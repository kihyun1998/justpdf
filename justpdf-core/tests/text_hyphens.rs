#[path = "common/lines.rs"]
mod lines;
#[path = "common/pdf.rs"]
mod pdf;
#[path = "common/timeout.rs"]
mod timeout;
#[path = "common/to_unicode.rs"]
mod to_unicode;
#[path = "common/type0.rs"]
mod type0;

use justpdf_core::text::PageText;
use lines::line_texts;
use timeout::within_10s;
use to_unicode::{IDENTITY, to_unicode_page};
use type0::round;

fn lines_at(x: f64, top: f64, lines: &[&str]) -> String {
    (0..)
        .zip(lines)
        .map(|(i, text)| {
            let codes: String = text.encode_utf16().map(|c| format!("{c:04X}")).collect();
            format!("1 0 0 1 {x} {} Tm <{codes}> Tj ", top - 12.0 * f64::from(i))
        })
        .collect()
}

fn page_of(content: &str) -> PageText {
    to_unicode_page("Identity-H", "/DW 600", IDENTITY, content)
}

fn text_of(lines: &[&str]) -> String {
    page_of(&lines_at(60.0, 700.0, lines)).plain_text()
}

#[test]
fn a_word_split_at_a_line_end_is_joined_and_the_rest_of_the_line_stays() {
    let drawn = [
        "First line",
        "the token rep-",
        "resentations are fed",
        "to it",
    ];
    let page = page_of(&lines_at(60.0, 700.0, &drawn));
    assert_eq!(
        page.plain_text(),
        "First line\nthe token representations\nare fed\nto it"
    );
    assert_eq!(line_texts(&page), drawn);
    let lines = &page.blocks[0].lines;
    assert_eq!(lines[2].text, "resentations are fed");
    assert_eq!((round(lines[2].x), round(lines[2].y)), (60.0, 676.0));
}

#[test]
fn a_line_that_gives_its_first_word_away_can_end_in_a_split_word_too() {
    assert_eq!(
        text_of(&[
            "the rep-",
            "resentations are to-",
            "kens of",
            "a rep-",
            "resen-",
            "tation"
        ]),
        "the representations\nare tokens\nof\na representation"
    );
}

#[test]
fn the_hyphen_stays_where_the_page_spells_the_word_with_it_and_not_without() {
    let split = ["we will fine-", "tune the model"];
    for (elsewhere, expected) in [
        ("(Fine-tune, then", "we will fine-tune\nthe model"),
        ("Fine-tuned models", "we will finetune\nthe model"),
        ("fine-tune or finetune", "we will finetune\nthe model"),
        ("nothing", "we will finetune\nthe model"),
    ] {
        let page = page_of(&(lines_at(60.0, 700.0, &split) + &lines_at(60.0, 600.0, &[elsewhere])));
        assert_eq!(page.plain_text(), format!("{expected}\n\n{elsewhere}"));
    }
}

#[test]
fn a_word_is_looked_up_without_what_is_written_around_it() {
    assert_eq!(
        text_of(&["(fine-", "tune) is", "one/fine-", "tune's use", "fine-tune"]),
        "(fine-tune)\nis\none/fine-tune's\nuse\nfine-tune"
    );
}

#[test]
fn the_spelling_counts_in_another_column_too() {
    let left = [
        "we will now fine-",
        "tune all of the big",
        "models that we have",
        "and see what we get",
        "from it in the end",
        "when all is done now",
    ];
    let right = [
        "this is the other one",
        "where we fine-tune it",
        "and then look at what",
        "it does to the scores",
        "of all the other ones",
        "that we had before it",
    ];
    let page = page_of(&(lines_at(60.0, 700.0, &left) + &lines_at(360.0, 700.0, &right)));
    assert_eq!(page.blocks.len(), 2);
    assert!(
        page.blocks[0]
            .text
            .starts_with("we will now fine-tune\nall of")
    );
}

