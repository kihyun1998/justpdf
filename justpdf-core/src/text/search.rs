//! Text search: exact string, case-insensitive, and regex with quad coordinates.

use std::collections::HashSet;
use std::ops::Range;

use super::PageText;
use super::search_text::{Letter, Match, SearchText};

/// A rectangle in user space: the box of a character or of a search hit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextQuad {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl TextQuad {
    pub(super) fn union(self, other: Self) -> Self {
        Self {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }
}

/// A search result: matched text with page location.
#[derive(Debug, Clone)]
pub struct SearchResult {
    /// 0-based page index.
    pub page_index: usize,
    /// The text of the characters the match covers, whole: a match of `off`
    /// that ends inside an `ffi` ligature gives `offi`. It has a space where
    /// the match has one that the page does not draw, and leaves out a hyphen
    /// at a line end that the match passed over.
    pub matched_text: String,
    /// The box around the whole match.
    pub quad: TextQuad,
    /// The box of the match on each line, or in each vertical column, that it
    /// covers, in the order of the text.
    pub quads: Vec<TextQuad>,
    /// Start index into the page's char array.
    pub char_start: usize,
    /// End index (exclusive) into the page's char array.
    pub char_end: usize,
}

/// Search options.
#[derive(Debug, Clone, Default)]
pub struct SearchOptions {
    /// Case-insensitive search.
    pub case_insensitive: bool,
    /// Use regex pattern.
    pub regex: bool,
    /// Maximum number of results (0 = unlimited).
    pub max_results: usize,
}

/// Search for a text pattern in a single page's extracted text.
///
/// The page is searched in the order it draws its characters, with a space
/// wherever text extraction starts a new word and at a line end:
///
/// - After a Chinese or Japanese character or a hyphen a line end is no space.
///   After a Hangul character, or a hyphen that stands alone, it is found with
///   and without one.
/// - A word split by a hyphen at a line end is found joined, as
///   [`TextBlock::text`](super::TextBlock) spells it, and with the hyphen.
///
/// Without the space, a query does not match where the page has one:
/// `theTransformer` does not find `the Transformer`. A match covers whole
/// characters, and the same range is reported once.
pub fn search_page(
    page_text: &PageText,
    pattern: &str,
    options: &SearchOptions,
) -> Vec<SearchResult> {
    if pattern.is_empty() || page_text.chars.is_empty() {
        return Vec::new();
    }

    if options.regex {
        search_page_regex(page_text, pattern, options)
    } else {
        search_page_exact(page_text, pattern, options)
    }
}

fn search_page_exact(
    page_text: &PageText,
    pattern: &str,
    options: &SearchOptions,
) -> Vec<SearchResult> {
    let text = SearchText::of(page_text, options.case_insensitive);
    let pattern: Vec<char> = if options.case_insensitive {
        pattern.chars().flat_map(char::to_lowercase).collect()
    } else {
        pattern.chars().collect()
    };
    results(&text, options.max_results, |start| {
        (start..text.letters.len()).find_map(|start| match_exact(&text.letters, &pattern, start))
    })
}

fn match_exact(letters: &[Letter], pattern: &[char], start: usize) -> Option<Match> {
    if letters[start].value != *pattern.first()? {
        return None;
    }
    let mut end = start;
    let mut skipped = Vec::new();
    for &c in pattern {
        while letters.get(end)?.value != c {
            let next = letters[end].skip_to?;
            skipped.push(end..next);
            end = next;
        }
        end += 1;
    }
    Some(Match {
        letters: start..end,
        skipped,
    })
}

fn search_page_regex(
    page_text: &PageText,
    pattern: &str,
    options: &SearchOptions,
) -> Vec<SearchResult> {
    let pattern = if options.case_insensitive {
        format!("(?i){pattern}")
    } else {
        pattern.to_string()
    };
    let Some(regex) = SimpleRegex::compile(&pattern) else {
        return Vec::new();
    };
    let text = SearchText::of(page_text, false);
    results(&text, options.max_results, |start| {
        regex.find_at(&text.letters, start)
    })
}

