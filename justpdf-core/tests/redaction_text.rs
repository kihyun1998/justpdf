#[path = "common/bytes.rs"]
mod bytes;
#[path = "common/false_count.rs"]
mod false_count;
#[path = "common/file.rs"]
mod file;
#[path = "common/missing.rs"]
mod missing;
#[path = "common/page.rs"]
mod page;
#[path = "common/pdf.rs"]
mod pdf;
#[path = "common/redact.rs"]
mod redact;
#[path = "common/shared_nodes.rs"]
mod shared_nodes;

use bytes::contains;
use false_count::page_tree_with_an_inner_count;
use file::{assert_not_in_file, stream};
use justpdf_core::PdfDocument;
use justpdf_core::annot::redact::apply_redactions;
use justpdf_core::error::JustPdfError;
use justpdf_core::object::{PdfDict, PdfObject};
use justpdf_core::page::collect_pages;
use justpdf_core::text::extract_page_text;
use justpdf_core::writer::DocumentModifier;
use missing::without_object;
use page::page_content;
use redact::{document, with_redactions_applied};
use shared_nodes::{PAGES, shared_node_page_tree};

type Shown = Vec<(String, f64, f64)>;

const FONTS: &str = "/Font << /F1 5 0 R /F2 7 0 R /F3 14 0 R /F4 17 0 R >>";

const ZERO_WIDTH: u8 = b'z';

fn objects(content: &str, area: [f64; 4]) -> Vec<(u32, String)> {
    let widths: String = (0..=255)
        .map(|code| if code == ZERO_WIDTH { "0 " } else { "500 " })
        .collect();
    vec![
        (4, stream("", content)),
        (
            5,
            format!(
                "<< /Type /Font /Subtype /Type1 /BaseFont /Test /Encoding /WinAnsiEncoding \
                 /FirstChar 0 /LastChar 255 /Widths [{widths}] >>"
            ),
        ),
        (
            6,
            format!("<< /Type /Annot /Subtype /Redact /Rect {area:?} >>").replace(',', " "),
        ),
        (
            7,
            "<< /Type /Font /Subtype /Type0 /BaseFont /Test /Encoding /Identity-H \
             /DescendantFonts [8 0 R] >>"
                .into(),
        ),
        (
            8,
            "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Test /DW 500 /CIDSystemInfo \
             << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> >>"
                .into(),
        ),
        (
            14,
            "<< /Type /Font /Subtype /Type0 /BaseFont /Test /Encoding /Identity-V \
             /DescendantFonts [8 0 R] >>"
                .into(),
        ),
        (
            17,
            format!(
                "<< /Type /Font /Subtype /Type3 /FontMatrix [0.01 0 0 0.01 0 0] \
                 /FontBBox [0 0 50 50] /CharProcs << >> /Encoding << /Differences [65 /A /B /C] >> \
                 /FirstChar 0 /LastChar 255 /Widths [{}] >>",
                "50 ".repeat(256)
            ),
        ),
    ]
}

fn source(content: &str, area: [f64; 4]) -> Vec<u8> {
    let page = format!("/Contents 4 0 R /Annots [6 0 R] /Resources << {FONTS} >>");
    document("", "", 20, &[page], &objects(content, area))
}

fn redacted(content: &str, area: [f64; 4]) -> Vec<u8> {
    let (_, modifier) = with_redactions_applied(&source(content, area));
    modifier.build().unwrap()
}

fn shown(output: &[u8]) -> Shown {
    let doc = PdfDocument::from_bytes(output.to_vec()).unwrap();
    let page = collect_pages(&doc).unwrap().remove(0);
    extract_page_text(&doc, &page)
        .unwrap()
        .chars
        .into_iter()
        .map(|c| (c.unicode, c.x, c.y))
        .collect()
}

fn run(text: &str, start: (f64, f64), step: (f64, f64)) -> Shown {
    text.chars()
        .enumerate()
        .map(|(i, c)| {
            let i = i as f64;
            (c.to_string(), start.0 + i * step.0, start.1 + i * step.1)
        })
        .collect()
}

fn assert_shown(output: &[u8], expected: &[Shown]) {
    let actual = shown(output);
    let expected = expected.concat();
    let matches = actual.len() == expected.len()
        && actual
            .iter()
            .zip(&expected)
            .all(|(a, e)| a.0 == e.0 && (a.1 - e.1).abs() < 1e-6 && (a.2 - e.2).abs() < 1e-6);
    assert!(matches, "shown {actual:?}\nexpected {expected:?}");
}

