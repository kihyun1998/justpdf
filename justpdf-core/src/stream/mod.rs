mod ascii85;
mod ascii_hex;
pub mod ccitt;
pub mod dct;
mod flate;
mod lzw;
mod predictor;
mod run_length;

use std::borrow::Cow;

use crate::error::{JustPdfError, Result, preview_bytes};
use crate::object::{IndirectRef, PdfDict, PdfObject};

/// Tolerant variant of [`decode_stream`] that attempts to recover partial data
/// from broken or truncated streams instead of returning an error.
///
/// Recovery strategies (tried in order):
/// 1. Normal decode (delegates to [`decode_stream`]).
/// 2. For single-filter streams: filter-specific partial decode (e.g. FlateDecode
///    partial decompression).
/// 3. For filter chains: try each filter individually, skipping any that fail.
///
/// The decoded-size limit of [`decode_stream`] holds here too and is not
/// recovered from: a filter whose output would pass it fails the whole call
/// with [`JustPdfError::DecodeLimitExceeded`].
pub fn decode_stream_tolerant(data: &[u8], dict: &PdfDict) -> Result<Vec<u8>> {
    let limit = DecodeLimit::of_stream(data.len());
    // Strategy 1: try normal decode
    match decode_chain(data, dict, ChainLimit::uniform(limit)) {
        Ok(result) => return Ok(result),
        Err(e @ JustPdfError::DecodeLimitExceeded { .. }) => return Err(e),
        Err(_) => {}
    }

    let filters = get_filters(dict);
    let params_list = get_decode_params(dict);

    if filters.is_empty() {
        return Ok(data.to_vec());
    }

    // Strategy 2 & 3: walk the filter chain, recovering where possible
    let mut result = data.to_vec();

    for (i, filter) in filters.iter().enumerate() {
        let params = params_list.get(i).and_then(|p| p.as_ref());
        match decode_single_tolerant(&result, filter, params, limit) {
            Ok(decoded) => result = decoded,
            Err(e @ JustPdfError::DecodeLimitExceeded { .. }) => return Err(e),
            Err(_) => {
                // Skip this filter entirely — keep the data as-is and continue
                // with the next filter in the chain.
            }
        }
    }

    Ok(result)
}

/// Tolerant single-filter decode: tries normal decode, then partial strategies.
fn decode_single_tolerant(
    data: &[u8],
    filter: &[u8],
    params: Option<&PdfDict>,
    limit: DecodeLimit,
) -> Result<Vec<u8>> {
    // Try normal first
    match decode_single(data, filter, params, limit) {
        Ok(result) => return Ok(result),
        Err(e @ JustPdfError::DecodeLimitExceeded { .. }) => return Err(e),
        Err(_) => {}
    }

    // Filter-specific partial recovery
    match filter {
        b"FlateDecode" | b"Fl" => {
            let decoded = flate::decode_partial(data, limit)?;
            if let Some(p) = params {
                // Try predictor; if it fails, return raw partial data
                predictor::apply(decoded.clone(), p).or(Ok(decoded))
            } else {
                Ok(decoded)
            }
        }
        // For unknown / unsupported filters, just pass through
        _ => Err(JustPdfError::StreamDecode {
            filter: String::from_utf8_lossy(filter).into_owned(),
            detail: "unsupported filter (tolerant)".into(),
        }),
    }
}

/// Decode a stream's raw data using the filters specified in its dictionary.
///
/// No filter may output more than `max(200 × data.len(), 100 MiB)` bytes,
/// whatever the dictionary says; `image::decode_image` gives an image a
/// limit from its size instead. A filter stops as soon as its output would
/// pass the limit, and the call fails with
/// [`JustPdfError::DecodeLimitExceeded`].
///
/// Only direct `/Filter` and `/DecodeParms` values are read: with no
/// document to resolve it, a reference counts as a missing value.
/// [`PdfDocument::decode_stream`](crate::PdfDocument::decode_stream)
/// resolves them.
pub fn decode_stream(data: &[u8], dict: &PdfDict) -> Result<Vec<u8>> {
    decode_chain(
        data,
        dict,
        ChainLimit::uniform(DecodeLimit::of_stream(data.len())),
    )
}

