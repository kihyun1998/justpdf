//! CCITT Fax (Group 3 / Group 4) decoder for PDF streams.
//!
//! Implements ITU-T T.4 (Group 3) and T.6 (Group 4) decompression
//! as specified in the PDF Reference for the CCITTFaxDecode filter.

use super::DecodeLimit;
use crate::error::{JustPdfError, Result};
use crate::object::PdfDict;

const FILTER: &str = "CCITTFaxDecode";

/// Parameters extracted from the CCITTFaxDecode DecodeParms dictionary.
#[derive(Debug, Clone)]
pub struct CcittParams {
    /// K parameter: <0 = Group 4, 0 = Group 3 (1D only), >0 = Group 3 (mixed 1D/2D)
    pub k: i64,
    /// Image width in pixels (columns).
    pub columns: u32,
    /// Image height in pixels (rows). 0 = unknown.
    pub rows: u32,
    /// Whether EOL markers are expected.
    pub end_of_line: bool,
    /// Whether each encoded line is byte-aligned.
    pub encoded_byte_align: bool,
    /// Whether end-of-block pattern is present.
    pub end_of_block: bool,
    /// If true, 1-bits are black; otherwise 0-bits are black (default: false → 0=black).
    pub black_is1: bool,
}

impl CcittParams {
    /// The byte [`decode`] writes for a white pixel: 0xFF, or 0x00 when
    /// `/BlackIs1` is true.
    pub fn white(&self) -> u8 {
        if self.black_is1 { 0x00 } else { 0xFF }
    }

    /// Parse CCITT parameters from a DecodeParms dictionary.
    pub fn from_dict(params: Option<&PdfDict>) -> Self {
        let params = match params {
            Some(p) => p,
            None => {
                return Self {
                    k: 0,
                    columns: 1728,
                    rows: 0,
                    end_of_line: false,
                    encoded_byte_align: false,
                    end_of_block: true,
                    black_is1: false,
                };
            }
        };

        Self {
            k: params.get_i64(b"K").unwrap_or(0),
            columns: params.get_i64(b"Columns").unwrap_or(1728) as u32,
            rows: params.get_i64(b"Rows").unwrap_or(0) as u32,
            end_of_line: params
                .get(b"EndOfLine")
                .and_then(|o| o.as_bool())
                .unwrap_or(false),
            encoded_byte_align: params
                .get(b"EncodedByteAlign")
                .and_then(|o| o.as_bool())
                .unwrap_or(false),
            end_of_block: params
                .get(b"EndOfBlock")
                .and_then(|o| o.as_bool())
                .unwrap_or(true),
            black_is1: params
                .get(b"BlackIs1")
                .and_then(|o| o.as_bool())
                .unwrap_or(false),
        }
    }
}

/// Decode CCITT-encoded data. Returns 1-byte-per-pixel data, `columns`
/// pixels for each line the data codes, at most `/Rows` lines when `/Rows` is
/// set: black is 0x00 and white is 0xFF, or the reverse when `/BlackIs1` is
/// true ([`CcittParams::white`]). Data that ends before `/Rows` gives fewer
/// lines; nothing is padded. Output past `max(200 × data.len(), 100 MiB)`
/// is `DecodeLimitExceeded`, the limit of `decode_stream`.
pub fn decode(data: &[u8], params: Option<&PdfDict>) -> Result<Vec<u8>> {
    decode_within(data, params, DecodeLimit::of_stream(data.len()))
}

pub(crate) fn decode_within(
    data: &[u8],
    params: Option<&PdfDict>,
    limit: DecodeLimit,
) -> Result<Vec<u8>> {
    let p = CcittParams::from_dict(params);
    let columns = p.columns as usize;
    if columns == 0 {
        return Ok(Vec::new());
    }
    limit.check(FILTER, columns)?;

    let mut reader = BitReader::new(data);
    let mut out = if p.k < 0 {
        decode_group4(&mut reader, &p, columns, limit)
    } else if p.k == 0 {
        decode_group3_1d(&mut reader, &p, columns, limit)
    } else {
        decode_group3_mixed(&mut reader, &p, columns, limit)
    }?;

    let white = p.white();
    let black = !white;
    for pixel in &mut out {
        *pixel = if *pixel != 0 { black } else { white };
    }
    Ok(out)
}

