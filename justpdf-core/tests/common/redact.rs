use justpdf_core::PdfDocument;
use justpdf_core::annot::redact::apply_redactions;
use justpdf_core::writer::DocumentModifier;

use crate::pdf::pdf;

pub fn document(
    catalog_entries: &str,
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
        (
            1,
            format!("<< /Type /Catalog /Pages 2 0 R {catalog_entries} >>"),
        ),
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