fn decode_chain(data: &[u8], dict: &PdfDict, limit: ChainLimit) -> Result<Vec<u8>> {
    let filters = get_filters(dict);
    let params_list = get_decode_params(dict);

    if filters.is_empty() {
        return Ok(data.to_vec());
    }

    let mut result = data.to_vec();

    for (i, filter) in filters.iter().enumerate() {
        let params = params_list.get(i).and_then(|p| p.as_ref());
        let decoder_after = filters[i + 1..].iter().any(|f| !is_passthrough_filter(f));
        let stage = if decoder_after || predicts(filter, params) {
            limit.before_last
        } else {
            limit.last
        };
        result = decode_single(&result, filter, params, stage)?;
        if !decoder_after {
            limit
                .last
                .check(&String::from_utf8_lossy(filter), result.len())?;
        }
    }

    Ok(result)
}

fn predicts(filter: &[u8], params: Option<&PdfDict>) -> bool {
    matches!(filter, b"FlateDecode" | b"Fl" | b"LZWDecode" | b"LZW")
        && params
            .and_then(|p| p.get_i64_rounded(b"Predictor"))
            .is_some_and(|v| v > 1)
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ChainLimit {
    last: DecodeLimit,
    before_last: DecodeLimit,
}

impl ChainLimit {
    pub(crate) fn uniform(limit: DecodeLimit) -> Self {
        Self {
            last: limit,
            before_last: limit,
        }
    }

    pub(crate) fn tripled_before_last(last: DecodeLimit) -> Self {
        Self {
            last,
            before_last: DecodeLimit(last.0.saturating_mul(3)),
        }
    }
}

const RATIO: usize = 200;
const MIN_LIMIT: usize = 100 << 20;

#[derive(Clone, Copy, Debug)]
pub(crate) struct DecodeLimit(usize);

impl DecodeLimit {
    pub(crate) fn of_stream(encoded_len: usize) -> Self {
        Self::at_least(encoded_len.saturating_mul(RATIO))
    }

    pub(crate) fn at_least(bytes: usize) -> Self {
        Self(bytes.max(MIN_LIMIT))
    }

    pub(crate) fn reserve(self, filter: &str, out: &mut Vec<u8>, additional: usize) -> Result<()> {
        let needed = out.len().saturating_add(additional);
        self.check(filter, needed)?;
        if needed > out.capacity() {
            let target = needed.max(out.capacity().saturating_mul(2)).min(self.0);
            out.reserve_exact(target - out.len());
        }
        Ok(())
    }

    pub(crate) fn check(self, filter: &str, len: usize) -> Result<()> {
        if len > self.0 {
            Err(JustPdfError::DecodeLimitExceeded {
                filter: filter.into(),
                limit: self.0,
            })
        } else {
            Ok(())
        }
    }
}

/// Returns `true` if the given filter name is a pass-through filter that
/// returns the raw bytes unchanged (e.g. DCTDecode, JPXDecode, JBIG2Decode, Crypt).
fn is_passthrough_filter(filter: &[u8]) -> bool {
    matches!(
        filter,
        b"DCTDecode" | b"DCT" | b"JPXDecode" | b"JBIG2Decode" | b"Crypt"
    )
}

/// Decode a stream, returning borrowed data when possible (zero-copy).
///
/// For streams with no filter, or pass-through filters like DCTDecode /
/// JPXDecode / JBIG2Decode / Crypt (applied as the sole filter), this returns
/// a reference to the original data without copying.
///
/// When actual decompression is needed (FlateDecode, LZWDecode, etc.) or when
/// a filter chain mixes pass-through and non-pass-through filters, the decoded
/// data is returned as an owned `Vec`, under the limit of [`decode_stream`].
pub fn decode_stream_cow<'a>(data: &'a [u8], dict: &PdfDict) -> Result<Cow<'a, [u8]>> {
    decode_within(
        data,
        dict,
        ChainLimit::uniform(DecodeLimit::of_stream(data.len())),
    )
}

