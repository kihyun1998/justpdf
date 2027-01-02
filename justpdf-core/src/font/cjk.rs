//! CID font material: the system info and Adobe orderings of CID fonts, with
//! the characters their CIDs stand for, and, for writing, the ToUnicode CMaps
//! and `/W` arrays of the Type0 fonts embedded fonts are written as.

use std::fmt::Write as FmtWrite;

use crate::object::{PdfDict, PdfObject};

/// CID font system info (Registry-Ordering-Supplement).
#[derive(Debug, Clone)]
pub struct CIDSystemInfo {
    pub registry: String,
    pub ordering: String,
    pub supplement: i64,
}

impl CIDSystemInfo {
    /// Convert to a PDF dictionary.
    pub fn to_pdf_dict(&self) -> PdfDict {
        let mut dict = PdfDict::new();
        dict.insert(
            b"Registry".to_vec(),
            PdfObject::String(self.registry.as_bytes().to_vec()),
        );
        dict.insert(
            b"Ordering".to_vec(),
            PdfObject::String(self.ordering.as_bytes().to_vec()),
        );
        dict.insert(b"Supplement".to_vec(), PdfObject::Integer(self.supplement));
        dict
    }
}

/// Known CJK orderings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CJKOrdering {
    /// Adobe-Japan1 (Japanese)
    Japan1,
    /// Adobe-GB1 (Simplified Chinese)
    GB1,
    /// Adobe-CNS1 (Traditional Chinese)
    CNS1,
    /// Adobe-Korea1 (Korean)
    Korea1,
    /// Adobe-KR (Korean)
    KR,
    /// Adobe-Identity (generic)
    Identity,
}

const REGISTRY: &str = "Adobe";

impl CJKOrdering {
    const ALL: [Self; 6] = [
        Self::Japan1,
        Self::GB1,
        Self::CNS1,
        Self::Korea1,
        Self::KR,
        Self::Identity,
    ];

    fn name(&self) -> &'static str {
        match self {
            Self::Japan1 => "Japan1",
            Self::GB1 => "GB1",
            Self::CNS1 => "CNS1",
            Self::Korea1 => "Korea1",
            Self::KR => "KR",
            Self::Identity => "Identity",
        }
    }

    /// Get the CIDSystemInfo for this ordering.
    pub fn system_info(&self) -> CIDSystemInfo {
        CIDSystemInfo {
            registry: REGISTRY.into(),
            ordering: self.name().into(),
            supplement: match self {
                Self::Japan1 => 7,
                Self::GB1 => 6,
                Self::CNS1 => 7,
                Self::Korea1 => 2,
                Self::KR => 9,
                Self::Identity => 0,
            },
        }
    }

    /// Get the predefined CMap name for this ordering.
    pub fn cmap_name(&self) -> &'static str {
        match self {
            Self::Japan1 => "UniJIS-UTF16-H",
            Self::GB1 => "UniGB-UTF16-H",
            Self::CNS1 => "UniCNS-UTF16-H",
            Self::Korea1 => "UniKS-UTF16-H",
            Self::KR => "UniAKR-UTF16-H",
            Self::Identity => "Identity-H",
        }
    }

    /// The ordering a `/CIDSystemInfo` dictionary names; `None` for a registry
    /// other than Adobe, another ordering, or an entry that is missing or
    /// indirect. [`resolve_font_entries`](super::resolve_font_entries)
    /// resolves a CID font's `/CIDSystemInfo` and its entries beforehand.
    pub fn from_system_info(system_info: &PdfDict) -> Option<Self> {
        if system_info.get_string(b"Registry")? != REGISTRY.as_bytes() {
            return None;
        }
        let name = system_info.get_string(b"Ordering")?;
        Self::ALL.into_iter().find(|o| o.name().as_bytes() == name)
    }

    /// The text `cid` stands for in this collection: one character, or
    /// several for a CID such as 8322 of Adobe-Japan1, 財団法人. `None` for a
    /// CID the collection gives no Unicode, for [`Identity`](Self::Identity),
    /// and without the `predefined-cmaps` feature.
    ///
    /// It is Adobe's `Adobe-*-UCS2` mapping, without variation selectors,
    /// unless another Unicode mapping of Adobe's gives a character more likely
    /// to be typed: one that is no compatibility form, radical, modifier
    /// letter, combining mark or Private Use character. In
    /// [`Korea1`](Self::Korea1) the other mapping comes first.
    pub fn cid_to_unicode(&self, cid: u32) -> Option<&'static str> {
        #[cfg(feature = "predefined-cmaps")]
        return super::encoding_cmap::cid_to_unicode(*self, cid);
        #[cfg(not(feature = "predefined-cmaps"))]
        {
            let _ = cid;
            None
        }
    }
}

