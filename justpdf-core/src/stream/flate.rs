use flate2::read::{DeflateDecoder, ZlibDecoder};
use std::io::Read;

use super::DecodeLimit;
use crate::error::{JustPdfError, Result};

const FILTER: &str = "FlateDecode";

/// Decode FlateDecode (zlib/deflate) compressed data.
pub fn decode(data: &[u8], limit: DecodeLimit) -> Result<Vec<u8>> {
    // Try zlib first (with header)
    match whole(ZlibDecoder::new(data), limit, "zlib") {
        Err(JustPdfError::StreamDecode { .. }) => {}
        done => return done,
    }

    // Fallback: try raw deflate (no zlib header)
    whole(DeflateDecoder::new(data), limit, "deflate")
}

fn inflate(mut decoder: impl Read, limit: DecodeLimit) -> Result<(Vec<u8>, std::io::Result<()>)> {
    let mut out = Vec::new();
    let mut chunk = [0u8; 32 * 1024];
    loop {
        match decoder.read(&mut chunk) {
            Ok(0) => return Ok((out, Ok(()))),
            Ok(n) => {
                limit.reserve(FILTER, &mut out, n)?;
                out.extend_from_slice(&chunk[..n]);
            }
            Err(e) => return Ok((out, Err(e))),
        }
    }
}

fn whole(decoder: impl Read, limit: DecodeLimit, kind: &str) -> Result<Vec<u8>> {
    let (out, read) = inflate(decoder, limit)?;
    read.map_err(|e| JustPdfError::StreamDecode {
        filter: FILTER.into(),
        detail: format!("{kind} decode error: {e}"),
    })?;
    Ok(out)
}

/// Attempt to decode FlateDecode data, returning whatever was successfully
/// decompressed even if the stream is truncated or corrupted partway through.
/// Returns `Ok(data)` with partial data on soft failures, `Err` only if
/// absolutely nothing could be decoded.
pub fn decode_partial(data: &[u8], limit: DecodeLimit) -> Result<Vec<u8>> {
    // Try normal decode first
    match decode(data, limit) {
        Err(JustPdfError::StreamDecode { .. }) => {}
        done => return done,
    }

    // Try zlib partial first (most PDF streams use zlib headers).
    // Only fall back to raw deflate if zlib produced nothing, since raw
    // deflate can misinterpret the zlib header bytes and produce garbage.
    let (out, _) = inflate(ZlibDecoder::new(data), limit)?;
    if !out.is_empty() {
        return Ok(out);
    }
    let (out, _) = inflate(DeflateDecoder::new(data), limit)?;
    if !out.is_empty() {
        return Ok(out);
    }

    Err(JustPdfError::StreamDecode {
        filter: FILTER.into(),
        detail: "could not recover any data from broken stream".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use std::io::Write;

    const LIMIT: DecodeLimit = DecodeLimit(1 << 20);

    #[test]
    fn test_flate_roundtrip() {
        let original = b"Hello, World! This is a test of FlateDecode compression.";

        // Compress
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(original).unwrap();
        let compressed = encoder.finish().unwrap();

        // Decompress
        let decoded = decode(&compressed, LIMIT).unwrap();
        assert_eq!(decoded, original);
    }

    #[test]
    fn test_flate_empty() {
        let original = b"";
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(original).unwrap();
        let compressed = encoder.finish().unwrap();

        let decoded = decode(&compressed, LIMIT).unwrap();
        assert_eq!(decoded, original);
    }

    #[test]
    fn test_flate_corrupted() {
        let result = decode(b"\x00\x01\x02\x03\x04", LIMIT);
        assert!(result.is_err());
    }
}
