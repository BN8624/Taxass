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

fn footer_font(d: &mut Document, base: &str) -> Dictionary {
    let embedded = base == "DejaVuSans";
    let mut font = dictionary! {
        "Type" => "Font", "Subtype" => if base == "Times-Roman" { "Type1" } else { "TrueType" },
        "BaseFont" => base, "Encoding" => "WinAnsiEncoding"
    };
    if base != "Times-Roman" {
        let mut desc = dictionary! {
            "Type" => "FontDescriptor", "FontName" => base, "Flags" => 32,
            "FontBBox" => vec![(-1100).into(), (-500).into(), 1800.into(), 1300.into()],
            "ItalicAngle" => 0, "Ascent" => 930, "Descent" => -240, "CapHeight" => 730, "StemV" => 80,
        };
        if embedded {
            let ttf = include_bytes!("review-fixtures/footer-dejavu.ttf");
            desc.set(
                "FontFile2",
                d.add_object(Stream::new(dictionary! { "Length1" => ttf.len() as i64 }, ttf.to_vec())),
            );
        }
        font.set("FontDescriptor", d.add_object(desc));
        font.set("FirstChar", 32);
        font.set("LastChar", 121);
        font.set("Widths", Object::Array(vec![650.into(); 90]));
    }
    font
}

fn unchanged_rows(pdf: &[u8]) {
    let result = prepare_bytes(BOOK, pdf).unwrap().confirm();
    assert_eq!(result.rows.len(), 31);
    assert!(result.rows.iter().all(|r| r.difference() == Some(0)));
    assert_eq!(row(&result, 30).pdf, Ok(53_400));
}

#[test]
fn standard_times_footer_keeps_all_31_amounts() {
    check_footer("Times-Roman", "Printed by Test");
}
#[test]
fn unembedded_arial_footer_keeps_all_31_amounts() {
    check_footer("Arial", "Printed by Test");
}
#[test]
fn embedded_winansi_truetype_footer_keeps_all_31_amounts() {
    check_footer("DejaVuSans", "Printed by Test");
}

#[test]
fn ordinary_page_numbers_in_supported_pdf_footers_preserve_all_amounts() {
    for font in ["Times-Roman", "Arial"] {
        check_footer(font, "Page 1");
    }
}

fn check_footer(base: &str, text: &str) {
    let pdf = document(|d, p, s| {
        let font = footer_font(d, base);
        let id = d.add_object(font);
        add_resource(d, p, "Font", "Footer", id);
        format!("{s}\nq 0 g BT /Footer 8 Tf 30 10 Td ({text}) Tj ET Q\n")
    });
    unchanged_rows(&pdf);
}

#[test]
fn resaved_fixed_title_preserves_all_31_amounts() {
    let pdf = document(|d, _, s| {
        let title = d
            .objects
            .values()
            .filter_map(|o| o.as_dict().ok())
            .find(|f| f.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Type3"))
            .unwrap();
        let procs = title.get_deref(b"CharProcs", d).unwrap().as_dict().unwrap();
        let id = procs.get(b"HFT1").unwrap().as_reference().unwrap();
        let st = d.get_object_mut(id).unwrap().as_stream_mut().unwrap();
        let src = String::from_utf8(st.get_plain_content().unwrap()).unwrap();
        st.set_plain_content(format!("% print export\r\n{}\n", src.replace("331 760 m", "331.0   760 m")).into_bytes());
        s
    });
    unchanged_rows(&pdf);
}

// Preserve the actual Writer-produced glyph codes, cmap and embedded outlines.
// Only translate its single printed line into the bottom margin of the synthetic form.
#[test]
fn libreoffice_exported_footer_preserves_all_31_amounts() {
    let src = Document::load_mem(include_bytes!("review-fixtures/footer-libreoffice.pdf")).unwrap();
    let page = src.get_pages()[&1];
    let res = src.get_dictionary(page).unwrap().get_deref(b"Resources", &src).unwrap().as_dict().unwrap();
    let fonts = res.get_deref(b"Font", &src).unwrap().as_dict().unwrap();
    let mut f = fonts.get_deref(b"F1", &src).unwrap().as_dict().unwrap().clone();
    let mut desc = f.get_deref(b"FontDescriptor", &src).unwrap().as_dict().unwrap().clone();
    let file = desc.get_deref(b"FontFile2", &src).unwrap().clone();
    let unicode = f.get_deref(b"ToUnicode", &src).unwrap().clone();
    let mut body = pdf_extract::content::Content::decode(&src.get_page_content(page).unwrap()).unwrap();
    body.operations.retain(|o| o.operator == "TJ");
    assert_eq!(body.operations.len(), 1);
    let show = String::from_utf8(body.encode().unwrap()).unwrap();
    let pdf = document(|d, p, s| {
        desc.set("FontFile2", d.add_object(file));
        f.set("ToUnicode", d.add_object(unicode));
        f.set("FontDescriptor", d.add_object(desc));
        let font = d.add_object(f);
        add_resource(d, p, "Font", "Footer", font);
        format!("{s}\nq 0 g BT /Footer 8 Tf 30 10 Td {show} ET Q\n")
    });
    unchanged_rows(&pdf);
}