fn decode_lines(
    reader: &mut BitReader,
    params: &CcittParams,
    columns: usize,
    limit: DecodeLimit,
    mut line: impl FnMut(&mut BitReader, Option<&[u8]>) -> Option<Vec<u8>>,
) -> Result<Vec<u8>> {
    let max_rows = if params.rows > 0 {
        params.rows as usize
    } else {
        100_000
    };

    let mut out: Vec<u8> = Vec::new();
    for _ in 0..max_rows {
        let start = reader.position();
        let previous = out.len().checked_sub(columns).map(|at| &out[at..]);
        let Some(row) = line(reader, previous) else {
            break;
        };
        limit.reserve(FILTER, &mut out, row.len())?;
        out.extend_from_slice(&row);
        if reader.position() == start {
            break;
        }
    }
    Ok(out)
}

fn decode_group3_1d(
    reader: &mut BitReader,
    params: &CcittParams,
    columns: usize,
    limit: DecodeLimit,
) -> Result<Vec<u8>> {
    decode_lines(reader, params, columns, limit, |reader, _| {
        if params.end_of_line {
            skip_eol(reader);
        }
        if params.encoded_byte_align {
            reader.align_byte();
        }
        if reader.is_eof() {
            return None;
        }
        decode_1d_line(reader, columns).ok()
    })
}

// ---------------------------------------------------------------------------
// Group 3 Mixed (1D/2D)
// ---------------------------------------------------------------------------

fn decode_group3_mixed(
    reader: &mut BitReader,
    params: &CcittParams,
    columns: usize,
    limit: DecodeLimit,
) -> Result<Vec<u8>> {
    let white_ref = vec![0u8; columns];
    decode_lines(reader, params, columns, limit, |reader, previous| {
        if params.end_of_line {
            skip_eol(reader);
        }
        if params.encoded_byte_align {
            reader.align_byte();
        }
        if reader.is_eof() {
            return None;
        }
        if reader.read_bit()? == 1 {
            decode_1d_line(reader, columns).ok()
        } else {
            decode_2d_line(reader, previous.unwrap_or(&white_ref), columns).ok()
        }
    })
}

// ---------------------------------------------------------------------------
// Group 4 (2D)
// ---------------------------------------------------------------------------

fn decode_group4(
    reader: &mut BitReader,
    params: &CcittParams,
    columns: usize,
    limit: DecodeLimit,
) -> Result<Vec<u8>> {
    let white_ref = vec![0u8; columns];
    decode_lines(reader, params, columns, limit, |reader, previous| {
        if params.encoded_byte_align {
            reader.align_byte();
        }
        if reader.is_eof() {
            return None;
        }
        // Check for EOFB (two consecutive EOL codes = 000000000001 000000000001)
        if params.end_of_block && reader.peek_bits(24) == Some(0x001001) {
            return None;
        }
        decode_2d_line(reader, previous.unwrap_or(&white_ref), columns).ok()
    })
}

// ---------------------------------------------------------------------------
// 1D line decoder (Modified Huffman)
// ---------------------------------------------------------------------------

fn decode_1d_line(reader: &mut BitReader, columns: usize) -> Result<Vec<u8>> {
    let mut row = vec![0u8; columns];
    let mut pos: usize = 0;
    let mut is_white = true; // Always start with white run

    while pos < columns {
        let run_len = if is_white {
            read_white_run(reader)?
        } else {
            read_black_run(reader)?
        };

        let end = (pos + run_len).min(columns);
        if !is_white {
            row[pos..end].fill(1); // black
        }
        pos = end;
        is_white = !is_white;
    }

    Ok(row)
}

