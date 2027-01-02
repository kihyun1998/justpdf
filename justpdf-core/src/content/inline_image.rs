use std::ops::Range;

use super::{ContentOp, ContentParser, Operand};
use crate::tokenizer::reader::{is_pdf_delimiter, is_pdf_whitespace};

type Entries = [(Vec<u8>, Operand)];

const OPERATION_WINDOW: usize = 256;
const READS_IN_VAIN_OF_THE_STREAM: usize = 16;

struct FoundEnd {
    data: usize,
    ei: usize,
}

struct NoMarker {
    read: usize,
}

pub(super) struct InlineImageEnds {
    reads_in_vain_left: usize,
    no_operation_after_later_ei: bool,
}

impl InlineImageEnds {
    pub(super) fn new(stream: &[u8]) -> Self {
        Self {
            reads_in_vain_left: stream.len().saturating_mul(READS_IN_VAIN_OF_THE_STREAM),
            no_operation_after_later_ei: false,
        }
    }

    pub(super) fn find(
        &mut self,
        dict: &Entries,
        stream: &[u8],
        start: usize,
    ) -> (Range<usize>, usize) {
        let data = &stream[start..];
        let image = |end: usize, next: usize| (start..start + end, start + next);

        let mut known_end = None;
        if self.reads_in_vain_left > 0 {
            let (mut ends, mut read) = declared_ends(dict, data);
            let certain = ends.len() == 1;
            ends.retain(|&end| end <= data.len());
            for &end in &ends {
                let ei = end + leading_whitespace(&data[end..]);
                if is_ei(data, ei) {
                    return image(widest_end(&ends, data, ei).unwrap_or(end), ei + 2);
                }
                read += ei - end;
            }
            self.read_in_vain(read);
            known_end = ends.first().copied().filter(|_| certain);
        }

        match self.search(data) {
            Some(found) => image(found.data, found.ei + 2),
            None => image(known_end.unwrap_or(0), data.len()),
        }
    }

    fn read_in_vain(&mut self, bytes: usize) {
        self.reads_in_vain_left = self.reads_in_vain_left.saturating_sub(bytes);
    }

    fn search(&mut self, data: &[u8]) -> Option<FoundEnd> {
        let mut unchecked = None;
        for ei in (0..data.len()).filter(|&at| is_ei(data, at)) {
            let spaced = ei > 0 && is_pdf_whitespace(data[ei - 1]);
            let found = Some(FoundEnd {
                data: ei - usize::from(spaced),
                ei,
            });
            if self.no_operation_after_later_ei {
                if spaced {
                    return found;
                }
            } else if self.operation_follows(&data[ei + 2..]) {
                return found;
            } else if spaced {
                unchecked = unchecked.or(found);
            }
        }
        self.no_operation_after_later_ei = true;
        unchecked
    }

    fn operation_follows(&mut self, rest: &[u8]) -> bool {
        let rest = &rest[leading_whitespace(rest)..];
        if rest.is_empty() {
            return true;
        }
        let mut length = OPERATION_WINDOW;
        loop {
            let window = &rest[..rest.len().min(length)];
            let mut parser = ContentParser::new(window);
            let Ok(op) = parser.read_operation() else {
                return false;
            };
            let cut_short = parser.pos == window.len() && window.len() < rest.len();
            if !cut_short {
                return op.is_some_and(|op| takes_its_operands(&op));
            }
            if self.reads_in_vain_left == 0 {
                return false;
            }
            self.read_in_vain(window.len());
            length *= 2;
        }
    }
}

fn declared_ends(dict: &Entries, data: &[u8]) -> (Vec<usize>, usize) {
    let (filter, only) = match entry(dict, b"F", b"Filter") {
        Some(Operand::Array(filters)) => (filters.first(), filters.len() == 1),
        filter => (filter, true),
    };
    let end = match filter {
        None | Some(Operand::Null) => return (data_sizes(dict), 0),
        Some(Operand::Name(name)) => match name.as_slice() {
            b"AHx" | b"ASCIIHexDecode" => ascii_hex_end(data),
            b"A85" | b"ASCII85Decode" => ascii85_end(data),
            b"RL" | b"RunLengthDecode" => {
                let size = data_sizes(dict).last().copied().filter(|_| only);
                run_length_end(data, size.unwrap_or(usize::MAX))
            }
            b"DCT" | b"DCTDecode" => jpeg_end(data),
            _ => return (Vec::new(), 0),
        },
        Some(_) => return (Vec::new(), 0),
    };
    match end {
        Ok(end) => (vec![end], end),
        Err(NoMarker { read }) => (Vec::new(), read),
    }
}