#[test]
fn only_the_glyphs_in_the_area_go_and_the_rest_keep_their_positions() {
    let output = redacted(
        "BT /F1 10 Tf 20 100 Td (Name: SECRET end) Tj ET",
        [51.0, 95.0, 79.0, 105.0],
    );
    assert_not_in_file(&output, b"SECRET");
    assert_shown(
        &output,
        &[
            run("Name: ", (20.0, 100.0), (5.0, 0.0)),
            run(" end", (80.0, 100.0), (5.0, 0.0)),
        ],
    );
}

fn redacted_with_filter(filter: &str) -> justpdf_core::Result<Vec<u8>> {
    let hex: String = b"BT /F1 10 Tf 20 100 Td (SECRET end) Tj ET"
        .iter()
        .map(|b| format!("{b:02X}"))
        .chain([">".into()])
        .collect();
    let mut all = objects("", [15.0, 95.0, 49.0, 105.0]);
    all[0].1 = stream(&format!("/Filter {filter}"), &hex);
    all.push((15, "/ASCIIHexDecode".into()));
    all.push((16, "/Crypt".into()));
    let page = format!("/Contents 4 0 R /Annots [6 0 R] /Resources << {FONTS} >>");
    let doc = PdfDocument::from_bytes(document("", "", 20, &[page], &all)).unwrap();
    let mut modifier = DocumentModifier::from_document(&doc).unwrap();
    apply_redactions(&mut modifier, &doc, 0)?;
    modifier.build()
}

#[test]
fn text_in_a_content_stream_whose_filter_is_a_reference_is_erased() {
    for filter in ["15 0 R", "[15 0 R]"] {
        let output = redacted_with_filter(filter).unwrap();
        assert_not_in_file(&output, b"SECRET");
        assert_not_in_file(&output, b"534543524554");
        assert_shown(&output, &[run(" end", (50.0, 100.0), (5.0, 0.0))]);
    }
}

#[test]
fn redaction_fails_on_a_content_stream_with_more_filter_references_than_are_followed() {
    let filter = format!("[{}15 0 R]", "16 0 R ".repeat(8));
    assert!(redacted_with_filter(&filter).is_err());
}

#[test]
fn text_moved_by_a_rotated_cm_and_a_scaled_tm_is_erased_where_it_is_drawn() {
    let output = redacted(
        "0 1 -1 0 150 20 cm BT /F1 1 Tf 10 0 0 10 0 0 Tm (Name: SECRET end) Tj ET",
        [145.0, 51.0, 151.0, 79.0],
    );
    assert_not_in_file(&output, b"SECRET");
    assert_shown(
        &output,
        &[
            run("Name: ", (150.0, 20.0), (0.0, 5.0)),
            run(" end", (150.0, 80.0), (0.0, 5.0)),
        ],
    );
}

#[test]
fn an_area_beside_slanted_text_but_inside_its_bounding_box_erases_nothing() {
    let content = "1 1 -1 1 100 50 cm BT /F1 10 Tf (a) Tj ET";
    let beside = redacted(content, [90.0, 48.0, 92.0, 50.0]);
    assert_shown(&beside, &[run("a", (100.0, 50.0), (0.0, 0.0))]);
    let inside = redacted(content, [96.0, 55.0, 98.0, 57.0]);
    assert_shown(&inside, &[]);
}

fn kerned_text_without_its_middle() -> Vec<u8> {
    redacted(
        "BT /F1 10 Tf 20 100 Td [(AB) -200 (SEC) 100 (CD)] TJ ET",
        [33.0, 95.0, 45.0, 105.0],
    )
}

#[test]
fn glyphs_around_erased_ones_in_a_tj_array_keep_their_positions() {
    assert_shown(
        &kerned_text_without_its_middle(),
        &[
            run("AB", (20.0, 100.0), (5.0, 0.0)),
            run("CD", (46.0, 100.0), (5.0, 0.0)),
        ],
    );
}

#[test]
fn one_number_stands_for_neighbouring_erased_glyphs_and_kerning() {
    let doc = PdfDocument::from_bytes(kerned_text_without_its_middle()).unwrap();
    let content = page_content(&doc, 0);
    assert!(contains(&content, b"[(AB) -1600.0 (CD)] TJ"));
}

#[test]
fn a_glyph_whose_place_is_not_a_number_is_erased() {
    let huge = format!("1{}", "0".repeat(400));
    let output = redacted(
        &format!("BT /F1 10 Tf 1 0 0 1 {huge} 100 Tm (SECRET) Tj ET"),
        [10.0, 10.0, 20.0, 20.0],
    );
    assert_not_in_file(&output, b"SECRET");
}

