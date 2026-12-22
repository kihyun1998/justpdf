use justpdf_core::PdfDocument;
use justpdf_core::page::get_page;
use justpdf_core::text::{PageText, TextChar, extract_page_text};

use crate::pdf::pdf;

pub fn stream(entries: &str, content: &str) -> String {
    format!(
        "<< /Length {} {entries} >>\nstream\n{content}\nendstream",
        content.len()
    )
}

pub fn cid_font(entries: &str) -> String {
    format!(
        "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /CIDTest \
         /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> {entries} >>"
    )
}

pub fn type0_chars<S: AsRef<str>>(
    font_entries: &str,
    text: &str,
    objects_from_6: &[S],
) -> Vec<TextChar> {
    type0_page(font_entries, text, objects_from_6).chars
}

pub fn type0_page<S: AsRef<str>>(font_entries: &str, text: &str, objects_from_6: &[S]) -> PageText {
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] \
         /Resources << /Font << /F1 4 0 R /F2 << /Type /Font /Subtype /Type1 \
         /BaseFont /Courier >> >> >> /Contents 5 0 R >>"
            .to_string(),
        format!("<< /Type /Font /Subtype /Type0 /BaseFont /CIDTest {font_entries} >>"),
        stream("", &format!("BT /F1 10 Tf {text} ET")),
    ];
    objects.extend(objects_from_6.iter().map(|body| body.as_ref().to_string()));
    let objects: Vec<(u32, String)> = (1..).zip(objects).collect();

    let doc = PdfDocument::from_bytes(pdf(&objects)).unwrap();
    let page = get_page(&doc, 0).unwrap();
    extract_page_text(&doc, &page).unwrap()
}

pub fn round(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}