fn results(
    text: &SearchText,
    max_results: usize,
    find_from: impl Fn(usize) -> Option<Match>,
) -> Vec<SearchResult> {
    let mut results: Vec<SearchResult> = Vec::new();
    let mut start = 0;
    while let Some(found) = find_from(start) {
        start = found.letters.start + 1;
        let Some(result) = text.result(&found) else {
            continue;
        };
        let is_known = results
            .iter()
            .rev()
            .take_while(|r| r.char_start == result.char_start)
            .any(|r| r.char_end == result.char_end);
        if !is_known {
            results.push(result);
            if results.len() == max_results {
                break;
            }
        }
    }
    results
}

// ---------------------------------------------------------------------------
// Simple regex engine (subset of regex syntax)
// ---------------------------------------------------------------------------

#[derive(Debug)]
enum RegexNode {
    Literal(char),
    AnyChar,                      // .
    Digit,                        // \d
    Word,                         // \w
    Whitespace,                   // \s
    CharClass(Vec<CharRange>),    // [...]
    NegCharClass(Vec<CharRange>), // [^...]
}

#[derive(Debug)]
enum Quantifier {
    One,
    ZeroOrMore,                  // *
    OneOrMore,                   // +
    ZeroOrOne,                   // ?
    Exact(usize),                // {n}
    Range(usize, Option<usize>), // {n,m}
}

impl Quantifier {
    fn bounds(&self) -> (usize, usize) {
        match *self {
            Self::One => (1, 1),
            Self::ZeroOrMore => (0, usize::MAX),
            Self::OneOrMore => (1, usize::MAX),
            Self::ZeroOrOne => (0, 1),
            Self::Exact(n) => (n, n),
            Self::Range(min, max) => (min, max.unwrap_or(usize::MAX).max(min)),
        }
    }
}

#[derive(Debug)]
struct RegexPart {
    node: RegexNode,
    quantifier: Quantifier,
}

#[derive(Debug, Clone)]
struct CharRange {
    start: char,
    end: char,
}

impl CharRange {
    fn contains(&self, c: char) -> bool {
        c >= self.start && c <= self.end
    }
}

#[derive(Debug)]
struct SimpleRegex {
    /// Alternatives separated by |
    alternatives: Vec<Vec<RegexPart>>,
    case_insensitive: bool,
}

#[derive(Default)]
struct Attempt {
    skipped: Vec<Range<usize>>,
    seen: HashSet<(usize, usize, usize)>,
}

enum Step {
    Take,
    Skip,
    Rest,
    Back,
}

impl Attempt {
    fn arrive(&mut self, parts: &[RegexPart], count: usize, text: &[Letter], pos: usize) -> Step {
        let is_after_skippable = pos > 0 && text[pos - 1].skip_to.is_some();
        let count = match parts[0].quantifier.bounds() {
            (min, usize::MAX) => count.min(min),
            _ => count,
        };
        if is_after_skippable && !self.seen.insert((parts.len(), count, pos)) {
            Step::Back
        } else {
            Step::Take
        }
    }
}

impl SimpleRegex {
    fn compile(pattern: &str) -> Option<Self> {
        let mut pat = pattern;
        let mut case_insensitive = false;

        // Handle (?i) prefix
        if pat.starts_with("(?i)") {
            case_insensitive = true;
            pat = &pat[4..];
        }

        // Split by unescaped |
        let alternatives = split_alternatives(pat);
        let mut compiled_alts = Vec::new();

        for alt in alternatives {
            let parts = compile_sequence(&alt)?;
            compiled_alts.push(parts);
        }

        Some(SimpleRegex {
            alternatives: compiled_alts,
            case_insensitive,
        })
    }

    fn find_at(&self, text: &[Letter], start: usize) -> Option<Match> {
        (start..text.len()).find_map(|start| {
            self.alternatives
                .iter()
                .find_map(|parts| self.try_match(parts, text, start))
        })
    }

    fn try_match(&self, parts: &[RegexPart], text: &[Letter], start: usize) -> Option<Match> {
        let mut attempt = Attempt::default();
        let end = self.try_match_parts(parts, text, start, &mut attempt)?;
        let skipped = attempt.skipped;
        let starts_at_skipped = skipped.first().is_some_and(|s| s.start == start);
        (!starts_at_skipped).then_some(Match {
            letters: start..end,
            skipped,
        })
    }

