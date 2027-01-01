mod common;

use common::{Obj, Plain, Stream, pdf, pixels, rgb};
use justpdf_core::page::collect_pages;
use justpdf_core::writer::merge_documents;
use justpdf_core::{JustPdfError, PdfDict, PdfDocument, PdfObject};

const BLACK: [u8; 3] = [0, 0, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const APPEARANCE: &str = "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << >>";

/// A 100 × 100 page with a signature at `[10 20 50 40]`, drawn as `appearance`
/// over `content`, whose `/Flat0` is a blue square.
fn signed_page(content: &str, widget: &str, appearance: &str) -> PdfDocument {
    let field = format!(
        "<< /Type /Annot /Subtype /Widget /FT /Sig /T (Signature) /P 3 0 R /V 6 0 R \
         /AP << /N 7 0 R >> {widget} >>"
    );
    let objects: Vec<Obj> = vec![
        Plain("<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [5 0 R] /SigFlags 3 >> >>"),
        Plain(
            "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 100 100] \
             /Resources << /XObject 8 0 R >> >>",
        ),
        Plain("<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Annots [5 0 R] >>"),
        Stream("", content),
        Plain(&field),
        Plain("<< /Type /Sig /Filter /Adobe.PPKLite /ByteRange [0 0 0 0] >>"),
        Stream(APPEARANCE, appearance),
        Plain("<< /Flat0 9 0 R >>"),
        Stream(APPEARANCE, "0 0 1 rg 0 0 10 10 re f"),
    ];
    pdf(&objects)
}

fn merged(doc: &PdfDocument) -> PdfDocument {
    assert!(merge_documents(&[doc], false).is_err());
    let bytes = merge_documents(&[doc], true).unwrap();
    PdfDocument::from_bytes(bytes).unwrap()
}

fn page_dict(doc: &PdfDocument) -> PdfDict {
    let page = doc.resolve(&collect_pages(doc).unwrap()[0].page_ref);
    page.unwrap().as_dict().unwrap().clone()
}

fn has_annotations(doc: &PdfDocument) -> bool {
    page_dict(doc).contains_key(b"Annots")
}

#[test]
fn a_signature_stays_drawn_whatever_state_the_content_leaves() {
    let black_by_default = "1 0 8 10 re f";
    for (content, balanced) in [
        ("", ""),
        (
            "q 1 0 0 1 60 60 cm /Flat0 Do Q",
            "q 1 0 0 1 60 60 cm /Flat0 Do Q",
        ),
        ("1 0 0 rg 60 60 20 20 re f", "q 1 0 0 rg 60 60 20 20 re f Q"),
        (
            "1 0 0 rg 0.5 0 0 0.5 0 0 cm 60 60 20 20 re f",
            "q 1 0 0 rg 30 30 10 10 re f Q",
        ),
        (
            "0.5 0 0 0.5 0 0 cm Q 1 0 0 rg 60 60 20 20 re f",
            "q 1 0 0 rg 30 30 10 10 re f Q",
        ),
        (
            "q q 0 1 0 rg 0.5 0 0 0.5 0 0 cm 60 60 20 20 re f",
            "q 0 1 0 rg 30 30 10 10 re f Q",
        ),
        ("0 1 0 rg 60 60 20 20 re W n", ""),
        ("0 1 0 rg 60 60 20 20 re W", ""),
        ("0 1 0 rg 60 60 20 20 re", ""),
        ("BT 3 Tr 0 1 0 rg", ""),
        (
            "/Span BMC 1 0 0 rg 60 60 20 20 re f",
            "q 1 0 0 rg 60 60 20 20 re f Q",
        ),
        (
            "1 0 0 rg 0.5 0 0 0.5 0 0 cm 60 60 20 20 re f % end",
            "q 1 0 0 rg 30 30 10 10 re f Q",
        ),
        (
            "q 1 0 0 rg 60 60 20 20 re f Q % end",
            "q 1 0 0 rg 60 60 20 20 re f Q",
        ),
        ("(abc", ""),
        ("[1 2", ""),
        ("<41", ""),
        ("<< /Key", ""),
        ("BI /W 1", ""),
        ("1 2", ""),
    ] {
        let signed = |content| signed_page(content, "/Rect [10 20 50 40]", black_by_default);
        let after = merged(&signed(content));
        assert!(!has_annotations(&after), "{content}");
        assert_eq!(rgb(&after, 30, 70), BLACK, "{content}");
        assert!(
            pixels(&signed(balanced), 0) == pixels(&after, 0),
            "{content}"
        );
    }
}

#[test]
fn a_signature_is_drawn_under_a_name_the_page_does_not_use() {
    let content = "q 1 0 0 1 60 60 cm /Flat0 Do Q";
    let after = merged(&signed_page(
        content,
        "/Rect [10 20 50 40]",
        "1 0 8 10 re f",
    ));
    assert_eq!(rgb(&after, 65, 35), BLUE);
    assert_eq!(rgb(&after, 30, 70), BLACK);
}

#[test]
fn a_signature_that_shows_nothing_is_not_drawn() {
    for widget in [
        "/Rect [10 20 50 40] /F 2",
        "/Rect [10 20 50 40] /F 32",
        "/Rect [0 0 0 0]",
        "",
    ] {
        let doc = signed_page("1 0 0 rg 60 60 20 20 re f", widget, "0 0 10 10 re f");
        let after = merged(&doc);
        assert!(!has_annotations(&after), "{widget}");
        assert!(page_dict(&after).get_ref(b"Contents").is_some(), "{widget}");
        assert!(pixels(&doc, 0) == pixels(&after, 0), "{widget}");
    }
}

#[test]
fn a_signature_is_drawn_after_the_source_stream_that_cannot_be_parsed() {
    let content = format!("{}{} rg % end", "[".repeat(70), "]".repeat(70));
    let after = merged(&signed_page(
        &content,
        "/Rect [10 20 50 40]",
        "1 0 8 10 re f",
    ));
    let page = page_dict(&after);
    let text = |entry: &PdfObject| {
        let PdfObject::Stream { dict, data } =
            after.resolve(entry.as_reference().unwrap()).unwrap()
        else {
            panic!("not a stream");
        };
        String::from_utf8(after.decode_stream(&dict, &data).unwrap()).unwrap()
    };
    let contents: Vec<_> = page
        .get_array(b"Contents")
        .unwrap()
        .iter()
        .map(text)
        .collect();
    assert_eq!(contents[..3], ["q\n", &content, "\nQ\n"]);
    assert!(contents[3].contains("/Flat1 Do"), "{}", contents[3]);
    assert_eq!(contents.len(), 4);
}

#[test]
fn the_refusal_names_the_signed_input() {
    let doc = signed_page("", "", "");
    let Err(JustPdfError::MergeInput { index, source }) = merge_documents(&[&doc], false) else {
        panic!("not refused");
    };
    assert_eq!(index, 0);
    assert!(matches!(*source, JustPdfError::SignedDocument));
}
