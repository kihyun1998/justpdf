use std::collections::HashMap;

/// How many characters [`ToUnicodeCMap::entries`] lists from ranges, a code
/// without one counting as one.
const MAX_RANGE_CHARACTERS: usize = 1 << 20;

/// A parsed ToUnicode CMap: maps character codes to Unicode strings.
#[derive(Debug, Clone)]
pub struct ToUnicodeCMap {
    /// Single char code → Unicode string.
    mappings: HashMap<u32, String>,
    ranges: Vec<BfRange>,
}

#[derive(Debug, Clone)]
struct BfRange {
    start: u32,
    end: u32,
    prefix: String,
    last_at_start: u32,
}

impl BfRange {
    fn new(start: u32, end: u32, destination: &str) -> Self {
        let number = u32::from_str_radix(destination, 16).unwrap_or(0);
        let (prefix, last_at_start) = if number != 0 && char::from_u32(number).is_some() {
            (String::new(), number)
        } else {
            let mut text = hex_to_unicode_string(destination);
            let last = text.pop().map_or(number, u32::from);
            (text, last)
        };
        BfRange {
            start,
            end,
            prefix,
            last_at_start,
        }
    }

    fn text(&self, code: u32) -> Option<String> {
        let offset = code.checked_sub(self.start)?;
        let last = char::from_u32(self.last_at_start.checked_add(offset)?)?;
        (code <= self.end).then(|| format!("{}{last}", self.prefix))
    }
}

impl ToUnicodeCMap {
    /// Parse a ToUnicode CMap from its raw stream data.
    pub fn parse(data: &[u8]) -> Self {
        let mut cmap = Self {
            mappings: HashMap::new(),
            ranges: Vec::new(),
        };

        let text = String::from_utf8_lossy(data);

        // Parse "beginbfchar" sections: <src> <dst>
        let mut pos = 0;
        while let Some(start) = text[pos..].find("beginbfchar") {
            let section_start = pos + start + "beginbfchar".len();
            let section_end = text[section_start..]
                .find("endbfchar")
                .map(|i| section_start + i)
                .unwrap_or(text.len());

            let section = &text[section_start..section_end];
            parse_bfchar_section(section, &mut cmap.mappings);

            pos = section_end;
        }

        // Parse "beginbfrange" sections: <start> <end> <dst>
        pos = 0;
        while let Some(start) = text[pos..].find("beginbfrange") {
            let section_start = pos + start + "beginbfrange".len();
            let section_end = text[section_start..]
                .find("endbfrange")
                .map(|i| section_start + i)
                .unwrap_or(text.len());

            let section = &text[section_start..section_end];
            parse_bfrange_section(section, &mut cmap.mappings, &mut cmap.ranges);

            pos = section_end;
        }

        cmap
    }

    /// Look up a character code and return the Unicode string.
    pub fn lookup(&self, code: u32) -> Option<String> {
        // Check direct mappings first
        if let Some(s) = self.mappings.get(&code) {
            return Some(s.clone());
        }

        // Check range mappings
        self.ranges.iter().find_map(|range| range.text(code))
    }

    /// Every code with a mapping and the text [`Self::lookup`] gives it,
    /// sorted by code. Ranges are walked until they have given
    /// `MAX_RANGE_CHARACTERS` characters in all.
    pub(crate) fn entries(&self) -> Vec<(u32, String)> {
        let mut entries: HashMap<u32, String> = self.mappings.clone();
        let mut budget = MAX_RANGE_CHARACTERS;
        for range in &self.ranges {
            for code in range.start..=range.end {
                if budget == 0 {
                    break;
                }
                budget -= 1;
                if entries.contains_key(&code) {
                    continue;
                }
                if let Some(text) = range.text(code) {
                    budget = budget.saturating_sub(text.chars().count() - 1);
                    entries.insert(code, text);
                }
            }
        }
        let mut entries: Vec<(u32, String)> = entries.into_iter().collect();
        entries.sort_unstable_by_key(|&(code, _)| code);
        entries
    }

    /// Number of mappings.
    pub fn len(&self) -> usize {
        self.mappings.len() + self.ranges.len()
    }

    pub fn is_empty(&self) -> bool {
        self.mappings.is_empty() && self.ranges.is_empty()
    }
}

