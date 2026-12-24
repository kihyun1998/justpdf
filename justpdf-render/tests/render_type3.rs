//! Type3 glyphs: the raster and SVG renderers run each code's CharProc
//! (ISO 32000-2 §9.6.4, #226).

mod common;

use common::{Obj, Plain, RED, Stream, WHITE, bounds, numbers, page, pixels};
use justpdf_core::PdfDocument;
use justpdf_render::render_page_to_svg;
use roxmltree::{Document, Node};

const BLUE: [u8; 3] = [0, 0, 255];
const GREEN: [u8; 3] = [0, 255, 0];

/// [x0, y0, x1, y1] in points, y up.
type Rect = [f64; 4];
type Painted = ([u8; 3], Rect);

/// Entries of a 1000-unit Type3 font whose codes 65, 66 and 67 are the glyphs
/// /A, /B and /C, each 1000 wide.
const ENTRIES: &str = "/FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] \
                       /Encoding << /Differences [65 /A /B /C] >>";

fn type3(entries: &str) -> String {
    format!(
        "<< /Type /Font /Subtype /Type3 /FirstChar 65 /LastChar 67 \
         /Widths [1000 1000 1000] {entries} >>"
    )
}

/// A page with `/F1` (object 5), a font of [`ENTRIES`] whose `/A`, `/B`, … run the
/// streams `procs` (objects 6 on).
fn show(content: &str, procs: &[&str]) -> PdfDocument {
    show_with("", "", content, procs, vec![])
}

/// [`show`] with entries added to the font and the page's resources; `rest` are
/// the objects after the CharProcs.
fn show_with(
    font_entries: &str,
    resources: &str,
    content: &str,
    procs: &[&str],
    rest: Vec<Obj>,
) -> PdfDocument {
    let names: String = ["A", "B", "C"]
        .iter()
        .zip(procs)
        .enumerate()
        .map(|(i, (name, _))| format!("/{name} {} 0 R ", i + 6))
        .collect();
    let font = type3(&format!("{ENTRIES} /CharProcs << {names}>> {font_entries}"));
    let mut objects = vec![Plain(&font)];
    objects.extend(procs.iter().map(|body| Stream("", body)));
    objects.extend(rest);
    page(
        &format!("<< /Font << /F1 5 0 R >> {resources} >>"),
        content,
        objects,
    )
}

/// A glyph painting x 0–200, y 0–1000 of its 1000-unit em.
const BAR: &str = "1000 0 0 0 1000 1000 d1 0 0 200 1000 re f";

/// Shows `(A)` in red at 50 pt from (10, 40): [`BAR`] paints [`BAR_BOX`].
const SHOW_A: &str = "1 0 0 rg BT /F1 50 Tf 10 40 Td (A) Tj ET";
const BAR_BOX: Rect = [10.0, 40.0, 20.0, 90.0];

/// What a path element of a rectangle, or of a stroked horizontal or vertical
/// line, paints.
fn svg_painted(path: Node) -> Painted {
    let points: Vec<[f64; 2]> = numbers(path.attribute("d").unwrap())
        .chunks(2)
        .map(|p| [p[0], p[1]])
        .collect();
    let [mut x0, mut y0, mut x1, mut y1] = bounds(points);
    let mut colour = path.attribute("fill").unwrap();
    if colour == "none" {
        colour = path.attribute("stroke").unwrap();
        let half = numbers(path.attribute("stroke-width").unwrap())[0] / 2.0;
        if x0 == x1 {
            (x0, x1) = (x0 - half, x1 + half);
        } else {
            (y0, y1) = (y0 - half, y1 + half);
        }
    }
    let m = numbers(path.attribute("transform").unwrap());
    let corners = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]].map(|[x, y]| {
        [
            m[0] * x + m[2] * y + m[4],
            100.0 - (m[1] * x + m[3] * y + m[5]),
        ]
    });
    let rgb = numbers(colour);
    (
        [rgb[0] as u8, rgb[1] as u8, rgb[2] as u8],
        bounds(corners).map(|v| (v * 1000.0).round() / 1000.0),
    )
}