    fn try_match_parts(
        &self,
        parts: &[RegexPart],
        text: &[Letter],
        start: usize,
        attempt: &mut Attempt,
    ) -> Option<usize> {
        let Some((part, rest)) = parts.split_first() else {
            return Some(start);
        };
        let (min, max) = part.quantifier.bounds();
        let before = attempt.skipped.len();
        let (mut count, mut end) = (0, start);
        let mut step = attempt.arrive(parts, count, text, end);
        loop {
            let last_skip = attempt.skipped[before..].last();
            let skipped_from = last_skip.filter(|s| s.end == end).map(|s| s.start);
            step = match step {
                Step::Take if count < max && self.matches_node(&part.node, text, end) => {
                    count += 1;
                    end += 1;
                    attempt.arrive(parts, count, text, end)
                }
                Step::Take => Step::Skip,
                Step::Skip => match text.get(end).and_then(|l| l.skip_to) {
                    Some(to) => {
                        attempt.skipped.push(end..to);
                        end = to;
                        attempt.arrive(parts, count, text, end)
                    }
                    _ => Step::Rest,
                },
                Step::Rest => {
                    if count >= min
                        && skipped_from.is_none()
                        && let Some(end) = self.try_match_parts(rest, text, end, attempt)
                    {
                        return Some(end);
                    }
                    Step::Back
                }
                Step::Back => {
                    if let Some(from) = skipped_from {
                        attempt.skipped.pop();
                        end = from;
                        Step::Rest
                    } else if count > 0 {
                        count -= 1;
                        end -= 1;
                        Step::Skip
                    } else {
                        return None;
                    }
                }
            };
        }
    }

    fn matches_node(&self, node: &RegexNode, text: &[Letter], pos: usize) -> bool {
        let Some(c) = text.get(pos).map(|l| l.value) else {
            return false;
        };
        let c_lower = if self.case_insensitive {
            c.to_lowercase().next().unwrap_or(c)
        } else {
            c
        };

        match node {
            RegexNode::Literal(lit) => {
                if self.case_insensitive {
                    c_lower == lit.to_lowercase().next().unwrap_or(*lit)
                } else {
                    c == *lit
                }
            }
            RegexNode::AnyChar => c != '\n',
            RegexNode::Digit => c.is_ascii_digit(),
            RegexNode::Word => c.is_alphanumeric() || c == '_',
            RegexNode::Whitespace => c.is_whitespace(),
            RegexNode::CharClass(ranges) => ranges.iter().any(|r| r.contains(c_lower)),
            RegexNode::NegCharClass(ranges) => !ranges.iter().any(|r| r.contains(c_lower)),
        }
    }
}

fn split_alternatives(pattern: &str) -> Vec<String> {
    let mut alts = Vec::new();
    let mut current = String::new();
    let mut escaped = false;
    let mut bracket_depth = 0;

    for c in pattern.chars() {
        if escaped {
            current.push('\\');
            current.push(c);
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '[' => {
                bracket_depth += 1;
                current.push(c);
            }
            ']' if bracket_depth > 0 => {
                bracket_depth -= 1;
                current.push(c);
            }
            '|' if bracket_depth == 0 => {
                alts.push(std::mem::take(&mut current));
            }
            _ => current.push(c),
        }
    }
    if escaped {
        current.push('\\');
    }
    alts.push(current);
    alts
}

fn compile_sequence(pattern: &str) -> Option<Vec<RegexPart>> {
    let mut parts = Vec::new();
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let node = match chars[i] {
            '\\' => {
                i += 1;
                if i >= chars.len() {
                    return None;
                }
                match chars[i] {
                    'd' => RegexNode::Digit,
                    'w' => RegexNode::Word,
                    's' => RegexNode::Whitespace,
                    'D' => RegexNode::NegCharClass(vec![CharRange {
                        start: '0',
                        end: '9',
                    }]),
                    'W' => {
                        // Non-word: we'll approximate
                        RegexNode::NegCharClass(vec![
                            CharRange {
                                start: 'a',
                                end: 'z',
                            },
                            CharRange {
                                start: 'A',
                                end: 'Z',
                            },
                            CharRange {
                                start: '0',
                                end: '9',
                            },
                            CharRange {
                                start: '_',
                                end: '_',
                            },
                        ])
                    }
                    'S' => RegexNode::NegCharClass(vec![
                        CharRange {
                            start: ' ',
                            end: ' ',
                        },
                        CharRange {
                            start: '\t',
                            end: '\t',
                        },
                        CharRange {
                            start: '\n',
                            end: '\n',
                        },
                        CharRange {
                            start: '\r',
                            end: '\r',
                        },
                    ]),
                    c => RegexNode::Literal(c), // Escaped literal
                }
            }
            '.' => RegexNode::AnyChar,
            '[' => {
                i += 1;
                let (node, consumed) = parse_char_class(&chars[i..])?;
                i += consumed;
                node
            }
            c => RegexNode::Literal(c),
        };

        i += 1;

        // Check for quantifier
        let quantifier = if i < chars.len() {
            match chars[i] {
                '*' => {
                    i += 1;
                    Quantifier::ZeroOrMore
                }
                '+' => {
                    i += 1;
                    Quantifier::OneOrMore
                }
                '?' => {
                    i += 1;
                    Quantifier::ZeroOrOne
                }
                '{' => {
                    let (q, consumed) = parse_quantifier_braces(&chars[i..])?;
                    i += consumed;
                    q
                }
                _ => Quantifier::One,
            }
        } else {
            Quantifier::One
        };

        parts.push(RegexPart { node, quantifier });
    }

    Some(parts)
}