#[test]
fn text_that_runs_into_the_area_loses_the_glyphs_inside() {
    let output = redacted(
        "BT /F1 10 Tf 20 100 Td (abcSECRET) Tj ET",
        [36.0, 95.0, 200.0, 105.0],
    );
    assert_not_in_file(&output, b"SECRET");
    assert_shown(&output, &[run("abc", (20.0, 100.0), (5.0, 0.0))]);
}

#[test]
fn erased_glyphs_leave_their_character_word_and_scaled_spacing() {
    let glyph = (5.0 + 2.0) / 2.0;
    let space = (5.0 + 2.0 + 3.0) / 2.0;
    let output = redacted(
        "BT /F1 10 Tf 2 Tc 3 Tw 50 Tz 20 100 Td (ab SEC cd) Tj ET",
        [28.0, 95.0, 43.0, 105.0],
    );
    assert_shown(
        &output,
        &[
            run("ab", (20.0, 100.0), (glyph, 0.0)),
            run(
                "cd",
                (20.0 + 5.0 * glyph + 2.0 * space, 100.0),
                (glyph, 0.0),
            ),
        ],
    );
}

#[test]
fn invisible_text_is_erased() {
    let output = redacted(
        "BT 3 Tr /F1 10 Tf 20 100 Td (SECRET end) Tj ET",
        [21.0, 95.0, 49.0, 105.0],
    );
    assert_not_in_file(&output, b"SECRET");
    assert_shown(&output, &[run(" end", (50.0, 100.0), (5.0, 0.0))]);
}

#[test]
fn only_the_type3_glyph_in_the_area_goes() {
    let output = redacted(
        "BT /F4 10 Tf 72 700 Td (AB C) Tj ET",
        [78.0, 701.0, 81.0, 704.0],
    );
    assert_shown(
        &output,
        &[
            run("A", (72.0, 700.0), (0.0, 0.0)),
            run(" C", (82.0, 700.0), (5.0, 0.0)),
        ],
    );
}

/// `content` redacted under `area`, `/F1` being the font dictionary `font`.
fn redacted_in(font: &str, content: &str, area: [f64; 4]) -> Vec<u8> {
    let mut objects = objects(content, area);
    objects.push((9, font.into()));
    let page = "/Contents 4 0 R /Annots [6 0 R] /Resources << /Font << /F1 9 0 R >> >>";
    let (_, modifier) =
        with_redactions_applied(&document("", "", 20, &[page.to_string()], &objects));
    modifier.build().unwrap()
}

#[test]
fn a_glyph_outside_widths_goes_with_an_area_within_one_em_of_it() {
    let font = "<< /Type /Font /Subtype /Type1 /BaseFont /Test /Encoding /WinAnsiEncoding \
                /FirstChar 97 /LastChar 97 /Widths [500] >>";
    let content = "BT /F1 10 Tf 20 100 Td (aSb) Tj 40 0 Td (a) Tj ET";
    let rest = run("a", (60.0, 100.0), (0.0, 0.0));
    let beside = redacted_in(font, content, [36.0, 95.0, 40.0, 105.0]);
    assert_shown(
        &beside,
        &[
            run("a", (20.0, 100.0), (0.0, 0.0)),
            run("Sb", (25.0, 100.0), (0.0, 0.0)),
            rest.clone(),
        ],
    );
    let right_part = redacted_in(font, content, [33.0, 95.0, 34.0, 105.0]);
    assert_shown(&right_part, &[run("a", (20.0, 100.0), (0.0, 0.0)), rest]);
}

#[test]
fn a_glyph_outside_widths_does_not_follow_the_erased_one_before_it() {
    let font = "<< /Type /Font /Subtype /Type1 /BaseFont /Test /Encoding /WinAnsiEncoding \
                /FirstChar 97 /LastChar 98 /Widths [500 0] >>";
    let content = "BT /F1 10 Tf 20 100 Td (a) Tj 200 80 Td (S) Tj ET";
    let area = [19.0, 95.0, 26.0, 110.0];
    let output = redacted_in(font, content, area);
    assert_shown(&output, &[run("S", (220.0, 180.0), (0.0, 0.0))]);
    let written_as_0 = redacted_in(font, &content.replace("(S)", "(b)"), area);
    assert_shown(&written_as_0, &[]);
}

