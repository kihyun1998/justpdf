#[path = "common/pdf.rs"]
mod pdf;

use justpdf_core::PdfDocument;
use justpdf_core::page::get_page;
use justpdf_core::text::extract_page_text_string;

fn stream(entries: &str, body: &str) -> String {
    format!(
        "<< {entries} /Length {} >>\nstream\n{body}\nendstream",
        body.len()
    )
}

fn extract(contents: &str) -> justpdf_core::Result<String> {
    let page = format!(
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents {contents} \
         /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> >>"
    );
    let doc = PdfDocument::from_bytes(pdf::pdf(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string()),
        (3, page),
        (4, stream("", "BT /F1 12 Tf 72 700 Td (Secret)% shown next")),
        (5, stream("", "Tj ET")),
        (6, "[4 0 R 5 0 R]".to_string()),
        (7, "[4 0 R 2 0 R 99 0 R 5 0 R]".to_string()),
        (8, stream("/Filter /FlateDecode", "not deflate data")),
        (9, "[4 0 R 5 0 R 8 0 R]".to_string()),
    ]))
    .unwrap();
    extract_page_text_string(&doc, &get_page(&doc, 0).unwrap())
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