fn widest_end(ends: &[usize], data: &[u8], ei: usize) -> Option<usize> {
    let separated = ei > 0 && is_pdf_whitespace(data[ei - 1]) && data[ei - 1] != 0;
    if separated && ends.contains(&(ei - 1)) {
        return Some(ei - 1);
    }
    ends.iter().copied().rfind(|&end| end <= ei)
}

fn data_sizes(dict: &Entries) -> Vec<usize> {
    let number = |short: &[u8], full: &[u8]| entry(dict, short, full).map(Operand::as_i64);
    let (bits, components): (_, &[usize]) = if is_stencil(dict) {
        (1, &[1])
    } else {
        let bits = match number(b"BPC", b"BitsPerComponent") {
            None => 8,
            Some(Some(bits @ (1 | 2 | 4 | 8 | 16))) => bits as usize,
            Some(_) => return Vec::new(),
        };
        (bits, component_counts(entry(dict, b"CS", b"ColorSpace")))
    };
    let side = |short: &[u8], full: &[u8]| {
        let side = usize::try_from(number(short, full)??).ok()?;
        (side > 0).then_some(side)
    };
    let (Some(width), Some(height)) = (side(b"W", b"Width"), side(b"H", b"Height")) else {
        return Vec::new();
    };
    components
        .iter()
        .filter_map(|components| {
            let row_bits = width.checked_mul(components * bits)?;
            row_bits.div_ceil(8).checked_mul(height)
        })
        .collect()
}

fn component_counts(color_space: Option<&Operand>) -> &'static [usize] {
    let name = match color_space {
        Some(Operand::Array(items)) => items.first(),
        color_space => color_space,
    };
    match name.and_then(Operand::as_name) {
        Some(b"G" | b"DeviceGray" | b"I" | b"Indexed") => &[1],
        Some(b"RGB" | b"DeviceRGB") => &[3],
        Some(b"CMYK" | b"DeviceCMYK") => &[4],
        _ => &[1, 3, 4],
    }
}

pub(crate) fn is_stencil(dict: &Entries) -> bool {
    entry(dict, b"IM", b"ImageMask") == Some(&Operand::Bool(true))
}

fn entry<'d>(dict: &'d Entries, short: &[u8], full: &[u8]) -> Option<&'d Operand> {
    dict.iter()
        .rfind(|(key, _)| key == short || key == full)
        .map(|(_, value)| value)
}

fn ascii_hex_end(data: &[u8]) -> Result<usize, NoMarker> {
    let end = data
        .iter()
        .position(|&b| !b.is_ascii_hexdigit() && !is_pdf_whitespace(b))
        .unwrap_or(data.len());
    match data.get(end) {
        Some(b'>') => Ok(end + 1),
        _ => Err(NoMarker { read: end }),
    }
}

fn ascii85_end(data: &[u8]) -> Result<usize, NoMarker> {
    let end = data
        .iter()
        .position(|&b| !matches!(b, b'!'..=b'u' | b'z') && !is_pdf_whitespace(b))
        .unwrap_or(data.len());
    if data.get(end) != Some(&b'~') {
        return Err(NoMarker { read: end });
    }
    let tilde = end + 1;
    let close = tilde + leading_whitespace(&data[tilde..]);
    Ok(if data.get(close) == Some(&b'>') {
        close + 1
    } else {
        tilde
    })
}

fn run_length_end(data: &[u8], size: usize) -> Result<usize, NoMarker> {
    let mut at = 0;
    let mut decoded = 0;
    while at < data.len() && decoded <= size {
        let length = usize::from(data[at]);
        match length {
            0..=127 => {
                at += length + 2;
                decoded += length + 1;
            }
            128 => return Ok(at + 1),
            _ => {
                at += 2;
                decoded += 257 - length;
            }
        }
    }
    Err(NoMarker { read: at })
}