pub(crate) fn decode_within<'a>(
    data: &'a [u8],
    dict: &PdfDict,
    limit: ChainLimit,
) -> Result<Cow<'a, [u8]>> {
    let filters = get_filters(dict);

    // No filters at all — return borrowed.
    if filters.is_empty() {
        return Ok(Cow::Borrowed(data));
    }

    // Single pass-through filter — return borrowed.
    if filters.len() == 1 && is_passthrough_filter(&filters[0]) {
        return Ok(Cow::Borrowed(data));
    }

    // All filters are pass-through — return borrowed.
    if filters.iter().all(|f| is_passthrough_filter(f)) {
        return Ok(Cow::Borrowed(data));
    }

    // Otherwise, fall back to the allocating decode path.
    decode_chain(data, dict, limit).map(Cow::Owned)
}

/// Decode a single filter.
fn decode_single(
    data: &[u8],
    filter: &[u8],
    params: Option<&PdfDict>,
    limit: DecodeLimit,
) -> Result<Vec<u8>> {
    match filter {
        b"FlateDecode" | b"Fl" => {
            let decoded = flate::decode(data, limit)?;
            if let Some(p) = params {
                predictor::apply(decoded, p)
            } else {
                Ok(decoded)
            }
        }
        b"ASCIIHexDecode" | b"AHx" => ascii_hex::decode(data),
        b"ASCII85Decode" | b"A85" => ascii85::decode(data, limit),
        b"LZWDecode" | b"LZW" => {
            let decoded = lzw::decode(data, params, limit)?;
            if let Some(p) = params {
                predictor::apply(decoded, p)
            } else {
                Ok(decoded)
            }
        }
        b"RunLengthDecode" | b"RL" => run_length::decode(data, limit),
        b"DCTDecode" | b"DCT" => {
            // JPEG decode → raw pixels; but for stream decoding we just
            // return the raw JPEG bytes (the image module handles actual decoding)
            Ok(data.to_vec())
        }
        b"JPXDecode" => {
            // JPEG2000: passed through raw; pixels are decoded at the image layer (image::decode_image)
            Ok(data.to_vec())
        }
        b"JBIG2Decode" => {
            // JBIG2: passed through raw; pixels are decoded at the image layer (image::decode_image)
            Ok(data.to_vec())
        }
        b"CCITTFaxDecode" | b"CCF" => ccitt::decode_within(data, params, limit),
        b"Crypt" => {
            // Crypt filter is handled at the document level (transparent decryption).
            // By the time we reach here, the data has already been decrypted.
            Ok(data.to_vec())
        }
        _ => Err(JustPdfError::StreamDecode {
            filter: preview_bytes(filter),
            detail: "unsupported filter".into(),
        }),
    }
}

const MAX_FILTER_REFERENCES: usize = 8;

pub(crate) fn with_direct_filters(
    dict: &PdfDict,
    mut load: impl FnMut(&IndirectRef) -> Result<PdfObject>,
) -> Result<Cow<'_, PdfDict>> {
    let mut out = Cow::Borrowed(dict);
    for key in [&b"Filter"[..], b"DecodeParms"] {
        let Some(entry) = dict.get(key).filter(|entry| holds_reference(entry)) else {
            continue;
        };
        let mut value = match entry {
            PdfObject::Reference(r) => load(r)?,
            direct => direct.clone(),
        };
        if let PdfObject::Array(items) = &mut value {
            let mut followed = 0;
            for item in items {
                let PdfObject::Reference(r) = &*item else {
                    continue;
                };
                if followed == MAX_FILTER_REFERENCES {
                    return Err(JustPdfError::LimitExceeded {
                        obj_num: r.obj_num,
                        gen_num: r.gen_num,
                    });
                }
                followed += 1;
                *item = match load(r)? {
                    value @ (PdfObject::Name(_) | PdfObject::Dict(_)) => value,
                    _ => PdfObject::Null,
                };
            }
        }
        out.to_mut().insert(key.to_vec(), value);
    }
    Ok(out)
}

