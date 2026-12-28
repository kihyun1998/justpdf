#[path = "common/pdf.rs"]
mod pdf;

use justpdf_core::form::flatten_form;
use justpdf_core::page::get_page;
use justpdf_core::text::extract_page_text_string;
use justpdf_core::writer::DocumentModifier;
use justpdf_core::{PdfDocument, PdfObject};

fn stream(entries: &str, body: &str) -> String {
    format!(
        "<< {entries} /Length {} >>\nstream\n{body}\nendstream",
        body.len()
    )
}

fn document(contents: &str) -> PdfDocument {
    let page = format!(
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents {contents} \
         /Annots [10 0 R] \
         /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> >>"
    );
    PdfDocument::from_bytes(pdf::pdf(&[
        (
            1,
            "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [10 0 R] >> >>".to_string(),
        ),
        (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string()),
        (3, page),
        (4, stream("", "BT /F1 12 Tf 72 700 Td (Secret)% shown next")),
        (5, stream("", "Tj ET")),
        (6, "[4 0 R 5 0 R]".to_string()),
        (7, "[4 0 R 2 0 R 99 0 R 5 0 R]".to_string()),
        (8, stream("/Filter /FlateDecode", "not deflate data")),
        (9, "[4 0 R 5 0 R 8 0 R]".to_string()),
        (
            10,
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (f) /Rect [0 0 9 9] \
             /AP << /N 11 0 R >> >>"
                .to_string(),
        ),
        (
            11,
            stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 9 9]",
                "0 0 9 9 re f",
            ),
        ),
    ]))
    .unwrap()
}

fn page_text(doc: &PdfDocument) -> justpdf_core::Result<String> {
    extract_page_text_string(doc, &get_page(doc, 0).unwrap())
}

fn extract(contents: &str) -> justpdf_core::Result<String> {
    page_text(&document(contents))
}

#[test]
fn contents_that_refer_to_an_array_are_extracted() {
    for contents in ["[4 0 R 5 0 R]", "6 0 R"] {
        assert_eq!(extract(contents).unwrap().trim(), "Secret", "{contents}");
    }
}

#[test]
fn an_entry_of_contents_that_is_no_stream_is_passed_over() {
    for contents in ["[4 0 R 2 0 R 99 0 R 5 0 R]", "7 0 R"] {
        assert_eq!(extract(contents).unwrap().trim(), "Secret", "{contents}");
    }
    for contents in ["2 0 R", "99 0 R", "null", "[]"] {
        assert_eq!(extract(contents).unwrap(), "", "{contents}");
    }
}

#[test]
fn a_stream_of_contents_that_does_not_decode_is_an_error() {
    for contents in ["8 0 R", "[4 0 R 5 0 R 8 0 R]", "9 0 R"] {
        assert!(extract(contents).is_err(), "{contents}");
    }
}

#[test]
fn flattening_a_form_keeps_the_streams_of_contents() {
    let streams = ["4 0 R", "5 0 R"];
    for (contents, kept) in [
        ("[4 0 R 5 0 R]", &streams[..]),
        ("6 0 R", &streams),
        ("6 5 R", &["6 5 R"]),
        ("4 0 R", &["4 0 R"]),
    ] {
        let doc = document(contents);
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        flatten_form(&mut modifier, &doc).unwrap();
        let flat = PdfDocument::from_bytes(modifier.build().unwrap()).unwrap();

        let page = flat.resolve(&get_page(&flat, 0).unwrap().page_ref).unwrap();
        let entries = page.as_dict().unwrap().get_array(b"Contents").unwrap();
        let entries: Vec<String> = entries
            .iter()
            .map(|entry| match entry {
                PdfObject::Reference(r) => format!("{} {} R", r.obj_num, r.gen_num),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(entries[1..entries.len() - 1], *kept, "{contents}");
        assert_eq!(
            page_text(&flat).unwrap().trim(),
            page_text(&doc).unwrap().trim(),
            "{contents}"
        );
    }
}
