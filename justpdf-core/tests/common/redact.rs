use justpdf_core::PdfDocument;
use justpdf_core::annot::redact::apply_redactions;
use justpdf_core::object::PdfObject;
use justpdf_core::writer::DocumentModifier;

use crate::bytes::contains;
use crate::pdf::pdf;

pub fn stream(entries: &str, content: &str) -> String {
    format!(
        "<< /Length {} {entries} >>\nstream\n{content}\nendstream",
        content.len()
    )
}

pub fn document(
    pages_entries: &str,
    first_page: u32,
    pages: &[String],
    objects: &[(u32, String)],
) -> Vec<u8> {
    let kids: String = (first_page..)
        .take(pages.len())
        .map(|num| format!("{num} 0 R "))
        .collect();
    let mut all = vec![
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        (
            2,
            format!(
                "<< /Type /Pages /Kids [{kids}] /Count {} {pages_entries} >>",
                pages.len()
            ),
        ),
    ];
    for (num, entries) in (first_page..).zip(pages) {
        all.push((
            num,
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] {entries} >>"),
        ));
    }
    all.extend_from_slice(objects);
    pdf(&all)
}

pub fn with_redactions_applied(bytes: &[u8]) -> (PdfDocument, DocumentModifier) {
    let doc = PdfDocument::from_bytes(bytes.to_vec()).unwrap();
    let mut modifier = DocumentModifier::from_document(&doc).unwrap();
    apply_redactions(&mut modifier, &doc, 0).unwrap();
    (doc, modifier)
}

pub fn assert_not_in_file(output: &[u8], text: &[u8]) {
    assert!(!contains(output, text), "the raw output holds the text");
    let doc = PdfDocument::from_bytes(output.to_vec()).unwrap();
    for r in doc.object_refs() {
        let object = doc.resolve(&r).unwrap();
        if let PdfObject::Stream { dict, data } = &object {
            let decoded = doc.decode_stream(dict, data).unwrap();
            assert!(!contains(&decoded, text), "object {r:?} holds the text");
        }
    }
}
