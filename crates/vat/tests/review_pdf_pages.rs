//! Only the first page supplies values. Unreadable attachments are not zero-valued forms.
use pdf_extract::{Document, Object, Stream};
use vat::review::prepare_bytes;

const XLSX: &[u8] = include_bytes!("review-fixtures/finalized.xlsx");
const PDF: &[u8] = include_bytes!("review-fixtures/return.pdf");

fn with_page(edit: impl FnOnce(&mut Document, pdf_extract::ObjectId)) -> Vec<u8> {
    let mut d = Document::load_mem(PDF).unwrap();
    let first = d.get_pages()[&1];
    let second = d.add_object(d.get_dictionary(first).unwrap().clone());
    let parent = d.get_dictionary(first).unwrap().get(b"Parent").unwrap().as_reference().unwrap();
    d.get_dictionary_mut(parent).unwrap().set("Kids", vec![Object::from(first), Object::from(second)]);
    d.get_dictionary_mut(parent).unwrap().set("Count", 2);
    edit(&mut d, second);
    let mut bytes = vec![];
    d.save_to(&mut bytes).unwrap();
    bytes
}

#[test]
fn textless_or_unreadable_later_page_does_not_block_body() {
    for content in [vec![], b"(unclosed string".to_vec()] {
        let p = with_page(|d, id| {
            let stream = d.add_object(Stream::new(Default::default(), content));
            let page = d.get_dictionary_mut(id).unwrap();
            page.set("Contents", Object::Reference(stream));
            page.set("Rotate", 90);
        });
        let report = prepare_bytes(XLSX, &p).unwrap().confirm();
        assert!(report.rows.iter().all(|row| row.difference() == Some(0)), "{:?}", report.rows);
    }
}

#[test]
fn separate_copy_of_body_is_detected_without_positional_extraction() {
    let p = with_page(|d, id| {
        d.get_dictionary_mut(id).unwrap().set("Rotate", 90);
    });
    let error = prepare_bytes(XLSX, &p).unwrap_err();
    assert!(error.contains("두 번"), "{error}");
}

fn with_edited_amount(content: Vec<u8>) -> Vec<u8> {
    let mut d = Document::load_mem(PDF).unwrap();
    let id = d.get_pages()[&1];
    let original = d
        .get_page_contents(id)
        .into_iter()
        .find(|&o| {
            let s = d.get_object(o).unwrap().as_stream().unwrap();
            let c = s.decompressed_content().unwrap_or_else(|_| s.content.clone());
            String::from_utf8_lossy(&c).contains("513.656 240.87975 Tm")
        })
        .unwrap();
    d.get_object_mut(original).unwrap().as_stream_mut().unwrap().set_plain_content(content);
    let mut bytes = vec![];
    d.save_to(&mut bytes).unwrap();
    bytes
}

#[test]
fn missing_amount_is_zero_but_an_unmapped_glyph_is_not() {
    let amounts = [
        (vec![], Ok(0)),
        (
            b"q BT 1 0 0 1 513.656 240.87975 Tm /SyntheticKR 8 Tf [<FFFF>]TJ ET Q".to_vec(),
            Err("(29): 보이는 금액인지 확인할 수 없습니다.".into()),
        ),
    ];
    for (content, expected) in amounts {
        let pdf = with_edited_amount(content);
        let report = prepare_bytes(XLSX, &pdf).unwrap().confirm();
        let amount = report.rows.iter().find(|r| r.item.starts_with("(29)") && r.item.ends_with("세액")).unwrap();
        assert_eq!(amount.pdf, expected, "{amount:?}");
    }
}
