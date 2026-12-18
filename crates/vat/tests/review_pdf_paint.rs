use pdf_extract::{Dictionary, Document, Object, ObjectId, Stream, dictionary};
use vat::review::{Report, Row, prepare_bytes};

const BOOK: &[u8] = include_bytes!("review-fixtures/finalized.xlsx");
const PDF: &[u8] = include_bytes!("review-fixtures/return.pdf");
const AMOUNT: &str = "<35332c343030>";
const SHOW: &str = "[<35332c343030>]TJ";

fn document(change: impl FnOnce(&mut Document, ObjectId, String) -> String) -> Vec<u8> {
    let mut d = Document::load_mem(PDF).unwrap();
    let page = d.get_pages()[&1];
    let mut overlays = d.get_page_contents(page).into_iter().filter_map(|id| {
        let s = d.get_object(id).ok()?.as_stream().ok()?;
        let data = s.decompressed_content().unwrap_or_else(|_| s.content.clone());
        let data = String::from_utf8(data).ok()?;
        data.contains(SHOW).then_some((id, data))
    });
    let (stream, data) = overlays.next().unwrap();
    assert!(overlays.next().is_none());
    let data = change(&mut d, page, data);
    d.get_object_mut(stream).unwrap().as_stream_mut().unwrap().set_plain_content(data.into_bytes());
    let mut out = Vec::new();
    d.save_to(&mut out).unwrap();
    out
}

fn add_resource(d: &mut Document, p: ObjectId, kind: &str, name: &str, value: impl Into<Object>) {
    let mut resources = d.get_dictionary(p).unwrap().get_deref(b"Resources", d).unwrap().as_dict().unwrap().clone();
    let mut items =
        resources.get_deref(kind.as_bytes(), d).ok().and_then(|r| r.as_dict().ok()).cloned().unwrap_or_default();
    items.set(name, value);
    resources.set(kind, items);
    d.get_object_mut(p).unwrap().as_dict_mut().unwrap().set("Resources", resources);
}

fn row(report: &Report, n: u8) -> &Row {
    report.rows.iter().find(|r| r.item.starts_with(&format!("({n})")) && r.item.ends_with("세액")).unwrap()
}

fn report(pdf: &[u8]) -> Report {
    let r = prepare_bytes(BOOK, pdf).unwrap().confirm();
    assert_eq!(row(&r, 29).difference(), Some(0));
    r
}

#[test]
fn extracted_quotes_with_marked_content_and_opaque_gstate_keep_the_amount() {
    for (prefix, alias) in [("", "'"), ("0 0 ", "\"")] {
        let pdf = document(|d, p, s| {
            add_resource(d, p, "ExtGState", "Solid", dictionary! { "CA" => 1, "ca" => 1, "SMask" => "None" });
            s.replace(
                SHOW,
                &format!("/Artifact <<>> BDC /Note <<>> DP /Solid gs /DeviceCMYK cs 0 0 0 1 scn 0 TL {prefix}{AMOUNT} {alias} EMC"),
            )
        });
        assert_eq!(row(&report(&pdf), 30).pdf, Ok(53_400));
    }
}

#[test]
fn unsupported_color_and_transparency_make_only_overlapping_text_unreadable() {
    for setting in ["/Pattern cs /NotRendered scn", "/Fade gs", "/Mask gs", "/StrokeFade gs"] {
        let pdf = document(|d, p, s| {
            add_resource(d, p, "ExtGState", "Fade", dictionary! { "ca" => Object::Real(0.25) });
            add_resource(d, p, "ExtGState", "Mask", dictionary! { "SMask" => dictionary! { "S" => "Alpha" } });
            add_resource(d, p, "ExtGState", "StrokeFade", dictionary! { "CA" => Object::Real(0.25) });
            s.replace(SHOW, &format!("{setting} {AMOUNT} Tj"))
        });
        assert!(row(&report(&pdf), 30).pdf.is_err(), "{setting}");
    }
}

#[test]
fn form_text_and_shading_are_local_obstructions_not_absent_zeroes() {
    for command in ["/Cover Do", "/Shade sh"] {
        let pdf = document(|d, p, s| {
            let mut inherited = Dictionary::new();
            let fonts = d
                .get_dictionary(p)
                .unwrap()
                .get_deref(b"Resources", d)
                .unwrap()
                .as_dict()
                .unwrap()
                .get_deref(b"Font", d)
                .unwrap()
                .clone();
            inherited.set("Font", fonts);
            let form = d.add_object(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 12.into(), 7.into()],
                    "Resources" => inherited
                },
                b"BT /helv 7 Tf 1 1 Td (0) Tj ET".to_vec(),
            ));
            add_resource(d, p, "XObject", "Cover", form);
            add_resource(
                d,
                p,
                "Shading",
                "Shade",
                dictionary! {
                    "ShadingType" => 2, "ColorSpace" => "DeviceGray", "BBox" => vec![0.into(), 0.into(), 12.into(), 7.into()],
                    "Coords" => vec![0.into(), 0.into(), 12.into(), 0.into()],
                    "Function" => dictionary! {
                        "FunctionType" => 2, "Domain" => vec![0.into(), 1.into()], "C0" => vec![0.into()],
                        "C1" => vec![1.into()], "N" => 1
                    }
                },
            );
            let without = s.replace(SHOW, "");
            format!("{without}\nq 1 0 0 1 497 231 cm {command} Q\n")
        });
        let r = report(&pdf);
        assert!(row(&r, 30).pdf.is_err(), "{command}");
        assert_eq!(row(&r, 30).difference(), None);
    }
}
