#![doc(
    html_logo_url = "https://raw.githubusercontent.com/kihyun1998/justpdf/master/logo/icons/justpdf-icon-light-128.png"
)]
#![doc(
    html_favicon_url = "https://raw.githubusercontent.com/kihyun1998/justpdf/master/logo/favicon/favicon-32.png"
)]

use justpdf_core::writer::compress;
use wasm_bindgen::prelude::*;

/// Result of PDF compression.
#[wasm_bindgen]
pub struct CompressResult {
    data: Vec<u8>,
    original_size: u32,
    compressed_size: u32,
    images_found: u32,
    images_recompressed: u32,
    images_downscaled: u32,
    images_skipped: u32,
    duplicates_removed: u32,
    objects_removed_gc: u32,
    streams_recompressed: u32,
    fonts_subsetted: u32,
    unused_resources_removed: u32,
    metadata_items_stripped: u32,
    images_grayscaled: u32,
    conformance_preserved: Option<String>,
    unreadable_objects: u32,
}

#[wasm_bindgen]
impl CompressResult {
    /// Get the compressed PDF bytes.
    pub fn data(&self) -> Vec<u8> {
        self.data.clone()
    }

    #[wasm_bindgen(getter)]
    pub fn original_size(&self) -> u32 {
        self.original_size
    }

    #[wasm_bindgen(getter)]
    pub fn compressed_size(&self) -> u32 {
        self.compressed_size
    }

    #[wasm_bindgen(getter)]
    pub fn images_found(&self) -> u32 {
        self.images_found
    }

    #[wasm_bindgen(getter)]
    pub fn images_recompressed(&self) -> u32 {
        self.images_recompressed
    }

    #[wasm_bindgen(getter)]
    pub fn images_downscaled(&self) -> u32 {
        self.images_downscaled
    }

    #[wasm_bindgen(getter)]
    pub fn images_skipped(&self) -> u32 {
        self.images_skipped
    }

    #[wasm_bindgen(getter)]
    pub fn duplicates_removed(&self) -> u32 {
        self.duplicates_removed
    }

    #[wasm_bindgen(getter)]
    pub fn objects_removed_gc(&self) -> u32 {
        self.objects_removed_gc
    }

    #[wasm_bindgen(getter)]
    pub fn streams_recompressed(&self) -> u32 {
        self.streams_recompressed
    }

    #[wasm_bindgen(getter)]
    pub fn fonts_subsetted(&self) -> u32 {
        self.fonts_subsetted
    }

    #[wasm_bindgen(getter)]
    pub fn unused_resources_removed(&self) -> u32 {
        self.unused_resources_removed
    }

    #[wasm_bindgen(getter)]
    pub fn metadata_items_stripped(&self) -> u32 {
        self.metadata_items_stripped
    }

    #[wasm_bindgen(getter)]
    pub fn images_grayscaled(&self) -> u32 {
        self.images_grayscaled
    }

    /// The standards the PDF declares for which stripping left something in
    /// place, such as `"PDF/A-3B, associated files"`; `undefined` when
    /// stripping held nothing back.
    #[wasm_bindgen(getter)]
    pub fn conformance_preserved(&self) -> Option<String> {
        self.conformance_preserved.clone()
    }

    /// How many of the PDF's objects could not be read and are not in the
    /// output.
    #[wasm_bindgen(getter)]
    pub fn unreadable_objects(&self) -> u32 {
        self.unreadable_objects
    }

    /// Compression ratio (0.0–1.0). Lower = more compression.
    #[wasm_bindgen(getter)]
    pub fn ratio(&self) -> f64 {
        if self.original_size == 0 {
            1.0
        } else {
            self.compressed_size as f64 / self.original_size as f64
        }
    }
}

fn js_error(e: String) -> JsValue {
    JsValue::from_str(&e)
}

fn compress_with(
    data: &[u8],
    options: compress::CompressOptions,
    allow_invalidating_signatures: Option<bool>,
) -> Result<CompressResult, String> {
    let options = compress::CompressOptions {
        allow_invalidating_signatures: allow_invalidating_signatures.unwrap_or(false),
        ..options
    };
    let (output, stats) = compress::compress_pdf(data, &options).map_err(|e| format!("{e}"))?;
    Ok(stats_to_result(output, stats))
}