#[test]
fn a_glyph_the_afm_does_not_name_goes_with_an_area_over_its_right_part() {
    // The substitute's `infinity` is 713 units wide.
    let output = redacted_in(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica \
         /Encoding << /Differences [65 /infinity] >> >>",
        "BT /F1 100 Tf 20 100 Td (A) Tj ET",
        [60.0, 110.0, 85.0, 140.0],
    );
    assert_shown(&output, &[]);
}

#[test]
fn text_in_a_font_with_neither_widths_nor_a_program_goes_where_its_substitute_draws_it() {
    let output = redacted_in(
        "<< /Type /Font /Subtype /TrueType /BaseFont /Arial >>",
        "BT /F1 10 Tf 20 100 Td (SECRET) Tj 60 0 Td (end) Tj ET",
        [19.0, 95.0, 60.0, 110.0],
    );
    let left: String = shown(&output).into_iter().map(|(c, ..)| c).collect();
    assert_eq!(left, "end");
}

#[test]
fn a_glyph_of_a_font_with_neither_widths_nor_a_program_goes_with_an_area_within_one_em_of_it() {
    // PDFium paints them at 20 to 86.75 and 29 to 108.5; the substitute has no
    // `uni0410`, and gives `m` 83.3 of its own font.
    for (font, encoding, area) in [
        (
            "Arial",
            "<< /Differences [65 /uni0410] >>",
            [60.0, 60.0, 95.0, 140.0],
        ),
        (
            "Verdana",
            "<< /Differences [65 /m] >>",
            [104.5, 60.0, 112.5, 140.0],
        ),
    ] {
        let font =
            format!("<< /Type /Font /Subtype /TrueType /BaseFont /{font} /Encoding {encoding} >>");
        let content = "BT /F1 100 Tf 20 100 Td (A) Tj ET";
        assert_shown(&redacted_in(&font, content, area), &[]);
        let past = redacted_in(&font, content, [121.0, 60.0, 130.0, 140.0]);
        assert_eq!(shown(&past).len(), 1, "{font}");
    }
}

#[test]
fn quote_operators_without_glyphs_still_move_the_line_and_set_the_spacing() {
    let output = redacted(
        "BT /F1 10 Tf 14 TL 20 150 Td (top) Tj (SECRET) ' 3 2 (SECRET) \" (it is) ' ET",
        [10.0, 119.0, 190.0, 147.0],
    );
    assert_not_in_file(&output, b"SECRET");
    assert_shown(
        &output,
        &[
            run("top", (20.0, 150.0), (5.0, 0.0)),
            run("it ", (20.0, 108.0), (7.0, 0.0)),
            run("is", (44.0, 108.0), (7.0, 0.0)),
        ],
    );
}

#[test]
fn a_zero_width_glyph_goes_on_contact_or_with_the_glyph_before_it() {
    let content = "BT /F1 10 Tf 20 100 Td (azzb) Tj ET";
    let a = run("a", (20.0, 100.0), (5.0, 0.0));
    let zz = run("zz", (25.0, 100.0), (0.0, 0.0));
    let b = run("b", (25.0, 100.0), (5.0, 0.0));
    for (area, expected) in [
        ([10.0, 95.0, 20.0, 105.0], vec![a.clone(), zz, b.clone()]),
        ([10.0, 95.0, 24.0, 105.0], vec![b.clone()]),
        ([25.0, 95.0, 25.0, 105.0], vec![a.clone(), b]),
        (
            [25.0, 110.0, 40.0, 120.0],
            vec![a.clone(), run("b", (25.0, 100.0), (5.0, 0.0))],
        ),
        ([25.0, 95.0, 40.0, 105.0], vec![a]),
    ] {
        assert_shown(&redacted(content, area), &expected);
    }
}

#[test]
fn text_at_size_zero_keeps_the_positions_its_spacing_gives() {
    let output = redacted(
        "BT /F1 0 Tf 7 Tc 20 100 Td (aSb) Tj /F1 10 Tf (c) Tj ET",
        [26.0, 95.0, 28.0, 105.0],
    );
    assert_shown(
        &output,
        &[
            run("ab", (20.0, 100.0), (14.0, 0.0)),
            run("c", (41.0, 100.0), (0.0, 0.0)),
        ],
    );
}

