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
    /// Whether EOL markers are expected. [`decode`] skips EOLs and the zero
    /// fill before them wherever a code can start, and ends a line at one,
    /// whether or not this is set; when set, it does not byte-align lines.
    pub end_of_line: bool,
    /// Whether each encoded line is byte-aligned. [`decode`] aligns only when
    /// `end_of_line` is false, before it looks for an EOL; when it is true,
    /// the line starts after the EOL and the zero fill before it.
    pub encoded_byte_align: bool,
    /// Whether an end-of-block pattern is present. When set, [`decode`] stops
    /// at six EOLs in a row with no line in progress (RTC) under Group 3 and
    /// at two (EOFB) under Group 4, an EOL that ended a line counted; when
    /// not set, it skips any number of EOLs and stops only at `rows` or the
    /// end of the data.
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

    fn aligns_lines(&self) -> bool {
        self.encoded_byte_align && !self.end_of_line
    }

    fn eols_ending_data(&self) -> Option<usize> {
        self.end_of_block.then_some(if self.k < 0 { 2 } else { 6 })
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
            k: params.get_i64_rounded(b"K").unwrap_or(0),
            columns: params.get_i64_rounded(b"Columns").unwrap_or(1728) as u32,
            rows: params.get_i64_rounded(b"Rows").unwrap_or(0) as u32,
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
    mut line: impl FnMut(&mut BitReader, Option<&[u8]>, Option<u8>) -> Option<Line>,
) -> Result<Vec<u8>> {
    let max_rows = if params.rows > 0 {
        params.rows as usize
    } else {
        100_000
    };

    let mut out: Vec<u8> = Vec::new();
    let mut after_eol = false;
    for _ in 0..max_rows {
        let start = reader.position();
        let Some(tag) = start_line(reader, params, after_eol) else {
            break;
        };
        let previous = out.len().checked_sub(columns).map(|at| &out[at..]);
        let Some(line) = line(reader, previous, tag) else {
            break;
        };
        after_eol = line.ended_at_eol;
        limit.reserve(FILTER, &mut out, line.row.len())?;
        out.extend_from_slice(&line.row);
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
    decode_lines(reader, params, columns, limit, |reader, _, _| {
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
    decode_lines(reader, params, columns, limit, |reader, previous, tag| {
        let tag = match tag {
            Some(tag) => tag,
            None => reader.read_bit()?,
        };
        if tag == 1 {
            decode_1d_line(reader, columns)
        } else {
            decode_2d_line(reader, previous.unwrap_or(&white_ref), columns)
        }
        .ok()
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
    decode_lines(reader, params, columns, limit, |reader, previous, _| {
        decode_2d_line(reader, previous.unwrap_or(&white_ref), columns).ok()
    })
}

fn start_line(reader: &mut BitReader, params: &CcittParams, after_eol: bool) -> Option<Option<u8>> {
    let tagged = params.k > 0;
    let mut tag = None;
    if tagged && after_eol {
        tag = Some(reader.read_bit()?);
    }
    if params.aligns_lines() {
        reader.align_byte();
    }
    let mut eols = usize::from(after_eol);
    while skip_eol(reader) {
        eols += 1;
        if params.eols_ending_data().is_some_and(|end| eols >= end) {
            return None;
        }
        if tagged {
            tag = Some(reader.read_bit()?);
        }
    }
    if reader.is_eof() {
        return None;
    }
    Some(tag)
}

// ---------------------------------------------------------------------------
// 1D line decoder (Modified Huffman)
// ---------------------------------------------------------------------------

struct Line {
    row: Vec<u8>,
    ended_at_eol: bool,
}

fn decode_1d_line(reader: &mut BitReader, columns: usize) -> Result<Line> {
    let mut row = vec![0u8; columns];
    let mut pos: usize = 0;
    let mut colour = WHITE;
    let mut ended_at_eol = false;

    while pos < columns && !ended_at_eol {
        let run = read_run(reader, colour)?;
        let end = pos.saturating_add(run.pixels).min(columns);
        paint(&mut row[pos..end], colour);
        pos = end;
        colour ^= BLACK;
        ended_at_eol = run.ends_line;
    }

    Ok(Line { row, ended_at_eol })
}

// ---------------------------------------------------------------------------
// 2D line decoder (Group 3 2D / Group 4)
// ---------------------------------------------------------------------------

fn decode_2d_line(reader: &mut BitReader, ref_line: &[u8], columns: usize) -> Result<Line> {
    let mut row = vec![0u8; columns];
    let mut a0: Option<usize> = None;
    let mut colour = WHITE;
    let mut ended_at_eol = false;

    while a0.is_none_or(|a0| a0 < columns) && !ended_at_eol {
        let start = a0.unwrap_or(0);
        let next = match read_2d_mode(reader)? {
            Mode2D::Eol => {
                ended_at_eol = true;
                start
            }
            Mode2D::Pass => {
                let b2 = find_next_change(ref_line, find_b1(ref_line, a0, colour));
                paint(&mut row[start..b2], colour);
                b2
            }
            Mode2D::Horizontal => {
                let first = read_run(reader, colour)?;
                let a1 = start.saturating_add(first.pixels).min(columns);
                paint(&mut row[start..a1], colour);
                if first.ends_line {
                    ended_at_eol = true;
                    a1
                } else {
                    let second = read_run(reader, colour ^ BLACK)?;
                    let a2 = a1.saturating_add(second.pixels).min(columns);
                    paint(&mut row[a1..a2], colour ^ BLACK);
                    ended_at_eol = second.ends_line;
                    a2
                }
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

    Ok(Line { row, ended_at_eol })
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
    Eol,
    Pass,
    Horizontal,
    Vertical(isize),
}

fn read_2d_mode(reader: &mut BitReader) -> Result<Mode2D> {
    if skip_eol(reader) {
        return Ok(Mode2D::Eol);
    }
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

#[derive(Debug, PartialEq)]
struct Run {
    pixels: usize,
    ends_line: bool,
}

fn read_run(reader: &mut BitReader, colour: u8) -> Result<Run> {
    let codes = if colour == WHITE {
        &WHITE_CODES
    } else {
        &BLACK_CODES
    };
    let mut total = 0usize;
    loop {
        match read_code(reader, codes)? {
            Code::Eol => {
                return Ok(Run {
                    pixels: total,
                    ends_line: true,
                });
            }
            Code::Run(run) => {
                total = total.saturating_add(run as usize);
                if run < 64 {
                    return Ok(Run {
                        pixels: total,
                        ends_line: false,
                    });
                }
            }
        }
    }
}

fn read_code(reader: &mut BitReader, codes: &CodeTable) -> Result<Code> {
    if skip_eol(reader) {
        return Ok(Code::Eol);
    }
    let mut key = 1usize;
    for _ in 0..LONGEST_CODE {
        let b = reader.read_bit().ok_or_else(eof_err)?;
        key = key << 1 | b as usize;
        if let Some(code) = codes[key] {
            return Ok(code);
        }
    }
    Ok(Code::Run(0))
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
const LONGEST_CODE: usize = 13;

#[derive(Debug, Clone, Copy)]
enum Code {
    Run(u16),
    Eol,
}

type CodeTable = [Option<Code>; 2 << LONGEST_CODE];

static WHITE_CODES: CodeTable = code_table(&WHITE_TERMINATING, &WHITE_MAKEUP);
static BLACK_CODES: CodeTable = code_table(&BLACK_TERMINATING, &BLACK_MAKEUP);

const fn code_table(terminating: &[&str; 64], makeup: &[&str; 27]) -> CodeTable {
    let mut table = [None; 2 << LONGEST_CODE];
    let mut i = 0;
    while i < terminating.len() {
        insert_code(&mut table, terminating[i], Code::Run(i as u16));
        i += 1;
    }
    i = 0;
    while i < makeup.len() {
        insert_code(&mut table, makeup[i], Code::Run(64 * (i as u16 + 1)));
        i += 1;
    }
    i = 0;
    while i < EXTENDED_MAKEUP.len() {
        insert_code(
            &mut table,
            EXTENDED_MAKEUP[i],
            Code::Run(1792 + 64 * i as u16),
        );
        i += 1;
    }
    insert_code(&mut table, EOL, Code::Eol);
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

const fn insert_code(table: &mut CodeTable, code: &str, value: Code) {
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
    table[key] = Some(value);
}

// ---------------------------------------------------------------------------
// EOL handling
// ---------------------------------------------------------------------------

fn skip_eol(reader: &mut BitReader) -> bool {
    let zeros = reader.zeros_ahead();
    let eol = zeros >= 11 && reader.bit_ahead(zeros) == Some(1);
    if eol {
        reader.skip_bits(zeros + 1);
    } else if zeros > 11 {
        reader.skip_bits(zeros - 11);
    }
    eol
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

    fn skip_bits(&mut self, count: usize) {
        let to = (self.position() + count).min(self.data.len() * 8);
        self.byte_pos = to / 8;
        self.bit_pos = (to % 8) as u8;
    }

    fn bit_ahead(&self, offset: usize) -> Option<u8> {
        let at = self.position() + offset;
        self.data.get(at / 8).map(|byte| (byte >> (7 - at % 8)) & 1)
    }

    fn zeros_ahead(&self) -> usize {
        let mut zeros = 0;
        while self.bit_pos as usize + zeros < 8 && self.bit_ahead(zeros) == Some(0) {
            zeros += 1;
        }
        if self.bit_pos as usize + zeros < 8 {
            return zeros;
        }
        let rest = self.data.get(self.byte_pos + 1..).unwrap_or_default();
        let zero_bytes = rest.iter().take_while(|&&byte| byte == 0).count();
        let partial = rest.get(zero_bytes).map_or(0, |byte| byte.leading_zeros());
        zeros + 8 * zero_bytes + partial as usize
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
    fn read_run_ends_at_an_eol_keeping_only_the_make_up_before_it() {
        let eol = [0x00, 0x10];
        let at_eol = |pixels| Run {
            pixels,
            ends_line: true,
        };
        for colour in [WHITE, BLACK] {
            let mut reader = BitReader::new(&eol);
            assert_eq!(read_run(&mut reader, colour).unwrap(), at_eol(0));
            assert_eq!(reader.position(), 12);
        }
        let makeup_then_eol = [0b1101_1000, 0b0000_0000, 0b1000_0000];
        let mut reader = BitReader::new(&makeup_then_eol);
        assert_eq!(read_run(&mut reader, WHITE).unwrap(), at_eol(64));
        assert_eq!(reader.position(), 17);
    }

    #[test]
    fn skip_eol_eats_fill_and_one_eol_and_nothing_else() {
        let fill_then_eol = [0b0000_0000, 0b0000_0010, 0b0000_0000];
        let mut reader = BitReader::new(&fill_then_eol);
        assert!(skip_eol(&mut reader));
        assert_eq!(reader.position(), 15);

        let zeros_to_the_end = [0u8; 3];
        let mut reader = BitReader::new(&zeros_to_the_end);
        assert!(!skip_eol(&mut reader));
        assert_eq!(reader.position(), 13);

        let white_29 = [0b0000_0010];
        let mut reader = BitReader::new(&white_29);
        assert!(!skip_eol(&mut reader));
        assert_eq!(reader.position(), 0);

        let eol_from_bit_5 = [0b1110_0000, 0b0000_0000, 0b1000_0000];
        let mut reader = BitReader::new(&eol_from_bit_5);
        reader.skip_bits(3);
        assert!(skip_eol(&mut reader));
        assert_eq!(reader.position(), 17);
    }

    #[test]
    #[cfg(target_pointer_width = "32")]
    fn read_run_saturates_a_chain_of_make_up_codes() {
        const CODES: usize = 1_677_722;
        let mut data = [0x01, 0xF0, 0x1F].repeat(CODES / 2);
        data.push(0x35);
        let mut reader = BitReader::new(&data);
        assert_eq!(
            read_run(&mut reader, WHITE).unwrap(),
            Run {
                pixels: CODES.saturating_mul(2560),
                ends_line: false,
            }
        );
    }

    #[test]
    fn decode_lines_keeps_a_line_that_reads_no_bit_and_stops() {
        let params = CcittParams::from_dict(None);
        let mut reader = BitReader::new(&[0xFF; 4]);
        let out = decode_lines(
            &mut reader,
            &params,
            8,
            DecodeLimit::of_stream(4),
            |_, _, _| {
                Some(Line {
                    row: vec![1; 8],
                    ended_at_eol: false,
                })
            },
        )
        .unwrap();
        assert_eq!(out, [1; 8]);
    }
}