fn stats_to_result(output: Vec<u8>, stats: compress::CompressStats) -> CompressResult {
    CompressResult {
        data: output,
        original_size: stats.original_size as u32,
        compressed_size: stats.compressed_size as u32,
        images_found: stats.images_found as u32,
        images_recompressed: stats.images_recompressed as u32,
        images_downscaled: stats.images_downscaled as u32,
        images_skipped: stats.images_skipped as u32,
        duplicates_removed: stats.duplicates_removed as u32,
        objects_removed_gc: stats.objects_removed_gc as u32,
        streams_recompressed: stats.streams_recompressed as u32,
        fonts_subsetted: stats.fonts_subsetted as u32,
        unused_resources_removed: stats.unused_resources_removed as u32,
        metadata_items_stripped: stats.metadata_items_stripped as u32,
        images_grayscaled: stats.images_grayscaled as u32,
        conformance_preserved: stats.conformance_preserved,
        unreadable_objects: stats.unreadable_objects.len() as u32,
    }
}

/// Result of PDF analysis.
#[wasm_bindgen]
pub struct AnalyzeResult {
    pages: u32,
    images: u32,
    total_image_bytes: u32,
    is_encrypted: bool,
    signatures_append_only: bool,
}

#[wasm_bindgen]
impl AnalyzeResult {
    #[wasm_bindgen(getter)]
    pub fn pages(&self) -> u32 {
        self.pages
    }

    #[wasm_bindgen(getter)]
    pub fn images(&self) -> u32 {
        self.images
    }

    #[wasm_bindgen(getter)]
    pub fn total_image_bytes(&self) -> u32 {
        self.total_image_bytes
    }

    #[wasm_bindgen(getter)]
    pub fn is_encrypted(&self) -> bool {
        self.is_encrypted
    }

    /// Whether the PDF's `/AcroForm /SigFlags` has AppendOnly set: it holds
    /// signatures that compressing invalidates, so `compress`,
    /// `compress_custom` and `compress_advanced` refuse it unless their
    /// `allow_invalidating_signatures` argument is `true`. `false` for an
    /// encrypted PDF that does not open without a password, whose
    /// `/AcroForm` cannot be read.
    #[wasm_bindgen(getter)]
    pub fn signatures_append_only(&self) -> bool {
        self.signatures_append_only
    }
}

/// Compress a PDF using a preset.
///
/// Presets: `"low"`, `"medium"`, `"high"`, `"extreme"`. A PDF whose
/// `/AcroForm /SigFlags` has AppendOnly set is refused with an error unless
/// `allow_invalidating_signatures` is `true`, since compressing it
/// invalidates its signatures.
#[wasm_bindgen]
pub fn compress(
    data: &[u8],
    preset: &str,
    allow_invalidating_signatures: Option<bool>,
) -> Result<CompressResult, JsValue> {
    compress_preset(data, preset, allow_invalidating_signatures).map_err(js_error)
}

fn compress_preset(
    data: &[u8],
    preset: &str,
    allow_invalidating_signatures: Option<bool>,
) -> Result<CompressResult, String> {
    let options = compress::CompressOptions::from_preset(preset)
        .ok_or_else(|| format!("unknown preset: {preset}"))?;
    compress_with(data, options, allow_invalidating_signatures)
}

/// Compress a PDF with custom quality and DPI settings. A signed PDF is
/// refused as `compress` says.
#[wasm_bindgen]
pub fn compress_custom(
    data: &[u8],
    jpeg_quality: u8,
    max_dpi: f64,
    allow_invalidating_signatures: Option<bool>,
) -> Result<CompressResult, JsValue> {
    compress_with(
        data,
        custom_options(jpeg_quality, max_dpi),
        allow_invalidating_signatures,
    )
    .map_err(js_error)
}

fn custom_options(jpeg_quality: u8, max_dpi: f64) -> compress::CompressOptions {
    compress::CompressOptions {
        jpeg_quality: Some(jpeg_quality),
        max_image_dpi: if max_dpi > 0.0 { Some(max_dpi) } else { None },
        skip_below_bytes: 5_000,
        structural: true,
        compress_streams: true,
        font_subsetting: true,
        remove_unused_resources: true,
        strip_metadata: false,
        strip_extras: false,
        grayscale: false,
        allow_invalidating_signatures: false,
    }
}

