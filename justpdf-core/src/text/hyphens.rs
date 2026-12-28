use std::collections::HashSet;

use super::{TextLine, is_mark};

const SOFT_HYPHEN: char = '\u{AD}';
const HYPHENS: [char; 2] = ['-', '\u{2010}'];

pub(super) fn ends_in_hyphen(line: &str) -> bool {
    line.ends_with(SOFT_HYPHEN) || line.ends_with(HYPHENS)
}

pub(super) fn joined_end(line: &str, next_word: &str, spellings: &Spellings) -> Option<usize> {
    if line.ends_with(SOFT_HYPHEN) {
        let start = line.trim_end_matches(SOFT_HYPHEN);
        return (!start.is_empty() && !start.ends_with(char::is_whitespace)).then_some(start.len());
    }
    let start = line.strip_suffix(HYPHENS)?;
    if !start.ends_with(is_letter) || !next_word.starts_with(char::is_lowercase) {
        return None;
    }
    let keeps_hyphen = spellings.keep_hyphen(last_part(start), first_part(next_word));
    Some(if keeps_hyphen {
        line.len()
    } else {
        start.len()
    })
}

pub(super) struct Spellings(HashSet<String>);

impl Spellings {
    pub(super) fn of(lines: &[TextLine]) -> Self {
        Self::in_texts(lines.iter().map(|line| line.text.as_str()))
    }

    pub(super) fn in_texts<'a>(texts: impl IntoIterator<Item = &'a str>) -> Self {
        Self(
            texts
                .into_iter()
                .flat_map(|text| text.split(|c| !is_part_of_word(c)))
                .map(|word| spelling(word.trim_matches(HYPHENS)))
                .collect(),
        )
    }

    fn keep_hyphen(&self, first: &str, second: &str) -> bool {
        let (first, second) = (spelling(first), spelling(second));
        first.contains('-')
            || second.contains('-')
            || self.0.contains(&format!("{first}-{second}"))
                && !self.0.contains(&format!("{first}{second}"))
    }
}

fn spelling(word: &str) -> String {
    word.to_lowercase().replace(HYPHENS, "-")
}

const MAX_PART_CHARS: usize = 100;

fn last_part(line: &str) -> &str {
    let start = line
        .char_indices()
        .rev()
        .take(MAX_PART_CHARS)
        .take_while(|&(_, c)| is_part_of_word(c))
        .last()
        .map_or(line.len(), |(i, _)| i);
    line[start..].trim_start_matches(HYPHENS)
}

fn first_part(word: &str) -> &str {
    let end = word.find(|c| !is_part_of_word(c)).unwrap_or(word.len());
    word[..end].trim_end_matches(HYPHENS)
}

fn is_part_of_word(c: char) -> bool {
    c.is_alphanumeric() || is_mark(c) || HYPHENS.contains(&c)
}

fn is_letter(c: char) -> bool {
    c.is_alphabetic() || is_mark(c)
}
