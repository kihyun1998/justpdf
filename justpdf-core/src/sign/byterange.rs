//! ByteRange digest computation for PDF signatures.

use std::ops::Range;

use sha2::Digest;

use super::types::DigestAlgorithm;
use crate::error::{JustPdfError, Result};

/// The two ranges `byte_range` gives, whatever the length of the file.
fn signed_ranges(byte_range: &[i64]) -> Result<[Range<usize>; 2]> {
    let &[offset1, length1, offset2, length2] = byte_range else {
        return Err(JustPdfError::SignatureError {
            detail: format!("invalid ByteRange length: {}", byte_range.len()),
        });
    };
    let range = |offset, length| {
        let start = usize::try_from(offset).ok()?;
        let end = start.checked_add(usize::try_from(length).ok()?)?;
        Some(start..end)
    };
    match (range(offset1, length1), range(offset2, length2)) {
        (Some(first), Some(second)) => Ok([first, second]),
        _ => Err(JustPdfError::SignatureError {
            detail: format!("ByteRange is negative or overflows: {byte_range:?}"),
        }),
    }
}

/// Compute the digest over the signed byte ranges of a PDF.
///
/// `byte_range` is [offset1, length1, offset2, length2] from the signature dict.
/// The digest covers pdf_data[offset1..offset1+length1] + pdf_data[offset2..offset2+length2].
pub fn compute_byterange_digest(
    pdf_data: &[u8],
    byte_range: &[i64],
    algorithm: DigestAlgorithm,
) -> Result<Vec<u8>> {
    let ranges = signed_ranges(byte_range)?;

    // Validate ranges
    for range in &ranges {
        if range.end > pdf_data.len() {
            return Err(JustPdfError::SignatureError {
                detail: format!(
                    "ByteRange exceeds file size: offset={} length={} file_size={}",
                    range.start,
                    range.len(),
                    pdf_data.len()
                ),
            });
        }
    }

    match algorithm {
        DigestAlgorithm::Sha256 => {
            let mut hasher = sha2::Sha256::new();
            for range in &ranges {
                hasher.update(&pdf_data[range.clone()]);
            }
            Ok(hasher.finalize().to_vec())
        }
        DigestAlgorithm::Sha384 => {
            let mut hasher = sha2::Sha384::new();
            for range in &ranges {
                hasher.update(&pdf_data[range.clone()]);
            }
            Ok(hasher.finalize().to_vec())
        }
        DigestAlgorithm::Sha512 => {
            let mut hasher = sha2::Sha512::new();
            for range in &ranges {
                hasher.update(&pdf_data[range.clone()]);
            }
            Ok(hasher.finalize().to_vec())
        }
    }
}

/// Check whether the PDF has been modified after signing.
///
/// If the signed byte range doesn't extend to the end of the file,
/// there are extra bytes appended after signing.
pub fn detect_modification_after_signing(pdf_data: &[u8], byte_range: &[i64]) -> Result<bool> {
    let [_, last] = signed_ranges(byte_range)?;
    Ok(last.end < pdf_data.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compute_digest_sha256() {
        // 80 bytes total: [0..36] + skip [36..57] + [57..80]
        let data =
            b"Hello, World! This is signed content.SIGNATURE_PLACEHOLDERMore signed content!!";
        assert_eq!(data.len(), 79);
        let byte_range = vec![0i64, 36, 57, 22];
        let digest = compute_byterange_digest(data, &byte_range, DigestAlgorithm::Sha256).unwrap();
        assert_eq!(digest.len(), 32);

        // Same input => same digest
        let digest2 = compute_byterange_digest(data, &byte_range, DigestAlgorithm::Sha256).unwrap();
        assert_eq!(digest, digest2);
    }

    #[test]
    fn test_compute_digest_sha384() {
        let data = b"AAAAABBBBBCCCCCDDDDDEEEEE"; // 25 bytes
        let byte_range = vec![0i64, 10, 15, 10];
        let digest = compute_byterange_digest(data, &byte_range, DigestAlgorithm::Sha384).unwrap();
        assert_eq!(digest.len(), 48);
    }

    #[test]
    fn test_compute_digest_sha512() {
        let data = b"AAAAABBBBBCCCCCDDDDDEEEEE"; // 25 bytes
        let byte_range = vec![0i64, 10, 15, 10];
        let digest = compute_byterange_digest(data, &byte_range, DigestAlgorithm::Sha512).unwrap();
        assert_eq!(digest.len(), 64);
    }

    #[test]
    fn test_invalid_byte_range() {
        let data = b"short";
        let byte_range = vec![0i64, 100, 200, 300]; // exceeds data
        assert!(compute_byterange_digest(data, &byte_range, DigestAlgorithm::Sha256).is_err());
    }

    #[test]
    fn a_range_that_is_negative_or_overflows_is_an_error() {
        for bad in [
            [0, 10, -1, 0],
            [0, 10, -1, 2],
            [0, 10, 5, -1],
            [-1, 0, 0, 10],
            [i64::MIN, i64::MIN, 0, 10],
        ] {
            let digest = compute_byterange_digest(&[0u8; 100], &bad, DigestAlgorithm::Sha256);
            assert!(digest.is_err(), "{bad:?}");
            let modified = detect_modification_after_signing(&[0u8; 100], &bad);
            assert!(modified.is_err(), "{bad:?}");
        }
    }

    #[test]
    fn test_detect_modification() {
        // File is 100 bytes, signed range covers [0,40]+[60,40] = ends at 100
        assert!(!detect_modification_after_signing(&[0u8; 100], &[0, 40, 60, 40]).unwrap());

        // File is 120 bytes, signed range ends at 100 => modified
        assert!(detect_modification_after_signing(&[0u8; 120], &[0, 40, 60, 40]).unwrap());
    }
}