#[test]
fn a_font_without_a_resource_name_is_not_selected_by_name() {
    let mut objects = objects(
        "BT /G gs 7 Tc 20 100 Td (SECRETb) Tj ET",
        [10.0, 95.0, 61.0, 105.0],
    );
    objects.push((9, "<< /G << /Font [5 0 R 0] >> >>".into()));
    let page = "/Contents 4 0 R /Annots [6 0 R] /Resources << /ExtGState 9 0 R >>";
    let (_, modifier) =
        with_redactions_applied(&document("", "", 20, &[page.to_string()], &objects));
    let output = modifier.build().unwrap();
    assert_not_in_file(&output, b"SECRET");
    let doc = PdfDocument::from_bytes(output).unwrap();
    let content = page_content(&doc, 0);
    assert!(contains(&content, b"[(b)] TJ"));
    assert!(!contains(&content, b"Tf"));
}

#[test]
fn two_byte_codes_are_erased_whole() {
    let output = redacted(
        "BT /F2 10 Tf 20 100 Td <004100420043> Tj ET",
        [26.0, 95.0, 29.0, 105.0],
    );
    let xs: Vec<f64> = shown(&output).into_iter().map(|c| c.1).collect();
    assert_eq!(xs, [20.0, 30.0]);
}

#[test]
fn only_the_vertical_glyph_in_the_area_goes_and_the_rest_keep_their_positions() {
    let output = redacted(
        "BT /F3 10 Tf 100 150 Td <C380C381C382> Tj ET",
        [98.0, 132.0, 102.0, 136.0],
    );
    assert_shown(
        &output,
        &[
            run("À", (97.5, 141.2), (0.0, 0.0)),
            run("Â", (97.5, 121.2), (0.0, 0.0)),
        ],
    );
}

#[test]
fn erased_vertical_glyphs_leave_their_unscaled_spacing_and_adjustments() {
    let output = redacted(
        "BT /F3 10 Tf 2 Tc 3 Tw 50 Tz 100 150 Td [<C380C381> 200 <0020C382> -300 <C383>] TJ ET",
        [99.0, 124.0, 101.0, 132.0],
    );
    assert_shown(
        &output,
        &[
            run("À", (98.75, 141.2), (0.0, 0.0)),
            run("Ã", (98.75, 113.2), (0.0, 0.0)),
        ],
    );
}

#[test]
fn vertical_text_at_size_zero_keeps_the_positions_its_spacing_gives() {
    let output = redacted(
        "BT /F3 0 Tf -7 Tc 50 Tz 100 150 Td <C380C381C382> Tj ET",
        [98.0, 142.0, 102.0, 144.0],
    );
    assert_shown(&output, &[run("ÀÂ", (100.0, 150.0), (0.0, -14.0))]);
}

#[test]
fn state_set_in_an_emptied_text_object_reaches_the_next_one() {
    let output = redacted(
        "BT /F1 10 Tf 5 Tc 20 100 Td (SECRET) Tj ET BT 20 50 Td (ab) Tj ET",
        [10.0, 95.0, 190.0, 105.0],
    );
    assert_not_in_file(&output, b"SECRET");
    assert_shown(&output, &[run("ab", (20.0, 50.0), (10.0, 0.0))]);
}

#[test]
fn an_emptied_text_object_does_not_say_where_its_text_was() {
    let output = redacted(
        "/F1 10 Tf BT 23 101 Td (SECRET) Tj 0 -3 Td [(SEC) 77 (RET)] TJ ET",
        [10.0, 90.0, 190.0, 110.0],
    );
    let doc = PdfDocument::from_bytes(output).unwrap();
    let content = String::from_utf8(page_content(&doc, 0)).unwrap();
    for left in ["BT", "Td", "TJ", "ET\n"] {
        assert!(!content.contains(left), "{content}");
    }
}

#[test]
fn strings_the_interpreter_does_not_read_do_not_stay_in_a_showing_operator() {
    for show in [
        "() (SECRET) Tj",
        "(ab) (SECRET) Tj",
        "(ab) (SECRET) '",
        "1 (SECRET) Tj",
        "[(SECRET)] Tj",
        "(SECRET) TJ",
        "[(ab) [(SECRET)] /SECRET << /A (SECRET) >>] TJ",
        "[(ab)] (SECRET) TJ",
        "(SECRET) \"",
        "1 2 (ab) (SECRET) \"",
        "1 2 [(SECRET)] \"",
    ] {
        for area in [[10.0, 95.0, 190.0, 105.0], [190.0, 5.0, 195.0, 10.0]] {
            let content = format!("BT /F1 10 Tf 20 100 Td {show} ET");
            assert_not_in_file(&redacted(&content, area), b"SECRET");
        }
    }
}