fn assert_svg_paints(doc: &PdfDocument, expected: &[Painted]) {
    let svg = render_page_to_svg(doc, 0).unwrap();
    let parsed = Document::parse(&svg).unwrap();
    assert!(
        !parsed
            .descendants()
            .any(|n| n.has_tag_name(("http://www.w3.org/2000/svg", "text"))),
        "{svg}"
    );
    let painted: Vec<Painted> = parsed
        .descendants()
        .filter(|n| n.tag_name().name() == "path")
        .filter(|n| !n.ancestors().any(|a| a.tag_name().name() == "defs"))
        .map(svg_painted)
        .collect();
    assert_eq!(painted, expected, "{svg}");
}

/// Asserts that the raster page is white but for the boxes, painted in order.
fn assert_raster_paints(doc: &PdfDocument, expected: &[Painted]) {
    let px = pixels(doc, 0);
    for y in 0..100 {
        for x in 0..100 {
            let (cx, cy) = (x as f64 + 0.5, 99.5 - y as f64);
            let colour = expected
                .iter()
                .rev()
                .find(|(_, [x0, y0, x1, y1])| *x0 < cx && cx < *x1 && *y0 < cy && cy < *y1)
                .map_or(WHITE, |(colour, _)| *colour);
            let at = (y * 100 + x) * 4;
            let close = (0..3).all(|c| px[at + c].abs_diff(colour[c]) <= 8);
            assert!(
                close,
                "({cx}, {cy}) is {:?}, not {colour:?}",
                &px[at..at + 3]
            );
        }
    }
}

fn assert_paints(doc: &PdfDocument, expected: &[Painted]) {
    assert_raster_paints(doc, expected);
    assert_svg_paints(doc, expected);
}

// ---- the glyph and its place ---------------------------------------------

#[test]
fn a_glyph_paints_what_its_char_proc_does() {
    let doc = show(SHOW_A, &[BAR]);
    assert_paints(&doc, &[(RED, BAR_BOX)]);
}

#[test]
fn each_glyph_is_placed_by_the_advance_of_those_before_it() {
    let square = "1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f";
    let doc = show(
        "1 0 0 rg BT /F1 20 Tf 10 40 Td (AB) Tj [(A) 500 (A)] TJ ET",
        &[BAR, square],
    );
    assert_paints(
        &doc,
        &[
            (RED, [10.0, 40.0, 14.0, 60.0]),
            (RED, [30.0, 40.0, 50.0, 60.0]),
            (RED, [50.0, 40.0, 54.0, 60.0]),
            (RED, [60.0, 40.0, 64.0, 60.0]),
        ],
    );
}

#[test]
fn a_glyph_goes_through_the_font_matrix_the_text_state_and_the_ctm() {
    // Glyph (0..200, 0..1000) through the font matrix is (0.1..0.3, -1..0);
    // through Tfs 40, Tz 50 and Ts 60 it is (2..6, 20..60).
    let matrix = "/FontMatrix [0.001 0 0 -0.001 0.1 0]";
    for (place, expected) in [
        ("1 0 0 1 10 20 Tm", [12.0, 40.0, 16.0, 80.0]),
        // Tm turns by 90°: (x, y) → (90 - y, 10 + x).
        ("0 1 -1 0 90 10 Tm", [30.0, 12.0, 70.0, 16.0]),
    ] {
        let doc = show_with(
            matrix,
            "",
            &format!("1 0 0 rg BT /F1 40 Tf 50 Tz 60 Ts {place} (A) Tj ET"),
            &[BAR],
            vec![],
        );
        assert_paints(&doc, &[(RED, expected)]);
    }
    let doc = show_with(
        matrix,
        "",
        "2 0 0 0.5 10 10 cm 1 0 0 rg BT /F1 40 Tf 50 Tz 60 Ts (A) Tj ET",
        &[BAR],
        vec![],
    );
    assert_paints(&doc, &[(RED, [14.0, 20.0, 22.0, 40.0])]);
}

#[test]
fn text_at_size_0_paints_nothing() {
    let stroke = "1000 0 d0 100 w 0 500 m 1000 500 l S 0 0 1000 1000 re f";
    let doc = show("BT /F1 0 Tf 50 50 Td (A) Tj ET", &[stroke]);
    assert_raster_paints(&doc, &[]);
}

