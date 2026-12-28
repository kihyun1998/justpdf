#[path = "common/lines.rs"]
mod lines;
#[path = "common/pdf.rs"]
mod pdf;
#[path = "common/to_unicode.rs"]
mod to_unicode;
#[path = "common/type0.rs"]
mod type0;

use justpdf_core::text::format::{OutputFormat, format_page};
use justpdf_core::text::{PageText, WritingMode};
use lines::line_texts;
use to_unicode::{IDENTITY, to_unicode_page};
use type0::{cid_font, round, stream, type0_page};

struct Font<'a> {
    encoding: &'a str,
    metrics: &'a str,
    objects: &'a [&'a str],
}

fn origins(font: Font, text: &str) -> Vec<(f64, f64)> {
    let descendant = cid_font(font.metrics);
    let mut objects = vec![descendant.as_str()];
    objects.extend_from_slice(font.objects);
    type0_page(
        &format!("/Encoding {} /DescendantFonts [6 0 R]", font.encoding),
        &format!("300 700 Td {text}"),
        &objects,
    )
    .chars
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
        ("/W2 [19967.6 [-500 250 772]]", &[][..]),
        ("/W2 [19967.6 19967.6 -500 250 772]", &[][..]),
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
fn a_w2_range_ending_outside_the_cids_covers_those_inside() {
    assert_eq!(
        origins(
            identity_v("/W2 [-1 4294967296 -500 250 772]"),
            "<4E004E8C> Tj"
        ),
        [(297.5, 692.28), (297.5, 687.28)]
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

fn vertical_page(metrics: &str, content: &str) -> PageText {
    to_unicode_page("Identity-V", metrics, IDENTITY, content)
}

#[test]
fn a_vertical_column_is_one_word_and_one_line() {
    let page = vertical_page("/DW 1000 /DW2 [880 -1000]", "300 700 Td <4E004E8C4E09> Tj");

    assert_eq!(page.plain_text(), "一二三");
    let [line] = &page.lines[..] else {
        panic!("{:?}", page.lines)
    };
    assert_eq!((round(line.x), round(line.y)), (295.0, 691.2));
    let [word] = &line.words[..] else {
        panic!("{:?}", line.words)
    };
    assert_eq!((round(word.x), round(word.y)), (295.0, 691.2));
    assert_eq!(round(word.width), 30.0);
    assert_eq!(line.writing_mode, WritingMode::Vertical);
    assert_eq!(word.writing_mode, WritingMode::Vertical);
    for c in &page.chars {
        assert_eq!(c.writing_mode, WritingMode::Vertical);
    }
}

#[test]
fn vertical_columns_are_read_right_to_left() {
    for (content, blocks) in [
        (
            "300 700 Td <4E004E8C4E09> Tj -15 0 Td <56DB4E94516D> Tj",
            &["一二三\n四五六"][..],
        ),
        (
            "285 700 Td <56DB4E94516D> Tj 15 0 Td <4E004E8C4E09> Tj",
            &["一二三\n四五六"],
        ),
        (
            "300 700 Td <4E004E8C4E09> Tj -30 0 Td <56DB4E94516D> Tj",
            &["一二三", "四五六"],
        ),
    ] {
        let page = vertical_page("", content);
        assert_eq!(line_texts(&page), ["一二三", "四五六"], "{content}");
        let texts: Vec<_> = page.blocks.iter().map(|b| b.text.as_str()).collect();
        assert_eq!(texts, blocks, "{content}");
    }
}

#[test]
fn a_gap_down_a_column_splits_it_into_words_of_one_line() {
    for (adjustment, words) in [
        ("-290", &["一二", "AB"][..]),
        ("290", &["一二", "AB"]),
        ("-310", &["一 二", "A B"]),
        ("310", &["一 二", "A B"]),
    ] {
        for (codes, text) in [(["4E00", "4E8C"], words[0]), (["0041", "0042"], words[1])] {
            let [first, second] = codes;
            let content = format!("300 700 Td [<{first}> {adjustment} <{second}>] TJ");
            assert_eq!(
                line_texts(&vertical_page("", &content)),
                [text],
                "{content}"
            );
        }
    }
}

#[test]
fn a_gap_down_a_column_is_measured_from_the_character_before_it_also_from_a_mark() {
    let page = vertical_page(
        "/W2 [769 [0 500 880]]",
        "300 700 Td [<0041> -290 <0301> 490 <0042>] TJ",
    );
    assert_eq!(line_texts(&page), ["A\u{301} B"]);
}

#[test]
fn a_change_of_writing_mode_ends_the_word_and_the_line() {
    for (content, a_to_one) in [
        (
            "300 700 Td <4E00> Tj /F2 10 Tf -5 -18.8 Td (A) Tj",
            (0.0, 10.0),
        ),
        (
            "/F2 10 Tf 300 700 Td (A) Tj /F1 10 Tf 11 8.8 Td <4E00> Tj",
            (6.0, 0.0),
        ),
    ] {
        let page = vertical_page("", content);
        let at = |text| page.chars.iter().find(|c| c.unicode == text).unwrap();
        let (a, one) = (at("A"), at("一"));
        assert_eq!((round(one.x - a.x), round(one.y - a.y)), a_to_one);
        assert_eq!(line_texts(&page), ["A", "一"], "{content}");
    }
}

#[test]
fn horizontal_lines_come_before_vertical_columns_and_share_none_with_them() {
    let page = vertical_page("", "300 700 Td <4E00> Tj /F2 10 Tf -200 -405 Td (A) Tj");
    assert_eq!(page.chars[0].x, page.chars[1].y);
    assert_eq!(line_texts(&page), ["A", "一"]);
}

#[test]
fn a_mixed_page_reads_by_the_top_edge_of_each_block() {
    for (metrics, content, text) in [
        (
            "",
            "300 700 Td <4E004E8C4E09> Tj /F2 10 Tf -200 60 Td (Title) Tj 200 -700 Td (12) Tj",
            "Title\n\n一二三\n\n12",
        ),
        (
            "",
            "300 700 Td <4E00> Tj /F2 24 Tf -200 -10 Td (Large) Tj",
            "Large\n\n一",
        ),
        (
            "",
            "300 680 Td <4E00> Tj -15 20 Td <4E8C> Tj /F2 10 Tf -200 -12 Td (A) Tj",
            "一\n二\n\nA",
        ),
        (
            "",
            "300 600 Td <4E00> Tj -30 100 Td <4E8C> Tj /F2 10 Tf -200 -50 Td (A) Tj",
            "A\n\n一\n\n二",
        ),
        (
            "/DW2 [1000 -1000]",
            "300 700 Td <4E00> Tj /F2 10 Tf -200 -10 Td (A) Tj",
            "A\n\n一",
        ),
    ] {
        let page = vertical_page(metrics, content);
        assert_eq!(page.plain_text(), text, "{content}");
    }
}

#[test]
fn a_vertical_character_is_as_wide_as_its_unscaled_advance_down_the_page() {
    let page = vertical_page(
        "/W2 [19968 [-500 250 772]]",
        "50 Tz 300 700 Td <4E004E8C> Tj",
    );
    let widths: Vec<_> = page.chars.iter().map(|c| round(c.width)).collect();
    assert_eq!(widths, [5.0, 10.0]);
    assert_eq!(round(page.lines[0].words[0].width), 16.08);
}

#[test]
fn a_vertical_column_sized_through_the_text_matrix_is_one_word() {
    for (metrics, matrix, length) in [
        ("", "10 0 0 10", 30.0),
        ("", "20 0 0 10", 30.0),
        ("/DW 500", "10 0 0 10", 30.0),
        ("/DW2 [880 -500]", "10 0 0 10", 15.0),
        ("", "50 Tz 10 0 0 10", 30.0),
    ] {
        let page = vertical_page(
            metrics,
            &format!("/F1 1 Tf {matrix} 300 700 Tm <4E004E8C4E09> Tj"),
        );
        assert_eq!(page.plain_text(), "一二三", "{metrics} {matrix}");
        let width = page.lines[0].words[0].width;
        assert_eq!(round(width), length, "{metrics} {matrix}");
    }
}

#[test]
fn a_vertical_character_in_a_turned_or_slanted_matrix_keeps_its_advance() {
    for (matrix, length) in [
        ("0 10 -10 0", 10.0),
        ("10 0 6 8", 10.0),
        ("0 5 -20 0", 20.0),
    ] {
        let page = vertical_page("", &format!("/F1 1 Tf {matrix} 300 400 Tm <4E00> Tj"));
        assert_eq!(round(page.chars[0].width), length, "{matrix}");
    }
}

#[test]
fn a_space_ends_a_vertical_word_and_the_next_starts_at_its_own_first_glyph() {
    let page = vertical_page("/W [32 [500]]", "300 700 Td <00204E0000204E8C> Tj");
    let [line] = &page.lines[..] else {
        panic!("{:?}", page.lines)
    };
    assert_eq!(line.text, "一 二");
    assert_eq!((round(line.x), round(line.y)), (295.0, 681.2));
    let words: Vec<_> = line
        .words
        .iter()
        .map(|w| (round(w.x), round(w.y), round(w.width)))
        .collect();
    assert_eq!(words, [(295.0, 681.2, 10.0), (295.0, 661.2, 10.0)]);
}

#[test]
fn glyphs_over_half_an_em_aside_are_in_another_column() {
    for (shift, texts) in [("-4", &["一二"][..]), ("-6", &["一", "二"])] {
        let page = vertical_page(
            "",
            &format!("300 700 Td <4E00> Tj {shift} -10 Td <4E8C> Tj"),
        );
        assert_eq!(line_texts(&page), texts, "{shift}");
        assert_eq!(round(page.lines[0].words[0].x), 295.0, "{shift}");
    }
}

#[test]
fn words_of_a_column_are_joined_top_to_bottom_whatever_order_they_are_shown_in() {
    let page = vertical_page(
        "",
        "302 660 Td <4E09> Tj -2 40 Td <4E00> Tj 0 -20 Td <4E8C> Tj",
    );
    assert_eq!(line_texts(&page), ["一 二 三"]);
}

#[test]
fn horizontal_words_on_one_baseline_are_split_into_lines_from_left_to_right() {
    let page = vertical_page(
        "",
        "/F2 6 Tf 1 0 0 1 100 705 Tm (1) Tj /F2 8 Tf 1 0 0 1 200 700 Tm (small) Tj \
         /F2 12 Tf 1 0 0 1 120 700 Tm (Big) Tj",
    );
    assert_eq!(line_texts(&page), ["1 Big", "small"]);
}

#[test]
fn a_hyphen_ending_a_vertical_column_stays() {
    let page = vertical_page("", "300 700 Td <4E00002D> Tj -15 0 Td <4E8C> Tj");
    assert_eq!(page.plain_text(), "一-\n二");
}

#[test]
fn json_names_the_writing_mode_of_vertical_lines_and_words_only() {
    let page = vertical_page("", "300 700 Td <4E004E8C> Tj /F2 10 Tf -200 60 Td (A) Tj");
    assert_eq!(
        format_page(&page, OutputFormat::Json),
        r#"{
  "page_index": 0,
  "blocks": [
    {
      "text": "A",
      "lines": [
        {
          "text": "A",
          "x": 100.00,
          "y": 760.00,
          "words": [
            {
              "text": "A",
              "x": 100.00,
              "y": 760.00,
              "width": 6.00,
              "font_size": 10.00
            }
          ]
        }
      ]
    },
    {
      "text": "一二",
      "lines": [
        {
          "text": "一二",
          "x": 295.00,
          "y": 691.20,
          "writing_mode": "vertical",
          "words": [
            {
              "text": "一二",
              "x": 295.00,
              "y": 691.20,
              "writing_mode": "vertical",
              "width": 20.00,
              "font_size": 10.00
            }
          ]
        }
      ]
    }
  ],
  "char_count": 3
}"#
    );
}