// ---------------------------------------------------------------------------
// 2D line decoder (Group 3 2D / Group 4)
// ---------------------------------------------------------------------------

fn decode_2d_line(reader: &mut BitReader, ref_line: &[u8], columns: usize) -> Result<Vec<u8>> {
    let mut row = vec![0u8; columns];
    let mut a0: Option<usize> = None;
    let mut colour = WHITE;

    while a0.is_none_or(|a0| a0 < columns) {
        let start = a0.unwrap_or(0);
        let next = match read_2d_mode(reader)? {
            Mode2D::Pass => {
                let b2 = find_next_change(ref_line, find_b1(ref_line, a0, colour));
                paint(&mut row[start..b2], colour);
                b2
            }
            Mode2D::Horizontal => {
                let (first, second) = if colour == WHITE {
                    (read_white_run(reader)?, read_black_run(reader)?)
                } else {
                    (read_black_run(reader)?, read_white_run(reader)?)
                };
                let a1 = start.saturating_add(first).min(columns);
                let a2 = a1.saturating_add(second).min(columns);
                paint(&mut row[start..a1], colour);
                paint(&mut row[a1..a2], colour ^ BLACK);
                a2
            }
            Mode2D::Vertical(offset) => {
                let a1 = find_b1(ref_line, a0, colour)
                    .checked_add_signed(offset)
                    .filter(|&a1| a1 >= start)
                    .ok_or_else(|| invalid("vertical mode left of a0"))?
                    .min(columns);
                paint(&mut row[start..a1], colour);
                colour ^= BLACK;
                a1
            }
        };
        a0 = Some(next);
    }

    Ok(row)
}

const WHITE: u8 = 0;
const BLACK: u8 = 1;

fn paint(span: &mut [u8], colour: u8) {
    if colour == BLACK {
        span.fill(BLACK);
    }
}

fn find_b1(ref_line: &[u8], a0: Option<usize>, colour: u8) -> usize {
    let from = a0.map_or(0, |a0| a0 + 1);
    let in_opposite_run = from.checked_sub(1).is_some_and(|p| ref_line[p] != colour);
    let run_of_colour = if in_opposite_run {
        first_not(ref_line, from, colour ^ BLACK)
    } else {
        from
    };
    first_not(ref_line, run_of_colour, colour)
}

fn find_next_change(ref_line: &[u8], b1: usize) -> usize {
    match ref_line.get(b1) {
        Some(&colour) => first_not(ref_line, b1, colour),
        None => ref_line.len(),
    }
}

fn first_not(line: &[u8], from: usize, colour: u8) -> usize {
    line[from..]
        .iter()
        .position(|&p| p != colour)
        .map_or(line.len(), |at| from + at)
}

#[derive(Debug)]
enum Mode2D {
    Pass,
    Horizontal,
    Vertical(isize),
}

fn read_2d_mode(reader: &mut BitReader) -> Result<Mode2D> {
    let mut zeros = 0;
    while reader.read_bit().ok_or_else(eof_err)? == 0 {
        zeros += 1;
        if zeros > 5 {
            return Err(invalid("2D mode code"));
        }
    }
    let vertical = |reader: &mut BitReader, distance: isize| -> Result<Mode2D> {
        let right = reader.read_bit().ok_or_else(eof_err)? == 1;
        Ok(Mode2D::Vertical(if right { distance } else { -distance }))
    };
    match zeros {
        0 => Ok(Mode2D::Vertical(0)),
        1 => vertical(reader, 1),
        2 => Ok(Mode2D::Horizontal),
        3 => Ok(Mode2D::Pass),
        4 => vertical(reader, 2),
        _ => vertical(reader, 3),
    }
}

