mod table;

use std::collections::HashSet;

pub use table::{Xref, XrefEntry};

use crate::error::{JustPdfError, Result};
use crate::object::{self, PdfDict, PdfObject};
use crate::stream;
use crate::tokenizer::Tokenizer;
use crate::tokenizer::reader::{PdfReader, is_pdf_regular};

pub(crate) fn find_header(data: &[u8]) -> Option<(usize, (u8, u8))> {
    let search_len = data.len().min(1024);
    let needle = b"%PDF-";

    (0..search_len.saturating_sub(needle.len() + 3)).find_map(|i| {
        match data[i..].strip_prefix(needle)? {
            [major, b'.', minor, ..] if major.is_ascii_digit() && minor.is_ascii_digit() => {
                Some((i, (major - b'0', minor - b'0')))
            }
            _ => None,
        }
    })
}

/// Find the startxref offset by scanning backward from EOF. It is the number
/// as written, which counts from [`Xref::origin`].
pub fn find_startxref(data: &[u8]) -> Result<usize> {
    // Search backward for "startxref"
    let needle = b"startxref";
    let search_len = data.len().min(1024);
    let search_start = data.len() - search_len;

    for i in (search_start..data.len().saturating_sub(needle.len())).rev() {
        if &data[i..i + needle.len()] == needle {
            // Read the offset value after "startxref"
            let mut reader = PdfReader::new_at(data, i + needle.len());
            reader.skip_whitespace();
            let mut digits = Vec::new();
            while let Some(b) = reader.peek() {
                if b.is_ascii_digit() {
                    digits.push(b);
                    reader.advance(1);
                } else {
                    break;
                }
            }
            if digits.is_empty() {
                return Err(JustPdfError::StartXrefNotFound);
            }
            let s = std::str::from_utf8(&digits).unwrap();
            return s
                .parse::<usize>()
                .map_err(|_| JustPdfError::StartXrefNotFound);
        }
    }

    Err(JustPdfError::StartXrefNotFound)
}

/// Load the complete xref (following the /Prev chain, and /XRefStm in
/// hybrid-reference files) and merged trailer.
///
/// `data` is the whole file. Where it has bytes in front of its `%PDF-`
/// header, its offsets count from the header if `startxref` lands on an xref
/// section counted from there and the sections can be read from there, and
/// from byte 0 otherwise; [`Xref::origin`] says which. Where neither can be
/// read, the error is the one from the header if `startxref` lands there, and
/// an offset in it counts from the same place.
pub fn load_xref(data: &[u8]) -> Result<Xref> {
    let startxref = find_startxref(data)?;
    let counted_from = |origin: usize| {
        load_xref_at(&data[origin..], startxref).map(|xref| Xref { origin, ..xref })
    };
    let header = find_header(data)
        .map(|(header, _)| header)
        .filter(|&header| header > 0 && section_starts_at(&data[header..], startxref));
    match header {
        Some(header) => {
            counted_from(header).or_else(|refusal| counted_from(0).map_err(|_| refusal))
        }
        None => counted_from(0),
    }
}

fn section_starts_at(data: &[u8], offset: usize) -> bool {
    let inside_a_word = offset
        .checked_sub(1)
        .and_then(|before| data.get(before..=offset))
        .is_some_and(|around| around.iter().all(|&b| is_pdf_regular(b)));
    let Some(section) = data.get(offset..).filter(|_| !inside_a_word) else {
        return false;
    };
    is_table_at(data, offset) || object::parse_indirect_header(&mut Tokenizer::new(section)).is_ok()
}

pub(crate) fn is_table_at(data: &[u8], offset: usize) -> bool {
    data.get(offset..)
        .is_some_and(|section| section.starts_with(b"xref"))
}