#[test]
fn a_code_without_a_char_proc_paints_nothing_and_advances() {
    // B is named and has no CharProc, D (68) is not named and has no width.
    let doc = show("1 0 0 rg BT /F1 20 Tf 10 40 Td (BDA) Tj ET", &[BAR]);
    assert_paints(&doc, &[(RED, [30.0, 40.0, 34.0, 60.0])]);

    let no_procs = type3(ENTRIES);
    let doc = page(
        "<< /Font << /F1 5 0 R >> >>",
        SHOW_A,
        vec![Plain(&no_procs)],
    );
    assert_paints(&doc, &[]);
}

#[test]
fn invisible_text_paints_nothing_and_every_other_mode_paints_the_glyph() {
    for mode in 0..=7 {
        let doc = show(
            &format!("1 0 0 rg BT /F1 20 Tf {mode} Tr 10 40 Td (A) Tj 0 Tr (A) Tj ET"),
            &[BAR],
        );
        let second = (RED, [30.0, 40.0, 34.0, 60.0]);
        if mode == 3 || mode == 7 {
            assert_paints(&doc, &[second]);
        } else {
            assert_paints(&doc, &[(RED, [10.0, 40.0, 14.0, 60.0]), second]);
        }
    }
}

// ---- the font dictionary -------------------------------------------------

#[test]
fn indirect_char_procs_and_encoding_are_read_and_a_font_bbox_is_not_needed() {
    let font = type3("/FontMatrix [0.001 0 0 0.001 0 0] /CharProcs 7 0 R /Encoding 8 0 R");
    let doc = page(
        "<< /Font << /F1 5 0 R >> >>",
        SHOW_A,
        vec![
            Plain(&font),
            Stream("", BAR),
            Plain("<< /bar 6 0 R >>"),
            Plain("<< /Differences [65 /bar] >>"),
        ],
    );
    assert_paints(&doc, &[(RED, BAR_BOX)]);
}

#[test]
fn an_indirect_differences_array_names_the_glyphs() {
    let font = type3(
        "/FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /bar 6 0 R >> \
         /Encoding << /Differences 7 0 R >>",
    );
    let doc = page(
        "<< /Font << /F1 5 0 R >> >>",
        SHOW_A,
        vec![Plain(&font), Stream("", BAR), Plain("[65 /bar]")],
    );
    assert_paints(&doc, &[(RED, BAR_BOX)]);
}

#[test]
fn a_named_encoding_names_the_glyphs() {
    for encoding in [
        "/WinAnsiEncoding",
        "<< /BaseEncoding /WinAnsiEncoding /Differences [66 /other] >>",
    ] {
        let font = type3(&format!(
            "/FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /A 6 0 R >> /Encoding {encoding}"
        ));
        let doc = page(
            "<< /Font << /F1 5 0 R >> >>",
            SHOW_A,
            vec![Plain(&font), Stream("", BAR)],
        );
        assert_paints(&doc, &[(RED, BAR_BOX)]);
    }
}

// ---- colour --------------------------------------------------------------

#[test]
fn after_d1_the_glyph_paints_in_the_text_colour_whatever_it_sets() {
    for set in [
        "0 0 1 rg",
        "0.5 g",
        "1 0 0 0 k",
        "/DeviceRGB cs 0 0 1 sc",
        "/DeviceRGB cs 0 0 1 scn",
    ] {
        let doc = show(
            SHOW_A,
            &[&format!(
                "{set} 1000 0 0 0 1000 1000 d1 {set} 0 0 200 1000 re f"
            )],
        );
        assert_paints(&doc, &[(RED, BAR_BOX)]);
    }
}

#[test]
fn after_d1_strokes_paint_in_the_text_colour() {
    // A vertical line at x = 100 glyph units, 200 wide: the bar.
    for set in [
        "",
        "0 0 1 RG",
        "0.5 G",
        "1 0 0 0 K",
        "/DeviceRGB CS 0 0 1 SC",
        "/DeviceRGB CS 0 0 1 SCN",
    ] {
        let doc = show(
            &format!("0 1 0 RG {SHOW_A}"),
            &[&format!(
                "1000 0 0 0 1000 1000 d1 {set} 200 w 100 0 m 100 1000 l S"
            )],
        );
        assert_paints(&doc, &[(RED, BAR_BOX)]);
    }
}

