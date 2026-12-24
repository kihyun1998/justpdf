//! Content-stream recursion in the renderer: pattern tiles, soft mask
//! forms and Form XObjects (#119), and how deep they nest (#122).

mod common;

use common::{Obj, Plain, RED, Stream, WHITE, page, pixels, rgb};
use justpdf_core::PdfDocument;
use justpdf_render::render_page_to_svg;

/// Tiling pattern 5: a 10×10 cell whose tile is `tile`.
fn tiling_pattern(tile: &str) -> Obj<'_> {
    Stream(
        "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 \
         /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >>",
        tile,
    )
}

// ---- pattern tiles ------------------------------------------------------

/// The tile sets its own colour and fills; the fill paints that colour
/// rather than the pattern being drawn.
#[test]
fn tile_fill_paints_its_colour_not_the_pattern() {
    let doc = page(
        "<< /Pattern << /P0 5 0 R >> >>",
        "/Pattern cs /P0 scn 0 0 100 100 re f",
        vec![tiling_pattern("1 0 0 rg 0 0 5 5 re f")],
    );
    assert_eq!(rgb(&doc, 2, 7), RED);
    assert_eq!(rgb(&doc, 7, 7), WHITE);
}

/// The tile fills without setting a colour; the fill does not re-enter
/// the pattern.
#[test]
fn tile_fill_without_colour_does_not_reenter_the_pattern() {
    let doc = page(
        "<< /Pattern << /P0 5 0 R >> >>",
        "/Pattern cs /P0 scn 0 0 100 100 re f",
        vec![tiling_pattern("0 0 5 5 re f")],
    );
    assert_ne!(rgb(&doc, 2, 7), WHITE);
    assert_eq!(rgb(&doc, 7, 7), WHITE);
}

/// The tile selects its own pattern again; the inner fill paints the fill
/// colour instead of re-entering the pattern.
#[test]
fn tile_selecting_its_own_pattern_renders() {
    let doc = page(
        "<< /Pattern << /P0 5 0 R >> >>",
        "/Pattern cs /P0 scn 0 0 100 100 re f",
        vec![tiling_pattern("/Pattern cs /P0 scn 0 0 5 5 re f")],
    );
    assert_eq!(rgb(&doc, 2, 7), [0, 0, 0]);
    assert_eq!(rgb(&doc, 7, 7), WHITE);
}

/// A device colour operator after `scn` leaves the Pattern space: the fill
/// is a solid colour, including where the tile is empty.
#[test]
fn device_fill_colour_replaces_the_pattern() {
    for (op, expected) in [("1 0 0 rg", RED), ("1 g", WHITE), ("0 1 1 0 k", RED)] {
        let content = format!("/Pattern cs /P0 scn {op} 0 0 100 100 re f");
        let doc = page(
            "<< /Pattern << /P0 5 0 R >> >>",
            &content,
            vec![tiling_pattern("0 0 1 rg 0 0 5 5 re f")],
        );
        assert_eq!(rgb(&doc, 2, 7), expected, "{op} at the tile's square");
        assert_eq!(rgb(&doc, 7, 7), expected, "{op} outside the tile's square");
    }
}

/// The stroke counterpart: `RG`, `G`, `K` leave the Pattern space.
#[test]
fn device_stroke_colour_replaces_the_pattern() {
    for (op, expected) in [("1 0 0 RG", RED), ("0 G", [0, 0, 0]), ("0 1 1 0 K", RED)] {
        let content = format!("/Pattern CS /P0 SCN {op} 20 w 0 50 m 100 50 l S");
        let doc = page(
            "<< /Pattern << /P0 5 0 R >> >>",
            &content,
            vec![tiling_pattern("0 0 1 rg 0 0 5 5 re f")],
        );
        assert_eq!(rgb(&doc, 7, 47), expected, "{op}");
    }
}

// ---- soft masks ---------------------------------------------------------

/// A pattern fill under a soft mask draws its tile without that mask. The
/// mask form is white on the right half, where the tile's square shows.
#[test]
fn tile_is_drawn_without_the_page_soft_mask() {
    let doc = page(
        "<< /Pattern << /P0 5 0 R >> /ExtGState << /GS0 << /SMask << /S /Luminosity /G 6 0 R >> >> >> >>",
        "/GS0 gs /Pattern cs /P0 scn 0 0 100 100 re f",
        vec![
            tiling_pattern("1 0 0 rg 0 0 5 5 re f"),
            Stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100]",
                "1 g 50 0 50 100 re f",
            ),
        ],
    );
    assert_eq!(rgb(&doc, 52, 7), RED);
    assert_eq!(
        rgb(&doc, 2, 7),
        WHITE,
        "the page's soft mask applies to the pattern fill"
    );
}

