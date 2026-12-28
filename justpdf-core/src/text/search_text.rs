use std::ops::Range;

use super::hyphens::{Spellings, ends_in_hyphen, joined_end};
use super::search::SearchResult;
use super::{
    Boundary, LINE_OFFSET_EM, PageText, TextChar, TextQuad, boundaries, is_nonspacing_mark,
    is_word_gap,
};

pub(super) struct Letter {
    pub(super) value: char,
    pub(super) skip_to: Option<usize>,
    shown: Option<char>,
    glyph: Option<usize>,
}

pub(super) struct Match {
    pub(super) letters: Range<usize>,
    pub(super) skipped: Vec<Range<usize>>,
}

pub(super) struct SearchText<'a> {
    page: &'a PageText,
    boundaries: Vec<Option<Boundary>>,
    pub(super) letters: Vec<Letter>,
}

impl<'a> SearchText<'a> {
    pub(super) fn of(page: &'a PageText, lowercase: bool) -> Self {
        let mut boundaries = boundaries(&page.chars);
        rejoin_turned_text(&page.chars, &mut boundaries);
        let mut text = Self {
            page,
            boundaries,
            letters: Vec::with_capacity(page.chars.len()),
        };
        text.fill(lowercase);
        text
    }

    fn fill(&mut self, lowercase: bool) {
        let page = self.page;
        let mut line = String::new();
        let mut spellings = None;
        let mut pending = None;

        for (i, ch) in page.chars.iter().enumerate() {
            pending = pending.max(self.boundaries[i]);
            if !ch.unicode.trim().is_empty() {
                let beside_space = line.ends_with(char::is_whitespace)
                    || ch.unicode.starts_with(char::is_whitespace);
                match pending.take() {
                    Some(Boundary::Word) if !beside_space => {
                        self.add_space(false);
                        line.push(' ');
                    }
                    Some(Boundary::Line) => {
                        if let Some(end) = self.joined_end(line.trim_end(), i, &mut spellings) {
                            self.let_skip_last(line[end..].chars().count());
                            line.truncate(end);
                        } else {
                            if !beside_space {
                                self.end_line(&line);
                            }
                            line.clear();
                        }
                    }
                    _ => {}
                }
            }
            self.draw(i, lowercase);
            line.push_str(&ch.unicode);
        }
    }

    fn draw(&mut self, glyph: usize, lowercase: bool) {
        for c in self.page.chars[glyph].unicode.chars() {
            let mut shown = Some(c);
            let push = |value| {
                self.letters.push(Letter {
                    value,
                    skip_to: None,
                    shown: shown.take(),
                    glyph: Some(glyph),
                });
            };
            if lowercase {
                c.to_lowercase().for_each(push);
            } else {
                std::iter::once(c).for_each(push);
            }
        }
    }

    fn add_space(&mut self, can_be_skipped: bool) {
        self.letters.push(Letter {
            value: ' ',
            skip_to: can_be_skipped.then_some(self.letters.len() + 1),
            shown: Some(' '),
            glyph: None,
        });
    }

    fn let_skip_last(&mut self, count: usize) {
        let end = self.letters.len();
        for letter in &mut self.letters[end - count..] {
            letter.skip_to = Some(end);
        }
    }

    fn end_line(&mut self, line: &str) {
        let mut from_end = line.chars().rev();
        let Some(last) = from_end.next() else {
            return;
        };
        if ends_in_hyphen(line) {
            if from_end.next().is_none_or(char::is_whitespace) {
                self.add_space(true);
            }
        } else if line
            .trim_end_matches(is_chinese_or_japanese_mark)
            .ends_with(is_hangul)
        {
            self.add_space(true);
        } else if !is_chinese_or_japanese(last) {
            self.add_space(false);
        }
    }

    fn joined_end(
        &self,
        line: &str,
        next: usize,
        spellings: &mut Option<Spellings>,
    ) -> Option<usize> {
        if !ends_in_hyphen(line) {
            return None;
        }
        let spellings =
            spellings.get_or_insert_with(|| Spellings::in_texts([self.words().as_str()]));
        joined_end(line, &self.word_at(next), spellings)
    }

    fn words(&self) -> String {
        let mut text = String::new();
        for (ch, boundary) in self.page.chars.iter().zip(&self.boundaries) {
            if boundary.is_some() {
                text.push(' ');
            }
            text.push_str(&ch.unicode);
        }
        text
    }

    fn word_at(&self, start: usize) -> String {
        let length = self.boundaries[start + 1..]
            .iter()
            .take_while(|b| b.is_none())
            .count();
        self.page.chars[start..=start + length]
            .iter()
            .map(|ch| ch.unicode.as_str())
            .collect()
    }

