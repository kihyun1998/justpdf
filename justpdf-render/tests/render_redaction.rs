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

#[test]
fn what_lies_beside_the_area_is_painted_as_before_when_a_pattern_or_a_soft_mask_goes() {
    let tile = "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 \
                /Resources << >>";
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 100 100]";
    let group = format!("{form} /Group << /S /Transparency /CS /DeviceGray >>");
    for (case, content, patterns_left, masks_left) in [
        (
            "a pattern a removed and a kept fill use",
            "/Pattern cs /P scn 0 0 40 90 re f 60 10 30 80 re f",
            true,
            true,
        ),
        (
            "a pattern only a removed fill uses",
            "0 0 1 rg /Pattern cs /P scn 0 0 40 90 re f 0 1 0 rg 60 10 30 80 re B",
            false,
            true,
        ),
        (
            "a state that sets a soft mask and an opacity",
            "/Masked gs 0 0 40 90 re f /Unmasked gs 0 0 1 rg 60 10 30 80 re f",
            true,
            false,
        ),
        (
            "a soft mask kept content is painted under",
            "/Masked gs 0 0 40 90 re f 0 0 1 rg 60 10 30 80 re f",
            true,
            true,
        ),
        (
            "a soft mask over a group that sets none inside",
            "/Masked gs 0 0 40 90 re f 1 0 0 1 60 10 cm /Group Do",
            true,
            true,
        ),
        (
            "a soft mask replaced inside a form that is no group",
            "/Masked gs 0 0 40 90 re f 1 0 0 1 60 10 cm /Plain Do",
            true,
            false,
        ),
        (
            "a soft mask over a group that paints nothing",
            "/Masked gs 0 0 40 90 re f /Empty Do /Unmasked gs 60 10 30 80 re f",
            true,
            false,
        ),
        (
            "a pattern restored after the removed fill",
            "/Pattern cs /P scn q 1 0 0 rg 0 0 40 90 re f Q 60 10 30 80 re f",
            true,
            true,
        ),
        (
            "a pattern a form inherits",
            "/Pattern cs /P scn q 0 0 40 90 re f Q 1 0 0 1 60 10 cm /Fm Do",
            true,
            true,
        ),
        (
            "a pattern selected between a saved and a restored state",
            "0 0 1 rg q /Pattern cs /P scn 0 0 40 90 re f Q 60 10 30 80 re f",
            false,
            true,
        ),
    ] {
        let doc = pdf(&[
            Plain("<< /Type /Catalog /Pages 2 0 R >>"),
            Plain("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
            Plain(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R \
                 /Annots [5 0 R] /Resources << /Pattern << /P 6 0 R >> \
                 /XObject << /Fm 8 0 R /Group 9 0 R /Plain 10 0 R /Empty 11 0 R >> \
                 /ExtGState << /Unmasked << /SMask /None >> \
                 /Masked << /ca 0.5 /SMask << /S /Luminosity /G 7 0 R >> >> >> >> >>",
            ),
            Stream("", content),
            Plain("<< /Type /Annot /Subtype /Redact /Rect [0 0 50 100] >>"),
            Stream(tile, "1 0 0 rg 0 0 5 5 re f 0 1 1 rg 5 5 5 5 re f"),
            Stream(&group, "1 g 0 0 100 50 re f 0.5 g 0 50 100 50 re f"),
            Stream(form, "0 0 30 80 re f"),
            Stream(&group, "/Unmasked gs 0 0 1 rg 0 0 30 80 re f"),
            Stream(form, "/Unmasked gs 0 0 1 rg 0 0 30 80 re f"),
            Stream(&group, "/Unmasked gs"),
        ]);
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        apply_redactions(&mut modifier, &doc, 0).unwrap();
        let after = PdfDocument::from_bytes(modifier.build().unwrap()).unwrap();
        let holds = |num| after.object_refs().any(|r| r.obj_num == num);
        assert_eq!(holds(6), patterns_left, "{case}: the pattern");
        assert_eq!(holds(7), masks_left, "{case}: the soft mask");

        let beside = |doc: &PdfDocument| {
            let pixels = pixels(doc, 0);
            let pixels = pixels.chunks(4).enumerate().filter(|(i, _)| i % 100 >= 50);
            pixels.map(|(_, pixel)| pixel.to_vec()).collect::<Vec<_>>()
        };
        let before = beside(&doc);
        assert!(before.iter().any(|pixel| pixel[..3] != WHITE), "{case}");
        assert!(beside(&after) == before, "{case}: what lies beside changed");
    }
}