#[test]
fn after_d1_a_form_the_glyph_draws_keeps_the_text_colour() {
    let doc = show_with(
        "/Resources << /XObject << /Fm 7 0 R >> >>",
        "",
        SHOW_A,
        &["1000 0 0 0 1000 1000 d1 /Fm Do"],
        vec![Stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 1000 1000]",
            "0 0 1 rg 0 0 200 1000 re f",
        )],
    );
    assert_paints(&doc, &[(RED, BAR_BOX)]);
}

#[test]
fn after_d1_a_d0_glyph_the_glyph_shows_keeps_the_text_colour() {
    let doc = show(
        SHOW_A,
        &[
            "1000 0 0 0 1000 1000 d1 BT /F1 1000 Tf (B) Tj ET",
            "1000 0 d0 0 0 1 rg 0 0 200 1000 re f",
        ],
    );
    assert_paints(&doc, &[(RED, BAR_BOX)]);
}

#[test]
fn after_d0_or_neither_the_glyph_paints_in_its_own_colours() {
    for start in ["1000 0 d0", ""] {
        let glyph = format!("{start} 0 0 200 1000 re f 0 0 1 rg 200 0 200 1000 re f");
        let after = "50 40 10 50 re f";
        let doc = show(&format!("{SHOW_A} {after}"), &[&glyph]);
        assert_paints(
            &doc,
            &[
                (RED, BAR_BOX),
                (BLUE, [20.0, 40.0, 30.0, 90.0]),
                (RED, [50.0, 40.0, 60.0, 90.0]),
            ],
        );
    }
}

#[test]
fn colour_is_obeyed_again_after_a_d1_glyph() {
    let doc = show(&format!("{SHOW_A} 0 1 0 rg 50 40 10 50 re f"), &[BAR]);
    assert_paints(&doc, &[(RED, BAR_BOX), (GREEN, [50.0, 40.0, 60.0, 90.0])]);
}

#[test]
fn a_d1_outside_a_glyph_does_not_lock_the_colour() {
    let doc = show("1000 0 0 0 1000 1000 d1 1 0 0 rg 10 40 10 50 re f", &[BAR]);
    assert_paints(&doc, &[(RED, BAR_BOX)]);
}

/// A 20-unit cell: red left half, blue right half.
const TILE: &str = "1 0 0 rg 0 0 10 20 re f 0 0 1 rg 10 0 10 20 re f";
const TILE_DICT: &str = "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 \
                         /BBox [0 0 20 20] /XStep 20 /YStep 20 /Resources << >>";

#[test]
fn a_d1_glyph_shown_in_a_pattern_paints_the_pattern_as_the_page_places_it() {
    let square = "1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f";
    let doc = show_with(
        "",
        "/Pattern << /P0 7 0 R >>",
        "/Pattern cs /P0 scn BT /F1 40 Tf 10 40 Td (A) Tj ET",
        &[square],
        vec![Stream(TILE_DICT, TILE)],
    );
    assert_raster_paints(
        &doc,
        &[
            (RED, [10.0, 40.0, 50.0, 80.0]),
            (BLUE, [10.0, 40.0, 20.0, 80.0]),
            (BLUE, [30.0, 40.0, 40.0, 80.0]),
        ],
    );
}