/// The soft mask form applies the ExtGState that installs it; the inner
/// application is skipped and the masked fill still paints.
#[test]
fn soft_mask_form_applying_its_own_gstate_renders() {
    let doc = page(
        "<< /ExtGState << /GS0 << /SMask << /S /Luminosity /G 5 0 R >> >> >> >>",
        "/GS0 gs 1 0 0 rg 0 0 100 100 re f",
        vec![Stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100]",
            "/GS0 gs 1 g 0 0 100 100 re f",
        )],
    );
    assert_eq!(rgb(&doc, 50, 50), RED);
}

// ---- Form XObjects ------------------------------------------------------

/// Form 5 shifts right by 20, fills a 10×10 square and draws itself; only
/// the first square is painted.
fn self_drawing_form() -> PdfDocument {
    page(
        "<< /XObject << /X0 5 0 R >> >>",
        "/X0 Do",
        vec![Stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100]",
            "1 0 0 1 20 0 cm 1 0 0 rg 0 0 10 10 re f /X0 Do",
        )],
    )
}

#[test]
fn form_drawing_itself_stops_at_the_first_repeat() {
    let doc = self_drawing_form();
    assert_eq!(rgb(&doc, 25, 95), RED);
    assert_eq!(rgb(&doc, 45, 95), WHITE);
}

/// Form 5 draws form 6, which draws form 5 again; the cycle stops when
/// form 5 repeats, after one square.
#[test]
fn form_cycle_through_another_form_stops_at_the_first_repeat() {
    let doc = page(
        "<< /XObject << /X0 5 0 R /X1 6 0 R >> >>",
        "/X0 Do",
        vec![
            Stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100]",
                "1 0 0 1 20 0 cm 1 0 0 rg 0 0 10 10 re f /X1 Do",
            ),
            Stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100]",
                "/X0 Do",
            ),
        ],
    );
    assert_eq!(rgb(&doc, 25, 95), RED);
    assert_eq!(rgb(&doc, 45, 95), WHITE);
}

/// Form 5 draws form 6 twice; the second draw of 6 is not a repeat of an
/// ancestor.
#[test]
fn form_drawn_twice_by_its_parent_is_not_a_cycle() {
    let doc = page(
        "<< /XObject << /X0 5 0 R /X1 6 0 R >> >>",
        "/X0 Do",
        vec![
            Stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 100 100]",
                "/X1 Do 1 0 0 1 20 0 cm /X1 Do",
            ),
            Stream(
                "/Type /XObject /Subtype /Form /BBox [0 0 10 10]",
                "1 0 0 rg 0 0 10 10 re f",
            ),
        ],
    );
    assert_eq!(rgb(&doc, 5, 95), RED);
    assert_eq!(rgb(&doc, 25, 95), RED);
}

#[test]
fn svg_form_drawing_itself_stops_at_the_first_repeat() {
    let svg = render_page_to_svg(&self_drawing_form(), 0).unwrap();
    let (_, drawn) = svg.split_once("</defs>").unwrap();
    assert_eq!(drawn.matches("<path").count(), 1, "{svg}");
}

fn chain(
    page_resources: &str,
    page_content: &str,
    count: usize,
    stream: impl Fn(usize, usize) -> (String, String),
    after: &[String],
) -> PdfDocument {
    let streams: Vec<(String, String)> = (0..count).map(|i| stream(i, i + 6)).collect();
    let objects = streams
        .iter()
        .map(|(dict, content)| Stream(dict, content))
        .chain(after.iter().map(|body| Plain(body)))
        .collect();
    page(page_resources, page_content, objects)
}

fn red_columns(doc: &PdfDocument) -> usize {
    let row = &pixels(doc, 0)[50 * 100 * 4..51 * 100 * 4];
    (0..20)
        .take_while(|i| row[(i * 5 + 2) * 4..][..3] == RED)
        .count()
}

fn page_sized_pattern(resources: &str) -> String {
    format!(
        "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 \
         /BBox [0 0 100 100] /XStep 100 /YStep 100 /Resources << {resources} >>"
    )
}

