mod common;

use std::ops::Range;

use common::{Plain, RED, Stream, WHITE, pdf, pixels};
use justpdf_core::PdfDocument;
use justpdf_core::annot::redact::apply_redactions;
use justpdf_core::writer::DocumentModifier;

fn redacted(content: &str, annotation: &str) -> PdfDocument {
    let annotation = format!("<< /Type /Annot /Subtype /Redact /IC [1 0 0] {annotation} >>");
    let doc = pdf(&[
        Plain(
            "<< /Type /Catalog /Pages 2 0 R \
             /OCProperties << /OCGs [6 0 R] /D << /OFF [6 0 R] >> >> >>",
        ),
        Plain("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        Plain(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R \
             /Annots [5 0 R] /Resources << /ExtGState << /Faint << /ca 0.1 >> >> \
             /Properties << /Off 6 0 R >> >> >>",
        ),
        Stream("", content),
        Plain(&annotation),
        Plain("<< /Type /OCG /Name (Off) >>"),
    ]);
    let mut modifier = DocumentModifier::from_document(&doc).unwrap();
    apply_redactions(&mut modifier, &doc, 0).unwrap();
    PdfDocument::from_bytes(modifier.build().unwrap()).unwrap()
}

#[track_caller]
fn assert_covers(doc: &PdfDocument, covered: &[(Range<usize>, Range<usize>)], case: &str) {
    for (i, pixel) in pixels(doc, 0).chunks(4).enumerate() {
        let (x, y) = (i % 100, i / 100);
        let is_covered = covered
            .iter()
            .any(|(xs, ys)| xs.contains(&x) && ys.contains(&y));
        let expected = if is_covered { RED } else { WHITE };
        assert_eq!(pixel[..3], expected, "{case}: pixel ({x}, {y})");
    }
}

#[test]
fn the_cover_is_painted_over_the_area_whatever_state_the_content_leaves() {
    for content in [
        "",
        "0.5 0 0 0.5 0 0 cm",
        "q 0.5 0 0 0.5 0 0 cm",
        "q q 0.5 0 0 0.5 0 0 cm Q 0.5 0 0 0.5 0 0 cm",
        "Q 0.5 0 0 0.5 0 0 cm",
        "0.5 0 0 0.5 0 0 cm Q",
        "0.5 0 0 0.5 0 0 cm q Q Q Q 0.5 0 0 0.5 0 0 cm q",
        "0 0 20 20 re W n",
        "0 0 20 20 re W n Q",
        "/Faint gs",
        "0 0 m 90 0 l 90 30 l",
        "/OC /Off BDC",
        "/OC /Off BDC /Span BMC 0.5 0 0 0.5 0 0 cm",
    ] {
        let doc = redacted(content, "/Rect [10 60 50 80]");
        assert_covers(&doc, &[(10..50, 20..40)], content);
    }
}

#[test]
fn the_cover_leaves_what_lies_between_the_quadrilaterals() {
    for content in [
        "0.5 0 0 0.5 0 0 cm",
        "q 0 0 5 5 re W Q",
        "q 0 0 5 5 re W Q n",
        "0 0 5 5 re W q n Q",
        "0 0 5 5 re n W",
        "q W Q",
        "q W",
    ] {
        let doc = redacted(
            content,
            "/Rect [10 20 50 80] /QuadPoints [10 80 50 80 10 60 50 60 10 40 50 40 10 20 50 20]",
        );
        assert_covers(&doc, &[(10..50, 20..40), (10..50, 60..80)], content);
    }
}