#[test]
fn marked_content_around_an_erased_glyph_loses_its_replacement_text() {
    let secrets = "/ActualText (SECRET) /Alt (SECRET) /E (SECRET)";
    let output = redacted(
        &format!(
            "/P << /MCID 3 {secrets} >> BDC BT /F1 10 Tf 20 100 Td \
             /Span << /Lang (en) {secrets} >> BDC (SECRET) Tj EMC \
             /Span << /ActualText (kept) >> BDC ( end) Tj EMC ET EMC \
             /Span << /Alt (after) >> BDC BT 20 50 Td (ab) Tj ET EMC"
        ),
        [21.0, 95.0, 49.0, 105.0],
    );
    assert_not_in_file(&output, b"SECRET");
    let doc = PdfDocument::from_bytes(output).unwrap();
    let content = page_content(&doc, 0);
    for kept in [
        "/MCID 3",
        "/Lang (en)",
        "/ActualText (kept)",
        "/Alt (after)",
    ] {
        assert!(contains(&content, kept.as_bytes()), "{kept} is gone");
    }
    assert!(!contains(&content, b"/E "));
}

#[test]
fn replacement_text_outside_the_property_list_operand_goes_too() {
    for section in [
        "/Span << /MCID 4 (junk) /ActualText (SECRET) >> BDC",
        "/Span << /MCID 4 >> << /ActualText (SECRET) >> BDC",
        "/Span << /ActualText (SECRET) >> BMC",
    ] {
        let content = format!("{section} BT /F1 10 Tf 20 100 Td (SECRET) Tj ET EMC");
        let output = redacted(&content, [21.0, 95.0, 49.0, 105.0]);
        assert_not_in_file(&output, b"SECRET");
    }
}

fn resolved_dict(doc: &PdfDocument, obj: &PdfObject) -> PdfDict {
    match obj {
        PdfObject::Reference(r) => doc.resolve(r).unwrap().as_dict().unwrap().clone(),
        other => other.as_dict().unwrap().clone(),
    }
}

fn entry(doc: &PdfDocument, dict: &PdfDict, key: &[u8]) -> PdfDict {
    resolved_dict(doc, dict.get(key).unwrap())
}

fn property_lists(doc: &PdfDocument, page_index: usize) -> PdfDict {
    let page = collect_pages(doc).unwrap().remove(page_index);
    let resources = resolved_dict(doc, &page.resources_ref.unwrap());
    entry(doc, &resources, b"Properties")
}

const NAMED: &str = "/Span /P1 BDC BT /F1 10 Tf 20 100 Td (SECRET) Tj ET EMC \
                     /Span /P2 BDC BT 20 50 Td (ab) Tj ET EMC";

fn with_property_lists(pages_entries: &str, pages: &[&str]) -> Vec<u8> {
    let pages: Vec<String> = pages
        .iter()
        .map(|entries| format!("/Contents 4 0 R {entries}"))
        .collect();
    let mut objects = objects(NAMED, [21.0, 95.0, 49.0, 105.0]);
    objects.extend([
        (9, format!("<< {FONTS} /Properties 10 0 R >>")),
        (10, "<< /P1 11 0 R /P2 12 0 R /P3 11 0 R >>".into()),
        (
            11,
            "<< /MCID 0 /Alt (SECRET) /E (SECRET) /ActualText 13 0 R >>".into(),
        ),
        (12, "<< /MCID 1 /ActualText (kept) >>".into()),
        (13, "(SECRET)".into()),
    ]);
    document("", pages_entries, 20, &pages, &objects)
}

fn packed(source: &[u8]) -> Vec<u8> {
    let doc = PdfDocument::from_bytes(source.to_vec()).unwrap();
    let mut modifier = DocumentModifier::from_document(&doc).unwrap();
    let packed = modifier.pack_object_streams(100).unwrap();
    let output = modifier.build_with_xref_stream(&packed).unwrap();
    assert!(contains(&output, b"/ObjStm"));
    output
}

#[test]
fn a_named_property_list_around_an_erased_glyph_leaves_the_file() {
    let source = with_property_lists("", &["/Resources 9 0 R /Annots [6 0 R]"]);
    for source in [packed(&source), source] {
        let (_, modifier) = with_redactions_applied(&source);
        let output = modifier.build().unwrap();
        assert_not_in_file(&output, b"SECRET");
        let doc = PdfDocument::from_bytes(output).unwrap();
        let lists = property_lists(&doc, 0);
        for name in [b"P1", b"P3"] {
            let list = entry(&doc, &lists, name);
            assert_eq!(list.get_i64(b"MCID"), Some(0));
            assert_eq!(list.len(), 1, "{list:?}");
        }
        assert_eq!(
            entry(&doc, &lists, b"P2").get_string(b"ActualText"),
            Some(&b"kept"[..])
        );
    }
}