fn invalid(what: &str) -> JustPdfError {
    JustPdfError::StreamDecode {
        filter: FILTER.into(),
        detail: format!("invalid {what}"),
    }
}

fn eof_err() -> JustPdfError {
    JustPdfError::StreamDecode {
        filter: FILTER.into(),
        detail: "unexpected end of data".into(),
    }
}

// ---------------------------------------------------------------------------
// Huffman run-length decoders (Modified Huffman codes from ITU-T T.4)
// ---------------------------------------------------------------------------

fn read_white_run(reader: &mut BitReader) -> Result<usize> {
    read_run(reader, &WHITE_CODES)
}

fn read_black_run(reader: &mut BitReader) -> Result<usize> {
    read_run(reader, &BLACK_CODES)
}

fn read_run(reader: &mut BitReader, codes: &CodeTable) -> Result<usize> {
    let mut total = 0usize;
    loop {
        let code = read_code(reader, codes)?;
        total += code;
        if code < 64 {
            break;
        }
    }
    Ok(total)
}

fn read_code(reader: &mut BitReader, codes: &CodeTable) -> Result<usize> {
    let mut key = 1usize;
    for _ in 0..LONGEST_CODE {
        let b = reader.read_bit().ok_or_else(eof_err)?;
        key = key << 1 | b as usize;
        if let Some(run) = codes[key] {
            return Ok(run as usize);
        }
    }
    Ok(0)
}

// ITU-T T.4 (07/2003): Table 2 (terminating codes, run lengths 0..=63),
// Table 3a (make-up codes, 64..=1728 step 64) and Table 3b (make-up codes
// shared by both colours, 1792..=2560 step 64).
#[rustfmt::skip]
const WHITE_TERMINATING: [&str; 64] = [
    "00110101", "000111", "0111", "1000",
    "1011", "1100", "1110", "1111",
    "10011", "10100", "00111", "01000",
    "001000", "000011", "110100", "110101",
    "101010", "101011", "0100111", "0001100",
    "0001000", "0010111", "0000011", "0000100",
    "0101000", "0101011", "0010011", "0100100",
    "0011000", "00000010", "00000011", "00011010",
    "00011011", "00010010", "00010011", "00010100",
    "00010101", "00010110", "00010111", "00101000",
    "00101001", "00101010", "00101011", "00101100",
    "00101101", "00000100", "00000101", "00001010",
    "00001011", "01010010", "01010011", "01010100",
    "01010101", "00100100", "00100101", "01011000",
    "01011001", "01011010", "01011011", "01001010",
    "01001011", "00110010", "00110011", "00110100",
];
#[rustfmt::skip]
const WHITE_MAKEUP: [&str; 27] = [
    "11011", "10010", "010111", "0110111",
    "00110110", "00110111", "01100100", "01100101",
    "01101000", "01100111", "011001100", "011001101",
    "011010010", "011010011", "011010100", "011010101",
    "011010110", "011010111", "011011000", "011011001",
    "011011010", "011011011", "010011000", "010011001",
    "010011010", "011000", "010011011",
];
#[rustfmt::skip]
const BLACK_TERMINATING: [&str; 64] = [
    "0000110111", "010", "11", "10",
    "011", "0011", "0010", "00011",
    "000101", "000100", "0000100", "0000101",
    "0000111", "00000100", "00000111", "000011000",
    "0000010111", "0000011000", "0000001000", "00001100111",
    "00001101000", "00001101100", "00000110111", "00000101000",
    "00000010111", "00000011000", "000011001010", "000011001011",
    "000011001100", "000011001101", "000001101000", "000001101001",
    "000001101010", "000001101011", "000011010010", "000011010011",
    "000011010100", "000011010101", "000011010110", "000011010111",
    "000001101100", "000001101101", "000011011010", "000011011011",
    "000001010100", "000001010101", "000001010110", "000001010111",
    "000001100100", "000001100101", "000001010010", "000001010011",
    "000000100100", "000000110111", "000000111000", "000000100111",
    "000000101000", "000001011000", "000001011001", "000000101011",
    "000000101100", "000001011010", "000001100110", "000001100111",
];
#[rustfmt::skip]
const BLACK_MAKEUP: [&str; 27] = [
    "0000001111", "000011001000", "000011001001", "000001011011",
    "000000110011", "000000110100", "000000110101", "0000001101100",
    "0000001101101", "0000001001010", "0000001001011", "0000001001100",
    "0000001001101", "0000001110010", "0000001110011", "0000001110100",
    "0000001110101", "0000001110110", "0000001110111", "0000001010010",
    "0000001010011", "0000001010100", "0000001010101", "0000001011010",
    "0000001011011", "0000001100100", "0000001100101",
];
#[rustfmt::skip]
const EXTENDED_MAKEUP: [&str; 13] = [
    "00000001000", "00000001100", "00000001101", "000000010010",
    "000000010011", "000000010100", "000000010101", "000000010110",
    "000000010111", "000000011100", "000000011101", "000000011110",
    "000000011111",
];
const EOL: &str = "000000000001";
const EOL_RUN: u16 = 0xFFFF;
const LONGEST_CODE: usize = 13;