/// The bar as a stroke, so painted by the fill pattern and alpha of the text.
#[test]
fn a_d1_glyph_strokes_in_the_fill_pattern_and_alpha_of_the_text() {
    let line = "1000 0 0 0 1000 1000 d1 1000 w 500 0 m 500 1000 l S";
    let doc = show_with(
        "",
        "/Pattern << /P0 7 0 R >>",
        "/Pattern cs /P0 scn BT /F1 40 Tf 10 40 Td (A) Tj ET",
        &[line],
        vec![Stream(TILE_DICT, TILE)],
    );
    assert_raster_paints(
        &doc,
        &[
            (RED, [10.0, 40.0, 50.0, 80.0]),
            (BLUE, [10.0, 40.0, 20.0, 80.0]),
            (BLUE, [30.0, 40.0, 40.0, 80.0]),
        ],
    );

    let doc = show_with(
        "",
        "/ExtGState << /G0 << /ca 0.5 /CA 1 >> >>",
        "/G0 gs 1 0 0 rg BT /F1 40 Tf 10 40 Td (A) Tj ET",
        &[line],
        vec![],
    );
    assert_raster_paints(&doc, &[([255, 128, 128], [10.0, 40.0, 50.0, 80.0])]);
}

#[test]
fn a_d1_glyph_paints_a_stencil_image_in_the_colour_and_alpha_of_the_text() {
    let doc = show_with(
        "/Resources << /XObject << /Im 7 0 R >> >>",
        "/ExtGState << /G0 << /ca 0.5 >> >>",
        "/G0 gs 1 0 0 rg BT /F1 40 Tf 10 40 Td (A) Tj ET",
        &["1000 0 0 0 1000 1000 d1 1000 0 0 1000 0 0 cm /Im Do"],
        vec![Stream(
            "/Type /XObject /Subtype /Image /Width 8 /Height 1 /ImageMask true",
            "\0",
        )],
    );
    assert_raster_paints(&doc, &[([255, 128, 128], [10.0, 40.0, 50.0, 80.0])]);
}

#[test]
fn a_glyph_drawn_with_an_inline_stencil_paints_in_the_colour_of_the_text() {
    let doc = show(
        "1 0 0 rg BT /F1 40 Tf 10 40 Td (AA) Tj ET",
        &["1000 0 0 0 1000 1000 d1 500 0 0 1000 0 0 cm BI /W 1 /H 1 /IM true ID \0 EI"],
    );
    let boxes = [[10.0, 40.0, 30.0, 80.0], [50.0, 40.0, 70.0, 80.0]];
    assert_raster_paints(&doc, &boxes.map(|b| (RED, b)));

    let svg = render_page_to_svg(&doc, 0).unwrap();
    let parsed = Document::parse(&svg).unwrap();
    let placed: Vec<Rect> = parsed
        .descendants()
        .filter(|n| n.tag_name().name() == "image")
        .map(|n| {
            let m = numbers(n.attribute("transform").unwrap());
            bounds([[m[4], 100.0 - m[5]], [m[4] + m[0], 100.0 - m[5] - m[3]]])
                .map(|v| (v * 1000.0).round() / 1000.0)
        })
        .collect();
    assert_eq!(placed, boxes, "{svg}");
}

/// A 200-unit cell in glyph space is 10 pt wide on the page.
#[test]
fn a_pattern_a_d0_glyph_sets_is_placed_in_the_glyph() {
    let tile = "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 \
                /BBox [0 0 400 1000] /XStep 400 /YStep 1000 /Resources << >>";
    let doc = show_with(
        "/Resources << /Pattern << /P0 7 0 R >> >>",
        "",
        "BT /F1 50 Tf 10 40 Td (A) Tj ET",
        &["1000 0 d0 /Pattern cs /P0 scn 0 0 800 1000 re f"],
        vec![Stream(
            tile,
            "1 0 0 rg 0 0 200 1000 re f 0 0 1 rg 200 0 200 1000 re f",
        )],
    );
    assert_raster_paints(
        &doc,
        &[
            (RED, [10.0, 40.0, 50.0, 90.0]),
            (BLUE, [20.0, 40.0, 30.0, 90.0]),
            (BLUE, [40.0, 40.0, 50.0, 90.0]),
        ],
    );
}

#[test]
fn a_glyph_is_masked_by_the_soft_mask_of_the_text() {
    let doc = show_with(
        "",
        "/ExtGState << /G0 << /SMask << /S /Luminosity /G 7 0 R >> >> >>",
        "/G0 gs 1 0 0 rg BT /F1 40 Tf 0 40 Td (A) Tj 40 0 Td (A) Tj ET",
        &["1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f"],
        vec![Stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency >>",
            "1 g 50 0 50 100 re f",
        )],
    );
    assert_raster_paints(&doc, &[(RED, [50.0, 40.0, 80.0, 80.0])]);
}