/// Parse a bfchar section: pairs of <srcCode> <dstString>.
fn parse_bfchar_section(section: &str, mappings: &mut HashMap<u32, String>) {
    let hex_values = extract_hex_values(section);
    for pair in hex_values.chunks(2) {
        if pair.len() == 2 {
            let src_code = u32::from_str_radix(&pair[0], 16).unwrap_or(0);
            let dst_str = hex_to_unicode_string(&pair[1]);
            mappings.insert(src_code, dst_str);
        }
    }
}

/// Parse a bfrange section: triples of <startCode> <endCode> <dstStartOrArray>.
fn parse_bfrange_section(
    section: &str,
    mappings: &mut HashMap<u32, String>,
    ranges: &mut Vec<BfRange>,
) {
    let mut chars = section.chars().peekable();
    loop {
        // Skip to next '<'
        skip_until(&mut chars, '<');
        let start_hex = read_hex_token(&mut chars);
        if start_hex.is_empty() {
            break;
        }

        skip_until(&mut chars, '<');
        let end_hex = read_hex_token(&mut chars);
        if end_hex.is_empty() {
            break;
        }

        let start_code = u32::from_str_radix(&start_hex, 16).unwrap_or(0);
        let end_code = u32::from_str_radix(&end_hex, 16).unwrap_or(0);

        // Next could be <hex> or [ <hex> <hex> ... ]
        skip_whitespace(&mut chars);
        match chars.peek() {
            Some('<') => {
                chars.next(); // skip '<'
                let dst_hex = read_hex_token(&mut chars);
                ranges.push(BfRange::new(start_code, end_code, &dst_hex));
            }
            Some('[') => {
                chars.next(); // skip '['
                let mut code = start_code;
                loop {
                    skip_whitespace(&mut chars);
                    match chars.peek() {
                        Some(']') => {
                            chars.next();
                            break;
                        }
                        Some('<') => {
                            chars.next();
                            let hex = read_hex_token(&mut chars);
                            let dst_str = hex_to_unicode_string(&hex);
                            mappings.insert(code, dst_str);
                            code += 1;
                        }
                        None => break,
                        _ => {
                            chars.next();
                        }
                    }
                }
            }
            _ => break,
        }
    }
}

/// Extract all hex values enclosed in <...> from text.
fn extract_hex_values(text: &str) -> Vec<String> {
    let mut values = Vec::new();
    let mut in_hex = false;
    let mut current = String::new();

    for c in text.chars() {
        match c {
            '<' => {
                in_hex = true;
                current.clear();
            }
            '>' => {
                if in_hex {
                    values.push(current.clone());
                    in_hex = false;
                }
            }
            _ if in_hex && c.is_ascii_hexdigit() => {
                current.push(c);
            }
            _ => {}
        }
    }

    values
}

/// Convert a hex string to a Unicode string.
/// Each pair of hex digits is a byte; interpreted as UTF-16BE.
fn hex_to_unicode_string(hex: &str) -> String {
    let units = hex
        .as_bytes()
        .chunks_exact(4)
        .filter_map(|unit| u16::from_str_radix(std::str::from_utf8(unit).ok()?, 16).ok());
    char::decode_utf16(units).filter_map(Result::ok).collect()
}

fn skip_until(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, target: char) {
    while let Some(&c) = chars.peek() {
        if c == target {
            chars.next(); // consume the target
            return;
        }
        chars.next();
    }
}

fn skip_whitespace(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    while let Some(&c) = chars.peek() {
        if c.is_ascii_whitespace() {
            chars.next();
        } else {
            break;
        }
    }
}