fn holds_reference(entry: &PdfObject) -> bool {
    match entry {
        PdfObject::Reference(_) => true,
        PdfObject::Array(items) => items.iter().any(|o| matches!(o, PdfObject::Reference(_))),
        _ => false,
    }
}

/// Extract filter names from stream dict.
pub(crate) fn get_filters(dict: &PdfDict) -> Vec<Vec<u8>> {
    match dict.get(b"Filter") {
        Some(PdfObject::Name(name)) => vec![name.clone()],
        Some(PdfObject::Array(arr)) => arr
            .iter()
            .filter_map(|obj| match obj {
                PdfObject::Name(n) => Some(n.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Extract DecodeParms from stream dict.
pub(crate) fn get_decode_params(dict: &PdfDict) -> Vec<Option<PdfDict>> {
    match dict.get(b"DecodeParms") {
        Some(PdfObject::Dict(d)) => vec![Some(d.clone())],
        Some(PdfObject::Array(arr)) => arr
            .iter()
            .map(|obj| match obj {
                PdfObject::Dict(d) => Some(d.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_no_filter() {
        let dict = PdfDict::new();
        let data = b"hello";
        let result = decode_stream(data, &dict).unwrap();
        assert_eq!(result, b"hello");
    }

    #[test]
    fn test_unsupported_filter() {
        let mut dict = PdfDict::new();
        dict.insert(
            b"Filter".to_vec(),
            PdfObject::Name(b"UnknownFilter".to_vec()),
        );
        let result = decode_stream(b"data", &dict);
        assert!(result.is_err());
    }

    #[test]
    fn test_unsupported_filter_error_is_short_and_printable() {
        let mut dict = PdfDict::new();
        let name = [b"\x1bc".as_slice(), &[b'F'; 10_000]].concat();
        dict.insert(b"Filter".to_vec(), PdfObject::Name(name));
        let error = decode_stream(b"data", &dict).unwrap_err().to_string();
        assert!(error.len() < 200, "{} bytes", error.len());
        assert!(!error.contains(char::is_control), "{error:?}");
    }

    #[test]
    fn test_get_filters_single() {
        let mut dict = PdfDict::new();
        dict.insert(b"Filter".to_vec(), PdfObject::Name(b"FlateDecode".to_vec()));
        let filters = get_filters(&dict);
        assert_eq!(filters, vec![b"FlateDecode".to_vec()]);
    }

    #[test]
    fn test_get_filters_array() {
        let mut dict = PdfDict::new();
        dict.insert(
            b"Filter".to_vec(),
            PdfObject::Array(vec![
                PdfObject::Name(b"ASCII85Decode".to_vec()),
                PdfObject::Name(b"FlateDecode".to_vec()),
            ]),
        );
        let filters = get_filters(&dict);
        assert_eq!(filters.len(), 2);
    }

    #[test]
    fn test_filter_chain_flate_then_ascii_hex() {
        use flate2::Compression;
        use flate2::write::ZlibEncoder;
        use std::io::Write;

        let original = b"Hello, filter chain!";

        // Step 1: FlateDecode compress
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(original).unwrap();
        let compressed = encoder.finish().unwrap();

        // Step 2: ASCIIHex encode the compressed bytes
        let mut hex_encoded: Vec<u8> = Vec::new();
        for &b in &compressed {
            hex_encoded.extend_from_slice(format!("{b:02X}").as_bytes());
        }
        hex_encoded.push(b'>');

        // Dict: Filter [ASCIIHexDecode FlateDecode] — applied in order
        let mut dict = PdfDict::new();
        dict.insert(
            b"Filter".to_vec(),
            PdfObject::Array(vec![
                PdfObject::Name(b"ASCIIHexDecode".to_vec()),
                PdfObject::Name(b"FlateDecode".to_vec()),
            ]),
        );

        let result = decode_stream(&hex_encoded, &dict).unwrap();
        assert_eq!(result, original);
    }

    #[test]
    fn test_filter_chain_ascii85_then_flate() {
        use flate2::Compression;
        use flate2::write::ZlibEncoder;
        use std::io::Write;

        let original = b"ASCII85 + Flate chain test data 1234567890";

        // Step 1: FlateDecode compress
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(original).unwrap();
        let compressed = encoder.finish().unwrap();

        // Step 2: ASCII85 encode
        let ascii85_encoded = ascii85_encode(&compressed);

        // Dict: Filter [ASCII85Decode FlateDecode]
        let mut dict = PdfDict::new();
        dict.insert(
            b"Filter".to_vec(),
            PdfObject::Array(vec![
                PdfObject::Name(b"ASCII85Decode".to_vec()),
                PdfObject::Name(b"FlateDecode".to_vec()),
            ]),
        );

        let result = decode_stream(&ascii85_encoded, &dict).unwrap();
        assert_eq!(result, original);
    }

    #[test]
    fn predictor_parameters_written_as_reals_decode_like_integers() {
        use flate2::Compression;
        use flate2::write::ZlibEncoder;
        use std::io::Write;

        let decode = |rows: &[u8], params: &[(&[u8], f64)]| {
            let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
            encoder.write_all(rows).unwrap();
            let mut parms = PdfDict::new();
            for (key, value) in params {
                parms.insert(key.to_vec(), PdfObject::Real(*value));
            }
            let mut dict = PdfDict::new();
            dict.insert(b"Filter".to_vec(), PdfObject::Name(b"FlateDecode".to_vec()));
            dict.insert(b"DecodeParms".to_vec(), PdfObject::Dict(parms));
            decode_stream(&encoder.finish().unwrap(), &dict).unwrap()
        };

        assert_eq!(
            decode(
                &[2, 1, 2, 3, 4, 2, 1, 1, 1, 1],
                &[(b"Predictor", 12.0), (b"Columns", 4.0)]
            ),
            [1, 2, 3, 4, 2, 3, 4, 5]
        );
        assert_eq!(
            decode(
                &[1, 1, 2, 1, 1],
                &[(b"Predictor", 11.0), (b"Columns", 2.0), (b"Colors", 2.0)]
            ),
            [1, 2, 2, 3]
        );
        assert_eq!(
            decode(
                &[1, 1, 2, 1, 1],
                &[
                    (b"Predictor", 11.0),
                    (b"Columns", 2.0),
                    (b"BitsPerComponent", 16.0)
                ]
            ),
            [1, 2, 2, 3]
        );
    }

    #[test]
    fn a_predictor_written_as_a_real_leaves_the_stage_before_it_its_own_limit() {
        let data = crate::writer::encode::encode_flate(&[0, 5, 0, 6]).unwrap();
        let mut parms = PdfDict::new();
        parms.insert(b"Predictor".to_vec(), PdfObject::Real(10.0));
        let mut dict = PdfDict::new();
        dict.insert(b"Filter".to_vec(), PdfObject::Name(b"FlateDecode".to_vec()));
        dict.insert(b"DecodeParms".to_vec(), PdfObject::Dict(parms));

        let limit = ChainLimit::tripled_before_last(DecodeLimit(2));
        assert_eq!(decode_chain(&data, &dict, limit).unwrap(), [5, 6]);
    }

    #[test]
    fn test_tolerant_normal_decode() {
        use flate2::Compression;
        use flate2::write::ZlibEncoder;
        use std::io::Write;

        let original = b"Tolerant decode should handle normal streams.";
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(original).unwrap();
        let compressed = encoder.finish().unwrap();

        let mut dict = PdfDict::new();
        dict.insert(b"Filter".to_vec(), PdfObject::Name(b"FlateDecode".to_vec()));

        let result = decode_stream_tolerant(&compressed, &dict).unwrap();
        assert_eq!(result, original);
    }

    #[test]
    fn test_tolerant_truncated_flate() {
        use flate2::Compression;
        use flate2::write::ZlibEncoder;
        use std::io::Write;

        // Compress a large amount of data with low compression so there is
        // enough valid compressed content that partial decoding yields output.
        let original: Vec<u8> = (0..100_000).map(|i| (i % 256) as u8).collect();
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(&original).unwrap();
        let mut compressed = encoder.finish().unwrap();

        // Corrupt bytes in the second half of the compressed stream so that
        // the zlib decoder fails partway through (not at the very end where
        // trailing junk might be ignored).
        let corrupt_start = compressed.len() / 2;
        for b in &mut compressed[corrupt_start..corrupt_start + 64] {
            *b ^= 0xFF;
        }

        let mut dict = PdfDict::new();
        dict.insert(b"Filter".to_vec(), PdfObject::Name(b"FlateDecode".to_vec()));

        // Normal decode should fail on the corrupted data
        assert!(decode_stream(&compressed, &dict).is_err());

        // Tolerant decode should return some data rather than failing.
        // Depending on how the corruption affects the decompressor, we may get
        // partial or even full data (the decompressor may flush before hitting
        // the corrupted block).
        let result = decode_stream_tolerant(&compressed, &dict).unwrap();
        assert!(!result.is_empty(), "should recover some data");
        // The very beginning of the recovered data should match the original.
        let check_len = 256.min(result.len()).min(original.len());
        assert_eq!(&result[..check_len], &original[..check_len]);
    }

    #[test]
    fn test_tolerant_corrupted_middle() {
        use flate2::Compression;
        use flate2::write::ZlibEncoder;
        use std::io::Write;

        let original: Vec<u8> = (0..10_000).map(|i| (i % 256) as u8).collect();
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&original).unwrap();
        let mut compressed = encoder.finish().unwrap();

        // Corrupt some bytes in the middle of the compressed stream
        let mid = compressed.len() / 2;
        for b in &mut compressed[mid..mid + 10] {
            *b = 0xFF;
        }

        let mut dict = PdfDict::new();
        dict.insert(b"Filter".to_vec(), PdfObject::Name(b"FlateDecode".to_vec()));

        // Normal decode should fail
        assert!(decode_stream(&compressed, &dict).is_err());

        // Tolerant should recover the prefix before corruption
        let result = decode_stream_tolerant(&compressed, &dict).unwrap();
        assert!(!result.is_empty(), "should recover data before corruption");
    }

    #[test]
    fn test_tolerant_unknown_filter_in_chain_skipped() {
        use flate2::Compression;
        use flate2::write::ZlibEncoder;
        use std::io::Write;

        let original = b"Data through a chain with an unknown filter.";
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(original).unwrap();
        let compressed = encoder.finish().unwrap();

        // Chain: BogusFilter -> FlateDecode
        // Normal decode fails because BogusFilter is unknown.
        // Tolerant should skip BogusFilter and still apply FlateDecode.
        let mut dict = PdfDict::new();
        dict.insert(
            b"Filter".to_vec(),
            PdfObject::Array(vec![
                PdfObject::Name(b"BogusFilter".to_vec()),
                PdfObject::Name(b"FlateDecode".to_vec()),
            ]),
        );

        // Normal decode should fail
        assert!(decode_stream(&compressed, &dict).is_err());

        // Tolerant should skip BogusFilter, apply FlateDecode, and recover original
        let result = decode_stream_tolerant(&compressed, &dict).unwrap();
        assert_eq!(result, original);
    }

    /// Simple ASCII85 encoder for testing.
    fn ascii85_encode(data: &[u8]) -> Vec<u8> {
        let mut result = Vec::new();
        for chunk in data.chunks(4) {
            if chunk.len() == 4 {
                let val = (chunk[0] as u32) << 24
                    | (chunk[1] as u32) << 16
                    | (chunk[2] as u32) << 8
                    | chunk[3] as u32;
                if val == 0 {
                    result.push(b'z');
                } else {
                    let mut digits = [0u8; 5];
                    let mut v = val;
                    for d in digits.iter_mut().rev() {
                        *d = (v % 85) as u8 + b'!';
                        v /= 85;
                    }
                    result.extend_from_slice(&digits);
                }
            } else {
                // Partial last group
                let mut val = 0u32;
                for (i, &b) in chunk.iter().enumerate() {
                    val |= (b as u32) << (24 - i * 8);
                }
                let mut digits = [0u8; 5];
                let mut v = val;
                for d in digits.iter_mut().rev() {
                    *d = (v % 85) as u8 + b'!';
                    v /= 85;
                }
                result.extend_from_slice(&digits[..chunk.len() + 1]);
            }
        }
        result.extend_from_slice(b"~>");
        result
    }

    // ================================================================
    // decode_stream_cow tests
    // ================================================================

    #[test]
    fn test_cow_no_filter_returns_borrowed() {
        let dict = PdfDict::new();
        let data = b"raw stream data";
        let result = decode_stream_cow(data, &dict).unwrap();
        assert!(matches!(result, Cow::Borrowed(_)));
        assert_eq!(&*result, b"raw stream data");
    }

    #[test]
    fn test_cow_dct_passthrough_returns_borrowed() {
        let mut dict = PdfDict::new();
        dict.insert(b"Filter".to_vec(), PdfObject::Name(b"DCTDecode".to_vec()));
        let data = b"\xFF\xD8\xFF\xE0fake jpeg";
        let result = decode_stream_cow(data, &dict).unwrap();
        assert!(matches!(result, Cow::Borrowed(_)));
        assert_eq!(&*result, data.as_slice());
    }

    #[test]
    fn test_cow_jpx_passthrough_returns_borrowed() {
        let mut dict = PdfDict::new();
        dict.insert(b"Filter".to_vec(), PdfObject::Name(b"JPXDecode".to_vec()));
        let data = b"fake jp2 data";
        let result = decode_stream_cow(data, &dict).unwrap();
        assert!(matches!(result, Cow::Borrowed(_)));
        assert_eq!(&*result, data.as_slice());
    }

    #[test]
    fn test_cow_jbig2_passthrough_returns_borrowed() {
        let mut dict = PdfDict::new();
        dict.insert(b"Filter".to_vec(), PdfObject::Name(b"JBIG2Decode".to_vec()));
        let data = b"fake jbig2 data";
        let result = decode_stream_cow(data, &dict).unwrap();
        assert!(matches!(result, Cow::Borrowed(_)));
    }

    #[test]
    fn test_cow_crypt_passthrough_returns_borrowed() {
        let mut dict = PdfDict::new();
        dict.insert(b"Filter".to_vec(), PdfObject::Name(b"Crypt".to_vec()));
        let data = b"already decrypted data";
        let result = decode_stream_cow(data, &dict).unwrap();
        assert!(matches!(result, Cow::Borrowed(_)));
    }

    #[test]
    fn test_cow_flate_returns_owned() {
        use flate2::Compression;
        use flate2::write::ZlibEncoder;
        use std::io::Write;

        let original = b"Hello, zero-copy world!";
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(original).unwrap();
        let compressed = encoder.finish().unwrap();

        let mut dict = PdfDict::new();
        dict.insert(b"Filter".to_vec(), PdfObject::Name(b"FlateDecode".to_vec()));

        let result = decode_stream_cow(&compressed, &dict).unwrap();
        assert!(matches!(result, Cow::Owned(_)));
        assert_eq!(&*result, original.as_slice());
    }

    #[test]
    fn test_cow_unsupported_filter_returns_error() {
        let mut dict = PdfDict::new();
        dict.insert(
            b"Filter".to_vec(),
            PdfObject::Name(b"UnknownFilter".to_vec()),
        );
        let result = decode_stream_cow(b"data", &dict);
        assert!(result.is_err());
    }
}