/// The mask form's own colours, not the text's, make the mask.
#[test]
fn a_soft_mask_a_d1_glyph_sets_is_drawn_in_its_own_colours() {
    let doc = show_with(
        "/Resources << /ExtGState << /G0 << /SMask << /S /Luminosity /G 7 0 R >> >> >> >>",
        "",
        "0 g BT /F1 50 Tf 10 40 Td (A) Tj ET",
        &["1000 0 0 0 1000 1000 d1 /G0 gs 0 0 1000 1000 re f"],
        vec![Stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 1000 1000] /Group << /S /Transparency >>",
            "1 g 0 0 200 1000 re f",
        )],
    );
    assert_raster_paints(&doc, &[([0, 0, 0], BAR_BOX)]);
}

// ---- names ---------------------------------------------------------------

const RED_FORM: &str = "1 0 0 rg 0 0 200 1000 re f";
const BLUE_FORM: &str = "0 0 1 rg 0 0 200 1000 re f";
const FORM: &str = "/Type /XObject /Subtype /Form /BBox [0 0 1000 1000]";

#[test]
fn names_resolve_in_the_font_resources_then_the_pages() {
    let page_resources = "/XObject << /Fm 8 0 R >>";
    for (font_resources, expected) in [
        ("/Resources << /XObject << /Fm 7 0 R >> >>", RED),
        ("/Resources 9 0 R", RED),
        ("/Resources << >>", BLUE),
        ("", BLUE),
    ] {
        let doc = show_with(
            font_resources,
            page_resources,
            "BT /F1 50 Tf 10 40 Td (A) Tj ET",
            &["1000 0 d0 /Fm Do"],
            vec![
                Stream(FORM, RED_FORM),
                Stream(FORM, BLUE_FORM),
                Plain("<< /XObject << /Fm 7 0 R >> >>"),
            ],
        );
        assert_paints(&doc, &[(expected, BAR_BOX)]);
    }
}

#[test]
fn a_name_after_the_text_resolves_in_the_page_again() {
    let doc = show_with(
        "/Resources << /XObject << /Fm 7 0 R >> >>",
        "/XObject << /Fm 8 0 R >>",
        "BT /F1 50 Tf 10 40 Td (A) Tj ET 0.05 0 0 0.05 50 40 cm /Fm Do",
        &["1000 0 d0 /Fm Do"],
        vec![Stream(FORM, RED_FORM), Stream(FORM, BLUE_FORM)],
    );
    assert_paints(&doc, &[(RED, BAR_BOX), (BLUE, [50.0, 40.0, 60.0, 90.0])]);
}

/// `/F1` and `/F2` run the same CharProc, which shows `(A)` in the `/In` that
/// the `/Resources` of each font hold as a direct dictionary.
#[test]
fn a_direct_font_in_the_resources_of_a_font_is_that_fonts_own() {
    let outer = |glyph: u32| {
        let inner = type3(&format!("{ENTRIES} /CharProcs << /A {glyph} 0 R >>"));
        type3(&format!(
            "{ENTRIES} /CharProcs << /A 7 0 R >> /Resources << /Font << /In {inner} >> >>"
        ))
    };
    let (first, second) = (outer(8), outer(9));
    let direct = format!("<< /Font << /F1 {first} /F2 {second} >> >>");
    for resources in ["<< /Font << /F1 5 0 R /F2 6 0 R >> >>", direct.as_str()] {
        let doc = page(
            resources,
            "BT /F1 50 Tf 10 40 Td (A) Tj /F2 50 Tf -10 0 Td (A) Tj ET",
            vec![
                Plain(&first),
                Plain(&second),
                Stream("", "1000 0 d0 BT /In 1000 Tf (A) Tj ET"),
                Stream("", "1000 0 d0 1 0 0 rg 0 0 200 1000 re f"),
                Stream("", "1000 0 d0 0 0 1 rg 0 0 200 1000 re f"),
            ],
        );
        assert_paints(&doc, &[(RED, BAR_BOX), (BLUE, [0.0, 40.0, 10.0, 90.0])]);
    }
}