type CodeTable = [Option<u16>; 2 << LONGEST_CODE];

static WHITE_CODES: CodeTable = code_table(&WHITE_TERMINATING, &WHITE_MAKEUP);
static BLACK_CODES: CodeTable = code_table(&BLACK_TERMINATING, &BLACK_MAKEUP);

const fn code_table(terminating: &[&str; 64], makeup: &[&str; 27]) -> CodeTable {
    let mut table = [None; 2 << LONGEST_CODE];
    let mut i = 0;
    while i < terminating.len() {
        insert_code(&mut table, terminating[i], i as u16);
        i += 1;
    }
    i = 0;
    while i < makeup.len() {
        insert_code(&mut table, makeup[i], 64 * (i as u16 + 1));
        i += 1;
    }
    i = 0;
    while i < EXTENDED_MAKEUP.len() {
        insert_code(&mut table, EXTENDED_MAKEUP[i], 1792 + 64 * i as u16);
        i += 1;
    }
    insert_code(&mut table, EOL, EOL_RUN);
    let mut key = 2;
    while key < table.len() {
        if table[key].is_some() {
            let mut prefix = key >> 1;
            while prefix > 1 {
                assert!(table[prefix].is_none(), "a code is a prefix of another");
                prefix >>= 1;
            }
        }
        key += 1;
    }
    table
}

const fn insert_code(table: &mut CodeTable, code: &str, run: u16) {
    let bits = code.as_bytes();
    assert!(!bits.is_empty() && bits.len() <= LONGEST_CODE);
    let mut key = 1usize;
    let mut i = 0;
    while i < bits.len() {
        assert!(bits[i] == b'0' || bits[i] == b'1');
        key = key << 1 | (bits[i] - b'0') as usize;
        i += 1;
    }
    assert!(table[key].is_none(), "a code is listed twice");
    table[key] = Some(run);
}

// ---------------------------------------------------------------------------
// EOL handling
// ---------------------------------------------------------------------------

fn skip_eol(reader: &mut BitReader) {
    // EOL = 000000000001 (12 bits: eleven 0s followed by a 1)
    // Try to find and skip it
    let mut zeros = 0;
    for _ in 0..24 {
        match reader.peek_bit() {
            Some(0) => {
                reader.read_bit();
                zeros += 1;
            }
            Some(1) => {
                if zeros >= 11 {
                    reader.read_bit(); // consume the 1
                }
                return;
            }
            _ => return,
        }
    }
}

// ---------------------------------------------------------------------------
// Bit reader
// ---------------------------------------------------------------------------