/// Load xref starting from a specific offset, following /Prev chain.
fn load_xref_at(data: &[u8], offset: usize) -> Result<Xref> {
    let mut merged = Xref::new();
    let mut current_offset = Some(offset);
    let mut visited = HashSet::new();
    let mut visited_hidden = HashSet::new();

    while let Some(off) = current_offset {
        if !visited.insert(off) {
            // Circular /Prev chain
            break;
        }

        if off >= data.len() {
            return Err(JustPdfError::InvalidXref {
                offset: off,
                detail: "xref offset beyond file size".into(),
            });
        }

        // Determine if this is a traditional xref table or an xref stream
        let is_table = is_table_at(data, off);
        let (mut entries, trailer) = if is_table {
            table::parse_xref_table(data, off)?
        } else {
            parse_xref_stream(data, off)?
        };
        if is_table && let Some(hidden) = parse_hidden_stream(data, &trailer, &mut visited_hidden) {
            let (free, in_use): (Vec<_>, Vec<_>) = entries
                .into_iter()
                .partition(|(_, entry)| entry.defined_generation().is_none());
            entries = [in_use, hidden, free].concat();
        }
        // Entries from earlier xref sections don't override later ones
        for (obj_num, entry) in entries {
            merged.entries.entry(obj_num).or_insert(entry);
        }
        // First trailer wins for main keys, /Prev is used for chaining
        current_offset = trailer
            .get_i64(b"Prev")
            .filter(|&prev| prev > 0)
            .map(|prev| usize::try_from(prev).unwrap_or(usize::MAX));
        if merged.trailer.is_empty() {
            merged.trailer = trailer;
        }
    }

    if merged.trailer.is_empty() {
        return Err(JustPdfError::TrailerNotFound);
    }

    Ok(merged)
}

fn parse_hidden_stream(
    data: &[u8],
    trailer: &PdfDict,
    visited: &mut HashSet<usize>,
) -> Option<Vec<(u32, XrefEntry)>> {
    let offset = usize::try_from(trailer.get_i64(b"XRefStm")?).ok()?;
    let mut tokenizer = Tokenizer::new_at(data, offset);
    object::parse_indirect_header(&mut tokenizer).ok()?;
    let body = tokenizer.pos();
    if !visited.insert(body) {
        return None;
    }
    let (entries, _) = parse_xref_stream(data, offset).ok()?;
    Some(entries)
}

/// Parse an xref stream object at the given offset.
fn parse_xref_stream(data: &[u8], offset: usize) -> Result<(Vec<(u32, XrefEntry)>, PdfDict)> {
    let mut tokenizer = Tokenizer::new_at(data, offset);
    let (_iref, obj) = object::parse_indirect_object(&mut tokenizer)?;

    let (dict, raw_data) = match obj {
        PdfObject::Stream { dict, data } => (dict, data),
        _ => {
            return Err(JustPdfError::InvalidXref {
                offset,
                detail: "expected xref stream object".into(),
            });
        }
    };

    // Decode the stream
    let decoded = stream::decode_stream(&raw_data, &dict)?;

    // Parse W array
    let w = dict
        .get_array(b"W")
        .ok_or_else(|| JustPdfError::InvalidXref {
            offset,
            detail: "missing /W in xref stream".into(),
        })?;

    if w.len() != 3 {
        return Err(JustPdfError::InvalidXref {
            offset,
            detail: format!("/W array must have 3 elements, got {}", w.len()),
        });
    }

    let bad_widths = || JustPdfError::InvalidXref {
        offset,
        detail: "a /W width is negative or too large".into(),
    };
    let mut widths = [0; 3];
    for (width, value) in widths.iter_mut().zip(w) {
        *width = usize::try_from(value.as_i64().unwrap_or(0)).map_err(|_| bad_widths())?;
    }
    let [w0, w1, w2] = widths;
    let entry_size = w0
        .checked_add(w1)
        .and_then(|sum| sum.checked_add(w2))
        .ok_or_else(bad_widths)?;

    if entry_size == 0 {
        return Ok((Vec::new(), dict));
    }

    // Parse Index array (or default)
    let index_pairs = if let Some(idx) = dict.get_array(b"Index") {
        let mut pairs = Vec::new();
        for chunk in idx.chunks(2) {
            if chunk.len() == 2 {
                let start = chunk[0].as_i64().unwrap_or(0);
                let count = chunk[1].as_i64().unwrap_or(0);
                pairs.push((start, count));
            }
        }
        pairs
    } else {
        let size = dict.get_i64(b"Size").unwrap_or(0);
        vec![(0, size)]
    };

    let mut entries = Vec::new();
    let mut data_pos = 0;

    for (start, count) in index_pairs {
        for i in 0..count {
            if data_pos + entry_size > decoded.len() {
                break;
            }

            let field0 = read_field(&decoded[data_pos..], w0);
            let field1 = read_field(&decoded[data_pos + w0..], w1);
            let field2 = read_field(&decoded[data_pos + w0 + w1..], w2);
            data_pos += entry_size;

            let obj_num = start.checked_add(i).and_then(|n| u32::try_from(n).ok());
            let typ = if w0 == 0 { Some(1) } else { field0 }; // default type is 1

            let (Some(obj_num), Some(entry)) = (obj_num, xref_stream_entry(typ, field1, field2))
            else {
                continue;
            };

            entries.push((obj_num, entry));
        }
    }

    Ok((entries, dict))
}