#[test]
fn the_hyphen_stays_where_a_part_already_has_one() {
    assert_eq!(
        text_of(&[
            "a state-of-the-",
            "art model",
            "trained end-",
            "to-end here"
        ]),
        "a state-of-the-art\nmodel\ntrained end-to-end\nhere"
    );
}

#[test]
fn any_kind_of_space_ends_the_word_that_moves_up() {
    assert_eq!(
        text_of(&["the rep-", "resentations\u{A0}\u{A0}are fed"]),
        "the representations\nare fed"
    );
    assert_eq!(text_of(&["so\u{A0}\u{AD}", "none"]), "so\u{A0}\u{AD}\nnone");
}

#[test]
fn a_line_end_that_is_not_a_split_word_stays_as_drawn() {
    for lines in [
        ["the R-", "CNN model"],
        ["pages 10-", "20 only"],
        ["the 152-", "layer nets"],
        ["see (a)-", "or below"],
        ["it is so--", "and not so"],
        ["a word -", "and another"],
        ["the split-", "(of a word)"],
        ["-", "none"],
        ["the last-", "3d one"],
    ] {
        assert_eq!(text_of(&lines), lines.join("\n"));
    }
}

#[test]
fn a_word_split_over_two_blocks_stays_as_drawn() {
    for hyphen in ["-", "\u{AD}"] {
        let end = format!("the exam{hyphen}");
        let page =
            page_of(&(lines_at(60.0, 700.0, &[&end]) + &lines_at(60.0, 600.0, &["ple works"])));
        assert_eq!(page.plain_text(), format!("{end}\n\nple works"));
    }
}

#[test]
fn a_hyphen_at_the_edge_of_a_word_is_no_part_of_its_spelling() {
    assert_eq!(
        text_of(&["the suffix -abil-", "ity, fine-", "tune, -fine-tune-"]),
        "the suffix -ability,\nfine-tune,\n-fine-tune-"
    );
}

#[test]
fn a_letter_with_an_accent_of_its_own_ends_a_word_too() {
    assert_eq!(
        text_of(&["the cafe\u{301}-", "teria"]),
        "the cafe\u{301}teria"
    );
    assert_eq!(
        text_of(&["the cafe\u{301}-", "bar, cafe\u{301}-bar"]),
        "the cafe\u{301}-bar,\ncafe\u{301}-bar"
    );
}

#[test]
fn a_soft_hyphen_is_dropped_and_the_word_joined_whatever_follows() {
    assert_eq!(
        text_of(&[
            "a fine\u{AD}",
            "tune (fine-tune) of 10\u{AD}",
            "20 Mac\u{AD}",
            "Book"
        ]),
        "a finetune\n(fine-tune) of 1020\nMacBook"
    );
    assert_eq!(text_of(&["\u{AD}", "none"]), "\u{AD}\nnone");
    assert_eq!(text_of(&["a \u{AD}", "none"]), "a \u{AD}\nnone");
}

#[test]
fn u_2010_is_a_hyphen_like_the_ascii_one() {
    assert_eq!(
        text_of(&[
            "the exam\u{2010}",
            "ple of a fine\u{2010}",
            "tune, fine-tune"
        ]),
        "the example\nof a fine\u{2010}tune,\nfine-tune"
    );
    assert_eq!(
        text_of(&["we fine-", "tune fine\u{2010}tune"]),
        "we fine-tune\nfine\u{2010}tune"
    );
    assert_eq!(
        text_of(&["a state\u{2010}of\u{2010}the\u{2010}", "art"]),
        "a state\u{2010}of\u{2010}the\u{2010}art"
    );
}

#[test]
fn a_word_split_over_thousands_of_lines_is_joined_in_reasonable_time() {
    let part = "a".repeat(40);
    let line = format!("{part}-");
    let content = lines_at(60.0, 700.0, &vec![line.as_str(); 10_000]);
    let text = within_10s("the page", move || page_of(&content).plain_text());
    assert_eq!(text, format!("{}-", part.repeat(10_000)));
}