fn parse_char_class(chars: &[char]) -> Option<(RegexNode, usize)> {
    let mut i = 0;
    let negated = if i < chars.len() && chars[i] == '^' {
        i += 1;
        true
    } else {
        false
    };

    let mut ranges = Vec::new();

    while i < chars.len() && chars[i] != ']' {
        let start = if chars[i] == '\\' && i + 1 < chars.len() {
            i += 1;
            chars[i]
        } else {
            chars[i]
        };
        i += 1;

        if i + 1 < chars.len() && chars[i] == '-' && chars[i + 1] != ']' {
            i += 1; // skip '-'
            let end = if chars[i] == '\\' && i + 1 < chars.len() {
                i += 1;
                chars[i]
            } else {
                chars[i]
            };
            i += 1;
            ranges.push(CharRange { start, end });
        } else {
            ranges.push(CharRange { start, end: start });
        }
    }

    if i < chars.len() && chars[i] == ']' {
        i += 1; // skip ']'
    }

    let node = if negated {
        RegexNode::NegCharClass(ranges)
    } else {
        RegexNode::CharClass(ranges)
    };

    Some((node, i))
}

fn parse_quantifier_braces(chars: &[char]) -> Option<(Quantifier, usize)> {
    if chars.is_empty() || chars[0] != '{' {
        return None;
    }

    let mut i = 1;
    let mut num1 = String::new();

    while i < chars.len() && chars[i].is_ascii_digit() {
        num1.push(chars[i]);
        i += 1;
    }

    if i >= chars.len() {
        return None;
    }

    if chars[i] == '}' {
        let n: usize = num1.parse().ok()?;
        return Some((Quantifier::Exact(n), i + 1));
    }

    if chars[i] == ',' {
        i += 1;
        let mut num2 = String::new();
        while i < chars.len() && chars[i].is_ascii_digit() {
            num2.push(chars[i]);
            i += 1;
        }
        if i < chars.len() && chars[i] == '}' {
            let min: usize = num1.parse().ok()?;
            let max = if num2.is_empty() {
                None
            } else {
                Some(num2.parse().ok()?)
            };
            return Some((Quantifier::Range(min, max), i + 1));
        }
    }

    None
}

// ---------------------------------------------------------------------------
// Public search functions
// ---------------------------------------------------------------------------

/// Search for exact text across multiple pages.
pub fn search_exact(pages: &[PageText], query: &str) -> Vec<SearchResult> {
    let options = SearchOptions::default();
    let mut results = Vec::new();
    for page in pages {
        results.extend(search_page(page, query, &options));
    }
    results
}

/// Case-insensitive search across multiple pages.
pub fn search_case_insensitive(pages: &[PageText], query: &str) -> Vec<SearchResult> {
    let options = SearchOptions {
        case_insensitive: true,
        ..Default::default()
    };
    let mut results = Vec::new();
    for page in pages {
        results.extend(search_page(page, query, &options));
    }
    results
}

