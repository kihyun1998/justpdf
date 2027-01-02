use std::cmp::Ordering;
use std::sync::OnceLock;

use super::predefined::inflate;
use super::{Mappings, named_cmap};
use crate::font::ToUnicodeCMap;
use crate::font::cjk::CJKOrdering;

type Characters = Vec<Option<Box<str>>>;

pub(in crate::font) fn cid_to_unicode(ordering: CJKOrdering, cid: u32) -> Option<&'static str> {
    characters(ordering)?.get(cid as usize)?.as_deref()
}

macro_rules! ucs2_cmap {
    ($name:literal) => {
        include_bytes!(concat!("../../../cmaps/adobe/ucs2/", $name, ".z"))
    };
}

fn characters(ordering: CJKOrdering) -> Option<&'static Characters> {
    static JAPAN1: OnceLock<Characters> = OnceLock::new();
    static GB1: OnceLock<Characters> = OnceLock::new();
    static CNS1: OnceLock<Characters> = OnceLock::new();
    static KOREA1: OnceLock<Characters> = OnceLock::new();
    static KR: OnceLock<Characters> = OnceLock::new();

    let (table, vertical, ucs2): (_, _, &[u8]) = match ordering {
        CJKOrdering::Japan1 => (&JAPAN1, None, ucs2_cmap!("Adobe-Japan1-UCS2")),
        CJKOrdering::GB1 => (&GB1, None, ucs2_cmap!("Adobe-GB1-UCS2")),
        CJKOrdering::CNS1 => (&CNS1, Some("UniCNS-UTF16-V"), ucs2_cmap!("Adobe-CNS1-UCS2")),
        CJKOrdering::Korea1 => (
            &KOREA1,
            Some("UniKS-UTF16-V"),
            ucs2_cmap!("Adobe-Korea1-UCS2"),
        ),
        CJKOrdering::KR => (&KR, None, ucs2_cmap!("Adobe-KR-UCS2")),
        CJKOrdering::Identity => return None,
    };
    Some(table.get_or_init(|| {
        let mut characters = invert([Some(ordering.cmap_name()), vertical]);
        for (cid, text) in ToUnicodeCMap::parse(&inflate(ucs2)).entries() {
            if let Some(text) = readable(&text) {
                let known = slot(&mut characters, cid);
                if takes_ucs2(ordering, cid, known.as_deref(), &text) {
                    *known = Some(text.into());
                }
            }
        }
        characters
    }))
}

fn slot<T>(table: &mut Vec<Option<T>>, cid: u32) -> &mut Option<T> {
    let cid = cid as usize;
    if table.len() <= cid {
        table.resize_with(cid + 1, || None);
    }
    &mut table[cid]
}

fn takes_ucs2(ordering: CJKOrdering, cid: u32, known: Option<&str>, ucs2: &str) -> bool {
    let Some(known) = known else {
        return true;
    };
    let keeps_known_on_a_tie = ordering == CJKOrdering::Korea1 && !matches!(cid, 176 | 177);
    match Rank::of_text(ucs2).cmp(&Rank::of_text(known)) {
        Ordering::Less => true,
        Ordering::Equal => !keeps_known_on_a_tie,
        Ordering::Greater => false,
    }
}

fn readable(ucs2: &str) -> Option<String> {
    let text: String = ucs2
        .chars()
        .filter(|c| !matches!(c, '\u{FE00}'..='\u{FE0F}' | '\u{E0100}'..='\u{E01EF}'))
        .map(|c| if c == HALF_WIDTH_BAR { '|' } else { c })
        .collect();
    let unreadable = |c: char| c.is_control() || c == char::REPLACEMENT_CHARACTER;
    (!text.is_empty() && !text.contains(unreadable)).then_some(text)
}

const HALF_WIDTH_BAR: char = '\u{FFE8}';

fn invert(cmaps: [Option<&str>; 2]) -> Characters {
    let mut best: Vec<Option<(Rank, usize, char)>> = Vec::new();
    for (place, name) in cmaps.into_iter().flatten().enumerate() {
        let cmap = named_cmap(name.as_bytes()).expect("a bundled CMap is found by its name");
        for (cid, c) in mapped_characters(&cmap.layers[0]) {
            let candidate = (Rank::of(c), place, c);
            let known = slot(&mut best, cid);
            if known.is_none_or(|known| candidate < known) {
                *known = Some(candidate);
            }
        }
    }
    best.into_iter()
        .map(|best| best.map(|(_, _, c)| c.to_string().into()))
        .collect()
}

fn mapped_characters(mappings: &Mappings) -> impl Iterator<Item = (u32, char)> {
    mappings.cids.0.iter().flat_map(|range| {
        (range.low..=range.high)
            .filter_map(|code| Some((range.cid_of(code), utf16_character(code)?)))
    })
}

fn utf16_character(code: u32) -> Option<char> {
    match ((code >> 16) as u16, code as u16) {
        (0, unit) => char::from_u32(unit.into()),
        (high, low) => char::decode_utf16([high, low]).next()?.ok(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    Ordinary,
    Uncommon,
    Combining,
    PrivateUse,
}

impl Rank {
    fn of(c: char) -> Self {
        match c {
            '\u{E000}'..='\u{F8FF}' | '\u{F0000}'.. => Self::PrivateUse,
            '\u{300}'..='\u{36F}' | '\u{AD}' => Self::Combining,
            '\u{2B0}'..='\u{2FF}'
            | '\u{2003}'
            | '\u{2329}'
            | '\u{232A}'
            | '\u{2E80}'..='\u{2EFF}'
            | '\u{2F00}'..='\u{2FDF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{FE10}'..='\u{FE19}'
            | '\u{FE30}'..='\u{FE4F}'
            | '\u{2F800}'..='\u{2FA1F}' => Self::Uncommon,
            _ => Self::Ordinary,
        }
    }

    fn of_text(text: &str) -> Self {
        text.chars().map(Self::of).fold(Self::Ordinary, Self::max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_collection_is_inverted_once() {
        let (first, second) = (characters(CJKOrdering::KR), characters(CJKOrdering::KR));
        assert!(std::ptr::eq(first.unwrap(), second.unwrap()));
    }

    #[test]
    fn a_value_of_variation_selectors_alone_is_no_text() {
        assert_eq!(readable("\u{FE00}\u{E0100}"), None);
        assert_eq!(readable("一\u{FE00}").as_deref(), Some("一"));
    }
}
