#[path = "common/pdf.rs"]
mod pdf;
#[path = "common/type0.rs"]
mod type0;

use justpdf_core::text::PageText;
use justpdf_core::text::search::{SearchOptions, search_page};
use type0::{cid_font, round, type0_chars, type0_page};

const TYPE0: &str = "/Encoding /Identity-H /DescendantFonts [6 0 R]";

fn courier_page(content: &str) -> PageText {
    type0_page(TYPE0, content, &[cid_font("")])
}

fn widths(content: &str) -> Vec<f64> {
    type0_chars(TYPE0, content, &[cid_font("")])
        .iter()
        .map(|c| round(c.width))
        .collect()
}

#[test]
fn text_sized_through_the_text_matrix_or_the_ctm_keeps_its_words_whole() {
    for content in [
        "/F2 12 Tf 72 700 Td (Hello World) Tj",
        "/F2 1 Tf 12 0 0 12 72 700 Tm (Hello World) Tj",
        "ET q 12 0 0 12 0 0 cm BT /F2 1 Tf 6 50 Td (Hello World) Tj ET Q BT",
    ] {
        let page = courier_page(content);
        assert_eq!(page.plain_text(), "Hello World", "{content}");
        let words: Vec<_> = page.lines[0]
            .words
            .iter()
            .map(|w| (w.text.as_str(), round(w.width)))
            .collect();
        assert_eq!(words, [("Hello", 36.0), ("World", 36.0)], "{content}");
    }
}

#[test]
fn a_character_is_as_wide_as_its_advance_on_the_page() {
    for (content, width) in [
        ("/F2 12 Tf (A) Tj", 7.2),
        ("/F2 1 Tf 12 0 0 12 72 700 Tm (A) Tj", 7.2),
        ("/F2 2 Tf 3 0 0 3 72 700 Tm (A) Tj", 3.6),
        ("/F2 1 Tf 20 0 0 10 72 700 Tm (A) Tj", 12.0),
        ("/F2 1 Tf 0 12 -12 0 72 700 Tm (A) Tj", 7.2),
        ("/F2 1 Tf -12 0 0 12 72 700 Tm (A) Tj", 7.2),
        ("/F2 1 Tf 10 0 7 10 72 700 Tm (A) Tj", 6.0),
        (
            "ET q 2 0 0 2 0 0 cm BT /F2 2 Tf 3 0 0 3 36 350 Tm (A) Tj ET Q BT",
            7.2,
        ),
    ] {
        assert_eq!(widths(content), [width], "{content}");
    }
}

#[test]
fn horizontal_scaling_applies_to_the_width_once() {
    for content in [
        "/F2 12 Tf 50 Tz 72 700 Td (A) Tj",
        "/F2 1 Tf 50 Tz 12 0 0 12 72 700 Tm (A) Tj",
    ] {
        assert_eq!(widths(content), [3.6], "{content}");
    }
}

#[test]
fn a_search_match_in_text_sized_through_the_text_matrix_is_boxed_whole() {
    let page = courier_page("/F2 1 Tf 12 0 0 12 72 700 Tm (Hello World) Tj");
    let options = SearchOptions::default();
    let [found] = &search_page(&page, "World", &options)[..] else {
        panic!("one match expected")
    };
    let quad = &found.quad;
    assert_eq!(
        (
            round(quad.x0),
            round(quad.y0),
            round(quad.x1),
            round(quad.y1)
        ),
        (115.2, 700.0, 151.2, 712.0)
    );
}