/// Detect the appropriate CJK ordering from Unicode text.
///
/// Examines the character ranges present in the text:
/// - Japanese: Hiragana (U+3040-309F), Katakana (U+30A0-30FF)
/// - Korean: Hangul Syllables (U+AC00-D7AF), Hangul Jamo (U+1100-11FF)
/// - Simplified Chinese / Traditional Chinese: detected by CJK Unified
///   Ideographs range (U+4E00-9FFF) with disambiguation heuristics
///
/// Returns `CJKOrdering::Identity` for mixed or unrecognized text.
pub fn detect_ordering(text: &str) -> CJKOrdering {
    let mut has_hiragana = false;
    let mut has_katakana = false;
    let mut has_hangul = false;
    let mut has_cjk_unified = false;
    let mut has_bopomofo = false;

    for ch in text.chars() {
        match ch as u32 {
            // Hiragana
            0x3040..=0x309F => has_hiragana = true,
            // Katakana
            0x30A0..=0x30FF => has_katakana = true,
            // Hangul Jamo
            0x1100..=0x11FF => has_hangul = true,
            // Hangul Compatibility Jamo
            0x3130..=0x318F => has_hangul = true,
            // Hangul Syllables
            0xAC00..=0xD7AF => has_hangul = true,
            // Bopomofo (Traditional Chinese phonetic)
            0x3100..=0x312F | 0x31A0..=0x31BF => has_bopomofo = true,
            // CJK Unified Ideographs
            0x4E00..=0x9FFF => has_cjk_unified = true,
            // CJK Extension A
            0x3400..=0x4DBF => has_cjk_unified = true,
            _ => {}
        }
    }

    // Japanese: presence of Hiragana or Katakana is a strong indicator.
    if has_hiragana || has_katakana {
        return CJKOrdering::Japan1;
    }

    // Korean: presence of Hangul.
    if has_hangul {
        return CJKOrdering::Korea1;
    }

    // Traditional Chinese: Bopomofo is a strong indicator.
    if has_bopomofo {
        return CJKOrdering::CNS1;
    }

    // If we have CJK ideographs but no script-specific indicators,
    // default to Simplified Chinese (GB1) as the most common case.
    if has_cjk_unified {
        return CJKOrdering::GB1;
    }

    // No CJK characters detected, use Identity.
    CJKOrdering::Identity
}

/// Generate a ToUnicode CMap for a set of (CID, Unicode) mappings.
///
/// The returned bytes can be used as a PDF stream for the `/ToUnicode` entry
/// of a Type0 font dictionary.
pub fn generate_to_unicode_cmap(mappings: &[(u16, char)]) -> Vec<u8> {
    let mut cmap = String::with_capacity(512 + mappings.len() * 32);

    cmap.push_str("/CIDInit /ProcSet findresource begin\n");
    cmap.push_str("12 dict begin\n");
    cmap.push_str("begincmap\n");
    cmap.push_str("/CIDSystemInfo\n");
    cmap.push_str("<< /Registry (Adobe)\n");
    cmap.push_str("/Ordering (UCS)\n");
    cmap.push_str("/Supplement 0\n");
    cmap.push_str(">> def\n");
    cmap.push_str("/CMapName /Adobe-Identity-UCS def\n");
    cmap.push_str("/CMapType 2 def\n");
    cmap.push_str("1 begincodespacerange\n");
    cmap.push_str("<0000> <FFFF>\n");
    cmap.push_str("endcodespacerange\n");

    if !mappings.is_empty() {
        // Process in chunks of 100 (PDF spec limit for beginbfchar sections).
        for chunk in mappings.chunks(100) {
            let _ = writeln!(cmap, "{} beginbfchar", chunk.len());
            for &(cid, unicode_char) in chunk {
                let unicode_val = unicode_char as u32;
                if unicode_val <= 0xFFFF {
                    let _ = writeln!(cmap, "<{:04X}> <{:04X}>", cid, unicode_val);
                } else {
                    // For supplementary plane characters, use a UTF-16 surrogate pair.
                    let high = ((unicode_val - 0x10000) >> 10) + 0xD800;
                    let low = ((unicode_val - 0x10000) & 0x3FF) + 0xDC00;
                    let _ = writeln!(cmap, "<{:04X}> <{:04X}{:04X}>", cid, high, low);
                }
            }
            cmap.push_str("endbfchar\n");
        }
    }

    cmap.push_str("endcmap\n");
    cmap.push_str("CMapName currentdict /CMap defineresource pop\n");
    cmap.push_str("end\n");
    cmap.push_str("end\n");

    cmap.into_bytes()
}