// ---- the nested stream ---------------------------------------------------

#[test]
fn nothing_a_glyph_leaves_open_reaches_the_page() {
    for open in [
        "q q 0 0 1 rg 9 0 0 9 0 0 cm",
        "Q Q Q",
        "0 0 1 1 re W n",
        "7 7 m 8 8 l",
    ] {
        let doc = show(
            &format!("q 1 0 0 1 5 0 cm {SHOW_A} 45 40 10 50 re f Q 0 0 5 5 re f"),
            &[&format!("1000 0 d0 0 0 200 1000 re f {open}")],
        );
        assert_paints(
            &doc,
            &[
                (RED, [15.0, 40.0, 25.0, 90.0]),
                (RED, [50.0, 40.0, 60.0, 90.0]),
                ([0, 0, 0], [0.0, 0.0, 5.0, 5.0]),
            ],
        );
    }
}

/// Glyph A shows itself, B shows A, which shows itself: each is painted once.
#[test]
fn a_glyph_that_shows_itself_is_not_run_again() {
    let nested = |inner: &str, x: u32| {
        format!("1000 0 d0 {x} 0 100 1000 re f BT /F1 1000 Tf 1 0 0 1 500 0 Tm ({inner}) Tj ET")
    };
    let (a, b) = (nested("A", 0), nested("A", 200));
    let doc = show(SHOW_A, &[&a, &b]);
    assert_paints(&doc, &[(RED, [10.0, 40.0, 15.0, 90.0])]);

    let doc = show("1 0 0 rg BT /F1 50 Tf 10 40 Td (B) Tj ET", &[&a, &b]);
    assert_paints(
        &doc,
        &[
            (RED, [20.0, 40.0, 25.0, 90.0]),
            (RED, [35.0, 40.0, 40.0, 90.0]),
        ],
    );
}

/// Glyph codes 0 to 39 each paint one 100-unit step of a staircase and show
/// the next code; the staircase stops at the depth limit forms have.
#[test]
fn nested_glyphs_stop_at_the_depth_forms_do() {
    let procs: Vec<String> = (0..40)
        .map(|i| {
            format!(
                "1000 0 d0 0 {} 1000 20 re f BT /F1 1000 Tf <{:02x}> Tj ET",
                i * 20,
                i + 1
            )
        })
        .collect();
    let names: String = (0..40).map(|i| format!("/g{i} {} 0 R ", i + 6)).collect();
    let codes: String = (0..40).map(|i| format!("/g{i} ")).collect();
    let font = type3(&format!(
        "/FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << {names}>> \
         /Encoding << /Differences [0 {codes}] >>"
    ));
    let mut objects = vec![Plain(&font)];
    objects.extend(procs.iter().map(|body| Stream("", body)));
    let doc = page(
        "<< /Font << /F1 5 0 R >> >>",
        "1 0 0 rg BT /F1 100 Tf <00> Tj ET",
        objects,
    );
    let steps: Vec<Painted> = (0..11)
        .map(|i| {
            (
                RED,
                [0.0, f64::from(i) * 2.0, 100.0, f64::from(i + 1) * 2.0],
            )
        })
        .collect();
    assert_paints(&doc, &steps);
}

#[test]
fn a_glyph_in_hidden_content_is_not_painted_and_advances() {
    let font = type3(&format!("{ENTRIES} /CharProcs << /A 6 0 R >>"));
    let doc = common::pdf(&[
        Plain(
            "<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [7 0 R] /D << /OFF [7 0 R] >> >> >>",
        ),
        Plain("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        Plain(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R \
             /Resources << /Font << /F1 5 0 R >> /Properties << /L 7 0 R >> >> >>",
        ),
        Stream(
            "",
            "1 0 0 rg BT /F1 20 Tf 10 40 Td /OC /L BDC (A) Tj EMC (A) Tj ET",
        ),
        Plain(&font),
        Stream("", BAR),
        Plain("<< /Type /OCG /Name (L) >>"),
    ]);
    assert_paints(&doc, &[(RED, [30.0, 40.0, 34.0, 60.0])]);
}