    pub(super) fn result(&self, found: &Match) -> Option<SearchResult> {
        let letters = &self.letters[found.letters.clone()];
        let is_drawn = |l: &Letter| l.glyph.is_some();
        let mut start = found.letters.start + letters.iter().position(is_drawn)?;
        let mut end = found.letters.start + letters.iter().rposition(is_drawn)? + 1;
        let (first, last) = (self.letters[start].glyph?, self.letters[end - 1].glyph?);
        while start > 0 && self.letters[start - 1].glyph == Some(first) {
            start -= 1;
        }
        while self.letters.get(end).is_some_and(|l| l.glyph == Some(last)) {
            end += 1;
        }

        let mut matched_text = String::new();
        let mut from = start;
        for skipped in found.skipped.iter().chain([&(end..end)]) {
            let shown = self.letters[from..skipped.start].iter();
            matched_text.extend(shown.filter_map(|l| l.shown));
            from = skipped.end;
        }

        let quads = self.line_quads(first..last + 1);
        Some(SearchResult {
            page_index: self.page.page_index,
            matched_text,
            quad: quads.iter().copied().reduce(TextQuad::union)?,
            quads,
            char_start: first,
            char_end: last + 1,
        })
    }

    fn line_quads(&self, glyphs: Range<usize>) -> Vec<TextQuad> {
        let mut quads: Vec<TextQuad> = Vec::new();
        for i in glyphs {
            let quad = self.page.chars[i].quad;
            match quads.last_mut() {
                Some(line) if self.boundaries[i] != Some(Boundary::Line) => {
                    *line = line.union(quad);
                }
                _ => quads.push(quad),
            }
        }
        quads
    }
}

fn rejoin_turned_text(chars: &[TextChar], boundaries: &mut [Option<Boundary>]) {
    let mut direction = None;
    let mut prev: Option<&TextChar> = None;
    for (ch, boundary) in chars.iter().zip(boundaries) {
        if let Some(prev) = prev
            && is_turned(prev)
            && is_turned(ch)
        {
            let (dx, dy) = (ch.x - prev.x, ch.y - prev.y);
            let distance = dx.hypot(dy);
            if !is_word_gap(prev, ch, (distance - prev.width) / prev.font_size) {
                *boundary = None;
                if distance > 0.0 {
                    direction = Some((dx / distance, dy / distance));
                }
            } else if boundary.is_some() {
                let is_beside =
                    |(x, y): (f64, f64)| (x * dy - y * dx).abs() <= prev.font_size * LINE_OFFSET_EM;
                let is_on_line = match direction {
                    Some(direction) => is_beside(direction),
                    None => directions_by_box(prev)
                        .into_iter()
                        .any(|(x, y)| x * dx + y * dy > 0.0 && is_beside((x, y))),
                };
                *boundary = Some(if is_on_line {
                    Boundary::Word
                } else {
                    Boundary::Line
                });
            }
        }
        if !is_nonspacing_mark(ch) {
            prev = Some(ch);
        }
    }
}

fn directions_by_box(ch: &TextChar) -> [(f64, f64); 2] {
    let (left, right) = (ch.x - ch.quad.x0, ch.quad.x1 - ch.x);
    let (below, above) = (ch.y - ch.quad.y0, ch.quad.y1 - ch.y);
    let other_side = |side: f64| (ch.width * ch.width - side * side).max(0.0).sqrt();
    let sides = if left.min(right) < below.min(above) {
        let side = if left < right { 1.0 } else { -1.0 };
        [
            (side * other_side(above), above),
            (side * other_side(below), -below),
        ]
    } else {
        let side = if below < above { 1.0 } else { -1.0 };
        [
            (right, side * other_side(right)),
            (-left, side * other_side(left)),
        ]
    };
    sides.map(|(x, y)| (x / x.hypot(y), y / x.hypot(y)))
}

const TURNED_EM: f64 = 0.1;

fn is_turned(ch: &TextChar) -> bool {
    (ch.x - ch.quad.x0).max(ch.y - ch.quad.y0) > ch.font_size * TURNED_EM
}

fn is_chinese_or_japanese(c: char) -> bool {
    matches!(c,
        '\u{3001}'..='\u{302D}'
        | '\u{3030}'..='\u{30FF}'
        | '\u{31F0}'..='\u{31FF}'
        | '\u{3400}'..='\u{4DBF}'
        | '\u{4E00}'..='\u{9FFF}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{FF01}'..='\u{FF0F}'
        | '\u{FF1A}'..='\u{FF20}'
        | '\u{FF3B}'..='\u{FF40}'
        | '\u{FF5B}'..='\u{FF9F}'
        | '\u{1AFF0}'..='\u{1B16F}'
        | '\u{20000}'..='\u{3FFFD}'
    )
}

fn is_chinese_or_japanese_mark(c: char) -> bool {
    is_chinese_or_japanese(c) && !c.is_alphabetic()
}

fn is_hangul(c: char) -> bool {
    matches!(c,
        '\u{1100}'..='\u{11FF}'
        | '\u{3131}'..='\u{318E}'
        | '\u{A960}'..='\u{A97C}'
        | '\u{AC00}'..='\u{D7A3}'
        | '\u{D7B0}'..='\u{D7FB}'
        | '\u{FFA0}'..='\u{FFDC}'
    )
}