/// Build the /W array for CID font widths from (glyph_id, width) pairs.
///
/// Uses the `[cid [w1 w2 ...]]` format for consecutive GIDs and the
/// `[cid1 cid2 w]` format for ranges of identical widths.
pub(crate) fn build_w_array(mut glyph_widths: Vec<(u16, u16)>) -> Vec<PdfObject> {
    if glyph_widths.is_empty() {
        return Vec::new();
    }

    // Sort by glyph ID.
    glyph_widths.sort_by_key(|&(gid, _)| gid);
    glyph_widths.dedup_by_key(|e| e.0);

    let mut w_array: Vec<PdfObject> = Vec::new();

    // Group consecutive GIDs into list entries.
    let mut i = 0;
    while i < glyph_widths.len() {
        let start_gid = glyph_widths[i].0;
        let mut widths_list = vec![PdfObject::Integer(glyph_widths[i].1 as i64)];

        let mut j = i + 1;
        while j < glyph_widths.len() && glyph_widths[j].0 == start_gid + (j - i) as u16 {
            widths_list.push(PdfObject::Integer(glyph_widths[j].1 as i64));
            j += 1;
        }

        // Emit as [start_gid [w1 w2 ...]]
        w_array.push(PdfObject::Integer(start_gid as i64));
        w_array.push(PdfObject::Array(widths_list));

        i = j;
    }

    w_array
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- CJKOrdering tests ---

    #[test]
    fn test_ordering_system_info_japan1() {
        let info = CJKOrdering::Japan1.system_info();
        assert_eq!(info.registry, "Adobe");
        assert_eq!(info.ordering, "Japan1");
        assert_eq!(info.supplement, 7);
    }

    #[test]
    fn test_ordering_system_info_gb1() {
        let info = CJKOrdering::GB1.system_info();
        assert_eq!(info.registry, "Adobe");
        assert_eq!(info.ordering, "GB1");
        assert_eq!(info.supplement, 6);
    }

    #[test]
    fn test_ordering_system_info_cns1() {
        let info = CJKOrdering::CNS1.system_info();
        assert_eq!(info.registry, "Adobe");
        assert_eq!(info.ordering, "CNS1");
        assert_eq!(info.supplement, 7);
    }

    #[test]
    fn test_ordering_system_info_korea1() {
        let info = CJKOrdering::Korea1.system_info();
        assert_eq!(info.registry, "Adobe");
        assert_eq!(info.ordering, "Korea1");
        assert_eq!(info.supplement, 2);
    }

    #[test]
    fn test_ordering_system_info_identity() {
        let info = CJKOrdering::Identity.system_info();
        assert_eq!(info.registry, "Adobe");
        assert_eq!(info.ordering, "Identity");
        assert_eq!(info.supplement, 0);
    }

    // --- CMap name tests ---

    #[test]
    fn test_cmap_name_japan1() {
        assert_eq!(CJKOrdering::Japan1.cmap_name(), "UniJIS-UTF16-H");
    }

    #[test]
    fn test_cmap_name_gb1() {
        assert_eq!(CJKOrdering::GB1.cmap_name(), "UniGB-UTF16-H");
    }

    #[test]
    fn test_cmap_name_cns1() {
        assert_eq!(CJKOrdering::CNS1.cmap_name(), "UniCNS-UTF16-H");
    }

    #[test]
    fn test_cmap_name_korea1() {
        assert_eq!(CJKOrdering::Korea1.cmap_name(), "UniKS-UTF16-H");
    }

    #[test]
    fn test_cmap_name_identity() {
        assert_eq!(CJKOrdering::Identity.cmap_name(), "Identity-H");
    }

    #[test]
    fn an_ordering_is_found_from_the_system_info_it_writes() {
        for ordering in CJKOrdering::ALL {
            let written = ordering.system_info().to_pdf_dict();
            assert_eq!(CJKOrdering::from_system_info(&written), Some(ordering));
        }
    }

    #[test]
    fn a_system_info_names_an_ordering_only_of_an_adobe_collection() {
        let found = |entries: &[(&[u8], &[u8])]| {
            let mut dict = PdfDict::new();
            for (key, value) in entries {
                dict.insert(key.to_vec(), PdfObject::String(value.to_vec()));
            }
            CJKOrdering::from_system_info(&dict)
        };
        assert_eq!(
            found(&[(b"Registry", b"Adobe"), (b"Ordering", b"Japan1")]),
            Some(CJKOrdering::Japan1)
        );
        assert_eq!(
            found(&[(b"Registry", b"Adobe"), (b"Ordering", b"KR")]),
            Some(CJKOrdering::KR)
        );
        assert_eq!(
            found(&[(b"Registry", b"Other"), (b"Ordering", b"Japan1")]),
            None
        );
        assert_eq!(
            found(&[(b"Registry", b"Adobe"), (b"Ordering", b"Japan2")]),
            None
        );
        assert_eq!(found(&[(b"Registry", b"Adobe")]), None);
        assert_eq!(found(&[(b"Ordering", b"Japan1")]), None);
    }

    #[cfg(feature = "predefined-cmaps")]
    fn assert_characters(cases: &[(CJKOrdering, u32, &str)]) {
        for (ordering, cid, expected) in cases {
            let found = ordering.cid_to_unicode(*cid);
            assert_eq!(found, Some(*expected), "{ordering:?} CID {cid}");
        }
    }

    #[cfg(feature = "predefined-cmaps")]
    #[test]
    fn each_adobe_collection_gives_a_cid_its_character() {
        assert_characters(&[
            (CJKOrdering::Japan1, 1201, "壱"),
            (CJKOrdering::GB1, 4162, "一"),
            (CJKOrdering::CNS1, 595, "一"),
            (CJKOrdering::CNS1, 14002, "\u{2008A}"),
            (CJKOrdering::Korea1, 1086, "가"),
            (CJKOrdering::KR, 221, "가"),
        ]);
    }

    #[cfg(feature = "predefined-cmaps")]
    #[test]
    fn a_cid_that_stands_for_several_characters_gives_them_all() {
        assert_characters(&[
            (CJKOrdering::Japan1, 8322, "財団法人"),
            (CJKOrdering::Japan1, 8295, "XIII"),
            (CJKOrdering::KR, 12239, "\u{1100}\u{119E}\u{11A8}"),
        ]);
    }

    #[cfg(feature = "predefined-cmaps")]
    #[test]
    fn the_character_a_person_types_is_taken_over_one_that_looks_like_it() {
        assert_characters(&[
            (CJKOrdering::Japan1, 1, " "),
            (CJKOrdering::Japan1, 1200, "一"),
            (CJKOrdering::Japan1, 96, "\u{2019}"),
            (CJKOrdering::Japan1, 138, "\u{2014}"),
            (CJKOrdering::Japan1, 633, "\u{3000}"),
            (CJKOrdering::Japan1, 682, "\u{3008}"),
            (CJKOrdering::Japan1, 7887, "、"),
            (CJKOrdering::Japan1, 7665, "櫛"),
            (CJKOrdering::Japan1, 7695, "杓"),
            (CJKOrdering::Japan1, 7750, "溺"),
            (CJKOrdering::Japan1, 7754, "屠"),
            (CJKOrdering::Japan1, 7809, "漣"),
            (CJKOrdering::Japan1, 7810, "煉"),
            (CJKOrdering::Japan1, 7817, "冤"),
        ]);
    }

    #[cfg(feature = "predefined-cmaps")]
    #[test]
    fn the_half_width_vertical_bar_of_japan1_is_the_ascii_one() {
        assert_characters(&[
            (CJKOrdering::Japan1, 323, "|"),
            (CJKOrdering::Japan1, 9042, "|"),
        ]);
    }

    #[cfg(feature = "predefined-cmaps")]
    #[test]
    fn a_mark_for_vertical_writing_is_the_usual_one() {
        assert_characters(&[
            (CJKOrdering::CNS1, 109, "\u{2025}"),
            (CJKOrdering::CNS1, 122, "\u{2014}"),
            (CJKOrdering::CNS1, 130, "（"),
            (CJKOrdering::CNS1, 159, "』"),
        ]);
    }

    #[cfg(feature = "predefined-cmaps")]
    #[test]
    fn a_combining_mark_is_taken_only_when_alone() {
        assert_characters(&[
            (CJKOrdering::Japan1, 95, "\u{2DC}"),
            (CJKOrdering::Japan1, 127, "\u{2CA}"),
            (CJKOrdering::CNS1, 504, "\u{2C7}"),
        ]);
    }

    #[cfg(feature = "predefined-cmaps")]
    #[test]
    fn a_private_use_character_is_taken_only_when_alone() {
        assert_characters(&[
            (CJKOrdering::CNS1, 13758, "\u{FF3B}"),
            (CJKOrdering::CNS1, 17608, "\u{2E80}"),
            (CJKOrdering::GB1, 22047, "\u{2E81}"),
            (CJKOrdering::Japan1, 15444, "\u{F860}"),
        ]);
    }

    #[cfg(feature = "predefined-cmaps")]
    #[test]
    fn a_cid_the_ucs2_cmap_leaves_out_takes_the_character_that_maps_to_it() {
        assert_characters(&[
            (CJKOrdering::GB1, 30284, "\u{9FA6}"),
            (CJKOrdering::Korea1, 8752, "\u{22BC}"),
            (CJKOrdering::KR, 11704, "\u{1F100}"),
            (CJKOrdering::KR, 11730, "\u{1F129}"),
        ]);
    }

    #[cfg(feature = "predefined-cmaps")]
    #[test]
    fn korea1_keeps_the_character_that_maps_to_a_cid() {
        assert_characters(&[
            (CJKOrdering::Korea1, 8792, "⑰"),
            (CJKOrdering::Korea1, 8795, "⑳"),
            (CJKOrdering::Korea1, 8700, "〒"),
            (CJKOrdering::Korea1, 8059, "\u{2013}"),
        ]);
    }

    #[cfg(feature = "predefined-cmaps")]
    #[test]
    fn korea1_takes_the_ucs2_character_over_none_an_uncommon_one_and_guillemets() {
        assert_characters(&[
            (CJKOrdering::Korea1, 8207, "(("),
            (CJKOrdering::Korea1, 8275, "'"),
            (CJKOrdering::Korea1, 176, "≪"),
            (CJKOrdering::Korea1, 177, "≫"),
        ]);
    }

    #[cfg(feature = "predefined-cmaps")]
    #[test]
    fn every_character_is_one_a_reader_can_see_or_type() {
        for (ordering, with_a_character) in [
            (CJKOrdering::Japan1, 23_059),
            (CJKOrdering::GB1, 30_571),
            (CJKOrdering::CNS1, 18_980),
            (CJKOrdering::Korea1, 18_075),
            (CJKOrdering::KR, 22_896),
        ] {
            let texts: Vec<(u32, &str)> = (0..=0xFFFF)
                .filter_map(|cid| Some((cid, ordering.cid_to_unicode(cid)?)))
                .collect();
            for (cid, text) in &texts {
                let unwanted = |c: char| {
                    c.is_control()
                        || matches!(c, '\u{FFFD}' | '\u{FE00}'..='\u{FE0F}' | '\u{E0100}'..='\u{E01EF}')
                };
                assert!(
                    !text.is_empty() && !text.contains(unwanted),
                    "{ordering:?} CID {cid}: {text:?}"
                );
            }
            assert_eq!(texts.len(), with_a_character, "{ordering:?}");
        }
    }

    #[test]
    fn a_cid_outside_the_collection_has_no_character() {
        assert_eq!(CJKOrdering::Japan1.cid_to_unicode(0), None);
        assert_eq!(CJKOrdering::Japan1.cid_to_unicode(u32::MAX), None);
        assert_eq!(CJKOrdering::Identity.cid_to_unicode(1200), None);
    }

    // --- detect_ordering tests ---

    #[test]
    fn test_detect_japanese_hiragana() {
        // Contains Hiragana characters
        assert_eq!(
            detect_ordering("\u{3042}\u{3044}\u{3046}"),
            CJKOrdering::Japan1
        );
    }

    #[test]
    fn test_detect_japanese_katakana() {
        // Contains Katakana characters
        assert_eq!(
            detect_ordering("\u{30A2}\u{30A4}\u{30A6}"),
            CJKOrdering::Japan1
        );
    }

    #[test]
    fn test_detect_japanese_mixed_with_kanji() {
        // Hiragana + CJK Unified Ideographs: Japanese wins because of Hiragana
        assert_eq!(detect_ordering("\u{3042}\u{4E00}"), CJKOrdering::Japan1);
    }

    #[test]
    fn test_detect_korean_hangul() {
        // Hangul syllables
        assert_eq!(detect_ordering("\u{AC00}\u{D7A3}"), CJKOrdering::Korea1);
    }

    #[test]
    fn test_detect_korean_jamo() {
        // Hangul Jamo
        assert_eq!(detect_ordering("\u{1100}\u{1161}"), CJKOrdering::Korea1);
    }

    #[test]
    fn test_detect_traditional_chinese_bopomofo() {
        // Bopomofo characters
        assert_eq!(detect_ordering("\u{3100}\u{3101}"), CJKOrdering::CNS1);
    }

    #[test]
    fn test_detect_simplified_chinese_cjk_only() {
        // CJK Unified Ideographs without script-specific indicators -> GB1
        assert_eq!(
            detect_ordering("\u{4E00}\u{4E8C}\u{4E09}"),
            CJKOrdering::GB1
        );
    }

    #[test]
    fn test_detect_identity_ascii() {
        assert_eq!(detect_ordering("Hello, World!"), CJKOrdering::Identity);
    }

    #[test]
    fn test_detect_identity_empty() {
        assert_eq!(detect_ordering(""), CJKOrdering::Identity);
    }

    #[test]
    fn test_detect_mixed_japanese_wins() {
        // Hiragana takes priority even if CJK ideographs are present
        assert_eq!(
            detect_ordering("\u{3042}\u{4E00}\u{4E8C}"),
            CJKOrdering::Japan1
        );
    }

    // --- CIDSystemInfo tests ---

    #[test]
    fn test_cid_system_info_to_pdf_dict() {
        let info = CIDSystemInfo {
            registry: "Adobe".into(),
            ordering: "Japan1".into(),
            supplement: 7,
        };
        let dict = info.to_pdf_dict();
        assert_eq!(dict.get_string(b"Registry"), Some(b"Adobe".as_slice()));
        assert_eq!(dict.get_string(b"Ordering"), Some(b"Japan1".as_slice()));
        assert_eq!(dict.get_i64(b"Supplement"), Some(7));
    }

    // --- ToUnicode CMap generation tests ---

    #[test]
    fn test_generate_to_unicode_cmap_basic() {
        let mappings = vec![(1u16, 'A'), (2, 'B'), (3, 'C')];
        let cmap = generate_to_unicode_cmap(&mappings);
        let cmap_str = String::from_utf8(cmap).expect("valid UTF-8");

        assert!(cmap_str.contains("begincmap"));
        assert!(cmap_str.contains("endcmap"));
        assert!(cmap_str.contains("<0000> <FFFF>"));
        assert!(cmap_str.contains("3 beginbfchar"));
        assert!(cmap_str.contains("<0001> <0041>")); // CID 1 -> 'A' (U+0041)
        assert!(cmap_str.contains("<0002> <0042>")); // CID 2 -> 'B'
        assert!(cmap_str.contains("<0003> <0043>")); // CID 3 -> 'C'
        assert!(cmap_str.contains("endbfchar"));
        assert!(cmap_str.contains("/CMapName /Adobe-Identity-UCS def"));
    }

    #[test]
    fn test_generate_to_unicode_cmap_empty() {
        let cmap = generate_to_unicode_cmap(&[]);
        let cmap_str = String::from_utf8(cmap).expect("valid UTF-8");

        assert!(cmap_str.contains("begincmap"));
        assert!(cmap_str.contains("endcmap"));
        // No bfchar section when empty
        assert!(!cmap_str.contains("beginbfchar"));
    }

    #[test]
    fn test_generate_to_unicode_cmap_cjk_chars() {
        // Map some CJK unified ideographs
        let mappings = vec![
            (10u16, '\u{4E00}'), // CJK "one"
            (11, '\u{4E8C}'),    // CJK "two"
        ];
        let cmap = generate_to_unicode_cmap(&mappings);
        let cmap_str = String::from_utf8(cmap).expect("valid UTF-8");

        assert!(cmap_str.contains("<000A> <4E00>"));
        assert!(cmap_str.contains("<000B> <4E8C>"));
    }

    #[test]
    fn test_generate_to_unicode_cmap_supplementary_plane() {
        // U+20000 is in CJK Extension B (supplementary plane)
        let mappings = vec![(100u16, '\u{20000}')];
        let cmap = generate_to_unicode_cmap(&mappings);
        let cmap_str = String::from_utf8(cmap).expect("valid UTF-8");

        // U+20000 -> surrogate pair D840 DC00
        assert!(cmap_str.contains("<0064> <D840DC00>"));
    }

    #[test]
    fn test_generate_to_unicode_cmap_chunking() {
        // Create more than 100 mappings to test chunking
        let mappings: Vec<(u16, char)> = (1..=150)
            .map(|i| (i as u16, char::from_u32(0x4E00 + i as u32).unwrap()))
            .collect();
        let cmap = generate_to_unicode_cmap(&mappings);
        let cmap_str = String::from_utf8(cmap).expect("valid UTF-8");

        // Should have two beginbfchar sections: one with 100 and one with 50
        assert!(cmap_str.contains("100 beginbfchar"));
        assert!(cmap_str.contains("50 beginbfchar"));
    }

    // --- build_w_array tests ---

    #[test]
    fn test_build_w_array_empty() {
        let result = build_w_array(vec![]);
        assert!(result.is_empty());
    }

    #[test]
    fn test_build_w_array_single() {
        let result = build_w_array(vec![(5, 600)]);
        // Should produce: [5 [600]]
        assert_eq!(result.len(), 2);
        assert_eq!(result[0], PdfObject::Integer(5));
        assert_eq!(result[1], PdfObject::Array(vec![PdfObject::Integer(600)]));
    }

    #[test]
    fn test_build_w_array_consecutive() {
        let result = build_w_array(vec![(1, 500), (2, 600), (3, 700)]);
        // Should produce: [1 [500 600 700]]
        assert_eq!(result.len(), 2);
        assert_eq!(result[0], PdfObject::Integer(1));
        assert_eq!(
            result[1],
            PdfObject::Array(vec![
                PdfObject::Integer(500),
                PdfObject::Integer(600),
                PdfObject::Integer(700),
            ])
        );
    }

    #[test]
    fn test_build_w_array_non_consecutive() {
        let result = build_w_array(vec![(1, 500), (5, 600)]);
        // Should produce: [1 [500] 5 [600]]
        assert_eq!(result.len(), 4);
        assert_eq!(result[0], PdfObject::Integer(1));
        assert_eq!(result[1], PdfObject::Array(vec![PdfObject::Integer(500)]));
        assert_eq!(result[2], PdfObject::Integer(5));
        assert_eq!(result[3], PdfObject::Array(vec![PdfObject::Integer(600)]));
    }

    #[test]
    fn test_build_w_array_unsorted_input() {
        // Input is not sorted; function should handle it
        let result = build_w_array(vec![(3, 700), (1, 500), (2, 600)]);
        // After sorting: 1,2,3 are consecutive -> [1 [500 600 700]]
        assert_eq!(result.len(), 2);
        assert_eq!(result[0], PdfObject::Integer(1));
        assert_eq!(
            result[1],
            PdfObject::Array(vec![
                PdfObject::Integer(500),
                PdfObject::Integer(600),
                PdfObject::Integer(700),
            ])
        );
    }

    #[test]
    fn test_build_w_array_duplicates() {
        // Duplicate GIDs should be deduplicated
        let result = build_w_array(vec![(1, 500), (1, 600), (2, 700)]);
        // After dedup: (1, 500), (2, 700) -> [1 [500 700]]
        assert_eq!(result.len(), 2);
        assert_eq!(result[0], PdfObject::Integer(1));
    }
}