fn nested_patterns(count: usize) -> PdfDocument {
    chain(
        "<< /Pattern << /P0 5 0 R >> >>",
        "/Pattern cs /P0 scn 0 0 100 100 re f",
        count,
        |i, next| {
            (
                page_sized_pattern(&format!("/Pattern << /P0 {next} 0 R >>")),
                format!(
                    "/Pattern cs /P0 scn 0 0 100 100 re f 1 0 0 rg {} 0 5 100 re f",
                    i * 5
                ),
            )
        },
        &[],
    )
}

#[test]
fn nested_patterns_stop_at_the_depth_forms_do() {
    for count in [12, 66] {
        let doc = nested_patterns(count);
        assert_eq!(red_columns(&doc), 11, "{count} patterns");
        assert_eq!(rgb(&doc, 57, 50), WHITE, "{count} patterns");
    }
}

#[test]
fn nested_soft_masks_stop_at_the_depth_forms_do() {
    let gstate = |form: usize| {
        format!("/ExtGState << /GS0 << /SMask << /S /Luminosity /G {form} 0 R >> >> >>")
    };
    let doc = chain(
        &format!("<< {} >>", gstate(5)),
        "/GS0 gs 1 0 0 rg 0 0 100 100 re f",
        20,
        |i, next| {
            (
                format!(
                    "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << {} >>",
                    gstate(next)
                ),
                format!("/GS0 gs 1 g {} 0 100 100 re f", i * 5),
            )
        },
        &[],
    );
    assert_eq!(rgb(&doc, 47, 50), WHITE);
    assert_eq!(rgb(&doc, 52, 50), RED);
}

#[test]
fn forms_and_patterns_count_together() {
    let doc = chain(
        "<< /XObject << /X0 5 0 R >> >>",
        "/X0 Do",
        24,
        |i, next| {
            let form = |resources: String| {
                format!(
                    "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << {resources} >>"
                )
            };
            let next_form = format!("/XObject << /X0 {next} 0 R >>");
            let next_pattern = format!("/Pattern << /P0 {next} 0 R >>");
            let (dict, draw_next) = match i {
                0..3 => (form(next_form), "/X0 Do"),
                3 => (form(next_pattern), "/Pattern cs /P0 scn 0 0 100 100 re f"),
                _ => (
                    page_sized_pattern(&next_pattern),
                    "/Pattern cs /P0 scn 0 0 100 100 re f",
                ),
            };
            (dict, format!("{draw_next} 1 0 0 rg {} 0 5 100 re f", i * 5))
        },
        &[],
    );
    assert_eq!(red_columns(&doc), 11);
}

#[test]
fn patterns_side_by_side_are_all_drawn() {
    let selected: String = (0..20).map(|i| format!("/P{i} {} 0 R ", i + 5)).collect();
    let content: String = (0..20)
        .map(|i| format!("/Pattern cs /P{i} scn {} 0 5 100 re f ", i * 5))
        .collect();
    let doc = chain(
        &format!("<< /Pattern << {selected} >> >>"),
        &content,
        20,
        |_, _| {
            (
                page_sized_pattern(""),
                "1 0 0 rg 0 0 100 100 re f".to_string(),
            )
        },
        &[],
    );
    assert_eq!(red_columns(&doc), 20);
}

#[test]
fn nested_patterns_over_nested_objects_fit_a_1_mib_stack() {
    let mut colour_spaces: Vec<String> = (17..80)
        .map(|next| format!("[/Indexed {next} 0 R 0 <FF0000>]"))
        .collect();
    colour_spaces.push(format!(
        "[/DeviceRGB {}{}]",
        "<< /A ".repeat(62),
        "[]".to_string() + &" >>".repeat(62)
    ));
    let doc = chain(
        "<< /Pattern << /P0 5 0 R >> >>",
        "/Pattern cs /P0 scn 0 0 100 100 re f",
        11,
        |i, next| {
            let resources = format!("/Pattern << /P0 {next} 0 R >> /ColorSpace << /C0 16 0 R >>");
            let content = if i < 10 {
                "/Pattern cs /P0 scn 0 0 100 100 re f"
            } else {
                "/C0 cs 0 sc 0 0 100 100 re f"
            };
            (page_sized_pattern(&resources), content.to_string())
        },
        &colour_spaces,
    );
    let resolved = doc.resolve(&justpdf_core::IndirectRef {
        obj_num: 79,
        gen_num: 0,
    });
    assert!(resolved.is_ok());
    // The main thread of a Windows program has a 1 MiB stack.
    std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(move || assert_ne!(rgb(&doc, 50, 50), WHITE))
        .unwrap()
        .join()
        .unwrap();
}