struct BitReader<'a> {
    data: &'a [u8],
    byte_pos: usize,
    bit_pos: u8, // 0-7, MSB first (7 = MSB)
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            byte_pos: 0,
            bit_pos: 0,
        }
    }

    fn position(&self) -> usize {
        self.byte_pos * 8 + self.bit_pos as usize
    }

    fn is_eof(&self) -> bool {
        self.byte_pos >= self.data.len()
    }

    fn read_bit(&mut self) -> Option<u8> {
        if self.byte_pos >= self.data.len() {
            return None;
        }
        let bit = (self.data[self.byte_pos] >> (7 - self.bit_pos)) & 1;
        self.bit_pos += 1;
        if self.bit_pos >= 8 {
            self.bit_pos = 0;
            self.byte_pos += 1;
        }
        Some(bit)
    }

    fn peek_bit(&self) -> Option<u8> {
        if self.byte_pos >= self.data.len() {
            return None;
        }
        Some((self.data[self.byte_pos] >> (7 - self.bit_pos)) & 1)
    }

    fn peek_bits(&self, count: u32) -> Option<u32> {
        let mut val = 0u32;
        let mut bp = self.byte_pos;
        let mut bi = self.bit_pos;

        for _ in 0..count {
            if bp >= self.data.len() {
                return None;
            }
            val = (val << 1) | ((self.data[bp] >> (7 - bi)) & 1) as u32;
            bi += 1;
            if bi >= 8 {
                bi = 0;
                bp += 1;
            }
        }
        Some(val)
    }

    fn align_byte(&mut self) {
        if self.bit_pos > 0 {
            self.bit_pos = 0;
            self.byte_pos += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_params_default() {
        let p = CcittParams::from_dict(None);
        assert_eq!(p.k, 0);
        assert_eq!(p.columns, 1728);
        assert!(!p.black_is1);
        assert!(p.end_of_block);
    }

    #[test]
    fn test_bit_reader_basic() {
        let data = [0b10110010, 0b01010101];
        let mut reader = BitReader::new(&data);
        assert_eq!(reader.read_bit(), Some(1));
        assert_eq!(reader.read_bit(), Some(0));
        assert_eq!(reader.read_bit(), Some(1));
        assert_eq!(reader.read_bit(), Some(1));
        assert_eq!(reader.read_bit(), Some(0));
        assert_eq!(reader.read_bit(), Some(0));
        assert_eq!(reader.read_bit(), Some(1));
        assert_eq!(reader.read_bit(), Some(0));
        // second byte
        assert_eq!(reader.read_bit(), Some(0));
        assert_eq!(reader.read_bit(), Some(1));
    }

    #[test]
    fn test_bit_reader_eof() {
        let data = [0xFF];
        let mut reader = BitReader::new(&data);
        for _ in 0..8 {
            assert!(reader.read_bit().is_some());
        }
        assert!(reader.read_bit().is_none());
        assert!(reader.is_eof());
    }

    #[test]
    fn test_decode_empty() {
        let result = decode(&[], None).unwrap();
        // columns=1728, rows=0 → empty output
        assert!(result.is_empty());
    }

    #[test]
    fn test_group4_all_white_line() {
        let mut params = PdfDict::new();
        params.insert(b"K".to_vec(), crate::object::PdfObject::Integer(-1));
        params.insert(b"Columns".to_vec(), crate::object::PdfObject::Integer(8));
        let result = decode(&[0b1100_0000], Some(&params)).unwrap();
        assert_eq!(result, [0xFF; 16]);
    }

    #[test]
    fn decode_lines_keeps_a_line_that_reads_no_bit_and_stops() {
        let params = CcittParams::from_dict(None);
        let mut reader = BitReader::new(&[0u8; 4]);
        let out = decode_lines(
            &mut reader,
            &params,
            8,
            DecodeLimit::of_stream(4),
            |_, _| Some(vec![1; 8]),
        )
        .unwrap();
        assert_eq!(out, [1; 8]);
    }
}
