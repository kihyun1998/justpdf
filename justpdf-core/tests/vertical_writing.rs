#[path = "common/pdf.rs"]
mod pdf;
#[path = "common/type0.rs"]
mod type0;

use type0::{cid_font, round, stream, type0_chars};

struct Font<'a> {
    encoding: &'a str,
    metrics: &'a str,
    objects: &'a [&'a str],
}

fn origins(font: Font, text: &str) -> Vec<(f64, f64)> {
    let descendant = cid_font(font.metrics);
    let mut objects = vec![descendant.as_str()];
    objects.extend_from_slice(font.objects);
    type0_chars(
        &format!("/Encoding {} /DescendantFonts [6 0 R]", font.encoding),
        &format!("300 700 Td {text}"),
        &objects,
    )
    .iter()
    .map(|c| (round(c.x), round(c.y)))
    .collect()
}

fn identity_v(metrics: &str) -> Font<'_> {
    Font {
        encoding: "/Identity-V",
        metrics,
        objects: &[],
    }
}

#[test]
fn glyphs_go_down_from_the_current_point_centred_on_it() {
    assert_eq!(
        origins(identity_v("/DW 1000"), "<4E004E8C4E09> Tj"),
        [(295.0, 691.2), (295.0, 681.2), (295.0, 671.2)]
    );
    assert_eq!(
        origins(identity_v("/DW 1000 /W [19968 [600]]"), "<4E004E8C> Tj"),
        [(297.0, 691.2), (295.0, 681.2)]
    );
}

#[test]
fn dw2_sets_the_position_vector_height_and_the_advance() {
    let expected = [(295.0, 691.0), (295.0, 686.0)];
    for (metrics, objects) in [
        ("/DW2 [900 -500]", &[][..]),
        ("/DW2 7 0 R", &["[900 8 0 R]", "-500"][..]),
    ] {
        let font = Font {
            objects,
            ..identity_v(metrics)
        };
        assert_eq!(origins(font, "<4E004E8C> Tj"), expected, "{metrics}");
    }
}

#[test]
fn a_dw2_value_that_is_missing_or_not_a_number_is_zero() {
    for (metrics, expected) in [
        ("/DW2 [/bad -500]", [(295.0, 700.0), (295.0, 695.0)]),
        ("/DW2 [900 /bad]", [(295.0, 691.0), (295.0, 691.0)]),
        ("/DW2 [900]", [(295.0, 691.0), (295.0, 691.0)]),
    ] {
        assert_eq!(
            origins(identity_v(metrics), "<4E004E8C> Tj"),
            expected,
            "{metrics}"
        );
    }
}

#[test]
fn both_w2_forms_place_the_glyphs_they_list() {
    let first_glyph = [(297.5, 692.28), (295.0, 686.2)];
    for (metrics, objects) in [
        ("/W2 [19968 [-500 250 772]]", &[][..]),
        ("/W2 [19968 19968 -500 250 772]", &[][..]),
        (
            "/W2 7 0 R",
            &["[19968 8 0 R]", "[-500 9 0 R 772]", "250"][..],
        ),
        ("/W2 [19968 19968 -500 7 0 R 772]", &["250"][..]),
    ] {
        let font = Font {
            objects,
            ..identity_v(metrics)
        };
        assert_eq!(origins(font, "<4E004E8C> Tj"), first_glyph, "{metrics}");
    }
}

#[test]
fn a_w2_entry_covers_consecutive_cids() {
    let text = "<4E004E014E024E03> Tj";
    assert_eq!(
        origins(
            identity_v("/W2 [19968 [-500 250 772 -1500 100 800] 19970 [-200 0 900]]"),
            text
        ),
        [
            (297.5, 692.28),
            (299.0, 687.0),
            (300.0, 671.0),
            (295.0, 669.2)
        ]
    );
    assert_eq!(
        origins(identity_v("/W2 [19968 19970 -500 250 772]"), text),
        [
            (297.5, 692.28),
            (297.5, 687.28),
            (297.5, 682.28),
            (295.0, 676.2)
        ]
    );
}

#[test]
fn a_non_number_in_w2_is_zero_and_the_metrics_after_it_stay_in_place() {
    assert_eq!(
        origins(
            identity_v(
                "/W2 [19968 [-500 /bad 772 -1500 100 800] 1 /bad -1 1 1 19970 19970 -500 250 /bad]"
            ),
            "<4E004E014E02> Tj"
        ),
        [(300.0, 692.28), (299.0, 687.0), (297.5, 680.0)]
    );
}

#[test]
fn an_embedded_cmap_with_wmode_1_looks_the_metrics_up_by_cid() {
    let cmap = "1 begincodespacerange <0000> <FFFF> endcodespacerange \
                1 begincidchar <0041> 300 endcidchar";
    for (entry, body) in [
        ("/WMode 1", cmap.to_string()),
        ("", format!("/WMode 1 def {cmap}")),
    ] {
        let cmap = stream(&format!("/Type /CMap /CMapName /Test {entry}"), &body);
        let font = Font {
            encoding: "7 0 R",
            metrics: "/W [300 [600]] /DW2 [900 -700] /W2 [65 [-500 250 772]]",
            objects: &[&cmap],
        };
        assert_eq!(
            origins(font, "<00410041> Tj"),
            [(297.0, 691.0), (297.0, 684.0)]
        );
    }
}

#[test]
fn spacing_moves_vertical_text_along_y_unscaled() {
    assert_eq!(
        origins(identity_v(""), "2 Tc 3 Tw 50 Tz <4E0000204E00> Tj"),
        [(297.5, 691.2), (297.5, 683.2), (297.5, 678.2)]
    );
}

#[test]
fn tj_numbers_move_vertical_text_along_y_unscaled() {
    let text = "[<4E00> 200 <4E8C> -300 <4E09>] TJ";
    let expected = |x| [(x, 691.2), (x, 679.2), (x, 672.2)];
    assert_eq!(origins(identity_v(""), text), expected(295.0));
    assert_eq!(
        origins(identity_v(""), &format!("50 Tz {text}")),
        expected(297.5)
    );
}
