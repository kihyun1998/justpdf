use std::iter;
use std::sync::OnceLock;

use super::{EncodingCMap, named_cmap};
use crate::font::cjk::CJKOrdering;

pub(in crate::font) fn cid_to_unicode(ordering: CJKOrdering, cid: u32) -> Option<char> {
    *characters(ordering)?.get(cid as usize)?
}

fn characters(ordering: CJKOrdering) -> Option<&'static [Option<char>]> {
    static JAPAN1: OnceLock<Vec<Option<char>>> = OnceLock::new();
    static GB1: OnceLock<Vec<Option<char>>> = OnceLock::new();
    static CNS1: OnceLock<Vec<Option<char>>> = OnceLock::new();
    static KOREA1: OnceLock<Vec<Option<char>>> = OnceLock::new();
    static KR: OnceLock<Vec<Option<char>>> = OnceLock::new();

    let (table, fills): (_, &[&str]) = match ordering {
        CJKOrdering::Japan1 => (&JAPAN1, &["UniJIS-UTF16-V", "UniJIS2004-UTF16-H"]),
        CJKOrdering::GB1 => (&GB1, &["UniGB-UTF16-V"]),
        CJKOrdering::CNS1 => (&CNS1, &["UniCNS-UTF16-V"]),
        CJKOrdering::Korea1 => (&KOREA1, &["UniKS-UTF16-V"]),
        CJKOrdering::KR => (&KR, &[]),
        CJKOrdering::Identity => return None,
    };
    Some(table.get_or_init(|| invert(ordering.cmap_name(), fills)))
}

fn invert(main: &str, fills: &[&str]) -> Vec<Option<char>> {
    let mut best: Vec<Option<(usize, Rank, char)>> = Vec::new();
    for (place, name) in iter::once(main).chain(fills.iter().copied()).enumerate() {
        let cmap = named_cmap(name.as_bytes()).expect("a bundled CMap is found by its name");
        for (cid, c) in mapped_characters(&cmap) {
            let cid = cid as usize;
            if best.len() <= cid {
                best.resize(cid + 1, None);
            }
            let candidate = (place, Rank::of(c), c);
            if best[cid].is_none_or(|known| candidate < known) {
                best[cid] = Some(candidate);
            }
        }
    }
    best.into_iter().map(|b| b.map(|(_, _, c)| c)).collect()
}

fn mapped_characters(cmap: &EncodingCMap) -> impl Iterator<Item = (u32, char)> {
    cmap.layers
        .iter()
        .flat_map(|layer| &layer.cids.0)
        .flat_map(|range| {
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
    Variant,
    PrivateUse,
}

impl Rank {
    fn of(c: char) -> Self {
        match c {
            '\u{E000}'..='\u{F8FF}' | '\u{F0000}'.. => Self::PrivateUse,
            '\u{2329}'
            | '\u{232A}'
            | '\u{2E80}'..='\u{2EFF}'
            | '\u{2F00}'..='\u{2FDF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{2F800}'..='\u{2FA1F}' => Self::Variant,
            _ => Self::Ordinary,
        }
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
}