/// Compress a PDF with full control over all options. A signed PDF is
/// refused as `compress` says.
#[allow(clippy::too_many_arguments)]
#[wasm_bindgen]
pub fn compress_advanced(
    data: &[u8],
    jpeg_quality: i32,
    max_dpi: f64,
    font_subsetting: bool,
    remove_unused_resources: bool,
    strip_metadata: bool,
    strip_extras: bool,
    grayscale: bool,
    allow_invalidating_signatures: Option<bool>,
) -> Result<CompressResult, JsValue> {
    let options = compress::CompressOptions {
        jpeg_quality: if jpeg_quality > 0 {
            Some(jpeg_quality as u8)
        } else {
            None
        },
        max_image_dpi: if max_dpi > 0.0 { Some(max_dpi) } else { None },
        skip_below_bytes: 5_000,
        structural: true,
        compress_streams: true,
        font_subsetting,
        remove_unused_resources,
        strip_metadata,
        strip_extras,
        grayscale,
        allow_invalidating_signatures: false,
    };
    compress_with(data, options, allow_invalidating_signatures).map_err(js_error)
}

/// Analyze a PDF without compressing it.
///
/// Returns page count, image count, total image bytes, encryption status,
/// and whether `/SigFlags` has AppendOnly set.
#[wasm_bindgen]
pub fn analyze(data: &[u8]) -> Result<AnalyzeResult, JsValue> {
    analyze_bytes(data).map_err(js_error)
}

fn analyze_bytes(data: &[u8]) -> Result<AnalyzeResult, String> {
    let result = compress::analyze_pdf(data).map_err(|e| format!("{e}"))?;
    Ok(AnalyzeResult {
        pages: result.pages as u32,
        images: result.images as u32,
        total_image_bytes: result.total_image_bytes as u32,
        is_encrypted: result.is_encrypted,
        signatures_append_only: result.signatures_append_only,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pdf(sig_flags: &str) -> Vec<u8> {
        pdf_with_catalog(&format!("/AcroForm << /Fields [] {sig_flags} >>"))
    }

    fn pdf_with_catalog(entries: &str) -> Vec<u8> {
        let objects = [
            format!("<< /Type /Catalog /Pages 2 0 R {entries} >>"),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>".to_string(),
        ];
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (i, body) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
        }
        let xref = out.len();
        out.extend_from_slice(b"xref\n0 4\n0000000000 65535 f \n");
        for offset in offsets {
            out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!("trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        out
    }

    fn assert_refused(result: Result<CompressResult, String>) {
        let err = result.err().expect("a signed PDF was compressed");
        assert!(err.contains("AppendOnly"), "{err}");
    }

    #[test]
    fn compress_refuses_append_only_unless_allowed() {
        let signed = pdf("/SigFlags 3");
        assert_refused(compress_preset(&signed, "low", None));
        assert_refused(compress_preset(&signed, "low", Some(false)));
        assert!(compress_preset(&signed, "low", Some(true)).is_ok());
        assert!(compress_preset(&pdf("/SigFlags 1"), "low", None).is_ok());
    }

    #[test]
    fn compress_custom_and_advanced_refuse_append_only_unless_allowed() {
        let signed = pdf("/SigFlags 3");
        assert_refused(compress_with(&signed, custom_options(75, 0.0), None));
        assert!(compress(&signed, "low", Some(true)).is_ok());
        assert!(compress_custom(&signed, 75, 0.0, Some(true)).is_ok());
        assert!(
            compress_advanced(
                &signed,
                75,
                0.0,
                true,
                true,
                false,
                false,
                false,
                Some(true)
            )
            .is_ok()
        );
    }

    #[test]
    fn compress_reports_the_conformance_it_preserved() {
        let associated =
            pdf_with_catalog("/AF [<< /Type /Filespec /F (a.xml) /EF << /F 4 0 R >> >>]");
        let preserved = |preset| {
            compress_preset(&associated, preset, None)
                .unwrap()
                .conformance_preserved()
        };
        assert_eq!(preserved("extreme").as_deref(), Some("associated files"));
        assert_eq!(preserved("low"), None);
    }

    #[test]
    fn compress_counts_the_objects_it_could_not_read() {
        let healthy = pdf_with_catalog("/Probe 4 0 R");
        let broken = String::from_utf8(healthy.clone()).unwrap().replace(
            "trailer\n<< /Size 4",
            "4 1\n0000099999 00000 n \ntrailer\n<< /Size 5",
        );
        let unreadable = |data: &[u8]| {
            compress_preset(data, "low", None)
                .unwrap()
                .unreadable_objects()
        };
        assert_eq!(unreadable(&healthy), 0);
        assert_eq!(unreadable(broken.as_bytes()), 1);
    }

    #[test]
    fn analyze_reports_append_only() {
        assert!(
            analyze_bytes(&pdf("/SigFlags 3"))
                .unwrap()
                .signatures_append_only()
        );
        assert!(
            !analyze_bytes(&pdf("/SigFlags 1"))
                .unwrap()
                .signatures_append_only()
        );
    }
}