#[test]
fn a_property_list_written_in_place_leaves_the_file() {
    let lists = "<< /P1 << /MCID 0 /Alt (SECRET) >> /P2 << >> >>";
    let resources = |properties: &str| format!("<< {FONTS} /Properties {properties} >>");
    for (entry, object) in [
        ("9 0 R".to_string(), resources(lists)),
        (resources("9 0 R"), lists.to_string()),
        (resources(lists), "null".to_string()),
    ] {
        let page = format!("/Contents 4 0 R /Annots [6 0 R] /Resources {entry}");
        let mut objects = objects(NAMED, [21.0, 95.0, 49.0, 105.0]);
        objects.push((9, object));
        let (_, modifier) = with_redactions_applied(&document("", "", 20, &[page], &objects));
        assert_not_in_file(&modifier.build().unwrap(), b"SECRET");
    }
}

#[test]
fn a_change_made_to_the_resources_before_redacting_is_kept() {
    let source = with_property_lists("", &["/Resources 9 0 R /Annots [6 0 R]"]);
    let doc = PdfDocument::from_bytes(source).unwrap();
    let mut modifier = DocumentModifier::from_document(&doc).unwrap();
    let mut resources = modifier
        .find_object_pub(9)
        .unwrap()
        .as_dict()
        .unwrap()
        .clone();
    resources.insert(b"Added".to_vec(), PdfObject::Bool(true));
    modifier.set_object(9, PdfObject::Dict(resources));
    apply_redactions(&mut modifier, &doc, 0).unwrap();
    let output = modifier.build().unwrap();
    assert_not_in_file(&output, b"SECRET");
    let doc = PdfDocument::from_bytes(output).unwrap();
    let page = collect_pages(&doc).unwrap().remove(0);
    let resources = page.resources_ref.unwrap();
    let resources = resources.as_dict().unwrap();
    assert_eq!(resources.get(b"Added"), Some(&PdfObject::Bool(true)));
}

#[test]
fn a_property_list_another_page_uses_stays_there() {
    let shared = "/Resources 9 0 R";
    let first = "/Annots [6 0 R]";
    for source in [
        with_property_lists("", &[&format!("{shared} {first}"), shared]),
        with_property_lists(shared, &[first, ""]),
    ] {
        let (_, modifier) = with_redactions_applied(&source);
        let doc = PdfDocument::from_bytes(modifier.build().unwrap()).unwrap();
        let list = |page| entry(&doc, &property_lists(&doc, page), b"P1");
        assert_eq!(list(0).len(), 1);
        assert_eq!(list(1).get_string(b"Alt"), Some(&b"SECRET"[..]));
        assert_eq!(list(1).len(), 4);
    }
}

#[test]
fn redaction_fails_when_an_object_it_needs_is_nowhere_in_the_file() {
    let area = [0.0, 0.0, 200.0, 200.0];
    let mut all = objects("BT /F1 10 Tf 20 100 Td (SECRET) Tj ET", area);
    all.push((9, "[6 0 R]".into()));
    all.push((10, "[4 0 R]".into()));
    let page =
        |contents: u32| format!("/Contents {contents} 0 R /Annots 9 0 R /Resources << {FONTS} >>");
    let apply = |bytes: Vec<u8>| {
        let doc = PdfDocument::from_bytes(bytes).unwrap();
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        apply_redactions(&mut modifier, &doc, 0)
    };
    let mut failed = Vec::new();
    for (contents, missing) in [(4, 4), (4, 6), (4, 9), (10, 4), (10, 10)] {
        let source = document("", "", 20, &[page(contents)], &all);
        assert!(apply(source.clone()).is_ok());
        let result = apply(without_object(source, missing));
        if matches!(&result, Err(JustPdfError::ObjectNotFound { obj_num, .. }) if *obj_num == missing)
        {
            failed.push((contents, missing));
        }
    }
    assert_eq!(failed, [(4, 4), (4, 6), (4, 9), (10, 4), (10, 10)]);

    let without_page = apply(without_object(document("", "", 20, &[page(4)], &all), 20));
    assert!(
        matches!(without_page, Err(JustPdfError::InvalidObject { .. })),
        "{without_page:?}"
    );
}