fn read_hex_token(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut hex = String::new();
    while let Some(&c) = chars.peek() {
        if c == '>' {
            chars.next(); // consume '>'
            break;
        }
        if c.is_ascii_hexdigit() {
            hex.push(c);
        }
        chars.next();
    }
    hex
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_bfchar() {
        let data = br#"
/CIDInit /ProcSet findresource begin
1 begincodespacerange
<0000> <FFFF>
endcodespacerange
3 beginbfchar
<0003> <0020>
<0011> <002E>
<0024> <0041>
endbfchar
endcmap
"#;
        let cmap = ToUnicodeCMap::parse(data);
        assert_eq!(cmap.lookup(0x0003), Some(" ".into()));
        assert_eq!(cmap.lookup(0x0011), Some(".".into()));
        assert_eq!(cmap.lookup(0x0024), Some("A".into()));
        assert_eq!(cmap.lookup(0x9999), None);
    }

    #[test]
    fn test_parse_bfrange() {
        let data = br#"
1 begincodespacerange
<00> <FF>
endcodespacerange
1 beginbfrange
<41> <5A> <0041>
endbfrange
"#;
        let cmap = ToUnicodeCMap::parse(data);
        assert_eq!(cmap.lookup(0x41), Some("A".into()));
        assert_eq!(cmap.lookup(0x42), Some("B".into()));
        assert_eq!(cmap.lookup(0x5A), Some("Z".into()));
        assert_eq!(cmap.lookup(0x40), None); // before range
    }

    #[test]
    fn test_parse_bfrange_with_array() {
        let data = br#"
1 beginbfrange
<01> <03> [<0041> <0042> <0043>]
endbfrange
"#;
        let cmap = ToUnicodeCMap::parse(data);
        assert_eq!(cmap.lookup(0x01), Some("A".into()));
        assert_eq!(cmap.lookup(0x02), Some("B".into()));
        assert_eq!(cmap.lookup(0x03), Some("C".into()));
    }

    #[test]
    fn a_range_counts_up_the_last_character_of_a_surrogate_pair_or_a_string() {
        let cmap = ToUnicodeCMap::parse(
            b"4 beginbfrange\n<40> <41> <0001F600>\n<2714> <2716> <D83CDD10>\n<20> <22> <00660069>\n\
<30> <31> <004100420043>\nendbfrange",
        );
        let found = |code| cmap.lookup(code).unwrap_or_default();
        assert_eq!(
            [0x2714, 0x2716, 0x20, 0x22, 0x30, 0x31, 0x41].map(found),
            [
                "\u{1F110}",
                "\u{1F112}",
                "fi",
                "fk",
                "ABC",
                "ABD",
                "\u{1F601}"
            ]
        );
        assert_eq!(cmap.entries().len(), 10);
        for (code, text) in cmap.entries() {
            assert_eq!(cmap.lookup(code), Some(text));
        }
    }

    #[test]
    fn test_empty_cmap() {
        let cmap = ToUnicodeCMap::parse(b"");
        assert!(cmap.is_empty());
    }

    #[test]
    fn test_hex_to_unicode() {
        assert_eq!(hex_to_unicode_string("0041"), "A");
        assert_eq!(hex_to_unicode_string("0048"), "H");
        assert_eq!(hex_to_unicode_string("AC00"), "가"); // Korean
    }

    #[test]
    fn test_multibyte_unicode() {
        // Two codepoints
        assert_eq!(hex_to_unicode_string("00480069"), "Hi");
        assert_eq!(
            hex_to_unicode_string("D83DDC68200DD83DDC69"),
            "\u{1F468}\u{200D}\u{1F469}"
        );
    }

    #[test]
    fn entries_give_what_lookup_gives_sorted_by_code() {
        let cmap = ToUnicodeCMap::parse(
            b"1 beginbfchar\n<0002> <0058>\nendbfchar\n\
2 beginbfrange\n<0001> <0003> <0041>\n<0003> <0004> <0061>\nendbfrange\n",
        );
        let entries = cmap.entries();
        assert_eq!(
            entries,
            vec![
                (1, "A".to_string()),
                (2, "X".to_string()),
                (3, "C".to_string()),
                (4, "b".to_string()),
            ]
        );
        for (code, text) in &entries {
            assert_eq!(cmap.lookup(*code).as_ref(), Some(text));
        }
    }

    #[test]
    fn a_range_to_a_long_string_is_listed_up_to_a_number_of_characters() {
        let range = format!(
            "1 beginbfrange\n<0000> <FFFF> <{}>\nendbfrange",
            "0041".repeat(1000)
        );
        let entries = ToUnicodeCMap::parse(range.as_bytes()).entries();
        let characters: usize = entries.iter().map(|(_, text)| text.chars().count()).sum();
        assert_eq!(characters.div_ceil(1000), 1_048_576_usize.div_ceil(1000));
        assert_eq!(entries[1], (1, format!("{}B", "A".repeat(999))));

        let single = ToUnicodeCMap::parse(b"1 beginbfrange\n<0000> <FFFF> <0041>\nendbfrange");
        assert_eq!(single.entries().len(), 0x10000 - 0x800);
    }
}
