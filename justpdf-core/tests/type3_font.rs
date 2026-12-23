//! A Type3 font's `/Widths` go from glyph space to text space through its
//! `/FontMatrix` (ISO 32000-2 §9.6.4).

#[path = "common/pdf.rs"]
mod pdf;

use justpdf_core::PdfDocument;
use justpdf_core::page::get_page;
use justpdf_core::text::{PageText, extract_page_text};
use pdf::pdf;

fn extracted(first_char: u32, entries: &str, objects_from_6: &[&str]) -> PageText {
    let content = "BT /F1 10 Tf 72 700 Td (AB C) Tj ET";
    let widths = "50 ".repeat(36);
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
         /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>"
            .to_string(),
        format!(
            "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 50 50] /CharProcs << >> \
             /Encoding << /Differences [65 /A /B /C] >> \
             /FirstChar {first_char} /LastChar {} /Widths [{widths}] {entries} >>",
            first_char + 35
        ),
        format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        ),
    ];
    objects.extend(objects_from_6.iter().map(|o| o.to_string()));
    let objects: Vec<(u32, String)> = (1..).zip(objects).collect();
    let doc = PdfDocument::from_bytes(pdf(&objects)).unwrap();
    let page = get_page(&doc, 0).unwrap();
    extract_page_text(&doc, &page).unwrap()
}

fn assert_xs(text: &PageText, expected: &[f64]) {
    let xs: Vec<f64> = text.chars.iter().map(|c| c.x).collect();
    assert!(
        xs.len() == expected.len() && xs.iter().zip(expected).all(|(x, e)| (x - e).abs() < 0.01),
        "{xs:?} != {expected:?}"
    );
}

#[test]
fn widths_go_through_the_font_matrix() {
    let text = extracted(32, "/FontMatrix [0.01 0 0 0.01 0 0]", &[]);
    assert_xs(&text, &[72.0, 77.0, 82.0, 87.0]);
    let word = &text.lines[0].words[0];
    assert_eq!(word.text, "AB");
    assert!((word.width - 10.0).abs() < 0.01, "{}", word.width);
}

#[test]
fn an_indirect_font_matrix_and_its_indirect_elements_are_read() {
    for (matrix, objects) in [
        ("/FontMatrix 6 0 R", ["[0.01 0 0 0.01 0 0]", "null"]),
        ("/FontMatrix 6 0 R", ["[7 0 R 0 0 7 0 R 0 0]", "0.01"]),
    ] {
        assert_xs(&extracted(32, matrix, &objects), &[72.0, 77.0, 82.0, 87.0]);
    }
}

#[test]
fn without_a_usable_font_matrix_widths_are_thousandths() {
    for matrix in [
        "",
        "/FontMatrix [0.01 0 0 0.01]",
        "/FontMatrix [9 0 R 0 0 0.01 0 0]",
    ] {
        assert_xs(&extracted(32, matrix, &[]), &[72.0, 72.5, 73.0, 73.5]);
    }
}

#[test]
fn a_code_outside_widths_advances_one_em_whatever_the_font_matrix() {
    let text = extracted(66, "/FontMatrix [0.01 0 0 0.01 0 0]", &[]);
    assert_xs(&text, &[72.0, 82.0, 87.0, 97.0]);
}