fn secret_on_the_second_page(root: &str, inner_count: usize) -> PdfDocument {
    let mut all = objects(
        "BT /F1 10 Tf 20 100 Td (SECRET) Tj ET",
        [0.0, 0.0, 200.0, 200.0],
    );
    all.extend(page_tree_with_an_inner_count(
        root,
        inner_count,
        &format!("/Contents 4 0 R /Annots [6 0 R] /Resources << {FONTS} >>"),
    ));
    PdfDocument::from_bytes(pdf::pdf(&all)).unwrap()
}

#[test]
fn the_page_at_an_index_is_redacted_where_a_count_below_the_root_is_false() {
    let doc = secret_on_the_second_page("/Kids [30 0 R 20 0 R] /Count 3", 1);
    let mut modifier = DocumentModifier::from_document(&doc).unwrap();
    apply_redactions(&mut modifier, &doc, 1).unwrap();
    assert_not_in_file(&modifier.build().unwrap(), b"SECRET");
}

#[test]
fn redaction_is_refused_where_the_pages_cannot_be_listed() {
    let damaged = secret_on_the_second_page("/Kids [30 0 R 20 0 R 99 0 R] /Count 3", 1);
    let mut modifier = DocumentModifier::from_document(&damaged).unwrap();
    let results = [0, 1, 2].map(|index| apply_redactions(&mut modifier, &damaged, index));
    assert!(
        results
            .iter()
            .all(|result| matches!(result, Err(JustPdfError::InvalidObject { .. }))),
        "{results:?}"
    );

    let shared = PdfDocument::from_bytes(pdf::pdf(&shared_node_page_tree())).unwrap();
    let mut modifier = DocumentModifier::from_document(&shared).unwrap();
    let result = apply_redactions(&mut modifier, &shared, PAGES - 1);
    assert!(
        matches!(result, Err(JustPdfError::LimitExceeded { .. })),
        "{result:?}"
    );
}

#[test]
fn an_index_past_the_listed_pages_is_not_redacted_under_a_count_that_is_too_large() {
    let doc = secret_on_the_second_page("/Kids [30 0 R 20 0 R] /Count 6", 5);
    let mut modifier = DocumentModifier::from_document(&doc).unwrap();
    let result = apply_redactions(&mut modifier, &doc, 5);
    assert!(
        matches!(
            result,
            Err(JustPdfError::PageOutOfRange { index: 5, count: 3 })
        ),
        "{result:?}"
    );
}

#[test]
fn redacting_a_page_past_the_last_is_out_of_range() {
    let doc = PdfDocument::from_bytes(source("", [0.0; 4])).unwrap();
    let mut modifier = DocumentModifier::from_document(&doc).unwrap();
    let result = apply_redactions(&mut modifier, &doc, 1);
    assert!(
        matches!(
            result,
            Err(JustPdfError::PageOutOfRange { index: 1, count: 1 })
        ),
        "{result:?}"
    );
}

#[test]
fn an_annots_entry_naming_an_undefined_object_is_absent() {
    let page = format!("/Contents 4 0 R /Annots 99 0 R /Resources << {FONTS} >>");
    let content = "BT /F1 10 Tf 20 100 Td (kept) Tj ET";
    let source = document("", "", 20, &[page], &objects(content, [0.0; 4]));
    let (_, modifier) = with_redactions_applied(&source);
    assert_eq!(
        shown(&modifier.build().unwrap()).len(),
        shown(&source).len()
    );
}

#[test]
fn text_in_a_font_whose_cmap_holds_an_operand_nested_too_deep_is_erased() {
    let cmap = format!(
        "/Deep {}{} def 1 begincodespacerange <00> <FF> endcodespacerange \
         1 begincidrange <41> <5A> 65 endcidrange",
        "[".repeat(65),
        "]".repeat(65)
    );
    let mut objects = objects(
        "BT /F5 10 Tf 20 100 Td (ABCD) Tj ET",
        [31.0, 90.0, 60.0, 120.0],
    );
    objects.push((
        18,
        "<< /Type /Font /Subtype /Type0 /BaseFont /Test /Encoding 19 0 R \
         /DescendantFonts [8 0 R] >>"
            .into(),
    ));
    objects.push((19, stream("/Type /CMap /CMapName /Test", &cmap)));
    let page = "/Contents 4 0 R /Annots [6 0 R] /Resources << /Font << /F5 18 0 R >> >>";
    let source = document("", "", 20, &[page.to_string()], &objects);
    let (_, modifier) = with_redactions_applied(&source);
    let output = modifier.build().unwrap();

    assert_eq!(shown(&source).len(), 4);
    assert_eq!(shown(&output).len(), 2);
    assert_not_in_file(&output, b"CD");
}