fn xref_stream_entry(
    typ: Option<u64>,
    field1: Option<u64>,
    field2: Option<u64>,
) -> Option<XrefEntry> {
    let (field1, field2) = (field1?, field2?);
    Some(match typ? {
        0 => XrefEntry::Free {
            next_free: field1.try_into().ok()?,
            gen_num: field2.try_into().ok()?,
        },
        1 if field1 == 0 => XrefEntry::Free {
            next_free: 0,
            gen_num: field2.try_into().ok()?,
        },
        1 => XrefEntry::InUse {
            offset: field1,
            gen_num: field2.try_into().ok()?,
        },
        2 => XrefEntry::Compressed {
            obj_stream_num: field1.try_into().ok()?,
            index_within: field2.try_into().ok()?,
        },
        _ => return None,
    })
}

fn read_field(data: &[u8], width: usize) -> Option<u64> {
    data.iter().take(width).try_fold(0u64, |value, &byte| {
        Some(value.checked_mul(256)? | u64::from(byte))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_find_startxref() {
        let pdf = b"%PDF-1.4\nsome content\nstartxref\n1234\n%%EOF";
        let offset = find_startxref(pdf).unwrap();
        assert_eq!(offset, 1234);
    }

    #[test]
    fn test_find_startxref_missing() {
        let data = b"this is not a pdf";
        assert!(find_startxref(data).is_err());
    }

    /// The object numbers in the xref of a file with two sections: object 7 in
    /// the first, at offset 9, and object 1 in the last, with `prev` in its
    /// trailer.
    fn numbers_read(prev: &str) -> Result<Vec<u32>> {
        let first = "%PDF-1.7\nxref\n7 1\n0000000009 00000 n \ntrailer\n<< /Size 8 >>\n";
        let file = format!(
            "{first}xref\n1 1\n0000000009 00000 n \ntrailer\n<< /Size 8 {prev} >>\n\
             startxref\n{}\n%%EOF\n",
            first.len()
        );
        let mut numbers: Vec<u32> = load_xref(file.as_bytes())?.entries.into_keys().collect();
        numbers.sort_unstable();
        Ok(numbers)
    }

    #[test]
    fn a_prev_written_as_an_integer_or_a_real_is_followed() {
        for prev in ["/Prev 9", "/Prev 9.0", "/Prev 8.6"] {
            assert_eq!(numbers_read(prev).unwrap(), [1, 7], "{prev}");
        }
    }

    #[test]
    fn a_prev_of_zero_or_less_ends_the_chain() {
        for prev in [
            "",
            "/Prev 0",
            "/Prev 0.0",
            "/Prev 0.4",
            "/Prev -1",
            "/Prev -9.0",
            "/Prev -9223372036854775808",
            "/Prev -99999999999999999999",
        ] {
            assert_eq!(numbers_read(prev).unwrap(), [1], "{prev}");
        }
    }

    #[test]
    fn a_real_prev_at_no_section_is_refused_as_the_integer_is() {
        for (real, integer) in [
            ("5.0", "5"),
            ("100000.0", "100000"),
            ("99999999999999999999", "9223372036854775807"),
        ] {
            let refusal = |value| numbers_read(&format!("/Prev {value}")).unwrap_err();
            assert_eq!(refusal(real).to_string(), refusal(integer).to_string());
        }
    }

    fn counted_from_byte_0(leading: usize, section: &str) -> String {
        let before = format!("{}%PDF-1.7\n", " ".repeat(leading));
        format!("{before}{section}startxref\n{}\n%%EOF\n", before.len())
    }

    const ONE_ENTRY: &str = "xref\n1 1\n0000000009 00000 n \ntrailer\n<< /Size 2 >>\n";

    #[test]
    fn a_landing_inside_an_object_number_is_not_a_section() {
        let section = "15 0 obj\n<< /Type /XRef /W [1 1 1] /Size 1 /Length 3 >>\n\
                       stream\nabc\nendstream\nendobj\n";
        let file = counted_from_byte_0(1, section);
        assert!(file[1..].contains("\n15 0 obj"));
        assert_eq!(load_xref(file.as_bytes()).unwrap().origin, 0);
    }

    #[test]
    fn a_landing_inside_the_word_startxref_is_not_a_section() {
        let leading = ONE_ENTRY.len() + "start".len();
        let file = counted_from_byte_0(leading, ONE_ENTRY);
        let startxref = find_startxref(file.as_bytes()).unwrap();
        assert!(file[..leading + startxref].ends_with("\nstart"));
        assert!(file[leading + startxref..].starts_with("xref"));
        assert_eq!(load_xref(file.as_bytes()).unwrap().origin, 0);
    }

    #[test]
    fn a_landing_on_a_reference_is_not_a_section() {
        let section = ONE_ENTRY.replace("/Size 2", "/Size 2 /Root 1 0 R");
        let leading = section.find("1 0 R").unwrap();
        let file = counted_from_byte_0(leading, &section);
        let startxref = find_startxref(file.as_bytes()).unwrap();
        assert!(file[leading + startxref..].starts_with("1 0 R"));
        assert_eq!(load_xref(file.as_bytes()).unwrap().origin, 0);
    }

    #[test]
    fn a_startxref_at_no_section_from_either_origin_is_refused_as_one_from_byte_0() {
        for offset in [20, 100_000] {
            let file = format!("  %PDF-1.7\n{ONE_ENTRY}startxref\n{offset}\n%%EOF\n");
            let refusal = load_xref(file.as_bytes()).unwrap_err().to_string();
            let from_byte_0 = load_xref_at(file.as_bytes(), offset).unwrap_err();
            assert_eq!(refusal, from_byte_0.to_string(), "{offset}");
        }
    }

    #[test]
    fn a_startxref_at_another_object_from_the_header_alone_is_refused_as_from_there() {
        let file = format!(
            "{}%PDF-1.7\n7 0 obj\nnull\nendobj\nstartxref\n9\n%%EOF\n",
            " ".repeat(5)
        );
        let refusal = load_xref(file.as_bytes()).unwrap_err().to_string();
        assert!(load_xref_at(file.as_bytes(), 9).is_err());
        assert_eq!(
            refusal,
            "invalid xref at offset 9: expected xref stream object"
        );
    }

    #[test]
    fn test_read_field() {
        assert_eq!(read_field(&[0x00, 0x01], 2), Some(1));
        assert_eq!(read_field(&[0x01, 0x00], 2), Some(256));
        assert_eq!(read_field(&[], 0), Some(0));
        assert_eq!(read_field(&[0xFF], 1), Some(255));
    }

    fn entries_of(w: [usize; 3], fields: &[[u128; 3]]) -> Vec<(u32, XrefEntry)> {
        entries_numbered(&format!("/Size {}", fields.len()), w, fields)
    }

    fn entries_numbered(
        numbers: &str,
        w: [usize; 3],
        fields: &[[u128; 3]],
    ) -> Vec<(u32, XrefEntry)> {
        let mut data = Vec::new();
        for entry in fields {
            for (value, width) in entry.iter().zip(w) {
                data.extend_from_slice(&value.to_be_bytes()[16 - width..]);
            }
        }
        let mut object = format!(
            "9 0 obj\n<< /Type /XRef /W [{} {} {}] {numbers} /Length {} >>\nstream\n",
            w[0],
            w[1],
            w[2],
            data.len()
        )
        .into_bytes();
        object.extend_from_slice(&data);
        object.extend_from_slice(b"\nendstream\nendobj\n");
        parse_xref_stream(&object, 0).unwrap().0
    }

    #[test]
    fn test_an_xref_stream_entry_whose_object_number_does_not_fit_is_skipped() {
        let max = u32::MAX;
        for (numbers, expected) in [
            ("/Index [4294967296 3]", vec![]),
            ("/Index [4294967295 2 5 1]", vec![(max, 1), (5, 3)]),
            ("/Index [-1 3]", vec![(0, 2), (1, 3)]),
            ("/Index [9223372036854775807 2 5 1]", vec![(5, 3)]),
            ("/Index [7 -1 5 1]", vec![(5, 1)]),
            ("/Index [0 4294967298]", vec![(0, 1), (1, 2), (2, 3)]),
            ("/Size 4294967298", vec![(0, 1), (1, 2), (2, 3)]),
        ] {
            let entries = entries_numbered(numbers, [1, 1, 1], &[[1, 1, 0], [1, 2, 0], [1, 3, 0]]);
            let read: Vec<(u32, u64)> = entries
                .into_iter()
                .map(|(obj_num, entry)| match entry {
                    XrefEntry::InUse { offset, .. } => (obj_num, offset),
                    other => panic!("{numbers}: {other:?}"),
                })
                .collect();
            assert_eq!(read, expected, "{numbers}");
        }
    }

    #[test]
    fn test_xref_stream_widths_that_are_negative_or_overflow_are_an_error() {
        let max = i64::MAX;
        for w in [
            "0 -1 5".to_string(),
            "1 -1 1".to_string(),
            "1 4 -1".to_string(),
            "-1 4 1".to_string(),
            format!("{max} {max} {max}"),
        ] {
            let object = format!(
                "9 0 obj\n<< /Type /XRef /W [{w}] /Size 2 /Length 8 >>\nstream\n12345678\nendstream\nendobj\n"
            );
            let parsed = parse_xref_stream(object.as_bytes(), 0);
            assert!(
                matches!(parsed, Err(JustPdfError::InvalidXref { .. })),
                "/W [{w}]"
            );
        }
    }

    #[test]
    fn test_an_xref_stream_field_at_the_limit_of_its_type_is_kept() {
        let (gen_max, max) = (u128::from(u16::MAX), u128::from(u32::MAX));
        let entries = entries_of(
            [1, 8, 8],
            &[
                [0, max, gen_max],
                [1, u128::from(u64::MAX), gen_max],
                [2, max, max],
            ],
        );

        assert_eq!(entries.len(), 3);
        for (obj_num, entry) in entries {
            let (second, third) = match entry {
                XrefEntry::Free { next_free, gen_num } => (next_free.into(), gen_num.into()),
                XrefEntry::InUse { offset, gen_num } => (offset, gen_num.into()),
                XrefEntry::Compressed {
                    obj_stream_num,
                    index_within,
                } => (obj_stream_num.into(), u64::from(index_within)),
            };
            let expected = [
                (max as u64, gen_max as u64),
                (u64::MAX, gen_max as u64),
                (max as u64, max as u64),
            ][obj_num as usize];
            assert_eq!((second, third), expected, "object {obj_num}");
        }
    }

    #[test]
    fn test_an_in_use_xref_stream_entry_at_offset_0_is_free() {
        let entries = entries_of([1, 2, 1], &[[1, 0, 3], [1, 1, 0], [2, 0, 0]]);
        let generations: Vec<Option<u16>> = entries
            .iter()
            .map(|(_, entry)| entry.defined_generation())
            .collect();
        assert_eq!(generations, [None, Some(0), Some(0)]);
    }

    #[test]
    fn test_an_xref_stream_entry_with_a_field_that_does_not_fit_is_skipped() {
        let (gen_over, over) = (1u128 << 16, 1u128 << 32);
        for fields in [
            [0, over, 0],
            [0, 0, gen_over],
            [1, 0, gen_over],
            [2, over, 0],
            [2, 0, over],
        ] {
            let entries = entries_of([1, 8, 8], &[fields, [1, 7, 0]]);
            assert_eq!(entries.len(), 1, "{fields:?}: {entries:?}");
            assert_eq!(entries[0].0, 1, "{fields:?}");
        }
        for (w, fields) in [
            ([9, 1, 1], [(1 << 64) + 1, 7, 0]),
            ([1, 9, 1], [1, (1 << 64) + 7, 0]),
            ([1, 1, 9], [1, 7, 1 << 64]),
        ] {
            let entries = entries_of(w, &[fields]);
            assert!(entries.is_empty(), "/W {w:?}: {entries:?}");
        }
    }
}