/// Regex search across multiple pages.
pub fn search_regex(
    pages: &[PageText],
    pattern: &str,
) -> std::result::Result<Vec<SearchResult>, String> {
    // Validate pattern by trying to compile
    if SimpleRegex::compile(pattern).is_none() {
        return Err(format!("Invalid regex pattern: {}", pattern));
    }

    let options = SearchOptions {
        regex: true,
        ..Default::default()
    };
    let mut results = Vec::new();
    for page in pages {
        results.extend(search_page(page, pattern, &options));
    }
    Ok(results)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::{TextChar, upright_char};

    fn make_page_text(text: &str, page_index: usize) -> PageText {
        let mut x = 72.0;
        let chars: Vec<TextChar> = text
            .chars()
            .map(|c| {
                let ch = upright_char(&c.to_string(), x, 7.0);
                x += 7.0;
                ch
            })
            .collect();

        PageText {
            page_index,
            chars,
            lines: Vec::new(),
            blocks: Vec::new(),
        }
    }

    fn hits(text: &str, pattern: &str, case_insensitive: bool) -> Vec<(usize, usize, String)> {
        let page = make_page_text(text, 0);
        let options = SearchOptions {
            case_insensitive,
            ..Default::default()
        };
        search_page(&page, pattern, &options)
            .into_iter()
            .map(|r| (r.char_start, r.char_end, r.matched_text))
            .collect()
    }

    #[test]
    fn a_non_ascii_pattern_is_found_at_every_occurrence() {
        assert_eq!(
            hits("a\u{e9}b \u{e9}", "\u{e9}", false),
            vec![(1, 2, "\u{e9}".into()), (4, 5, "\u{e9}".into())]
        );
        assert_eq!(
            hits(
                "\u{d55c}\u{ae00} \u{d55c}\u{ae00}",
                "\u{d55c}\u{ae00}",
                false
            ),
            vec![
                (0, 2, "\u{d55c}\u{ae00}".into()),
                (3, 5, "\u{d55c}\u{ae00}".into())
            ]
        );
        assert_eq!(
            hits("\u{1f600}x\u{1f600}", "\u{1f600}", false),
            vec![(0, 1, "\u{1f600}".into()), (2, 3, "\u{1f600}".into())]
        );
        assert_eq!(hits("aaa", "aa", false).len(), 2);
    }

    #[test]
    fn case_insensitive_matches_map_to_the_original_characters() {
        assert_eq!(hits("\u{130}x", "x", true), vec![(1, 2, "x".into())]);
        assert_eq!(
            hits("Hello WORLD", "world", true),
            vec![(6, 11, "WORLD".into())]
        );
        assert_eq!(
            hits("\u{130}\u{130}ab", "ab", true),
            vec![(2, 4, "ab".into())]
        );
        // A match ending inside a glyph of several characters covers it.
        let mut page = make_page_text("ice", 0);
        page.chars.insert(0, page.chars[0].clone());
        page.chars[0].unicode = "o".into();
        page.chars[1].unicode = "ffi".into();
        page.chars.remove(2);
        let ci = SearchOptions {
            case_insensitive: true,
            ..Default::default()
        };
        let r: Vec<_> = search_page(&page, "OFF", &ci)
            .into_iter()
            .map(|r| (r.char_start, r.char_end, r.matched_text))
            .collect();
        assert_eq!(r, vec![(0, 2, "offi".to_string())]);
        // Text and pattern lowercase the same way: a final capital sigma.
        assert_eq!(
            hits(
                "\u{39f}\u{394}\u{39f}\u{3a3}",
                "\u{39f}\u{394}\u{39f}\u{3a3}",
                true
            )
            .len(),
            1
        );
        // No panic, whatever these match.
        hits("Stra\u{df}e STRASSE", "\u{df}", true);
        hits("\u{130}x\u{130}", "i\u{307}", true);
    }

    #[test]
    fn a_range_is_reported_once_and_counted_once() {
        let mut page = make_page_text("o_ce f", 0);
        page.chars[1].unicode = "ffi".into();
        for (case_insensitive, regex) in [(false, false), (true, false), (false, true)] {
            let ranges = |max_results| -> Vec<_> {
                let options = SearchOptions {
                    case_insensitive,
                    regex,
                    max_results,
                };
                search_page(&page, "f", &options)
                    .iter()
                    .map(|r| (r.char_start, r.char_end))
                    .collect()
            };
            assert_eq!(ranges(0), [(1, 2), (5, 6)]);
            assert_eq!(ranges(2), [(1, 2), (5, 6)]);
            assert_eq!(ranges(1), [(1, 2)]);
        }
    }

    #[test]
    fn two_ranges_that_start_at_one_character_are_both_reported() {
        let mut page = make_page_text("o_ce", 0);
        page.chars[1].unicode = "ffi".into();
        let options = SearchOptions {
            regex: true,
            ..Default::default()
        };
        let ranges: Vec<_> = search_page(&page, "f{2}|fic", &options)
            .iter()
            .map(|r| (r.char_start, r.char_end))
            .collect();
        assert_eq!(ranges, [(1, 2), (1, 3)]);
    }

    #[test]
    fn test_exact_search() {
        let page = make_page_text("Hello World Test", 0);
        let results = search_page(&page, "World", &SearchOptions::default());
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].matched_text, "World");
        assert_eq!(results[0].page_index, 0);
    }

    #[test]
    fn test_case_insensitive_search() {
        let page = make_page_text("Hello World Test", 0);
        let options = SearchOptions {
            case_insensitive: true,
            ..Default::default()
        };
        let results = search_page(&page, "hello", &options);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].matched_text, "Hello");
    }

    #[test]
    fn test_multiple_matches() {
        let page = make_page_text("the cat and the dog", 0);
        let results = search_page(&page, "the", &SearchOptions::default());
        assert_eq!(results.len(), 2);
    }

    #[test]
    fn test_no_match() {
        let page = make_page_text("Hello World", 0);
        let results = search_page(&page, "xyz", &SearchOptions::default());
        assert!(results.is_empty());
    }

    #[test]
    fn test_empty_pattern() {
        let page = make_page_text("Hello", 0);
        let results = search_page(&page, "", &SearchOptions::default());
        assert!(results.is_empty());
    }

    #[test]
    fn test_max_results() {
        let page = make_page_text("aaa", 0);
        let options = SearchOptions {
            max_results: 1,
            ..Default::default()
        };
        let results = search_page(&page, "a", &options);
        assert_eq!(results.len(), 1);
    }

    #[test]
    fn test_regex_digit_pattern() {
        let page = make_page_text("Phone: 123-4567", 0);
        let options = SearchOptions {
            regex: true,
            ..Default::default()
        };
        let results = search_page(&page, "\\d{3}-\\d{4}", &options);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].matched_text, "123-4567");
    }

    #[test]
    fn test_regex_word_pattern() {
        let page = make_page_text("Hello World", 0);
        let options = SearchOptions {
            regex: true,
            ..Default::default()
        };
        let results = search_page(&page, "\\w+", &options);
        assert!(!results.is_empty());
        assert_eq!(results[0].matched_text, "Hello");
    }

    #[test]
    fn test_regex_dot_star() {
        let page = make_page_text("Hello World", 0);
        let options = SearchOptions {
            regex: true,
            ..Default::default()
        };
        let results = search_page(&page, "H.*d", &options);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].matched_text, "Hello World");
    }

    #[test]
    fn test_regex_alternation() {
        let page = make_page_text("cat and dog", 0);
        let options = SearchOptions {
            regex: true,
            ..Default::default()
        };
        let results = search_page(&page, "cat|dog", &options);
        assert_eq!(results.len(), 2);
    }

    #[test]
    fn test_regex_char_class() {
        let page = make_page_text("a1b2c3", 0);
        let options = SearchOptions {
            regex: true,
            ..Default::default()
        };
        let results = search_page(&page, "[a-c]", &options);
        assert_eq!(results.len(), 3);
    }

    #[test]
    fn test_quad_coordinates() {
        let page = make_page_text("Hello", 0);
        let results = search_page(&page, "Hello", &SearchOptions::default());
        assert_eq!(results.len(), 1);
        let quad = &results[0].quad;
        assert!(quad.x0 >= 72.0);
        assert!(quad.x1 > quad.x0);
        assert!((quad.y0 - 720.0).abs() < 0.1);
    }

    #[test]
    fn test_search_across_pages() {
        let pages = vec![
            make_page_text("Hello World", 0),
            make_page_text("World Peace", 1),
        ];
        let results = search_exact(&pages, "World");
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].page_index, 0);
        assert_eq!(results[1].page_index, 1);
    }

    #[test]
    fn test_regex_error() {
        // Trailing backslash is invalid
        let result = search_regex(&[], "abc\\");
        assert!(result.is_err());
    }
}