fn jpeg_end(data: &[u8]) -> Result<usize, NoMarker> {
    let mut at = 0;
    while at + 1 < data.len() {
        if data[at] != 0xFF {
            at += 1;
            continue;
        }
        match data[at + 1] {
            0xFF => at += 1,
            0xD9 => return Ok(at + 2),
            0xC0..=0xC7 | 0xC9..=0xCF | 0xDA..=0xEF | 0xFE => {
                let length = data.get(at + 2..at + 4).map_or(0, |length| {
                    usize::from(u16::from_be_bytes([length[0], length[1]]))
                });
                at += 2 + length;
            }
            _ => at += 2,
        }
    }
    Err(NoMarker { read: at })
}

fn leading_whitespace(data: &[u8]) -> usize {
    data.iter().take_while(|&&b| is_pdf_whitespace(b)).count()
}

fn is_ei(data: &[u8], at: usize) -> bool {
    data[at..].starts_with(b"EI")
        && data
            .get(at + 2)
            .is_none_or(|&b| is_pdf_whitespace(b) || is_pdf_delimiter(b))
}

// ISO 32000-1 Annex A
fn takes_its_operands(op: &ContentOp) -> bool {
    let count = op.operands.len();
    match op.operator.as_slice() {
        b"b" | b"B" | b"b*" | b"B*" | b"BI" | b"BT" | b"BX" | b"EMC" | b"ET" | b"EX" | b"f"
        | b"F" | b"f*" | b"h" | b"n" | b"q" | b"Q" | b"s" | b"S" | b"T*" | b"W" | b"W*" => {
            count == 0
        }
        b"BMC" | b"cs" | b"CS" | b"Do" | b"g" | b"G" | b"gs" | b"i" | b"j" | b"J" | b"M"
        | b"MP" | b"ri" | b"sh" | b"Tc" | b"Tj" | b"TJ" | b"TL" | b"Tr" | b"Ts" | b"Tw" | b"Tz"
        | b"w" | b"'" => count == 1,
        b"BDC" | b"d" | b"d0" | b"DP" | b"l" | b"m" | b"Td" | b"TD" | b"Tf" => count == 2,
        b"rg" | b"RG" | b"\"" => count == 3,
        b"k" | b"K" | b"re" | b"v" | b"y" => count == 4,
        b"c" | b"cm" | b"d1" | b"Tm" => count == 6,
        b"sc" | b"SC" | b"scn" | b"SCN" => (1..=33).contains(&count),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use crate::content::{ContentOp, Operand, parse_content_stream, write_content};
    use crate::error::Result;

    type Parse = fn(&[u8]) -> Result<Vec<ContentOp>>;

    const PARSERS: &[Parse] = &[
        parse_content_stream,
        #[cfg(feature = "arena")]
        crate::content::parse_content_stream_arena,
    ];

    const JPEG: &[u8] =
        b"\xFF\xD8\xFF\xE0\x00\x0C\xFF\xD9 EI Q q \xFF\xDA\x00\x02\x12\xFF\x00\x34\xFF\xFF\xD9";

    fn content(entries: &str, data: &[u8], rest: &[u8]) -> Vec<u8> {
        [b"q BI ", entries.as_bytes(), b" ID ", data, rest].concat()
    }

    fn read(parse: Parse, content: &[u8]) -> (Vec<Vec<u8>>, String) {
        let ops = parse(content).unwrap();
        assert_eq!(
            parse(&write_content(&ops)).unwrap(),
            ops,
            "written and read again: {}",
            content.escape_ascii()
        );
        let mut images = Vec::new();
        let mut operators = Vec::new();
        for op in &ops {
            match &op.operands[..] {
                [Operand::InlineImage { data, .. }] => images.push(data.clone()),
                _ => operators.push(op.operator_str()),
            }
        }
        (images, operators.join(" "))
    }

    fn assert_reads(entries: &str, data: &[u8], rest: &[u8], image: &[u8], operators: &str) {
        let content = content(entries, data, rest);
        for parse in PARSERS {
            assert_eq!(
                read(*parse, &content),
                (vec![image.to_vec()], operators.to_string()),
                "{}",
                content.escape_ascii()
            );
        }
    }

    #[test]
    fn data_ends_at_an_ei_with_no_whitespace_before_it() {
        for (entries, data) in [
            ("/W 2 /H 2 /CS /G /BPC 8", &b"\x80\x81\x82\x83"[..]),
            ("/F /AHx", b"80 81>"),
            ("/F /A85", b"9jqo^~>"),
            ("/F /RL", b"\xFD\x80\x80"),
            ("/F /DCT", JPEG),
            ("/F /Fl", b"\x78\x9C\x01\x02"),
            ("/F /LZW", b"\x80\x0B\x60\x50"),
            ("/F /CCF", b"\x00\x10\x01\x33"),
            ("/W 2 /H 2 /CS /C /BPC 8", b"\x80\x81\x82\x83"),
            ("/W 1", b"\x80"),
        ] {
            assert_reads(entries, data, b"EI Q 0 0 9 9 re f", data, "q Q re f");
            assert_reads(entries, data, b"EI", data, "q");
        }
    }

    #[test]
    fn an_ei_inside_the_declared_size_is_data() {
        let samples = |n: usize| [&b" EI Q q "[..], &vec![0x80; n - 8]].concat();
        for (entries, size) in [
            ("/W 4 /H 4 /CS /G /BPC 8", 16),
            (
                "/Width 4 /Height 4 /ColorSpace /DeviceGray /BitsPerComponent 8",
                16,
            ),
            ("/W 4 /H 4 /CS /G", 16),
            ("/W 9 /W 4 /H 4 /CS /G", 16),
            ("/W 4 /H 4 /CS /G /BPC 8 /F null", 16),
            ("/W 4 /H 4 /CS /G /BPC 8 /F []", 16),
            ("/W 4 /H 4 /CS /RGB /BPC 8", 48),
            ("/W 4 /H 4 /CS /DeviceRGB /BPC 8", 48),
            ("/W 4 /H 4 /CS /CMYK /BPC 8", 64),
            ("/W 4 /H 4 /CS /DeviceCMYK /BPC 8", 64),
            ("/W 3 /H 4 /CS /RGB /BPC 16", 72),
            ("/W 3 /H 8 /CS /RGB /BPC 4", 40),
            ("/W 9 /H 8 /IM true", 16),
            ("/W 9 /H 8 /ImageMask true /BPC 8 /CS /RGB", 16),
            ("/W 4 /H 4 /BPC 8 /CS [/I /RGB 1 <0000FFFF0000>]", 16),
            (
                "/W 4 /H 4 /BPC 8 /CS [/Indexed /DeviceRGB 1 <0000FFFF0000>]",
                16,
            ),
            ("/W 4 /H 4 /BPC 8 /CS /C", 16),
            ("/W 4 /H 4 /BPC 8 /CS /C", 48),
            ("/W 4 /H 4 /BPC 8 /CS /C", 64),
        ] {
            let data = samples(size);
            for ei in [&b"EI Q"[..], b"\nEI Q", b"\r\n  EI Q"] {
                assert_reads(entries, &data, ei, &data, "q Q");
            }
        }
    }

    #[test]
    fn an_ei_before_the_end_marker_is_data() {
        for (entries, data) in [
            ("/F /A85", &b"9jqo^ EI Q 9jqo^~>"[..]),
            ("/Filter /ASCII85Decode", b"9jqo^ EI Q 9jqo^~\n>"),
            ("/F /A85", b"z EI Q 9jqo^~"),
            ("/F /RL", b"\x07 EI Q q \xFD\x80\x80"),
            ("/Filter /RunLengthDecode", b"\x07 EI Q q \xFD\x80\x80"),
            (
                "/W 4 /H 3 /CS /G /BPC 8 /F /RL",
                b"\x07 EI Q q \xFD\x80\x80",
            ),
            ("/F /DCT", JPEG),
            ("/Filter /DCTDecode", JPEG),
            (
                "/W 1 /H 1 /CS /G /BPC 8 /F [/RL /Fl]",
                b"\x07 EI Q q \xFD\x80\x80",
            ),
        ] {
            for ei in [&b"EI Q"[..], b"\nEI Q"] {
                assert_reads(entries, data, ei, data, "q Q");
            }
        }
    }

    #[test]
    fn an_image_of_whitespace_bytes_under_a_named_space_keeps_every_component() {
        for (entries, pixels) in [
            ("/W 1 /H 1 /BPC 8 /CS /C", 1),
            ("/W 2 /H 2 /BPC 8 /CS /C", 4),
        ] {
            for components in [1, 3, 4] {
                let black = vec![0; pixels * components];
                for ei in [&b"EI Q"[..], b"\nEI Q"] {
                    assert_reads(entries, &black, ei, &black, "q Q");
                }
                let dark = vec![b' '; pixels * components];
                assert_reads(entries, &dark, b"\nEI Q", &dark, "q Q");
                if pixels > 1 {
                    assert_reads(entries, &dark, b"EI Q", &dark, "q Q");
                }
            }
        }
    }

    #[test]
    fn an_ei_no_operation_follows_is_data() {
        for inside in [
            &b"\x01 EI \x80\x81"[..],
            b"\x01EI \x80\x81",
            b"\x01 EI foo ",
            b"\x01 EI 1 Q ",
            b"\x01 EI 1 0 0 1 0 cm ",
            b"\x01 EI [1 2",
            b"\x01 EI EI ",
            b"\x01 EIQ ",
        ] {
            assert_reads(
                "/F /Fl",
                inside,
                b"\x02\nEI Q",
                &[inside, b"\x02"].concat(),
                "q Q",
            );
        }
        let word_past_the_window =
            [b" EI ", &[b' '; 9][..], b"(", &[b'a'; 252], b") g\x80"].concat();
        assert_reads(
            "/F /Fl",
            &word_past_the_window,
            b"\nEI Q",
            &word_past_the_window,
            "q Q",
        );
    }

    #[test]
    fn an_operation_of_any_length_may_follow_an_ei() {
        let long = "a".repeat(1000);
        for (rest, operators) in [
            (format!("/Span <</ActualText ({long})>> BDC"), "q BDC Q"),
            (format!("%{long}\nq"), "q q Q"),
            (format!("[({long})] TJ"), "q TJ Q"),
        ] {
            let content = format!("q BI /F /Fl ID \x01\nEI {rest} BI /F /Fl ID \x02\nEI Q");
            for parse in PARSERS {
                assert_eq!(
                    read(*parse, content.as_bytes()),
                    (vec![vec![1], vec![2]], operators.to_string())
                );
            }
        }
    }

    #[test]
    fn every_kind_of_operation_may_follow_an_ei() {
        for (rest, operators) in [
            (&b" 1 0 0 1 5 5 cm"[..], "q cm"),
            (b"\nBT (\x80\x81) Tj", "q BT Tj"),
            (b"/Span <</MCID 0>> BDC", "q BDC"),
            (b"%note\nQ", "q Q"),
            (b" /P 0.5 scn", "q scn"),
            (b" .1 .2 .3 sc", "q sc"),
            (b" (a) '", "q '"),
            (b"\0Q", "q Q"),
            (b" \r\n", "q"),
        ] {
            let rest = [b"EI", rest].concat();
            assert_reads("/F /Fl", b"\x78\x9C", &rest, b"\x78\x9C", operators);
        }
        let two = b"q BI /F /Fl ID \x01EI BI /F /Fl ID \x02EI Q";
        for parse in PARSERS {
            assert_eq!(
                read(*parse, two),
                (vec![vec![1], vec![2]], "q Q".to_string())
            );
        }
    }

    #[test]
    fn without_an_ei_an_image_of_known_end_keeps_its_data() {
        for (entries, data) in [
            ("/W 2 /H 2 /CS /G /BPC 8", &b"\x80\x81\x82\x83"[..]),
            ("/F /AHx", b"8081>"),
            ("/F /A85", b"9jqo^~>"),
            ("/F /RL", b"\xFD\x80\x80"),
            ("/F /DCT", b"\xFF\xD8\x80\xFF\xD9"),
        ] {
            assert_reads(entries, data, b"\n Q 0 0 9 9 re f", data, "q");
        }
        for entries in [
            "/F /Fl",
            "/W 2 /H 2 /CS /C /BPC 8",
            "/W 99 /H 99 /CS /G /BPC 8",
        ] {
            assert_reads(entries, b"\x80\x81\x82\x83", b"\n Q", b"", "q");
        }
    }

    #[test]
    fn data_of_another_length_than_declared_ends_at_its_ei() {
        for data in [&b"\x80\x81"[..], b"", b"\x80\x81\x82\x83\x84\x85"] {
            for rest in [&b"\nEI Q 0 0 9 9 re f"[..], b"EI Q 0 0 9 9 re f"] {
                assert_reads("/W 2 /H 2 /CS /G /BPC 8", data, rest, data, "q Q re f");
            }
        }
        for entries in [
            "/W 9223372036854775807 /H 9223372036854775807 /CS /CMYK /BPC 16",
            "/W 4294967295 /H 1 /CS /G /BPC 8",
            "/W -2 /H -2 /CS /G /BPC 8",
            "/W 0 /H 2 /CS /G /BPC 8",
            "/W 2 /H 2 /CS /G /BPC 3",
        ] {
            assert_reads(entries, b"\x80\x81", b"EI Q", b"\x80\x81", "q Q");
        }
    }

    #[test]
    fn an_ei_only_an_unknown_operator_follows_still_ends_the_data() {
        assert_reads("/F /Fl", b"\x78\x9C", b"\nEI foo Q", b"\x78\x9C", "q foo Q");
        let two = b"q BI /F /Fl ID \x01\nEI foo BI /F /Fl ID \x02\nEI foo Q";
        for parse in PARSERS {
            assert_eq!(
                read(*parse, two),
                (vec![vec![1], vec![2]], "q foo foo Q".to_string())
            );
        }
    }

    #[test]
    fn a_missing_end_marker_does_not_reach_into_the_next_image() {
        let runs_the_first_image_would_end_in = [&[53][..], &[0x81; 54], &[0x80]].concat();
        for (entries, first, next_entries, second) in [
            ("/F /AHx", &b"8081"[..], "/F /AHx", &b"8283>"[..]),
            ("/F /A85", b"9jqo^", "/F /A85", b"9jqo^~>"),
            (
                "/W 2 /H 2 /CS /G /BPC 8 /F /RL",
                b"\xFD\x80",
                "/F /RL",
                &runs_the_first_image_would_end_in,
            ),
        ] {
            let content = [
                content(entries, first, b"\nEI Q 1 w "),
                content(next_entries, second, b"\nEI Q"),
            ]
            .concat();
            for parse in PARSERS {
                assert_eq!(
                    read(*parse, &content),
                    (
                        vec![first.to_vec(), second.to_vec()],
                        "q Q w q Q".to_string()
                    ),
                    "{entries}"
                );
            }
        }
    }

    struct ImageStream {
        content: Vec<u8>,
        images: usize,
    }

    fn repeated(image: &str, count: usize, tail: &[u8]) -> ImageStream {
        ImageStream {
            content: [image.repeat(count).as_bytes(), tail].concat(),
            images: count,
        }
    }

    type StreamOf = fn(usize) -> ImageStream;

    const MANY_IMAGES: [(&str, StreamOf); 9] = [
        ("ASCII85 without an end marker", |count| {
            repeated("BI /F /A85 ID ! EI Q\n", count, b"")
        }),
        (
            "ASCII85 with its end marker after the last image",
            |count| repeated("BI /F /A85 ID ! EI Q\n", count, b"~>"),
        ),
        ("RunLength without an end marker", |count| {
            repeated("BI /F /RL ID ! EI Q\n", count, b"")
        }),
        (
            "RunLength with its end marker after the last image",
            |count| repeated("BI /F /RL ID ! EI Q\n", count, &[0x80; 130]),
        ),
        ("JPEG without an end marker", |count| {
            repeated("BI /F /DCT ID ! EI Q\n", count, b"")
        }),
        ("JPEG with its end marker after the last image", |count| {
            repeated("BI /F /DCT ID ! EI Q\n", count, b"\xFF\xD9")
        }),
        ("no operation after any EI", |count| {
            repeated("BI /F /Fl ID ! EI foo\n", count, b"")
        }),
        ("a string that does not end after every EI", |count| {
            ImageStream {
                images: 1,
                ..repeated("BI /F /Fl ID ! EI (\n", count, b"")
            }
        }),
        (
            "a declared size that ends in whitespace after the last image",
            |count| {
                let image = format!("BI /W {} /H 1 /BPC 8 /CS /G ID ! EI Q\n", 70 * count);
                repeated(&image, count, &vec![b' '; 50 * count])
            },
        ),
    ];

    #[test]
    fn many_images_are_read_in_time_linear_in_the_stream() {
        const PARTS: usize = 8;
        let time = |parse: Parse, stream: &ImageStream| {
            let start = Instant::now();
            let ops = parse(&stream.content).unwrap();
            let elapsed = start.elapsed();
            let read = ops.iter().filter(|op| op.operator == b"BI").count();
            assert_eq!(read, stream.images);
            elapsed
        };
        for (name, images) in MANY_IMAGES {
            let (part, whole) = (images(250), images(250 * PARTS));
            for parse in PARSERS {
                let is_linear = (0..5).any(|_| {
                    let parts: Duration = (0..PARTS).map(|_| time(*parse, &part)).sum();
                    time(*parse, &whole) < 3 * parts
                });
                assert!(is_linear, "{name}");
            }
        }
    }
}
