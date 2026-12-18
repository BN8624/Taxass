use pdf_extract::{Document, Object};
use std::io::{Cursor, Read, Write};
use vat::review::{Row, prepare_bytes};
const X: &[u8] = include_bytes!("review-fixtures/finalized.xlsx");
const P: &[u8] = include_bytes!("review-fixtures/return.pdf");
fn r<'a>(rows: &'a [Row], prefix: &str) -> &'a Row {
    rows.iter().find(|r| r.item.starts_with(prefix) && r.item.ends_with("세액")).unwrap()
}
fn saved(mut d: Document) -> Vec<u8> {
    let mut b = vec![];
    d.save_to(&mut b).unwrap();
    b
}
fn pdf(f: impl FnOnce(&mut Document, pdf_extract::ObjectId)) -> Vec<u8> {
    let mut d = Document::load_mem(P).unwrap();
    let id = d.get_pages()[&1];
    f(&mut d, id);
    saved(d)
}
// Change exactly one overlay from the generated public-form fixture; never use a live PDF.
fn overlay(needle: &str, change: impl FnOnce(&str) -> String) -> Vec<u8> {
    pdf(|d, id| {
        let hits: Vec<_> = d
            .get_page_contents(id)
            .into_iter()
            .filter_map(|o| {
                let s = d.get_object(o).ok()?.as_stream().ok()?;
                let b = s.decompressed_content().unwrap_or_else(|_| s.content.clone());
                let text = String::from_utf8(b).ok()?;
                (text.contains(needle) && text.contains("/helv")).then_some((o, text))
            })
            .collect();
        assert_eq!(hits.len(), 1, "{needle}");
        let (o, text) = &hits[0];
        d.get_object_mut(*o).unwrap().as_stream_mut().unwrap().set_plain_content(change(text).into_bytes());
    })
}
fn sheet_edit(edit: impl FnOnce(String) -> String) -> Vec<u8> {
    let mut input = zip::ZipArchive::new(Cursor::new(X)).unwrap();
    let mut dst = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let mut edit = Some(edit);
    for i in 0..input.len() {
        let mut e = input.by_index(i).unwrap();
        if e.name().unwrap() == "xl/worksheets/sheet1.xml" {
            let mut s = String::new();
            e.read_to_string(&mut s).unwrap();
            let next = edit.take().unwrap()(s);
            dst.start_file(e.name().unwrap(), zip::write::SimpleFileOptions::default()).unwrap();
            dst.write_all(next.as_bytes()).unwrap();
        } else {
            dst.raw_copy_file(e).unwrap();
        }
    }
    assert!(edit.is_none());
    dst.finish().unwrap().into_inner()
}
fn change_cell(input: String, addr: &str, body: &str) -> String {
    let tag = format!("r=\"{addr}\"");
    let pos = input.find(&tag).unwrap();
    let start = pos + input[pos..].find('>').unwrap() + 1;
    let end = start + input[start..].find("</c>").unwrap();
    let mut result = input;
    result.replace_range(start..end, body);
    result
}
#[test]
fn unknown_and_blank_cells_are_not_zero_and_do_not_disable_other_rows() {
    for x in
        [sheet_edit(|s| change_cell(s, "R9", "<v></v>")), sheet_edit(|s| change_cell(s, "R9", "<f>1+1</f><v>2500</v>"))]
    {
        let t = prepare_bytes(&x, P).unwrap().confirm();
        assert!(r(&t.rows, "(15)").difference().is_none());
        assert!(r(&t.rows, "(30)").difference().is_none());
        assert_eq!(r(&t.rows, "(9)").difference(), Some(0));
    }
    let blank = overlay("240.87975 Tm", |_| String::new());
    let t = prepare_bytes(X, &blank).unwrap().confirm();
    assert!(r(&t.rows, "(29)").pdf.is_err());
    assert_eq!(r(&t.rows, "(20)").pdf, Ok(0));
}
#[test]
fn edited_formula_rejected_and_cached_zero_or_stale_value_ignored() {
    let bad = sheet_edit(|s| change_cell(s, "R34", "<f>R26</f><v>53400</v>"));
    let report = prepare_bytes(&bad, P).unwrap().confirm();
    assert!(r(&report.rows, "(30)").difference().is_none());
    for cached in [0, 999999] {
        let x =
            sheet_edit(|s| change_cell(s, "R34", &format!("<f>R26-R27-R28-R29-R30-R31-R32+R33</f><v>{cached}</v>")));
        assert_eq!(r(&prepare_bytes(&x, P).unwrap().confirm().rows, "(30)").workbook, Ok(53400));
    }
}
#[test]
fn final_can_agree_while_intermediate_lines_differ() {
    let p = overlay("240.87975 Tm", |s| s.replace("<313030>", "<313031>"));
    let t = prepare_bytes(X, &p).unwrap().confirm();
    assert_eq!(r(&t.rows, "(29)").difference(), Some(-1));
    assert_eq!(r(&t.rows, "(30)").difference(), Some(0));
}
#[test]
fn negative_refund_and_changed_green_input() {
    let p = overlay("<35332c343030>", |s| s.replace("<35332c343030>", "<2d343030>"));
    let x = sheet_edit(|s| change_cell(s, "R31", "<v>54800</v>"));
    let t = prepare_bytes(&x, &p).unwrap().confirm();
    let f = r(&t.rows, "(30)");
    assert_eq!((f.workbook.clone(), f.pdf.clone(), f.difference()), (Ok(-400), Ok(-400), Some(0)));
    assert_eq!(r(&t.rows, "(24)").difference(), Some(53800));
}
#[test]
fn unreadable_or_absent_registration_number_does_not_block_a_matching_pair() {
    // Remove all ten synthetic taxpayer-ID glyphs while preserving the printed blank form.
    let missing = pdf(|d, id| {
        let mut changed = 0;
        for oid in d.get_page_contents(id) {
            let stream = d.get_object_mut(oid).unwrap().as_stream_mut().unwrap();
            let bytes = stream.decompressed_content().unwrap_or_else(|_| stream.content.clone());
            let content = String::from_utf8_lossy(&bytes);
            if content.contains("674 Tm") && content.contains("/helv 7.5 Tf [<30>]") {
                stream.set_plain_content(Vec::new());
                changed += 1;
            }
        }
        assert_eq!(changed, 10);
    });
    let unreadable = overlay("413 674 Tm", |s| s.replace("<30>", "<2a>"));
    for bytes in [missing, unreadable] {
        let result = prepare_bytes(X, &bytes).unwrap().confirm();
        assert_eq!(result.identity.return_name, "가상상사");
        assert_eq!(r(&result.rows, "(30)").difference(), Some(0));
    }
}
#[test]
fn wrong_period_unchecked_kind_and_rotation_are_blocked() {
    let year = overlay("<32303236>", |s| s.replace("<32303236>", "<32303235>"));
    let kind = overlay("253.4 757.4 Tm", |_| String::new());
    let rot = pdf(|d, id| d.get_dictionary_mut(id).unwrap().set("Rotate", 90));
    for (p, needle) in [(year, "불일치"), (kind, "체크"), (rot, "회전")] {
        let e = prepare_bytes(X, &p).unwrap_err();
        assert!(e.contains(needle), "{e}")
    }
}
#[test]
fn duplicate_body_and_missing_text_are_blocked() {
    let twice = pdf(|d, id| {
        let pg = d.get_dictionary(id).unwrap();
        let parent = pg.get(b"Parent").unwrap().as_reference().unwrap();
        let pages = d.get_dictionary_mut(parent).unwrap();
        pages.set("Kids", Object::Array(vec![id.into(), id.into()]));
        pages.set("Count", 2);
    });
    assert!(prepare_bytes(X, &twice).unwrap_err().contains("두 번"));
    let empty = pdf(|d, id| {
        d.get_dictionary_mut(id).unwrap().set("Contents", Object::Array(vec![]));
    });
    assert!(prepare_bytes(X, &empty).unwrap_err().contains("텍스트"));
}
#[test]
fn invalid_amount_characters_are_never_a_number() {
    let p = overlay("<35332c343030>", |s| s.replace("<35332c343030>", "<312c3233>"));
    let t = prepare_bytes(X, &p).unwrap().confirm();
    assert!(r(&t.rows, "(30)").pdf.is_err());
    assert_eq!(r(&t.rows, "(29)").difference(), Some(0));
}

#[test]
fn encrypted_input_and_a_mid_row_amount_are_not_treated_as_a_match() {
    use pdf_extract::{EncryptionState, EncryptionVersion, Permissions};
    let encrypted = pdf(|d, _| {
        d.trailer.set("ID", Object::Array(vec![Object::String(vec![7; 16], pdf_extract::StringFormat::Literal); 2]));
        let conf = EncryptionVersion::V2 {
            document: d,
            owner_password: "synthetic-owner",
            user_password: "synthetic-user",
            key_length: 128,
            permissions: Permissions::all(),
        };
        let state = EncryptionState::try_from(conf).unwrap();
        d.encrypt(&state).unwrap();
    });
    assert!(prepare_bytes(X, &encrypted).unwrap_err().contains("암호"));
    let shifted = overlay("240.87975 Tm", |s| s.replace("240.87975 Tm", "235.7 Tm"));
    let t = prepare_bytes(X, &shifted).unwrap().confirm();
    assert!(r(&t.rows, "(29)").pdf.is_err());
}
