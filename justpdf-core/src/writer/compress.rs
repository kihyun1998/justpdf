//! PDF compression engine.
//!
//! Compresses PDF files by re-encoding images at lower quality,
//! downscaling oversized images, and performing structural optimization
//! (garbage collection, deduplication, object stream packing).

mod strip;

use std::borrow::Cow;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::content::{ContentOp, parse_content_stream};
use crate::error::{JustPdfError, Result};
use crate::font::subset::subset_font;
use crate::image::{self, ImageInfo};
use crate::object::{IndirectRef, PdfDict, PdfObject};
use crate::page::contents::{PageContent, read_page_content};
use crate::parser::PdfDocument;
use crate::stream::with_direct_filters;
use crate::writer::clean::merge_duplicates;
use crate::writer::encode::{encode_flate, encode_flate_best};
use crate::writer::modify::{DocumentModifier, UnreadableObject};
use strip::strip_non_essential;

/// Compression options.
#[derive(Debug, Clone)]
pub struct CompressOptions {
    /// JPEG quality (1-100). `None` disables image re-encoding.
    pub jpeg_quality: Option<u8>,
    /// Maximum image DPI. `None` disables downscaling.
    pub max_image_dpi: Option<f64>,
    /// Skip images smaller than this many bytes.
    pub skip_below_bytes: usize,
    /// Run structural optimization (GC + stream dedup).
    pub structural: bool,
    /// Apply FlateDecode to uncompressed streams.
    pub compress_streams: bool,
    /// Enable font subsetting (remove unused glyphs from embedded TrueType fonts).
    pub font_subsetting: bool,
    /// Remove unused resources (fonts, images, ExtGState) from page Resources.
    pub remove_unused_resources: bool,
    /// Remove the catalog's XMP metadata, structure tree, output intents,
    /// `/MarkInfo` and `/PieceInfo`, and the pages' thumbnails, `/PieceInfo`
    /// and `/LastModified`. A document that declares PDF/A (`pdfaid:part` in
    /// its XMP) or associated files (catalog `/AF`) keeps its XMP and output
    /// intents; PDF/A level A keeps its structure tree and `/MarkInfo` too,
    /// and PDF/UA (`pdfuaid:part`) keeps those two and its XMP. See
    /// [`CompressStats::conformance_preserved`].
    pub strip_metadata: bool,
    /// Remove embedded files, with the `/AF` references to them, and
    /// JavaScript. The files stay in a document that declares PDF/A or
    /// associated files, a PDF/UA document keeps those of its structure
    /// elements, and a FileAttachment annotation always keeps its file.
    /// JavaScript goes from the name tree, `/OpenAction`, `/Next` chains, and
    /// the actions of annotations, form fields, outline items and
    /// presentation steps, whose other actions stay; the catalog's and the
    /// pages' `/AA` go whole.
    pub strip_extras: bool,
    /// Convert color images to grayscale (extreme preset option).
    pub grayscale: bool,
    /// Compress a document whose `/AcroForm /SigFlags` has AppendOnly set,
    /// which invalidates its signatures. `false` in every preset.
    pub allow_invalidating_signatures: bool,
}

impl CompressOptions {
    /// No image changes — structure cleanup only.
    pub fn preset_low() -> Self {
        Self {
            jpeg_quality: None,
            max_image_dpi: None,
            skip_below_bytes: 0,
            structural: true,
            compress_streams: true,
            font_subsetting: false,
            remove_unused_resources: false,
            strip_metadata: false,
            strip_extras: false,
            grayscale: false,
            allow_invalidating_signatures: false,
        }
    }

    /// Moderate compression, barely visible quality loss.
    pub fn preset_medium() -> Self {
        Self {
            jpeg_quality: Some(75),
            max_image_dpi: None,
            skip_below_bytes: 10_000,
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

    /// Strong compression for web/email. Also strips metadata
    /// (`strip_metadata`), except what a declared standard needs.
    pub fn preset_high() -> Self {
        Self {
            jpeg_quality: Some(65),
            max_image_dpi: Some(150.0),
            skip_below_bytes: 5_000,
            structural: true,
            compress_streams: true,
            font_subsetting: true,
            remove_unused_resources: true,
            strip_metadata: true,
            strip_extras: false,
            grayscale: false,
            allow_invalidating_signatures: false,
        }
    }

    /// Maximum compression, noticeable quality loss. Also strips metadata,
    /// embedded files and JavaScript (`strip_metadata`, `strip_extras`),
    /// except what a declared standard needs.
    pub fn preset_extreme() -> Self {
        Self {
            jpeg_quality: Some(40),
            max_image_dpi: Some(96.0),
            skip_below_bytes: 2_000,
            structural: true,
            compress_streams: true,
            font_subsetting: true,
            remove_unused_resources: true,
            strip_metadata: true,
            strip_extras: true,
            grayscale: false,
            allow_invalidating_signatures: false,
        }
    }

    /// Build options from a preset name.
    pub fn from_preset(name: &str) -> Option<Self> {
        match name {
            "low" => Some(Self::preset_low()),
            "medium" => Some(Self::preset_medium()),
            "high" => Some(Self::preset_high()),
            "extreme" => Some(Self::preset_extreme()),
            _ => None,
        }
    }
}

/// Compression result statistics.
#[derive(Debug, Clone, Default)]
pub struct CompressStats {
    pub original_size: usize,
    pub compressed_size: usize,
    pub images_found: usize,
    pub images_recompressed: usize,
    pub images_downscaled: usize,
    pub images_skipped: usize,
    pub duplicates_removed: usize,
    pub objects_removed_gc: usize,
    pub streams_recompressed: usize,
    pub fonts_subsetted: usize,
    pub unused_resources_removed: usize,
    /// Places `strip_metadata` and `strip_extras` removed something from: a
    /// key, or a JavaScript action or embedded file reference in a list.
    pub metadata_items_stripped: usize,
    pub images_grayscaled: usize,
    /// The standards the document declares for which `strip_metadata` or
    /// `strip_extras` left something in place: `"PDF/A-3B"`, `"PDF/UA-1"`,
    /// `"associated files"`, joined by `", "`. `None` when neither held
    /// anything back.
    pub conformance_preserved: Option<String>,
    /// The document's objects that could not be read and are not in the
    /// output, by object number.
    pub unreadable_objects: Vec<UnreadableObject>,
}

/// PDF analysis result (pre-compression preview).
#[derive(Debug, Clone, Default)]
pub struct AnalyzeResult {
    pub pages: usize,
    pub images: usize,
    pub total_image_bytes: usize,
    pub is_encrypted: bool,
    /// Whether `/AcroForm /SigFlags` has AppendOnly set: `compress_pdf`
    /// refuses the document unless `allow_invalidating_signatures` is set.
    /// `false` for an encrypted file that does not open without a password,
    /// whose `/AcroForm` cannot be read.
    pub signatures_append_only: bool,
}

/// Analyze a PDF without compressing it.
pub fn analyze_pdf(data: &[u8]) -> Result<AnalyzeResult> {
    let doc = PdfDocument::from_bytes(data.to_vec())?;

    let pages = crate::page::page_count(&doc).unwrap_or(0);
    let is_encrypted = doc.is_encrypted();

    let mut images = 0usize;
    let mut total_image_bytes = 0usize;

    let refs: Vec<_> = doc.object_refs().collect();
    for iref in &refs {
        if let Ok(obj) = doc.resolve(iref)
            && let PdfObject::Stream { ref dict, ref data } = obj
            && is_image_xobject(dict)
        {
            images += 1;
            total_image_bytes += data.len();
        }
    }

    Ok(AnalyzeResult {
        pages,
        images,
        total_image_bytes,
        is_encrypted,
        signatures_append_only: crate::sign::signatures_append_only(&doc),
    })
}

/// Compress a PDF and return the compressed bytes with statistics.
pub fn compress_pdf(data: &[u8], options: &CompressOptions) -> Result<(Vec<u8>, CompressStats)> {
    let original_size = data.len();
    let doc = PdfDocument::from_bytes(data.to_vec())?;

    if doc.is_encrypted() {
        return Err(JustPdfError::StreamDecode {
            filter: "compress".into(),
            detail: "cannot compress encrypted PDF — decrypt first".into(),
        });
    }

    let mut modifier = DocumentModifier::from_document(&doc)?;
    if options.allow_invalidating_signatures {
        modifier.allow_invalidating_signatures();
    }
    let mut stats = CompressStats {
        original_size,
        unreadable_objects: modifier.unreadable_objects().to_vec(),
        ..Default::default()
    };

    // --- Step 0.5: Collect image display sizes from CTM ---
    let image_display_sizes = if options.max_image_dpi.is_some() {
        collect_image_display_sizes(&mut modifier)
    } else {
        ImageDisplaySizes::default()
    };

    // --- Step 1: Image compression ---
    if options.jpeg_quality.is_some() || options.max_image_dpi.is_some() {
        recompress_images(
            &mut modifier,
            &doc,
            options,
            &mut stats,
            &image_display_sizes,
        )?;
    }

    // --- Step 1.5: Grayscale conversion ---
    if options.grayscale {
        convert_images_to_grayscale(&mut modifier, &doc, &mut stats);
        rewrite_color_operators_to_gray(&mut modifier)?;
    }

    // --- Step 1.6: Font subsetting ---
    if options.font_subsetting {
        subset_embedded_fonts(&mut modifier, &mut stats);
    }

    // --- Step 2: Compress uncompressed streams ---
    if options.compress_streams {
        compress_raw_streams(&mut modifier);
    }

    // --- Step 2.5: Recompress FlateDecode streams at best level ---
    if options.compress_streams {
        recompress_flate_streams(&mut modifier, &mut stats);
    }

    // --- Step 2.7: Remove unused resources from page Resources ---
    if options.remove_unused_resources {
        remove_unused_resources(&mut modifier, &mut stats);
    }

    // --- Step 2.8: Strip metadata and non-essential data ---
    if options.strip_metadata || options.strip_extras {
        strip_non_essential(&mut modifier, options, &mut stats);
    }

    // --- Step 3: Dedup identical streams ---
    if options.structural {
        dedup_streams(&mut modifier, &mut stats);
    }

    // --- Step 4: Structural optimization (GC) ---
    // Note: we only run GC (garbage_collect) here, not clean_objects().
    // clean_objects() renumbers all objects sequentially, which invalidates
    // the catalog_ref stored in DocumentModifier. GC alone is safe because
    // it only removes unreachable objects without changing any object numbers.
    if options.structural {
        let obj_count_before = modifier.writer().objects.len();
        modifier.garbage_collect();
        stats.objects_removed_gc = obj_count_before.saturating_sub(modifier.writer().objects.len());
    }

    // --- Step 5: Object stream packing ---
    // Disabled: xref stream implementation has compatibility issues with some
    // PDF viewers. Needs further testing before re-enabling.
    // if options.structural {
    //     let compressed_info = pack_into_object_streams(&mut modifier);
    //     if !compressed_info.is_empty() {
    //         let output = modifier.build_with_xref_stream(&compressed_info)?;
    //         stats.compressed_size = output.len();
    //         return Ok((output, stats));
    //     }
    // }

    let output = modifier.build()?;
    stats.compressed_size = output.len();

    Ok((output, stats))
}

/// Check if a dict represents an Image XObject.
fn is_image_xobject(dict: &PdfDict) -> bool {
    dict.get_name(b"Subtype") == Some(b"Image")
}

fn can_become_jpeg(info: &ImageInfo, dict: &PdfDict, doc: &PdfDocument) -> bool {
    let entry = |key: &[u8]| image::resolved(dict.get(key), doc);
    let stencil = entry(b"ImageMask").as_bool() == Some(true);
    let opacity_in_data = entry(b"SMaskInData").as_i64().is_some_and(|code| code != 0);
    let color_key = matches!(entry(b"Mask"), PdfObject::Array(_));
    let external_data = !matches!(entry(b"F"), PdfObject::Null);
    !(stencil || info.has_smask || opacity_in_data || color_key || external_data)
}

/// Should this image be skipped from re-encoding?
fn should_skip_image(
    info: &ImageInfo,
    dict: &PdfDict,
    doc: &PdfDocument,
    stream_size: usize,
    options: &CompressOptions,
) -> bool {
    // Skip images smaller than threshold
    if stream_size < options.skip_below_bytes {
        return true;
    }
    if !can_become_jpeg(info, dict, doc) {
        return true;
    }
    // Skip CMYK (color conversion risk)
    if info.color_space == b"DeviceCMYK" || info.color_space == b"CMYK" {
        return true;
    }
    false
}

fn jpeg_image(
    original: PdfDict,
    jpeg: Vec<u8>,
    (width, height): (u32, u32),
    color_space: &[u8],
) -> PdfObject {
    let mut dict = original;
    for key in [&b"DecodeParms"[..], b"Decode", b"DL"] {
        dict.remove(key);
    }
    for (key, value) in [
        (&b"Width"[..], PdfObject::Integer(width.into())),
        (b"Height", PdfObject::Integer(height.into())),
        (b"BitsPerComponent", PdfObject::Integer(8)),
        (b"ColorSpace", PdfObject::Name(color_space.to_vec())),
        (b"Filter", PdfObject::Name(b"DCTDecode".to_vec())),
        (b"Length", PdfObject::Integer(jpeg.len() as i64)),
    ] {
        dict.insert(key.to_vec(), value);
    }
    PdfObject::Stream { dict, data: jpeg }
}

/// Walk all objects, find Image XObjects, decode, re-encode, replace.
fn recompress_images(
    modifier: &mut DocumentModifier,
    doc: &PdfDocument,
    options: &CompressOptions,
    stats: &mut CompressStats,
    image_display_sizes: &ImageDisplaySizes,
) -> Result<()> {
    // Collect image object numbers first (can't mutate while iterating)
    let image_entries: Vec<(u32, PdfDict, Vec<u8>)> = modifier
        .writer()
        .objects
        .iter()
        .filter_map(|(obj_num, obj)| {
            if let PdfObject::Stream { dict, data } = obj
                && is_image_xobject(dict)
            {
                return Some((*obj_num, dict.clone(), data.clone()));
            }
            None
        })
        .collect();

    stats.images_found = image_entries.len();

    for (obj_num, dict, raw_data) in image_entries {
        let info = match image::image_info(&dict) {
            Some(info) => info,
            None => {
                stats.images_skipped += 1;
                continue;
            }
        };

        if should_skip_image(&info, &dict, doc, raw_data.len(), options) {
            stats.images_skipped += 1;
            continue;
        }

        // Decode the image pixels
        let decoded = match image::decode_image(&raw_data, &dict, doc) {
            Ok(d) => d,
            Err(_) => {
                stats.images_skipped += 1;
                continue;
            }
        };

        // Determine target dimensions (downscale if needed)
        let display_size = image_display_sizes.largest.get(&obj_num).copied();
        let max_dpi = options
            .max_image_dpi
            .filter(|_| !image_display_sizes.unknown.contains(&obj_num));
        let (target_w, target_h, downscaled) =
            compute_target_dimensions_with_ctm(&decoded, max_dpi, display_size);

        // Convert to RGB pixels for JPEG encoding
        let rgb_pixels = to_rgb_pixels(&decoded, target_w, target_h);
        if rgb_pixels.is_empty() {
            stats.images_skipped += 1;
            continue;
        }

        // Encode as JPEG
        let quality = options.jpeg_quality.unwrap_or(75);
        let jpeg_bytes = match encode_jpeg_rgb(&rgb_pixels, target_w, target_h, quality) {
            Ok(bytes) => bytes,
            Err(_) => {
                stats.images_skipped += 1;
                continue;
            }
        };

        // Safety: don't replace if new is larger than original
        if jpeg_bytes.len() >= raw_data.len() {
            stats.images_skipped += 1;
            continue;
        }

        modifier.set_object(
            obj_num,
            jpeg_image(dict, jpeg_bytes, (target_w, target_h), b"DeviceRGB"),
        );

        stats.images_recompressed += 1;
        if downscaled {
            stats.images_downscaled += 1;
        }
    }

    Ok(())
}

/// Compute target dimensions, applying max DPI constraint.
///
/// If `display_size` is provided (from CTM analysis), calculates actual DPI.
/// Otherwise falls back to pixel-budget heuristic.
#[allow(dead_code)]
fn compute_target_dimensions(
    decoded: &image::DecodedImage,
    max_dpi: Option<f64>,
) -> (u32, u32, bool) {
    compute_target_dimensions_with_ctm(decoded, max_dpi, None)
}

/// Compute target dimensions with optional CTM-derived display size.
///
/// `display_size` is `(width_points, height_points)` from the content stream CTM,
/// representing the actual display dimensions on the page.
fn compute_target_dimensions_with_ctm(
    decoded: &image::DecodedImage,
    max_dpi: Option<f64>,
    display_size: Option<(f64, f64)>,
) -> (u32, u32, bool) {
    let (w, h) = (decoded.width, decoded.height);

    let max_dpi = match max_dpi {
        Some(d) if d > 0.0 => d,
        _ => return (w, h, false),
    };

    // If we have CTM-derived display size, calculate actual DPI
    if let Some((disp_w, disp_h)) = display_size
        && disp_w > 0.0
        && disp_h > 0.0
    {
        // DPI = pixels / (display_points / 72)
        let dpi_x = w as f64 / (disp_w / 72.0);
        let dpi_y = h as f64 / (disp_h / 72.0);
        let effective_dpi = dpi_x.max(dpi_y);

        if effective_dpi <= max_dpi {
            return (w, h, false); // already within budget
        }

        // Scale down to target DPI
        let scale = max_dpi / effective_dpi;
        let new_w = ((w as f64) * scale).round() as u32;
        let new_h = ((h as f64) * scale).round() as u32;
        return (new_w.max(1), new_h.max(1), true);
    }

    // Fallback: pixel-budget heuristic (assumes 72 DPI baseline)
    let scale = max_dpi / 72.0;
    if scale >= 1.0 {
        let max_pixels = (max_dpi * 14.0) as u32;
        if w <= max_pixels && h <= max_pixels {
            return (w, h, false);
        }
        let ratio = (max_pixels as f64) / (w.max(h) as f64);
        let new_w = ((w as f64) * ratio).round() as u32;
        let new_h = ((h as f64) * ratio).round() as u32;
        return (new_w.max(1), new_h.max(1), true);
    }

    let new_w = ((w as f64) * scale).round() as u32;
    let new_h = ((h as f64) * scale).round() as u32;
    (new_w.max(1), new_h.max(1), true)
}

#[derive(Default)]
struct ImageDisplaySizes {
    largest: HashMap<u32, (f64, f64)>,
    unknown: HashSet<u32>,
}

/// Collect image display sizes from content streams using CTM analysis.
///
/// `largest` maps an XObject's object number to (display_width_pt,
/// display_height_pt); `unknown` holds every object a page whose content cannot
/// be read whole can reach. Parses `cm` operators to track the current
/// transformation matrix, and extracts display dimensions when `Do` is invoked
/// on an image.
fn collect_image_display_sizes(modifier: &mut DocumentModifier) -> ImageDisplaySizes {
    let mut result = ImageDisplaySizes::default();

    let pages = page_dicts(modifier);
    let mut unread_pages: Vec<&PdfDict> = Vec::new();
    for page_dict in pages.values() {
        let Some(ops) = page_ops(page_dict, modifier) else {
            unread_pages.push(page_dict);
            continue;
        };
        let xobject_map = extract_xobject_map(page_dict, modifier);

        // Track CTM with graphics state stack
        // CTM is [a b c d e f] where the image unit square maps to:
        // width = sqrt(a^2 + c^2), height = sqrt(b^2 + d^2)
        let mut ctm: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]; // identity
        let mut ctm_stack: Vec<[f64; 6]> = Vec::new();

        for op in &ops {
            match op.operator.as_slice() {
                b"q" => {
                    ctm_stack.push(ctm);
                }
                b"Q" => {
                    if let Some(saved) = ctm_stack.pop() {
                        ctm = saved;
                    }
                }
                b"cm" => {
                    if op.operands.len() >= 6 {
                        let vals: Vec<f64> = op
                            .operands
                            .iter()
                            .take(6)
                            .map(|o| match o {
                                crate::content::Operand::Real(v) => *v,
                                crate::content::Operand::Integer(v) => *v as f64,
                                _ => 0.0,
                            })
                            .collect();
                        // Multiply: CTM = new_matrix * current_CTM
                        let new = [vals[0], vals[1], vals[2], vals[3], vals[4], vals[5]];
                        ctm = multiply_matrix(&new, &ctm);
                    }
                }
                b"Do" => {
                    if let Some(name) = op.operands.first().and_then(|o| o.as_name())
                        && let Some(&obj_num) = xobject_map.get(name)
                    {
                        // Extract display size from CTM
                        // For images, Do maps the unit square [0,0]-[1,1] through CTM
                        let display_w = (ctm[0] * ctm[0] + ctm[2] * ctm[2]).sqrt();
                        let display_h = (ctm[1] * ctm[1] + ctm[3] * ctm[3]).sqrt();

                        // Keep the maximum display size across all usages
                        let entry = result.largest.entry(obj_num).or_insert((0.0, 0.0));
                        if display_w > entry.0 {
                            entry.0 = display_w;
                        }
                        if display_h > entry.1 {
                            entry.1 = display_h;
                        }
                    }
                }
                _ => {}
            }
        }
    }

    result.unknown = reachable_from_resources(&unread_pages, modifier);
    result
}

/// Multiply two 2D transformation matrices [a b c d e f].
fn multiply_matrix(a: &[f64; 6], b: &[f64; 6]) -> [f64; 6] {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

/// Extract XObject resource name → obj_num mapping from a Page dict.
fn extract_xobject_map(page_dict: &PdfDict, modifier: &DocumentModifier) -> HashMap<Vec<u8>, u32> {
    let mut map = HashMap::new();

    let resources = match page_dict.get(b"Resources") {
        Some(PdfObject::Dict(d)) => d.clone(),
        Some(PdfObject::Reference(r)) => match find_object_dict(r.obj_num, modifier) {
            Some(d) => d,
            None => return map,
        },
        _ => return map,
    };

    let xobject_dict = match resources.get(b"XObject") {
        Some(PdfObject::Dict(d)) => d.clone(),
        Some(PdfObject::Reference(r)) => match find_object_dict(r.obj_num, modifier) {
            Some(d) => d,
            None => return map,
        },
        _ => return map,
    };

    for (name, value) in xobject_dict.iter() {
        if let PdfObject::Reference(r) = value {
            map.insert(name.clone(), r.obj_num);
        }
    }

    map
}

/// Convert decoded image pixels to RGB and optionally resize.
fn to_rgb_pixels(decoded: &image::DecodedImage, target_w: u32, target_h: u32) -> Vec<u8> {
    use ::image::{DynamicImage, RgbImage, imageops::FilterType};

    let (src_w, src_h) = (decoded.width, decoded.height);
    let rgb_data = decoded.to_rgb8();

    let expected_len = src_w as usize * src_h as usize * 3;
    if rgb_data.len() < expected_len {
        return Vec::new();
    }

    let img = match RgbImage::from_raw(src_w, src_h, rgb_data) {
        Some(img) => img,
        None => return Vec::new(),
    };

    // Resize if needed
    if target_w != src_w || target_h != src_h {
        let dynamic = DynamicImage::ImageRgb8(img);
        let resized = dynamic.resize_exact(target_w, target_h, FilterType::Lanczos3);
        resized.to_rgb8().into_raw()
    } else {
        img.into_raw()
    }
}

/// Encode RGB pixels as JPEG with the given quality.
fn encode_jpeg_rgb(rgb_data: &[u8], width: u32, height: u32, quality: u8) -> Result<Vec<u8>> {
    use ::image::codecs::jpeg::JpegEncoder;
    use std::io::Cursor;

    let mut buf = Cursor::new(Vec::new());
    let mut encoder = JpegEncoder::new_with_quality(&mut buf, quality);
    encoder
        .encode(rgb_data, width, height, ::image::ExtendedColorType::Rgb8)
        .map_err(|e| JustPdfError::StreamDecode {
            filter: "compress".into(),
            detail: format!("JPEG encode error: {e}"),
        })?;
    Ok(buf.into_inner())
}

/// Apply FlateDecode to streams that have no filter.
fn compress_raw_streams(modifier: &mut DocumentModifier) {
    let entries: Vec<(u32, PdfDict, Vec<u8>)> = modifier
        .writer()
        .objects
        .iter()
        .filter_map(|(obj_num, obj)| {
            if let PdfObject::Stream { dict, data } = obj {
                // Only compress streams with no existing filter
                if dict.get(b"Filter").is_none() && data.len() > 128 {
                    return Some((*obj_num, dict.clone(), data.clone()));
                }
            }
            None
        })
        .collect();

    for (obj_num, mut dict, data) in entries {
        if let Ok(compressed) = encode_flate(&data) {
            // Only replace if compression actually helps
            if compressed.len() < data.len() {
                dict.remove(b"DecodeParms");
                dict.insert(b"Filter".to_vec(), PdfObject::Name(b"FlateDecode".to_vec()));
                dict.insert(
                    b"Length".to_vec(),
                    PdfObject::Integer(compressed.len() as i64),
                );
                modifier.set_object(
                    obj_num,
                    PdfObject::Stream {
                        dict,
                        data: compressed,
                    },
                );
            }
        }
    }
}

/// Recompress existing FlateDecode streams at maximum compression level.
///
/// Decodes each FlateDecode stream (single filter, no DecodeParms) and
/// re-encodes with `Compression::best()`. Replaces only if the result is smaller.
fn recompress_flate_streams(modifier: &mut DocumentModifier, stats: &mut CompressStats) {
    let entries: Vec<(u32, PdfDict, Vec<u8>)> = modifier
        .writer()
        .objects
        .iter()
        .filter_map(|(obj_num, obj)| {
            if let PdfObject::Stream { dict, data } = obj {
                // Only target single FlateDecode filter with no DecodeParms
                if is_single_flate(dict) && dict.get(b"DecodeParms").is_none() {
                    // Skip image XObjects — they were already handled by recompress_images
                    if is_image_xobject(dict) {
                        return None;
                    }
                    return Some((*obj_num, dict.clone(), data.clone()));
                }
            }
            None
        })
        .collect();

    for (obj_num, mut dict, compressed_data) in entries {
        // Decode the existing FlateDecode stream
        let decoded = match crate::stream::decode_stream(&compressed_data, &dict) {
            Ok(d) => d,
            Err(_) => continue,
        };

        // Re-encode at best compression level
        let recompressed = match encode_flate_best(&decoded) {
            Ok(d) => d,
            Err(_) => continue,
        };

        // Only replace if strictly smaller
        if recompressed.len() >= compressed_data.len() {
            continue;
        }

        dict.insert(
            b"Length".to_vec(),
            PdfObject::Integer(recompressed.len() as i64),
        );

        modifier.set_object(
            obj_num,
            PdfObject::Stream {
                dict,
                data: recompressed,
            },
        );

        stats.streams_recompressed += 1;
    }
}

/// Pack small non-stream objects into object streams (PDF 1.5+).
///
/// This reduces overhead by combining many small dict/integer/etc objects
/// into compressed object stream containers.
#[allow(dead_code)]
fn pack_into_object_streams(
    modifier: &mut DocumentModifier,
) -> Vec<crate::writer::object_stream::CompressedObjInfo> {
    modifier
        .pack_object_streams(100) // max objects per stream
        .unwrap_or_default()
}

/// Convert RGB/CMYK images to grayscale for additional size reduction.
///
/// For RGB: each pixel (3 bytes) → 1 byte grayscale using luminance formula.
/// For CMYK: each pixel (4 bytes) → 1 byte grayscale.
/// Already-grayscale images are skipped.
fn convert_images_to_grayscale(
    modifier: &mut DocumentModifier,
    doc: &PdfDocument,
    stats: &mut CompressStats,
) {
    let image_entries: Vec<(u32, PdfDict, Vec<u8>)> = modifier
        .writer()
        .objects
        .iter()
        .filter_map(|(obj_num, obj)| {
            if let PdfObject::Stream { dict, data } = obj
                && is_image_xobject(dict)
            {
                return Some((*obj_num, dict.clone(), data.clone()));
            }
            None
        })
        .collect();

    for (obj_num, dict, raw_data) in image_entries {
        let info = match image::image_info(&dict) {
            Some(info) => info,
            None => continue,
        };

        // Skip already grayscale
        if info.color_space == b"DeviceGray" {
            continue;
        }

        if !can_become_jpeg(&info, &dict, doc) {
            continue;
        }

        // Decode image pixels
        let decoded = match image::decode_image(&raw_data, &dict, doc) {
            Ok(d) => d,
            Err(_) => continue,
        };

        // Convert to grayscale
        if decoded.is_gray() {
            continue;
        }
        let gray_pixels: Vec<u8> = decoded
            .to_rgb8()
            .chunks_exact(3)
            .map(|rgb| {
                let [r, g, b] = [rgb[0], rgb[1], rgb[2]].map(f32::from);
                (0.299 * r + 0.587 * g + 0.114 * b).round() as u8
            })
            .collect();

        let jpeg_bytes = match encode_jpeg_gray(&gray_pixels, decoded.width, decoded.height, 65) {
            Ok(bytes) => bytes,
            Err(_) => continue,
        };

        // Safety: don't replace if larger
        if jpeg_bytes.len() >= raw_data.len() {
            continue;
        }

        modifier.set_object(
            obj_num,
            jpeg_image(
                dict,
                jpeg_bytes,
                (decoded.width, decoded.height),
                b"DeviceGray",
            ),
        );

        stats.images_grayscaled += 1;
    }
}

/// Encode grayscale pixels as JPEG.
fn encode_jpeg_gray(gray_data: &[u8], width: u32, height: u32, quality: u8) -> Result<Vec<u8>> {
    use ::image::codecs::jpeg::JpegEncoder;
    use std::io::Cursor;

    let expected = width as usize * height as usize;
    if gray_data.len() != expected {
        return Err(JustPdfError::StreamDecode {
            filter: "compress".into(),
            detail: format!(
                "grayscale pixels: expected {expected} for {width}x{height}, got {}",
                gray_data.len()
            ),
        });
    }

    let mut buf = Cursor::new(Vec::new());
    let mut encoder = JpegEncoder::new_with_quality(&mut buf, quality);
    encoder
        .encode(gray_data, width, height, ::image::ExtendedColorType::L8)
        .map_err(|e| JustPdfError::StreamDecode {
            filter: "compress".into(),
            detail: format!("JPEG grayscale encode error: {e}"),
        })?;
    Ok(buf.into_inner())
}

/// Rewrite color operators in content streams to grayscale equivalents.
///
/// Converts:
/// - `r g b rg` → `gray g` (non-stroking RGB)
/// - `r g b RG` → `gray G` (stroking RGB)
/// - `c m y k k` → `gray g` (non-stroking CMYK)
/// - `c m y k K` → `gray G` (stroking CMYK)
///
/// `sc`/`SC`/`scn`/`SCN` are left unchanged. Only page `/Contents` streams are
/// rewritten, not Form XObjects.
fn rewrite_color_operators_to_gray(modifier: &mut DocumentModifier) -> Result<()> {
    let pages = page_dicts(modifier);
    let mut kept: HashSet<u32> = HashSet::new();
    let mut in_place: BTreeMap<u32, PdfObject> = BTreeMap::new();
    let mut coloured: Vec<(&u32, &PdfDict, Option<Vec<u32>>)> = Vec::new();

    for (page_num, page) in &pages {
        let read = page_content(page, modifier)
            .and_then(|content| Some((parse_content_stream(&content.bytes).ok()?, content)));
        let Some((ops, content)) = read else {
            kept.extend(contents_streams(page, modifier));
            continue;
        };
        if !has_device_color(&ops) {
            kept.extend(content.stream_numbers());
            continue;
        }
        let Some(mut streams) = ops_by_stream(&content, &ops) else {
            coloured.push((page_num, page, None));
            continue;
        };
        streams.retain(|(_, ops)| has_device_color(ops));
        for (obj_num, ops) in &streams {
            if let Entry::Vacant(entry) = in_place.entry(*obj_num) {
                let dict = find_object_dict(*obj_num, modifier).unwrap_or_default();
                entry.insert(gray_stream(dict, ops)?);
            }
        }
        let streams = streams.into_iter().map(|(obj_num, _)| obj_num).collect();
        coloured.push((page_num, page, Some(streams)));
    }

    for (page_num, page, streams) in coloured {
        if streams.is_some_and(|streams| streams.iter().all(|obj_num| !kept.contains(obj_num))) {
            continue;
        }
        let Some(ops) = page_ops(page, modifier) else {
            continue;
        };
        let contents = modifier.add_object(gray_stream(PdfDict::new(), &ops)?);
        let mut page = page.clone();
        page.insert(b"Contents".to_vec(), PdfObject::Reference(contents));
        modifier.set_object(*page_num, PdfObject::Dict(page));
    }
    for (obj_num, stream) in in_place {
        if !kept.contains(&obj_num) {
            modifier.set_object(obj_num, stream);
        }
    }
    Ok(())
}

fn contents_streams(page: &PdfDict, modifier: &DocumentModifier) -> Vec<u32> {
    let content = read_page_content(
        page.get(b"Contents"),
        |r| Ok(load_object(r, modifier).unwrap_or(Cow::Owned(PdfObject::Null))),
        |_, _| Ok(Vec::new()),
    );
    content.map_or_else(|_| Vec::new(), |content| content.stream_numbers().collect())
}

fn ops_by_stream<'a>(
    content: &PageContent,
    ops: &'a [ContentOp],
) -> Option<Vec<(u32, Cow<'a, [ContentOp]>)>> {
    if let [(obj_num, _)] = content.streams[..] {
        return Some(vec![(obj_num, Cow::Borrowed(ops))]);
    }
    let mut streams: Vec<(u32, Cow<[ContentOp]>)> = Vec::new();
    for (obj_num, range) in &content.streams {
        let alone = parse_content_stream(&content.bytes[range.clone()]).ok()?;
        streams.push((*obj_num, Cow::Owned(alone)));
    }
    let alone = streams.iter().flat_map(|(_, ops)| ops.iter());
    alone.eq(ops).then_some(streams)
}

fn has_device_color(ops: &[ContentOp]) -> bool {
    ops.iter()
        .any(|op| matches!(op.operator.as_slice(), b"rg" | b"RG" | b"k" | b"K"))
}

fn gray_stream(mut dict: PdfDict, ops: &[ContentOp]) -> Result<PdfObject> {
    let mut content = Vec::new();
    for op in ops {
        match op.operator.as_slice() {
            b"rg" if op.operands.len() >= 3 => {
                // RGB non-stroking → grayscale
                let gray = rgb_to_gray_from_operands(&op.operands);
                write_gray(&mut content, gray);
                content.extend_from_slice(b" g\n");
            }
            b"RG" if op.operands.len() >= 3 => {
                // RGB stroking → grayscale
                let gray = rgb_to_gray_from_operands(&op.operands);
                write_gray(&mut content, gray);
                content.extend_from_slice(b" G\n");
            }
            b"k" if op.operands.len() >= 4 => {
                // CMYK non-stroking → grayscale
                let gray = cmyk_to_gray_from_operands(&op.operands);
                write_gray(&mut content, gray);
                content.extend_from_slice(b" g\n");
            }
            b"K" if op.operands.len() >= 4 => {
                // CMYK stroking → grayscale
                let gray = cmyk_to_gray_from_operands(&op.operands);
                write_gray(&mut content, gray);
                content.extend_from_slice(b" G\n");
            }
            _ => {
                op.write_to(&mut content);
                content.push(b'\n');
            }
        }
    }

    let data = encode_flate_best(&content)?;
    dict.remove(b"DecodeParms");
    dict.insert(b"Filter".to_vec(), PdfObject::Name(b"FlateDecode".to_vec()));
    dict.insert(b"Length".to_vec(), PdfObject::Integer(data.len() as i64));
    Ok(PdfObject::Stream { dict, data })
}

fn operand_to_f64(op: &crate::content::Operand) -> f64 {
    match op {
        crate::content::Operand::Real(v) => *v,
        crate::content::Operand::Integer(v) => *v as f64,
        _ => 0.0,
    }
}

fn rgb_to_gray_from_operands(operands: &[crate::content::Operand]) -> f64 {
    let r = operand_to_f64(&operands[0]);
    let g = operand_to_f64(&operands[1]);
    let b = operand_to_f64(&operands[2]);
    0.299 * r + 0.587 * g + 0.114 * b
}

fn cmyk_to_gray_from_operands(operands: &[crate::content::Operand]) -> f64 {
    let c = operand_to_f64(&operands[0]);
    let m = operand_to_f64(&operands[1]);
    let y = operand_to_f64(&operands[2]);
    let k = operand_to_f64(&operands[3]);
    let r = (1.0 - c) * (1.0 - k);
    let g = (1.0 - m) * (1.0 - k);
    let b = (1.0 - y) * (1.0 - k);
    0.299 * r + 0.587 * g + 0.114 * b
}

/// Write a gray value as a real rounded to four decimals.
fn write_gray(buf: &mut Vec<u8>, val: f64) {
    let rounded = (val * 10_000.0).round() / 10_000.0;
    let _ = crate::object::write_real(&mut crate::object::ByteSink(buf), rounded);
}

/// Subset embedded TrueType fonts to contain only used glyphs.
///
/// Walks all pages to collect used character codes per font, then subsets
/// each TrueType FontFile2 stream once, keeping the glyphs of every font that
/// reaches it. Glyph IDs are kept, so the font dictionaries are left as they
/// are. A stream is left whole when a font reaching it is reachable from
/// anything other than a page's own `/Resources`, is reachable from a page
/// whose content cannot be read whole, is shown with the `"` operator, or gets
/// `None` from [`simple_font_glyph_ids`] / [`cid_font_glyph_ids`], or when the
/// stream or an object between it and the fonts is referenced by something
/// outside that chain.
fn subset_embedded_fonts(modifier: &mut DocumentModifier, stats: &mut CompressStats) {
    // Step 1: Parse each page's content and collect used char codes per font obj_num
    let mut font_char_codes: HashMap<u32, HashSet<u16>> = HashMap::new();
    let mut unsafe_fonts: HashSet<u32> = HashSet::new();

    let pages = page_dicts(modifier);
    let mut unread_pages: Vec<&PdfDict> = Vec::new();
    for page_dict in pages.values() {
        let Some(ops) = page_ops(page_dict, modifier) else {
            unread_pages.push(page_dict);
            continue;
        };
        let font_map = extract_font_map(page_dict, modifier);

        let mut current_font_name: Option<Vec<u8>> = None;
        let mut saved_font_names: Vec<Option<Vec<u8>>> = Vec::new();

        for op in &ops {
            match op.operator.as_slice() {
                b"q" => saved_font_names.push(current_font_name.clone()),
                b"Q" => {
                    if let Some(name) = saved_font_names.pop() {
                        current_font_name = name;
                    }
                }
                b"Tf" => {
                    // Tf: font_name font_size
                    if let Some(name) = op.operands.first().and_then(|o| o.as_name()) {
                        current_font_name = Some(name.to_vec());
                    }
                }
                b"\"" => {
                    if let Some(&font_obj_num) = current_font_name
                        .as_ref()
                        .and_then(|name| font_map.get(name.as_slice()))
                    {
                        unsafe_fonts.insert(font_obj_num);
                    }
                }
                b"Tj" | b"'" => {
                    if let (Some(font_name), Some(s)) = (
                        &current_font_name,
                        op.operands.first().and_then(|o| o.as_str()),
                    ) && let Some(&font_obj_num) = font_map.get(font_name.as_slice())
                    {
                        let codes = font_char_codes.entry(font_obj_num).or_default();
                        extract_char_codes(s, font_obj_num, modifier, codes);
                    }
                }
                b"TJ" => {
                    if let (Some(font_name), Some(arr)) = (
                        &current_font_name,
                        op.operands.first().and_then(|o| o.as_array()),
                    ) && let Some(&font_obj_num) = font_map.get(font_name.as_slice())
                    {
                        let codes = font_char_codes.entry(font_obj_num).or_default();
                        for item in arr {
                            if let Some(s) = item.as_str() {
                                extract_char_codes(s, font_obj_num, modifier, codes);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    unsafe_fonts.extend(reachable_from_resources(&unread_pages, modifier));

    // Step 2: Group the fonts by the FontFile2 stream they reach, and subset
    // each stream once with the glyphs of all of them.
    let candidates: HashSet<u32> = font_char_codes.keys().copied().collect();
    let referrers = object_referrers(modifier);
    unsafe_fonts.extend(fonts_reachable_outside_page_resources(
        &candidates,
        &referrers,
        modifier,
    ));

    let mut programs: BTreeMap<u32, ProgramUsers> = BTreeMap::new();
    for &font_obj_num in &candidates {
        if let Some((fontfile2_obj_num, walked)) = find_fontfile2(font_obj_num, modifier) {
            let users = programs.entry(fontfile2_obj_num).or_default();
            users.fonts.insert(font_obj_num);
            users.chain.insert(font_obj_num);
            users.chain.extend(walked);
        }
    }

    for (fontfile2_obj_num, ProgramUsers { fonts, chain }) in programs {
        if fonts.iter().any(|font| unsafe_fonts.contains(font)) {
            continue;
        }
        // The stream, and each object between it and the fonts, is referenced
        // only from inside the chain.
        let chain_is_closed = std::iter::once(fontfile2_obj_num)
            .chain(chain.iter().copied().filter(|obj| !fonts.contains(obj)))
            .all(|obj| {
                referrers
                    .get(&obj)
                    .is_some_and(|refs| refs.iter().all(|r| chain.contains(r)))
            });
        if !chain_is_closed {
            continue;
        }
        if fonts.iter().all(|font| font_char_codes[font].is_empty()) {
            continue;
        }

        // Get the FontFile2 stream data
        let font_data = match get_stream_raw_data(fontfile2_obj_num, modifier) {
            Some(data) => data,
            None => continue,
        };

        // Decode if compressed
        let font_dict = match find_object_dict(fontfile2_obj_num, modifier) {
            Some(d) => d,
            None => continue,
        };
        let decoded_font = match crate::stream::decode_stream(&font_data, &font_dict) {
            Ok(d) => d,
            Err(_) => continue,
        };

        let glyph_ids = fonts
            .iter()
            .try_fold(BTreeSet::new(), |mut ids, &font_obj_num| {
                let char_codes = &font_char_codes[&font_obj_num];
                ids.extend(if is_cid_font(font_obj_num, modifier) {
                    cid_font_glyph_ids(font_obj_num, char_codes, modifier)?
                } else {
                    simple_font_glyph_ids(font_obj_num, char_codes, &decoded_font, modifier)?
                });
                Some(ids)
            });
        let glyph_ids: Vec<u16> = match glyph_ids {
            Some(ids) => ids.into_iter().collect(),
            None => continue,
        };

        // Subset the font
        let subset_result = match subset_font(&decoded_font, &glyph_ids) {
            Some(r) => r,
            None => continue, // CFF, invalid font, etc. — keep original
        };

        // Only replace if subset is smaller
        if subset_result.data.len() >= decoded_font.len() {
            continue;
        }

        // Re-encode with FlateDecode
        let compressed = match encode_flate_best(&subset_result.data) {
            Ok(c) if c.len() < font_data.len() => c,
            _ => continue,
        };

        // Replace the FontFile2 stream
        let mut new_dict = font_dict;
        new_dict.remove(b"DecodeParms");
        new_dict.insert(
            b"Length".to_vec(),
            PdfObject::Integer(compressed.len() as i64),
        );
        new_dict.insert(
            b"Length1".to_vec(),
            PdfObject::Integer(subset_result.data.len() as i64),
        );
        new_dict.insert(b"Filter".to_vec(), PdfObject::Name(b"FlateDecode".to_vec()));

        modifier.set_object(
            fontfile2_obj_num,
            PdfObject::Stream {
                dict: new_dict,
                data: compressed,
            },
        );

        stats.fonts_subsetted += 1;
    }
}

/// The fonts that reach one FontFile2 stream.
#[derive(Default)]
struct ProgramUsers {
    fonts: BTreeSet<u32>,
    /// `fonts` plus every object walked through between them and the stream.
    chain: HashSet<u32>,
}

/// Extract font resource name → font obj_num mapping from a Page dict.
fn extract_font_map(page_dict: &PdfDict, modifier: &DocumentModifier) -> HashMap<Vec<u8>, u32> {
    let mut map = HashMap::new();

    let resources = match page_dict.get(b"Resources") {
        Some(PdfObject::Dict(d)) => d.clone(),
        Some(PdfObject::Reference(r)) => match find_object_dict(r.obj_num, modifier) {
            Some(d) => d,
            None => return map,
        },
        _ => return map,
    };

    let font_dict = match resources.get(b"Font") {
        Some(PdfObject::Dict(d)) => d.clone(),
        Some(PdfObject::Reference(r)) => match find_object_dict(r.obj_num, modifier) {
            Some(d) => d,
            None => return map,
        },
        _ => return map,
    };

    for (name, value) in font_dict.iter() {
        if let PdfObject::Reference(r) = value {
            map.insert(name.clone(), r.obj_num);
        }
    }

    map
}

/// Extract character codes from a string operand, handling both 1-byte (simple)
/// and 2-byte (CID) encodings based on the font type.
fn extract_char_codes(
    string_data: &[u8],
    font_obj_num: u32,
    modifier: &DocumentModifier,
    codes: &mut HashSet<u16>,
) {
    let is_cid = is_cid_font(font_obj_num, modifier);

    if is_cid && string_data.len() >= 2 {
        // CID fonts use 2-byte big-endian character codes
        for chunk in string_data.chunks(2) {
            if chunk.len() == 2 {
                let cid = ((chunk[0] as u16) << 8) | (chunk[1] as u16);
                codes.insert(cid);
            } else {
                // Odd byte at end — treat as single byte
                codes.insert(chunk[0] as u16);
            }
        }
    } else {
        // Simple fonts use 1-byte character codes
        for &byte in string_data {
            codes.insert(byte as u16);
        }
    }
}

/// Glyph IDs a viewer may draw for `codes` in a simple TrueType font: the
/// union of every candidate `font::truetype_glyph_candidates` gives for each
/// code, so the kept set does not depend on which path a viewer takes.
/// Returns `None` when, in a non-symbolic font, a used code's `/Differences`
/// name is found by neither `post` nor the Unicode the Adobe Glyph List gives it.
fn simple_font_glyph_ids(
    font_obj_num: u32,
    codes: &HashSet<u16>,
    font_program: &[u8],
    modifier: &DocumentModifier,
) -> Option<Vec<u16>> {
    let face = ttf_parser::Face::parse(font_program, 0).ok()?;
    let font_dict =
        crate::font::resolve_font_entries(&find_object_dict(font_obj_num, modifier)?, |r| {
            modifier.find_referenced(r).cloned()
        });
    let encoding = match font_dict.get(b"Encoding") {
        None => None,
        Some(PdfObject::Name(_) | PdfObject::Dict(_)) => {
            Some(crate::font::parse_font_info(&font_dict).encoding)
        }
        Some(_) => return None,
    };
    let differences = crate::font::parse_font_info(&font_dict).differences;

    let flags = match font_dict.get(b"FontDescriptor") {
        Some(PdfObject::Reference(r)) => {
            find_object_dict(r.obj_num, modifier).and_then(|fd| fd.get_i64(b"Flags"))
        }
        Some(PdfObject::Dict(fd)) => fd.get_i64(b"Flags"),
        _ => None,
    };
    let symbolic = flags.unwrap_or(0) & 4 != 0;

    let mut gids: BTreeSet<u16> = BTreeSet::new();
    for &code in codes {
        let byte = u8::try_from(code).ok()?;
        // A symbolic font's glyph is chosen by code, so only a non-symbolic
        // font's /Differences name has to resolve.
        if !symbolic && let Some((_, name)) = differences.iter().rev().find(|(c, _)| *c == byte) {
            let by_post = std::str::from_utf8(name)
                .ok()
                .and_then(|n| face.glyph_index_by_name(n));
            let by_unicode = crate::font::glyph_name_to_unicode(name)
                .filter(|u| u.chars().count() == 1)
                .and_then(|u| u.chars().next())
                .and_then(|c| face.glyph_index(c));
            if by_post.is_none() && by_unicode.is_none() {
                return None;
            }
        }
        gids.extend(
            crate::font::truetype_glyph_candidates(&face, byte, encoding, &differences, symbolic)
                .into_iter()
                .map(|g| g.0),
        );
    }

    Some(gids.into_iter().collect())
}

/// Glyph IDs for `cids` in an `Identity-H`/`Identity-V` Type0 font, through the
/// descendant's `/CIDToGIDMap` (absent or `/Identity` means CID = GID).
/// Returns `None` for any other encoding, or a map that cannot be read.
fn cid_font_glyph_ids(
    font_obj_num: u32,
    cids: &HashSet<u16>,
    modifier: &DocumentModifier,
) -> Option<Vec<u16>> {
    let font_dict = find_object_dict(font_obj_num, modifier)?;
    match font_dict.get_name(b"Encoding") {
        Some(b"Identity-H") | Some(b"Identity-V") => {}
        _ => return None,
    }
    let cid_font_obj_num = match font_dict.get(b"DescendantFonts") {
        Some(PdfObject::Array(arr)) => match arr.first() {
            Some(PdfObject::Reference(r)) => r.obj_num,
            _ => return None,
        },
        _ => return None,
    };
    let cid_font_dict = find_object_dict(cid_font_obj_num, modifier)?;

    match cid_font_dict.get(b"CIDToGIDMap") {
        None => Some(cids.iter().copied().collect()),
        Some(PdfObject::Name(name)) if name == b"Identity" => Some(cids.iter().copied().collect()),
        Some(PdfObject::Reference(r)) => {
            let map = decoded_stream(modifier.find_referenced(r)?, modifier)?;
            Some(
                cids.iter()
                    .map(|&cid| {
                        let offset = cid as usize * 2;
                        match map.get(offset..offset + 2) {
                            Some(b) => u16::from_be_bytes([b[0], b[1]]),
                            None => 0,
                        }
                    })
                    .collect(),
            )
        }
        Some(_) => None,
    }
}

/// Fonts among `candidates` that are referenced from anything other than a
/// page's own `/Resources` — a form XObject, an annotation appearance, the
/// `/Resources` a page inherits from the page tree, the AcroForm `/DR`.
///
/// The objects allowed to hold a page-owned font reference are the page itself
/// (inline `/Resources` and `/Font`), the page's indirect `/Resources`, and its
/// indirect `/Font` dictionary — each referenced only by pages (or, for a
/// `/Font` dictionary, by such `/Resources`).
fn fonts_reachable_outside_page_resources(
    candidates: &HashSet<u32>,
    referrers: &HashMap<u32, Vec<u32>>,
    modifier: &mut DocumentModifier,
) -> HashSet<u32> {
    let mut page_dicts: Vec<(u32, PdfDict)> = Vec::new();
    for (obj_num, obj) in modifier.writer().objects.iter() {
        if let PdfObject::Dict(d) = obj
            && d.get_name(b"Type") == Some(b"Page")
        {
            page_dicts.push((*obj_num, d.clone()));
        }
    }
    let pages: HashSet<u32> = page_dicts.iter().map(|(n, _)| *n).collect();
    let referenced_only_by = |obj_num: u32, allowed: &HashSet<u32>| {
        referrers
            .get(&obj_num)
            .is_some_and(|refs| refs.iter().all(|r| allowed.contains(r)))
    };

    let mut resources_objs: HashSet<u32> = HashSet::new();
    let mut font_dict_objs: HashSet<u32> = HashSet::new();
    let mut holders: HashSet<u32> = HashSet::new();
    for (page_num, page) in &page_dicts {
        let (resources, resources_holder) = match page.get(b"Resources") {
            Some(PdfObject::Dict(d)) => (d.clone(), *page_num),
            Some(PdfObject::Reference(r)) => match find_object_dict(r.obj_num, modifier) {
                Some(d) => {
                    resources_objs.insert(r.obj_num);
                    (d, r.obj_num)
                }
                None => continue,
            },
            _ => continue,
        };
        match resources.get(b"Font") {
            Some(PdfObject::Dict(_)) => {
                holders.insert(resources_holder);
            }
            Some(PdfObject::Reference(r)) => {
                font_dict_objs.insert(r.obj_num);
            }
            _ => {}
        }
    }
    let valid_resources: HashSet<u32> = resources_objs
        .into_iter()
        .filter(|&r| referenced_only_by(r, &pages))
        .collect();
    holders.retain(|h| pages.contains(h) || valid_resources.contains(h));
    let font_dict_referrers: HashSet<u32> = pages.union(&valid_resources).copied().collect();
    holders.extend(
        font_dict_objs
            .into_iter()
            .filter(|&f| referenced_only_by(f, &font_dict_referrers)),
    );

    candidates
        .iter()
        .copied()
        .filter(|&font| !referenced_only_by(font, &holders))
        .collect()
}

fn reachable_from_resources(pages: &[&PdfDict], modifier: &mut DocumentModifier) -> HashSet<u32> {
    if pages.is_empty() {
        return HashSet::new();
    }
    let objects: HashMap<u32, &PdfObject> = modifier
        .writer()
        .objects
        .iter()
        .map(|(num, obj)| (*num, obj))
        .collect();
    let mut pending = Vec::new();
    let mut ancestors = HashSet::new();
    for &page in pages {
        let mut node = page;
        loop {
            if let Some(resources) = node.get(b"Resources") {
                collect_reference_targets(resources, &mut pending);
                break;
            }
            let parent = node.get_ref(b"Parent").map(|r| r.obj_num);
            let Some(parent) = parent.filter(|&parent| ancestors.insert(parent)) else {
                break;
            };
            let Some(PdfObject::Dict(dict)) = objects.get(&parent) else {
                break;
            };
            node = dict;
        }
    }

    let mut reached = HashSet::new();
    while let Some(obj_num) = pending.pop() {
        if reached.insert(obj_num)
            && let Some(obj) = objects.get(&obj_num)
        {
            collect_reference_targets(obj, &mut pending);
        }
    }
    reached
}

/// Object number → object numbers of the objects that reference it.
fn object_referrers(modifier: &mut DocumentModifier) -> HashMap<u32, Vec<u32>> {
    let mut referrers: HashMap<u32, Vec<u32>> = HashMap::new();
    for (obj_num, obj) in modifier.writer().objects.iter() {
        let mut refs = Vec::new();
        collect_reference_targets(obj, &mut refs);
        for target in refs {
            referrers.entry(target).or_default().push(*obj_num);
        }
    }
    referrers
}

/// Object numbers of every indirect reference inside `obj`.
fn collect_reference_targets(obj: &PdfObject, out: &mut Vec<u32>) {
    match obj {
        PdfObject::Reference(r) => out.push(r.obj_num),
        PdfObject::Array(arr) => arr.iter().for_each(|o| collect_reference_targets(o, out)),
        PdfObject::Dict(d) => d
            .iter()
            .for_each(|(_, o)| collect_reference_targets(o, out)),
        PdfObject::Stream { dict, .. } => dict
            .iter()
            .for_each(|(_, o)| collect_reference_targets(o, out)),
        _ => {}
    }
}

/// Check if a font object is a CID font (Type0 composite font).
fn is_cid_font(font_obj_num: u32, modifier: &DocumentModifier) -> bool {
    if let Some(dict) = find_object_dict(font_obj_num, modifier) {
        dict.get_name(b"Subtype") == Some(b"Type0")
    } else {
        false
    }
}

/// Find FontFile2 obj_num by walking Font → FontDescriptor → FontFile2, with
/// the objects walked through between the font and the stream (the descendant
/// CIDFont, the FontDescriptor).
fn find_fontfile2(font_obj_num: u32, modifier: &DocumentModifier) -> Option<(u32, Vec<u32>)> {
    let font_dict = find_object_dict(font_obj_num, modifier)?;

    let subtype = font_dict.get_name(b"Subtype")?;

    match subtype {
        b"TrueType" => {
            // Simple TrueType: Font → FontDescriptor → FontFile2
            let fd_obj_num = match font_dict.get(b"FontDescriptor") {
                Some(PdfObject::Reference(r)) => r.obj_num,
                _ => return None,
            };
            let fd_dict = find_object_dict(fd_obj_num, modifier)?;
            match fd_dict.get(b"FontFile2") {
                Some(PdfObject::Reference(r)) => Some((r.obj_num, vec![fd_obj_num])),
                _ => None,
            }
        }
        b"Type0" => {
            // CID font: Type0 → DescendantFonts[0] → FontDescriptor → FontFile2
            let descendants = match font_dict.get(b"DescendantFonts") {
                Some(PdfObject::Array(arr)) => arr.clone(),
                _ => return None,
            };
            let cid_font_ref = match descendants.first() {
                Some(PdfObject::Reference(r)) => r.obj_num,
                _ => return None,
            };
            let cid_font_dict = find_object_dict(cid_font_ref, modifier)?;

            // Must be CIDFontType2 (TrueType-based CID font)
            if cid_font_dict.get_name(b"Subtype") != Some(b"CIDFontType2") {
                return None;
            }

            let fd_obj_num = match cid_font_dict.get(b"FontDescriptor") {
                Some(PdfObject::Reference(r)) => r.obj_num,
                _ => return None,
            };
            let fd_dict = find_object_dict(fd_obj_num, modifier)?;
            match fd_dict.get(b"FontFile2") {
                Some(PdfObject::Reference(r)) => Some((r.obj_num, vec![cid_font_ref, fd_obj_num])),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Find an object by obj_num and return its dict (if it is a Dict or Stream).
fn find_object_dict(obj_num: u32, modifier: &DocumentModifier) -> Option<PdfDict> {
    let obj = modifier.find_object_pub(obj_num)?;
    match obj {
        PdfObject::Dict(d) => Some(d.clone()),
        PdfObject::Stream { dict, .. } => Some(dict.clone()),
        _ => None,
    }
}

/// Get raw (encoded) stream data for an object.
fn get_stream_raw_data(obj_num: u32, modifier: &DocumentModifier) -> Option<Vec<u8>> {
    let obj = modifier.find_object_pub(obj_num)?;
    match obj {
        PdfObject::Stream { data, .. } => Some(data.clone()),
        _ => None,
    }
}

/// Get decoded stream data for an object (handles FlateDecode etc).
fn get_stream_decoded_data(obj_num: u32, modifier: &DocumentModifier) -> Option<Vec<u8>> {
    decoded_stream(modifier.find_object_pub(obj_num)?, modifier)
}

fn decoded_stream(obj: &PdfObject, modifier: &DocumentModifier) -> Option<Vec<u8>> {
    match obj {
        PdfObject::Stream { dict, data } => decode_following_references(dict, data, modifier).ok(),
        _ => None,
    }
}

fn decode_following_references(
    dict: &PdfDict,
    data: &[u8],
    modifier: &DocumentModifier,
) -> Result<Vec<u8>> {
    let not_followed = || JustPdfError::StreamDecode {
        filter: "compress".into(),
        detail: "a reference in /Filter or /DecodeParms leads to another".into(),
    };
    let dict = with_direct_filters(dict, |r| match &*load_object(r, modifier)? {
        PdfObject::Reference(_) => Err(not_followed()),
        value => Ok(value.clone()),
    })?;
    let mut left = Vec::new();
    for entry in [&b"Filter"[..], b"DecodeParms"].map(|key| dict.get(key)) {
        entry
            .into_iter()
            .for_each(|entry| collect_reference_targets(entry, &mut left));
    }
    if !left.is_empty() {
        return Err(not_followed());
    }
    crate::stream::decode_stream(data, &dict)
}

fn load_object<'a>(r: &IndirectRef, modifier: &'a DocumentModifier) -> Result<Cow<'a, PdfObject>> {
    if let Some(obj) = modifier.find_referenced(r) {
        return Ok(Cow::Borrowed(obj));
    }
    let unreadable = modifier.unreadable_objects();
    match unreadable.binary_search_by_key(&r.obj_num, |object| object.obj_num) {
        Ok(_) => Err(JustPdfError::ObjectNotFound {
            obj_num: r.obj_num,
            gen_num: r.gen_num,
        }),
        Err(_) => Ok(Cow::Owned(PdfObject::Null)),
    }
}

fn page_dicts(modifier: &mut DocumentModifier) -> BTreeMap<u32, PdfDict> {
    let objects = &modifier.writer().objects;
    let pages = objects.iter().filter_map(|(obj_num, obj)| match obj {
        PdfObject::Dict(dict) if dict.get_name(b"Type") == Some(b"Page") => {
            Some((*obj_num, dict.clone()))
        }
        _ => None,
    });
    pages.collect()
}

fn page_content(page: &PdfDict, modifier: &DocumentModifier) -> Option<PageContent> {
    read_page_content(
        page.get(b"Contents"),
        |r| load_object(r, modifier),
        |dict, data| decode_following_references(dict, data, modifier),
    )
    .ok()
    .filter(|content| !content.skipped_an_entry)
}

fn page_ops(page: &PdfDict, modifier: &DocumentModifier) -> Option<Vec<ContentOp>> {
    parse_content_stream(&page_content(page, modifier)?.bytes).ok()
}

type UsedNames = BTreeMap<&'static [u8], HashSet<Vec<u8>>>;

#[derive(Default)]
struct DictUses<N> {
    references: usize,
    names: N,
}

fn remove_unused_resources(modifier: &mut DocumentModifier, stats: &mut CompressStats) {
    let referrers = object_referrers(modifier);
    let every_use_is_known = |obj_num: u32, known_references: usize| {
        referrers
            .get(&obj_num)
            .is_some_and(|refs| refs.len() == known_references)
    };

    let mut pages: Vec<(u32, PdfDict)> = Vec::new();
    for (obj_num, obj) in modifier.writer().objects.iter() {
        if let PdfObject::Dict(dict) = obj
            && dict.get_name(b"Type") == Some(b"Page")
        {
            pages.push((*obj_num, dict.clone()));
        }
    }

    let mut resources_objs: BTreeMap<u32, DictUses<UsedNames>> = BTreeMap::new();
    let mut subdict_objs: BTreeMap<u32, DictUses<HashSet<Vec<u8>>>> = BTreeMap::new();

    for (page_obj_num, mut page) in pages {
        let Some(used) = page_used_names(&page, modifier) else {
            continue;
        };
        match page.get(b"Resources") {
            Some(PdfObject::Dict(resources)) => {
                let mut resources = resources.clone();
                let removed = prune_resources(&mut resources, &used, &mut subdict_objs);
                if removed > 0 {
                    stats.unused_resources_removed += removed;
                    page.insert(b"Resources".to_vec(), PdfObject::Dict(resources));
                    modifier.set_object(page_obj_num, PdfObject::Dict(page));
                }
            }
            Some(PdfObject::Reference(r)) => {
                let uses = resources_objs.entry(r.obj_num).or_default();
                uses.references += 1;
                for (key, names) in used {
                    uses.names.entry(key).or_default().extend(names);
                }
            }
            _ => {}
        }
    }

    for (obj_num, uses) in resources_objs {
        if every_use_is_known(obj_num, uses.references) {
            stats.unused_resources_removed += prune_object(modifier, obj_num, |resources| {
                prune_resources(resources, &uses.names, &mut subdict_objs)
            });
        }
    }

    for (obj_num, uses) in subdict_objs {
        if every_use_is_known(obj_num, uses.references) {
            stats.unused_resources_removed += prune_object(modifier, obj_num, |subdict| {
                remove_unused_names(subdict, &uses.names)
            });
        }
    }
}

fn prune_object(
    modifier: &mut DocumentModifier,
    obj_num: u32,
    prune: impl FnOnce(&mut PdfDict) -> usize,
) -> usize {
    let Some(PdfObject::Dict(mut dict)) = modifier.find_object_pub(obj_num).cloned() else {
        return 0;
    };
    let removed = prune(&mut dict);
    if removed > 0 {
        modifier.set_object(obj_num, PdfObject::Dict(dict));
    }
    removed
}

fn page_used_names(page: &PdfDict, modifier: &DocumentModifier) -> Option<UsedNames> {
    let xobjects = extract_xobject_map(page, modifier);
    let mut used: UsedNames = [&b"Font"[..], b"XObject", b"ExtGState"]
        .map(|key| (key, HashSet::new()))
        .into();
    let mut forms: Vec<u32> = Vec::new();
    let mut ops = page_ops(page, modifier)?;
    loop {
        for op in ops {
            let key: &[u8] = match op.operator.as_slice() {
                b"Tf" => b"Font",
                b"Do" => b"XObject",
                b"gs" => b"ExtGState",
                _ => continue,
            };
            let Some(name) = op.operands.first().and_then(|o| o.as_name()) else {
                continue;
            };
            let first_use = used.entry(key).or_default().insert(name.to_vec());
            if first_use
                && key == b"XObject"
                && let Some(&obj_num) = xobjects.get(name)
                && let Some(PdfObject::Stream { dict, .. }) = modifier.find_object_pub(obj_num)
                && dict.get_name(b"Subtype") == Some(b"Form")
            {
                forms.push(obj_num);
            }
        }
        let Some(form) = forms.pop() else {
            return Some(used);
        };
        ops = parse_content_stream(&get_stream_decoded_data(form, modifier)?).ok()?;
    }
}

fn prune_resources(
    resources: &mut PdfDict,
    used: &UsedNames,
    subdict_objs: &mut BTreeMap<u32, DictUses<HashSet<Vec<u8>>>>,
) -> usize {
    let mut removed = 0;
    for (&key, names) in used {
        match resources.get(key) {
            Some(PdfObject::Dict(subdict)) => {
                let mut subdict = subdict.clone();
                removed += remove_unused_names(&mut subdict, names);
                resources.insert(key.to_vec(), PdfObject::Dict(subdict));
            }
            Some(PdfObject::Reference(r)) => {
                let uses = subdict_objs.entry(r.obj_num).or_default();
                uses.references += 1;
                uses.names.extend(names.iter().cloned());
            }
            _ => {}
        }
    }
    removed
}

fn remove_unused_names(subdict: &mut PdfDict, used: &HashSet<Vec<u8>>) -> usize {
    let unused: Vec<Vec<u8>> = subdict
        .keys()
        .filter(|name| !used.contains(*name))
        .cloned()
        .collect();
    for name in &unused {
        subdict.remove(name);
    }
    unused.len()
}

/// Deduplicate streams whose dictionary (without `/Length`) and data are both
/// equal ([`merge_duplicates`]): keeps the first of each and rewrites
/// references to it.
fn dedup_streams(modifier: &mut DocumentModifier, stats: &mut CompressStats) {
    let writer = modifier.writer();
    stats.duplicates_removed =
        merge_duplicates(&mut writer.objects, Some(&writer.generations), |obj| {
            matches!(obj, PdfObject::Stream { .. })
        });
}

/// Check if a stream dict has exactly one FlateDecode filter.
fn is_single_flate(dict: &PdfDict) -> bool {
    match dict.get(b"Filter") {
        Some(PdfObject::Name(name)) => name == b"FlateDecode" || name == b"Fl",
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::object::IndirectRef;
    use crate::writer::document::DocumentBuilder;
    use crate::writer::page::PageBuilder;

    /// Create a simple text-only PDF for testing.
    fn create_text_pdf(num_pages: usize) -> Vec<u8> {
        let mut doc = DocumentBuilder::new();
        let font = doc.add_standard_font("Helvetica");

        for i in 0..num_pages {
            let mut page = PageBuilder::new(612.0, 792.0);
            page.begin_text();
            page.set_font(&font, 12.0);
            page.move_to(72.0, 720.0);
            page.show_text(&format!("Test page {}", i + 1));
            page.end_text();
            doc.add_page(page);
        }

        doc.build().unwrap()
    }

    #[test]
    fn test_compress_reports_the_objects_it_could_not_read() {
        let doc = PdfDocument::from_bytes(create_text_pdf(1)).unwrap();
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        let probe = modifier.add_object(PdfObject::String(b"probe".to_vec()));
        let healthy = modifier.build().unwrap();
        let mut broken = healthy.clone();
        let header = format!("\n{} 0 obj", probe.obj_num);
        let at = broken
            .windows(header.len())
            .position(|w| w == header.as_bytes())
            .unwrap();
        broken[at + 1..at + header.len()].fill(b'x');

        for (pdf, listed) in [(&healthy, vec![]), (&broken, vec![probe.obj_num])] {
            let (_, stats) = compress_pdf(pdf, &CompressOptions::preset_low()).unwrap();
            let numbers: Vec<u32> = stats.unreadable_objects.iter().map(|o| o.obj_num).collect();
            assert_eq!(numbers, listed);
        }
    }

    /// Create a minimal JPEG image (red square).
    fn create_test_jpeg(width: u32, height: u32, quality: u8) -> Vec<u8> {
        use ::image::codecs::jpeg::JpegEncoder;
        use std::io::Cursor;

        let mut rgb = vec![0u8; (width * height * 3) as usize];
        for pixel in rgb.chunks_exact_mut(3) {
            pixel[0] = 255; // R
            pixel[1] = 0; // G
            pixel[2] = 0; // B
        }

        let mut buf = Cursor::new(Vec::new());
        let mut enc = JpegEncoder::new_with_quality(&mut buf, quality);
        enc.encode(&rgb, width, height, ::image::ExtendedColorType::Rgb8)
            .unwrap();
        buf.into_inner()
    }

    /// Create a PDF with an embedded JPEG image.
    fn create_pdf_with_jpeg(width: u32, height: u32, quality: u8) -> Vec<u8> {
        let jpeg_data = create_test_jpeg(width, height, quality);

        let mut doc = DocumentBuilder::new();
        let font = doc.add_standard_font("Helvetica");
        let (_img_name, img_ref) =
            crate::writer::document::embed_jpeg(&mut doc, &jpeg_data).unwrap();

        let mut page = PageBuilder::new(612.0, 792.0);
        page.add_image("Im1", img_ref);
        page.begin_text();
        page.set_font(&font, 12.0);
        page.move_to(72.0, 720.0);
        page.show_text("Image test");
        page.end_text();
        page.draw_image("Im1", 72.0, 400.0, width as f64, height as f64);
        doc.add_page(page);

        doc.build().unwrap()
    }

    #[test]
    fn test_analyze_text_pdf() {
        let pdf = create_text_pdf(3);
        let result = analyze_pdf(&pdf).unwrap();
        assert_eq!(result.pages, 3);
        assert_eq!(result.images, 0);
        assert!(!result.is_encrypted);
    }

    #[test]
    fn test_analyze_pdf_with_image() {
        let pdf = create_pdf_with_jpeg(100, 100, 95);
        let result = analyze_pdf(&pdf).unwrap();
        assert_eq!(result.pages, 1);
        assert_eq!(result.images, 1);
        assert!(result.total_image_bytes > 0);
    }

    #[test]
    fn test_compress_low_text_only() {
        let pdf = create_text_pdf(2);
        let original_size = pdf.len();

        let (compressed, stats) = compress_pdf(&pdf, &CompressOptions::preset_low()).unwrap();

        assert!(!compressed.is_empty());
        assert_eq!(stats.original_size, original_size);
        assert_eq!(stats.images_found, 0);
        // Output should be valid PDF
        assert!(compressed.starts_with(b"%PDF"));
    }

    #[test]
    fn test_compress_medium_with_image() {
        // 1000×1000 keeps the JPEG stream above preset_medium's
        // skip_below_bytes (10_000) so re-encoding is exercised.
        let pdf = create_pdf_with_jpeg(1000, 1000, 95);
        let original_size = pdf.len();

        let (compressed, stats) = compress_pdf(&pdf, &CompressOptions::preset_medium()).unwrap();

        assert!(compressed.starts_with(b"%PDF"));
        assert_eq!(stats.original_size, original_size);
        assert!(stats.images_found >= 1);
        // medium preset must re-encode the image (q95 source → q75 target)
        assert!(
            stats.images_recompressed > 0,
            "expected medium preset to re-encode the image"
        );
        assert!(stats.compressed_size < original_size);
    }

    #[test]
    fn test_compress_high_downscale() {
        // Large image that should be downscaled at 150 DPI
        let pdf = create_pdf_with_jpeg(2000, 2000, 95);
        let original_size = pdf.len();

        let (compressed, stats) = compress_pdf(&pdf, &CompressOptions::preset_high()).unwrap();

        assert!(compressed.starts_with(b"%PDF"));
        assert_eq!(stats.original_size, original_size);
        // high preset must re-encode (and likely downscale) the large image
        assert!(
            stats.images_recompressed > 0,
            "expected high preset to re-encode the large image"
        );
        assert!(stats.compressed_size < original_size);
    }

    #[test]
    fn test_compress_extreme() {
        // 1000×1000 keeps the JPEG stream above preset_extreme's
        // skip_below_bytes (2_000) and provides headroom for compression.
        let pdf = create_pdf_with_jpeg(1000, 1000, 95);
        let original_size = pdf.len();

        let (compressed, stats) = compress_pdf(&pdf, &CompressOptions::preset_extreme()).unwrap();

        assert!(compressed.starts_with(b"%PDF"));
        // extreme preset must re-encode the image
        assert!(
            stats.images_recompressed > 0,
            "expected extreme preset to re-encode the image"
        );
        // External baseline: compressed bytes must be smaller than input bytes
        assert!(
            compressed.len() < original_size,
            "compressed {} should be smaller than input {}",
            compressed.len(),
            original_size,
        );
        // Internal stat consistency
        assert!(stats.compressed_size < stats.original_size);
    }

    #[test]
    fn test_compress_roundtrip_valid() {
        let pdf = create_pdf_with_jpeg(100, 100, 90);

        let (compressed, _) = compress_pdf(&pdf, &CompressOptions::preset_medium()).unwrap();

        // Re-parse the compressed PDF to ensure it's valid
        let reparsed = PdfDocument::from_bytes(compressed).unwrap();
        let pages = crate::page::collect_pages(&reparsed).unwrap();
        assert_eq!(pages.len(), 1);
    }

    #[test]
    fn test_compress_skip_small_image() {
        let pdf = create_pdf_with_jpeg(10, 10, 95); // tiny image

        let mut options = CompressOptions::preset_medium();
        options.skip_below_bytes = 100_000; // very high threshold

        let (_, stats) = compress_pdf(&pdf, &options).unwrap();
        assert_eq!(stats.images_recompressed, 0);
        assert!(stats.images_skipped > 0);
    }

    #[test]
    fn test_preset_from_name() {
        assert!(CompressOptions::from_preset("low").is_some());
        assert!(CompressOptions::from_preset("medium").is_some());
        assert!(CompressOptions::from_preset("high").is_some());
        assert!(CompressOptions::from_preset("extreme").is_some());
        assert!(CompressOptions::from_preset("invalid").is_none());
    }

    #[test]
    fn test_safety_no_replace_if_larger() {
        // Very small image at low quality — re-encoding might make it larger
        let pdf = create_pdf_with_jpeg(4, 4, 10);

        let (_, stats) = compress_pdf(&pdf, &CompressOptions::preset_medium()).unwrap();

        // Either recompressed (if smaller) or skipped (if larger) — no panic
        assert!(
            stats.images_recompressed + stats.images_skipped
                >= stats.images_found.saturating_sub(0)
        );
    }

    #[test]
    fn test_encode_jpeg_rgb() {
        let rgb = vec![128u8; 30 * 30 * 3];
        let result = encode_jpeg_rgb(&rgb, 30, 30, 75);
        assert!(result.is_ok());
        let bytes = result.unwrap();
        // JPEG starts with FFD8
        assert_eq!(&bytes[0..2], &[0xFF, 0xD8]);
    }

    #[test]
    fn test_compute_target_dimensions_no_limit() {
        let decoded = image::DecodedImage {
            width: 1000,
            height: 500,
            components: 3,
            bpc: 8,
            data: vec![],
            source_format: image::ImageFormat::Raw,
            color_space: crate::color::ColorSpace::DeviceRGB,
            decode: None,
            soft_mask: None,
        };
        let (w, h, scaled) = compute_target_dimensions(&decoded, None);
        assert_eq!((w, h), (1000, 500));
        assert!(!scaled);
    }

    #[test]
    fn test_compute_target_dimensions_with_limit() {
        let decoded = image::DecodedImage {
            width: 4000,
            height: 3000,
            components: 3,
            bpc: 8,
            data: vec![],
            source_format: image::ImageFormat::Raw,
            color_space: crate::color::ColorSpace::DeviceRGB,
            decode: None,
            soft_mask: None,
        };
        // At 150 DPI max, max pixels = 150 * 14 = 2100
        let (w, h, scaled) = compute_target_dimensions(&decoded, Some(150.0));
        assert!(scaled);
        assert!(w <= 2100);
        assert!(h <= 2100);
    }

    // ── Phase B: Flate recompression tests ──────────────────────────

    /// Create a text PDF (~1000 chars per page) whose FlateDecode streams are
    /// stored at compression level 1, with no DecodeParms and no images.
    /// Returns the PDF and the number of streams stored at level 1.
    fn create_fast_flate_text_pdf(num_pages: usize) -> (Vec<u8>, usize) {
        use std::io::Write;

        let mut doc = DocumentBuilder::new();
        let font = doc.add_standard_font("Helvetica");
        for i in 0..num_pages {
            let mut page = PageBuilder::new(612.0, 792.0);
            page.begin_text();
            page.set_font(&font, 12.0);
            page.move_to(72.0, 720.0);
            page.show_text(&format!("Test page {} lorem ipsum dolor sit amet. ", i + 1).repeat(25));
            page.end_text();
            doc.add_page(page);
        }

        let parsed = PdfDocument::from_bytes(doc.build().unwrap()).unwrap();
        let mut modifier = DocumentModifier::from_document(&parsed).unwrap();
        let flate_streams: Vec<(u32, PdfDict, Vec<u8>)> = modifier
            .writer()
            .objects
            .iter()
            .filter_map(|(obj_num, obj)| match obj {
                PdfObject::Stream { dict, data }
                    if dict.get(b"Filter") == Some(&PdfObject::Name(b"FlateDecode".to_vec())) =>
                {
                    Some((*obj_num, dict.clone(), data.clone()))
                }
                _ => None,
            })
            .collect();
        assert!(
            !flate_streams.is_empty(),
            "fixture must contain FlateDecode streams"
        );
        for (_, dict, _) in &flate_streams {
            assert!(
                dict.get(b"DecodeParms").is_none(),
                "fixture stream has DecodeParms"
            );
            assert_ne!(
                dict.get(b"Subtype"),
                Some(&PdfObject::Name(b"Image".to_vec())),
                "fixture stream is an image"
            );
        }
        let fast_count = flate_streams.len();

        for (obj_num, dict, data) in flate_streams {
            let decoded = crate::stream::decode_stream(&data, &dict).unwrap();
            let mut encoder =
                flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
            encoder.write_all(&decoded).unwrap();
            let fast = encoder.finish().unwrap();
            modifier.set_object(obj_num, PdfObject::Stream { dict, data: fast });
        }
        (modifier.build().unwrap(), fast_count)
    }

    /// B-T1: FlateDecode streams recompressed at best level → output ≤ original.
    #[test]
    fn test_recompress_flate_output_not_larger() {
        let (pdf, fast_count) = create_fast_flate_text_pdf(5);
        let original_size = pdf.len();

        let (compressed, stats) = compress_pdf(&pdf, &CompressOptions::preset_low()).unwrap();

        // Output must be valid and no larger than original
        assert!(compressed.starts_with(b"%PDF"));
        assert!(compressed.len() <= original_size);
        assert!(
            stats.streams_recompressed > 0,
            "expected at least one stream recompression"
        );
        assert_eq!(
            stats.streams_recompressed, fast_count,
            "every level-1 stream should be recompressed"
        );
    }

    /// B-T2: Recompression roundtrip — decoded content identical after recompression.
    #[test]
    fn test_recompress_flate_roundtrip_identical() {
        let (pdf, fast_count) = create_fast_flate_text_pdf(3);

        let (compressed, stats) = compress_pdf(&pdf, &CompressOptions::preset_low()).unwrap();
        assert_eq!(
            stats.streams_recompressed, fast_count,
            "the roundtrip must go through a recompressed stream"
        );

        // Re-parse and extract text to verify content is preserved
        let reparsed = PdfDocument::from_bytes(compressed).unwrap();
        let pages = crate::page::collect_pages(&reparsed).unwrap();
        assert_eq!(pages.len(), 3);

        // Extract text from each page and verify it matches
        for (i, page) in pages.iter().enumerate() {
            let text = crate::text::extract_page_text_string(&reparsed, page).unwrap_or_default();
            let expected = format!("Test page {}", i + 1);
            assert!(
                text.contains(&expected),
                "Page {} text should contain '{}', got '{}'",
                i + 1,
                expected,
                text
            );
        }
    }

    /// B-T3: Already best-compressed streams → size change is zero or minimal.
    #[test]
    fn test_recompress_flate_already_best_no_growth() {
        let (pdf, fast_count) = create_fast_flate_text_pdf(3);

        // First pass: recompress to best
        let (pass1, stats1) = compress_pdf(&pdf, &CompressOptions::preset_low()).unwrap();
        let pass1_size = pass1.len();

        // Second pass: recompress again — should not grow
        let (pass2, stats2) = compress_pdf(&pass1, &CompressOptions::preset_low()).unwrap();

        // Allow tiny variance from re-serialization
        let tolerance = (pass1_size as f64 * 0.01) as usize + 10;
        assert!(
            pass2.len() <= pass1_size + tolerance,
            "Second recompression should not increase size significantly: {} > {} + {}",
            pass2.len(),
            pass1_size,
            tolerance,
        );

        // First pass recompresses; second pass finds every stream already at best
        assert_eq!(
            stats1.streams_recompressed, fast_count,
            "first pass must recompress for the second pass to mean anything"
        );
        assert_eq!(
            stats2.streams_recompressed, 0,
            "second pass should recompress nothing (already at best)"
        );
    }

    /// B-T4: Integration — text PDF with FlateDecode streams shows measurable improvement.
    #[test]
    fn test_recompress_flate_text_pdf_improvement() {
        let (pdf, fast_count) = create_fast_flate_text_pdf(20);
        let original_size = pdf.len();

        let (compressed, stats) = compress_pdf(&pdf, &CompressOptions::preset_low()).unwrap();

        assert!(compressed.starts_with(b"%PDF"));
        assert_eq!(stats.original_size, original_size);

        // The compressed output should be valid and re-parseable
        let reparsed = PdfDocument::from_bytes(compressed.clone()).unwrap();
        let pages = crate::page::collect_pages(&reparsed).unwrap();
        assert_eq!(pages.len(), 20);

        // Every content stream is recompressed and the output is smaller
        assert_eq!(
            stats.streams_recompressed, fast_count,
            "expected content streams to be recompressed"
        );
        assert!(
            compressed.len() < original_size,
            "Compressed size {} should be < original size {}",
            compressed.len(),
            original_size,
        );
    }

    // ── Phase C: Stream dedup tests ─────────────────────────────────

    /// Helper: create a PDF with two identical JPEG images embedded separately.
    fn create_pdf_with_duplicate_images(width: u32, height: u32, quality: u8) -> Vec<u8> {
        let jpeg_data = create_test_jpeg(width, height, quality);

        let mut doc = DocumentBuilder::new();
        let font = doc.add_standard_font("Helvetica");

        // Embed the same JPEG data twice — creates two separate stream objects
        let (_name1, img_ref1) = crate::writer::document::embed_jpeg(&mut doc, &jpeg_data).unwrap();
        let (_name2, img_ref2) = crate::writer::document::embed_jpeg(&mut doc, &jpeg_data).unwrap();

        let mut page = PageBuilder::new(612.0, 792.0);
        page.add_image("Im1", img_ref1);
        page.add_image("Im2", img_ref2);
        page.begin_text();
        page.set_font(&font, 12.0);
        page.move_to(72.0, 720.0);
        page.show_text("Duplicate images test");
        page.end_text();
        page.draw_image("Im1", 72.0, 400.0, width as f64, height as f64);
        page.draw_image("Im2", 72.0, 100.0, width as f64, height as f64);
        doc.add_page(page);

        doc.build().unwrap()
    }

    /// C-T1: Two identical images → dedup consolidates to one, references intact.
    #[test]
    fn test_dedup_identical_images() {
        let pdf = create_pdf_with_duplicate_images(100, 100, 90);
        let original_size = pdf.len();

        let (compressed, stats) = compress_pdf(&pdf, &CompressOptions::preset_low()).unwrap();

        assert!(compressed.starts_with(b"%PDF"));
        assert!(
            stats.duplicates_removed >= 1,
            "Should dedup at least 1 duplicate stream, got {}",
            stats.duplicates_removed,
        );
        assert!(
            compressed.len() < original_size,
            "Dedup should reduce size: {} >= {}",
            compressed.len(),
            original_size,
        );
    }

    /// Adds two streams with the same data and the given dictionaries, plus
    /// an array referencing both, and runs `dedup_streams`.
    /// Returns the stats, the two stream numbers and the array's references.
    fn dedup_two_streams(first: PdfDict, second: PdfDict) -> (CompressStats, u32, u32, Vec<u32>) {
        let doc = PdfDocument::from_bytes(create_text_pdf(1)).unwrap();
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        let data = vec![7u8; 16];
        let a = modifier.add_object(PdfObject::Stream {
            dict: first,
            data: data.clone(),
        });
        let b = modifier.add_object(PdfObject::Stream { dict: second, data });
        let holder = modifier.add_object(PdfObject::Array(vec![
            PdfObject::Reference(a.clone()),
            PdfObject::Reference(b.clone()),
        ]));

        let mut stats = CompressStats::default();
        dedup_streams(&mut modifier, &mut stats);

        let refs = match modifier.find_object_pub(holder.obj_num) {
            Some(PdfObject::Array(items)) => items
                .iter()
                .map(|item| match item {
                    PdfObject::Reference(r) => r.obj_num,
                    other => panic!("unexpected item {other:?}"),
                })
                .collect(),
            other => panic!("unexpected holder {other:?}"),
        };
        assert!(modifier.find_object_pub(a.obj_num).is_some());
        let b_kept = modifier.find_object_pub(b.obj_num).is_some();
        assert_eq!(b_kept, stats.duplicates_removed == 0);
        (stats, a.obj_num, b.obj_num, refs)
    }

    fn image_dict(width: i64, height: i64) -> PdfDict {
        let mut dict = PdfDict::new();
        dict.insert(b"Width".to_vec(), PdfObject::Integer(width));
        dict.insert(b"Height".to_vec(), PdfObject::Integer(height));
        dict
    }

    /// A duplicate merged into a kept stream of generation 1 → its references
    /// read `N 1 R`, the generation the kept stream is written at.
    #[test]
    fn test_dedup_points_references_at_the_generation_of_the_kept_stream() {
        let doc = PdfDocument::from_bytes(create_text_pdf(1)).unwrap();
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        let stream = PdfObject::Stream {
            dict: image_dict(4, 4),
            data: vec![7u8; 16],
        };
        let kept = modifier.add_object(stream.clone()).obj_num;
        modifier.writer().generations.insert(kept, 1);
        let duplicate = modifier.add_object(stream);
        let holder = modifier.add_object(PdfObject::Array(vec![
            PdfObject::Reference(IndirectRef {
                obj_num: kept,
                gen_num: 1,
            }),
            PdfObject::Reference(duplicate),
        ]));

        let mut stats = CompressStats::default();
        dedup_streams(&mut modifier, &mut stats);

        assert_eq!(stats.duplicates_removed, 1);
        let kept_ref = PdfObject::Reference(IndirectRef {
            obj_num: kept,
            gen_num: 1,
        });
        assert_eq!(
            modifier.find_object_pub(holder.obj_num),
            Some(&PdfObject::Array(vec![kept_ref.clone(), kept_ref]))
        );
    }

    #[test]
    fn test_dedup_rewrites_only_references_at_the_generation_of_the_duplicate() {
        let doc = PdfDocument::from_bytes(create_text_pdf(1)).unwrap();
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        let at = |obj_num, gen_num| PdfObject::Reference(IndirectRef { obj_num, gen_num });
        let kept = modifier.add_object(stream("<< >>", "equal")).obj_num;
        let duplicate = modifier.add_object(stream("<< >>", "equal")).obj_num;
        modifier.writer().generations.insert(duplicate, 1);
        let holder =
            modifier.add_object(PdfObject::Array(vec![at(duplicate, 1), at(duplicate, 0)]));

        let mut stats = CompressStats::default();
        dedup_streams(&mut modifier, &mut stats);

        assert_eq!(stats.duplicates_removed, 1);
        assert_eq!(
            modifier.find_object_pub(holder.obj_num),
            Some(&PdfObject::Array(vec![at(kept, 0), at(duplicate, 0)]))
        );
    }

    fn text_of_pages(doc: &PdfDocument) -> Vec<String> {
        let pages = crate::page::collect_pages(doc).unwrap();
        let text = |page| crate::text::extract_page_text_string(doc, page).unwrap();
        pages.iter().map(text).collect()
    }

    #[test]
    fn test_dedup_brings_no_reference_of_another_generation_to_life() {
        let page = |contents: &str| format!("/Resources {DIRECT_FONTS} /Contents {contents}");
        let pages = [page("[31 5 R 32 5 R]"), page("31 0 R"), page("32 0 R")];
        let pdf = pdf_with_pages(
            &pages.each_ref().map(|page| (page.as_str(), "")),
            vec![
                (31, stream("<< >>", DRAW_F1)),
                (32, stream("<< >>", DRAW_F1)),
            ],
        );
        let shown = ["", "A", "A"];
        assert_eq!(
            text_of_pages(&PdfDocument::from_bytes(pdf.clone()).unwrap()),
            shown
        );

        let (output, _) = compress_pdf(&pdf, &CompressOptions::preset_low()).unwrap();
        let doc = PdfDocument::from_bytes(output).unwrap();
        let left = [31, 32].map(|n| doc.resolve(reference(n).as_reference().unwrap()).unwrap());
        assert_eq!(left.iter().filter(|obj| obj.is_null()).count(), 1);
        assert_eq!(text_of_pages(&doc), shown);
    }

    #[test]
    fn test_unfiltered_stream_with_decode_parms_decodes_after_compression() {
        let content = format!("{DRAW_F1} {}", "0 0 m ".repeat(50));
        let entries = format!("/Resources {DIRECT_FONTS} /Contents 31 0 R");
        let unfiltered = stream(&format!("<< /DecodeParms {PNG_ROWS} >>"), &content);
        let pdf = pdf_with_pages(&[(entries.as_str(), "")], vec![(31, unfiltered)]);
        assert_eq!(
            text_of_pages(&PdfDocument::from_bytes(pdf.clone()).unwrap()),
            ["A"]
        );

        let (output, _) = compress_pdf(&pdf, &CompressOptions::preset_low()).unwrap();
        let doc = PdfDocument::from_bytes(output).unwrap();
        let PdfObject::Stream { dict, data } =
            doc.resolve(reference(31).as_reference().unwrap()).unwrap()
        else {
            panic!("object 31 is not a stream")
        };
        assert_eq!(dict.get_name(b"Filter"), Some(&b"FlateDecode"[..]));
        assert_eq!(
            crate::stream::decode_stream(&data, &dict).unwrap(),
            content.as_bytes()
        );
        assert_eq!(text_of_pages(&doc), ["A"]);
    }

    /// C-T2: Two streams with equal dictionaries and data → one, references merged.
    #[test]
    fn test_dedup_merges_streams_with_equal_dict_and_data() {
        let (stats, a, _, refs) = dedup_two_streams(image_dict(4, 4), image_dict(4, 4));
        assert_eq!(stats.duplicates_removed, 1);
        assert_eq!(refs, vec![a, a]);
    }

    /// Equal streams whose only difference is which indirect `/Length` they use → one.
    #[test]
    fn test_dedup_ignores_the_length_entry() {
        let doc = PdfDocument::from_bytes(create_text_pdf(1)).unwrap();
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        let mut streams = Vec::new();
        for _ in 0..2 {
            let length = modifier.add_object(PdfObject::Integer(16));
            let mut dict = image_dict(4, 4);
            dict.insert(b"Length".to_vec(), PdfObject::Reference(length));
            streams.push(modifier.add_object(PdfObject::Stream {
                dict,
                data: vec![7u8; 16],
            }));
        }

        let mut stats = CompressStats::default();
        dedup_streams(&mut modifier, &mut stats);

        assert_eq!(stats.duplicates_removed, 1);
        assert!(modifier.find_object_pub(streams[0].obj_num).is_some());
        assert!(modifier.find_object_pub(streams[1].obj_num).is_none());
    }

    /// Two equal images, each with its own equal `/SMask` → one image, one mask.
    #[test]
    fn test_dedup_merges_streams_that_become_equal_after_a_merge() {
        let doc = PdfDocument::from_bytes(create_text_pdf(1)).unwrap();
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        let mut images = Vec::new();
        for _ in 0..2 {
            let mask = modifier.add_object(PdfObject::Stream {
                dict: image_dict(4, 4),
                data: vec![1u8; 16],
            });
            let mut dict = image_dict(4, 4);
            dict.insert(b"SMask".to_vec(), PdfObject::Reference(mask));
            images.push(modifier.add_object(PdfObject::Stream {
                dict,
                data: vec![7u8; 16],
            }));
        }
        let holder = modifier.add_object(PdfObject::Array(
            images.iter().cloned().map(PdfObject::Reference).collect(),
        ));

        let mut stats = CompressStats::default();
        dedup_streams(&mut modifier, &mut stats);

        assert_eq!(stats.duplicates_removed, 2);
        let refs = match modifier.find_object_pub(holder.obj_num) {
            Some(PdfObject::Array(items)) => items.clone(),
            other => panic!("unexpected holder {other:?}"),
        };
        assert_eq!(
            refs,
            vec![
                PdfObject::Reference(images[0].clone()),
                PdfObject::Reference(images[0].clone())
            ]
        );
    }

    /// Same bytes, different dictionary → both kept.
    #[test]
    fn test_dedup_keeps_streams_whose_dicts_differ() {
        let (stats, a, b, refs) = dedup_two_streams(image_dict(4, 4), image_dict(2, 8));
        assert_eq!(stats.duplicates_removed, 0);
        assert_eq!(refs, vec![a, b]);
    }

    /// C-T3: Different streams → no false dedup.
    #[test]
    fn test_dedup_different_streams_no_false_positive() {
        // Create two images with different data
        let jpeg1 = create_test_jpeg(100, 100, 90); // red
        let mut jpeg2_pixels = vec![0u8; 100 * 100 * 3];
        for pixel in jpeg2_pixels.chunks_exact_mut(3) {
            pixel[0] = 0;
            pixel[1] = 0;
            pixel[2] = 255; // blue
        }
        let jpeg2 = {
            use ::image::codecs::jpeg::JpegEncoder;
            use std::io::Cursor;
            let mut buf = Cursor::new(Vec::new());
            let mut enc = JpegEncoder::new_with_quality(&mut buf, 90);
            enc.encode(&jpeg2_pixels, 100, 100, ::image::ExtendedColorType::Rgb8)
                .unwrap();
            buf.into_inner()
        };

        let mut doc = DocumentBuilder::new();
        let font = doc.add_standard_font("Helvetica");
        let (_, ref1) = crate::writer::document::embed_jpeg(&mut doc, &jpeg1).unwrap();
        let (_, ref2) = crate::writer::document::embed_jpeg(&mut doc, &jpeg2).unwrap();

        let mut page = PageBuilder::new(612.0, 792.0);
        #[allow(deprecated)]
        page.add_font(font.resource_name(), "Helvetica");
        page.add_image("Im1", ref1);
        page.add_image("Im2", ref2);
        page.draw_image("Im1", 72.0, 400.0, 100.0, 100.0);
        page.draw_image("Im2", 72.0, 100.0, 100.0, 100.0);
        doc.add_page(page);
        let pdf = doc.build().unwrap();

        let (compressed, stats) = compress_pdf(&pdf, &CompressOptions::preset_low()).unwrap();

        // The two different images must survive in the COMPRESSED output —
        // analyze the result, not the input, so a buggy dedup that merges
        // distinct streams gets caught.
        let analysis = analyze_pdf(&compressed).unwrap();
        assert_eq!(analysis.images, 2);
        assert_eq!(stats.duplicates_removed, 0);
    }

    /// C-T4: Dedup + re-parse → page count and text extraction intact.
    #[test]
    fn test_dedup_roundtrip_valid() {
        let pdf = create_pdf_with_duplicate_images(100, 100, 90);

        let (compressed, _stats) = compress_pdf(&pdf, &CompressOptions::preset_low()).unwrap();

        // Re-parse
        let reparsed = PdfDocument::from_bytes(compressed).unwrap();
        let pages = crate::page::collect_pages(&reparsed).unwrap();
        assert_eq!(pages.len(), 1);

        // Text should still be extractable
        let text = crate::text::extract_page_text_string(&reparsed, &pages[0]).unwrap_or_default();
        assert!(
            text.contains("Duplicate images test"),
            "Text should be preserved after dedup, got: '{}'",
            text,
        );
    }

    // ── Phase D: Font subsetting tests ──────────────────────────────

    /// D-T1: Standard fonts (not embedded) → subsetting safely skipped.
    #[test]
    fn test_subset_skips_standard_fonts() {
        let pdf = create_text_pdf(3);

        let options = CompressOptions::preset_medium(); // font_subsetting: true
        let (compressed, stats) = compress_pdf(&pdf, &options).unwrap();

        // Standard fonts have no FontFile2, so subsetting should be skipped
        assert_eq!(stats.fonts_subsetted, 0);
        assert!(compressed.starts_with(b"%PDF"));

        // Text should be preserved
        let reparsed = PdfDocument::from_bytes(compressed).unwrap();
        let pages = crate::page::collect_pages(&reparsed).unwrap();
        assert_eq!(pages.len(), 3);
    }

    /// D-T2: Font subsetting disabled → no fonts subsetted even with embedded fonts.
    #[test]
    fn test_subset_disabled() {
        let pdf = create_text_pdf(2);

        let options = CompressOptions::preset_low(); // font_subsetting: false
        assert!(!options.font_subsetting);

        let (_, stats) = compress_pdf(&pdf, &options).unwrap();
        assert_eq!(stats.fonts_subsetted, 0);
    }

    /// D-T3: Medium preset has font_subsetting enabled.
    #[test]
    fn test_subset_preset_config() {
        assert!(!CompressOptions::preset_low().font_subsetting);
        assert!(CompressOptions::preset_medium().font_subsetting);
        assert!(CompressOptions::preset_high().font_subsetting);
        assert!(CompressOptions::preset_extreme().font_subsetting);
    }

    /// Noto Sans Regular (SIL OFL 1.1): an unmodified TrueType font with `glyf` outlines.
    const NOTO_SANS_REGULAR: &[u8] = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/NotoSans-Regular.ttf"
    ));

    /// Create a one-page PDF that draws `text` with `ttf_bytes` embedded as a
    /// simple TrueType font.
    #[allow(deprecated)]
    fn create_pdf_with_truetype_font(ttf_bytes: &[u8], text: &str) -> Vec<u8> {
        let mut doc = DocumentBuilder::new();
        let font = doc.embed_truetype_font(ttf_bytes).unwrap();
        let font_ref = doc.font_ref(&font).unwrap();

        let mut page = PageBuilder::new(612.0, 792.0);
        page.add_font_ref(&font, font_ref);
        page.begin_text();
        page.set_font_name(&font, 24.0);
        page.move_to(72.0, 720.0);
        page.show_text(text);
        page.end_text();
        doc.add_page(page);

        doc.build().unwrap()
    }

    /// Decoded font programs reached through FontDescriptor → FontFile2 in `pdf`.
    fn fontfile2_programs(pdf: &[u8]) -> Vec<Vec<u8>> {
        let doc = PdfDocument::from_bytes(pdf.to_vec()).unwrap();
        let mut programs = Vec::new();
        for r in doc.object_refs().collect::<Vec<_>>() {
            if let Ok(PdfObject::Dict(fd)) = doc.resolve(&r)
                && let Some(PdfObject::Reference(ff2)) = fd.get(b"FontFile2")
                && let Ok(PdfObject::Stream { dict, data }) = doc.resolve(ff2)
            {
                programs.push(doc.decode_stream(&dict, &data).unwrap());
            }
        }
        programs
    }

    /// Outline of the glyph that `face`'s `cmap` maps `c` to, as path commands.
    fn glyph_outline_for_char(face: &ttf_parser::Face, c: char) -> Option<Vec<String>> {
        struct Recorder(Vec<String>);
        impl ttf_parser::OutlineBuilder for Recorder {
            fn move_to(&mut self, x: f32, y: f32) {
                self.0.push(format!("M {x} {y}"));
            }
            fn line_to(&mut self, x: f32, y: f32) {
                self.0.push(format!("L {x} {y}"));
            }
            fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
                self.0.push(format!("Q {x1} {y1} {x} {y}"));
            }
            fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
                self.0.push(format!("C {x1} {y1} {x2} {y2} {x} {y}"));
            }
            fn close(&mut self) {
                self.0.push("Z".to_string());
            }
        }

        let gid = face.glyph_index(c)?;
        let mut recorder = Recorder(Vec::new());
        face.outline_glyph(gid, &mut recorder)?;
        Some(recorder.0)
    }

    /// The TrueType fixture is the pinned upstream file.
    #[test]
    fn test_truetype_fixture_is_pinned() {
        use sha2::{Digest, Sha256};
        let hex: String = Sha256::digest(NOTO_SANS_REGULAR)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(
            hex,
            "f3961a9cde016d41a4879aecda1474d3a36d6bf54fa0e4643de029cc2248b0e8"
        );
    }

    /// D-T4: An embedded TrueType font is subsetted — counted in the stats, and
    /// the embedded font program keeps fewer glyph outlines than the original.
    #[test]
    fn test_subset_truetype_font_actually_subsets() {
        let pdf = create_pdf_with_truetype_font(NOTO_SANS_REGULAR, "Hello");
        assert_eq!(fontfile2_programs(&pdf), vec![NOTO_SANS_REGULAR.to_vec()]);

        let options = CompressOptions::preset_medium();
        assert!(options.font_subsetting);

        let (compressed, stats) = compress_pdf(&pdf, &options).unwrap();
        assert_eq!(stats.fonts_subsetted, 1);

        let programs = fontfile2_programs(&compressed);
        assert_eq!(programs.len(), 1);
        let original = ttf_parser::Face::parse(NOTO_SANS_REGULAR, 0).unwrap();
        let subset = ttf_parser::Face::parse(&programs[0], 0).unwrap();
        let outlines = |face: &ttf_parser::Face| {
            (0..face.number_of_glyphs())
                .filter(|&gid| face.glyph_bounding_box(ttf_parser::GlyphId(gid)).is_some())
                .count()
        };
        assert!(
            outlines(&subset) < outlines(&original),
            "subset keeps {} of {} glyph outlines",
            outlines(&subset),
            outlines(&original)
        );

        let reparsed = PdfDocument::from_bytes(compressed).unwrap();
        let pages = crate::page::collect_pages(&reparsed).unwrap();
        assert_eq!(pages.len(), 1);
        let text = crate::text::extract_page_text_string(&reparsed, &pages[0]).unwrap();
        assert!(text.contains("Hello"), "extracted text: {text:?}");
    }

    /// D-T4b: After subsetting, every drawn character still resolves through the
    /// font's `cmap` to the outline it had in the original font.
    #[test]
    fn test_subset_truetype_font_keeps_glyph_outlines() {
        let text = "Hello";
        let pdf = create_pdf_with_truetype_font(NOTO_SANS_REGULAR, text);

        let (compressed, stats) = compress_pdf(&pdf, &CompressOptions::preset_medium()).unwrap();
        assert_eq!(stats.fonts_subsetted, 1);

        let programs = fontfile2_programs(&compressed);
        assert_eq!(programs.len(), 1);
        let original = ttf_parser::Face::parse(NOTO_SANS_REGULAR, 0).unwrap();
        let subset = ttf_parser::Face::parse(&programs[0], 0).unwrap();

        for c in text.chars() {
            let expected = glyph_outline_for_char(&original, c);
            assert!(expected.is_some(), "fixture has no outline for {c:?}");
            assert_eq!(
                glyph_outline_for_char(&subset, c),
                expected,
                "outline for {c:?} changed after subsetting"
            );
        }
    }

    /// Outline of glyph `gid` in `face`, as path commands.
    fn glyph_outline_for_gid(face: &ttf_parser::Face, gid: u16) -> Option<Vec<String>> {
        struct Recorder(Vec<String>);
        impl ttf_parser::OutlineBuilder for Recorder {
            fn move_to(&mut self, x: f32, y: f32) {
                self.0.push(format!("M {x} {y}"));
            }
            fn line_to(&mut self, x: f32, y: f32) {
                self.0.push(format!("L {x} {y}"));
            }
            fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
                self.0.push(format!("Q {x1} {y1} {x} {y}"));
            }
            fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
                self.0.push(format!("C {x1} {y1} {x2} {y2} {x} {y}"));
            }
            fn close(&mut self) {
                self.0.push("Z".to_string());
            }
        }

        let mut recorder = Recorder(Vec::new());
        face.outline_glyph(ttf_parser::GlyphId(gid), &mut recorder)?;
        Some(recorder.0)
    }

    /// A one-page PDF with Noto Sans embedded as simple TrueType font `/F1`,
    /// opened for editing.
    struct TrueTypePdf {
        modifier: DocumentModifier,
        pages: u32,
        page: u32,
        contents: u32,
        font: u32,
    }

    impl TrueTypePdf {
        fn new() -> Self {
            let pdf = create_pdf_with_truetype_font(NOTO_SANS_REGULAR, "x");
            let doc = PdfDocument::from_bytes(pdf).unwrap();
            let mut modifier = DocumentModifier::from_document(&doc).unwrap();
            let find = |modifier: &mut DocumentModifier, pred: &dyn Fn(&PdfDict) -> bool| {
                modifier
                    .writer()
                    .objects
                    .iter()
                    .find_map(|(num, obj)| match obj {
                        PdfObject::Dict(d) if pred(d) => Some(*num),
                        _ => None,
                    })
                    .unwrap()
            };
            let pages = find(&mut modifier, &|d| d.get_name(b"Type") == Some(b"Pages"));
            let page = find(&mut modifier, &|d| d.get_name(b"Type") == Some(b"Page"));
            let font = find(&mut modifier, &|d| {
                d.get_name(b"Subtype") == Some(b"TrueType")
            });
            let contents = match find_object_dict(page, &modifier).unwrap().get(b"Contents") {
                Some(PdfObject::Reference(r)) => r.obj_num,
                other => panic!("unexpected /Contents {other:?}"),
            };
            Self {
                modifier,
                pages,
                page,
                contents,
                font,
            }
        }

        fn dict(&self, obj_num: u32) -> PdfDict {
            find_object_dict(obj_num, &self.modifier).unwrap()
        }

        fn set_dict(&mut self, obj_num: u32, dict: PdfDict) {
            self.modifier.set_object(obj_num, PdfObject::Dict(dict));
        }

        fn set_content(&mut self, content: &[u8]) {
            let (dict, data) = crate::writer::encode::make_stream(content, false);
            self.modifier
                .set_object(self.contents, PdfObject::Stream { dict, data });
        }

        fn font_ref(&self) -> PdfObject {
            PdfObject::Reference(IndirectRef {
                obj_num: self.font,
                gen_num: 0,
            })
        }

        fn build(self) -> Vec<u8> {
            self.modifier.build().unwrap()
        }
    }

    /// Compress `pdf` with font subsetting on; returns the stats and the
    /// original and output font programs.
    fn compress_and_fonts(pdf: &[u8]) -> (CompressStats, Vec<u8>, Vec<u8>) {
        let before = fontfile2_programs(pdf);
        assert_eq!(before.len(), 1);
        let (compressed, stats) = compress_pdf(pdf, &CompressOptions::preset_medium()).unwrap();
        let after = fontfile2_programs(&compressed);
        assert_eq!(after.len(), 1);
        (stats, before[0].clone(), after[0].clone())
    }

    /// Assert that `c`, looked up through each font's own `cmap`, has the same
    /// outline in `subset` as in `original`.
    fn assert_char_outline_kept(original: &[u8], subset: &[u8], c: char) {
        let original = ttf_parser::Face::parse(original, 0).unwrap();
        let subset = ttf_parser::Face::parse(subset, 0).unwrap();
        let expected = glyph_outline_for_char(&original, c);
        assert!(expected.is_some(), "fixture has no outline for {c:?}");
        assert_eq!(
            glyph_outline_for_char(&subset, c),
            expected,
            "outline for {c:?}"
        );
    }

    #[test]
    fn test_subset_differences_keeps_glyph_of_mapped_name() {
        let mut pdf = TrueTypePdf::new();
        let mut font = pdf.dict(pdf.font);
        let mut encoding = PdfDict::new();
        encoding.insert(
            b"BaseEncoding".to_vec(),
            PdfObject::Name(b"WinAnsiEncoding".to_vec()),
        );
        encoding.insert(
            b"Differences".to_vec(),
            PdfObject::Array(vec![PdfObject::Integer(72), PdfObject::Name(b"o".to_vec())]),
        );
        font.insert(b"Encoding".to_vec(), PdfObject::Dict(encoding));
        pdf.set_dict(pdf.font, font);
        pdf.set_content(b"BT /F1 24 Tf 72 720 Td (H) Tj ET");

        let (stats, original, subset) = compress_and_fonts(&pdf.build());
        assert_eq!(stats.fonts_subsetted, 1);
        assert_char_outline_kept(&original, &subset, 'o');
    }

    #[test]
    fn test_subset_font_keeps_the_glyph_an_indirect_differences_names() {
        let mut pdf = TrueTypePdf::new();
        let differences = pdf.modifier.add_object(PdfObject::Array(vec![
            PdfObject::Integer(72),
            PdfObject::Name(b"o".to_vec()),
        ]));
        let mut font = pdf.dict(pdf.font);
        let mut encoding = PdfDict::new();
        encoding.insert(b"Differences".to_vec(), PdfObject::Reference(differences));
        font.insert(b"Encoding".to_vec(), PdfObject::Dict(encoding));
        pdf.set_dict(pdf.font, font);
        pdf.set_content(b"BT /F1 24 Tf 72 720 Td (H) Tj ET");

        let (stats, original, subset) = compress_and_fonts(&pdf.build());
        assert_eq!(stats.fonts_subsetted, 1);
        assert_char_outline_kept(&original, &subset, 'o');
    }

    #[test]
    fn test_subset_skips_font_whose_encoding_is_of_another_generation() {
        let mut pdf = TrueTypePdf::new();
        pdf.set_content(b"BT /F1 24 Tf 72 720 Td (H) Tj ET");
        let mut encoding = pdf
            .modifier
            .add_object(object("<< /Type /Encoding /Differences [72 /o] >>"));
        encoding.gen_num = 5;
        let mut font = pdf.dict(pdf.font);
        font.insert(b"Encoding".to_vec(), PdfObject::Reference(encoding));
        pdf.set_dict(pdf.font, font);

        let (stats, original, subset) = compress_and_fonts(&pdf.build());
        assert_eq!(stats.fonts_subsetted, 0);
        assert_eq!(subset, original);
    }

    #[test]
    fn test_subset_font_program_with_a_predictor_decodes_after_subsetting() {
        let mut pdf = TrueTypePdf::new();
        pdf.set_content(b"BT /F1 24 Tf 72 720 Td (H) Tj ET");
        let (program, _) = find_fontfile2(pdf.font, &pdf.modifier).unwrap();
        pdf.modifier.set_object(
            program,
            encoded(
                &format!("<< /Filter /FlateDecode /DecodeParms {PNG_ROWS} >>"),
                encode_flate(&png_rows(NOTO_SANS_REGULAR)).unwrap(),
            ),
        );

        let (stats, original, subset) = compress_and_fonts(&pdf.build());
        assert_eq!(stats.fonts_subsetted, 1);
        assert_eq!(original, NOTO_SANS_REGULAR);
        assert_char_outline_kept(&original, &subset, 'H');
    }

    #[test]
    fn test_subset_skips_font_with_unresolvable_glyph_name() {
        let mut pdf = TrueTypePdf::new();
        let mut font = pdf.dict(pdf.font);
        let mut encoding = PdfDict::new();
        encoding.insert(
            b"Differences".to_vec(),
            PdfObject::Array(vec![
                PdfObject::Integer(72),
                PdfObject::Name(b"notAGlyphInThisFont".to_vec()),
            ]),
        );
        font.insert(b"Encoding".to_vec(), PdfObject::Dict(encoding));
        pdf.set_dict(pdf.font, font);
        pdf.set_content(b"BT /F1 24 Tf 72 720 Td (H) Tj ET");

        let (stats, original, subset) = compress_and_fonts(&pdf.build());
        assert_eq!(stats.fonts_subsetted, 0);
        assert_eq!(subset, original);
    }

    #[test]
    fn test_subset_winansi_high_code_keeps_glyph() {
        let mut pdf = TrueTypePdf::new();
        pdf.set_content(b"BT /F1 24 Tf 72 720 Td (H) Tj <E980> Tj ET");

        let (stats, original, subset) = compress_and_fonts(&pdf.build());
        assert_eq!(stats.fonts_subsetted, 1);
        assert_char_outline_kept(&original, &subset, '\u{e9}');
        assert_char_outline_kept(&original, &subset, '\u{20ac}');
    }

    #[test]
    fn test_subset_mac_roman_high_code_keeps_glyph() {
        // 0x8E is eacute in MacRoman; until #223 this kept the font whole.
        let mut pdf = TrueTypePdf::new();
        let mut font = pdf.dict(pdf.font);
        font.insert(
            b"Encoding".to_vec(),
            PdfObject::Name(b"MacRomanEncoding".to_vec()),
        );
        pdf.set_dict(pdf.font, font);
        pdf.set_content(b"BT /F1 24 Tf 72 720 Td (H) Tj <8E> Tj ET");

        let (stats, original, subset) = compress_and_fonts(&pdf.build());
        assert_eq!(stats.fonts_subsetted, 1);
        assert_char_outline_kept(&original, &subset, '\u{e9}');
    }

    /// The glyph IDs `simple_font_glyph_ids` keeps for `codes` when the page's
    /// TrueType font has `encoding` and `flags` but `program` as its font program.
    fn glyph_ids_for(
        program: &[u8],
        encoding: Option<PdfObject>,
        flags: i64,
        codes: &[u16],
    ) -> Option<Vec<u16>> {
        let mut pdf = TrueTypePdf::new();
        let mut font = pdf.dict(pdf.font);
        match encoding {
            Some(e) => {
                font.insert(b"Encoding".to_vec(), e);
            }
            None => {
                font.remove(b"Encoding");
            }
        }
        if let Some(PdfObject::Reference(r)) = font.get(b"FontDescriptor") {
            let mut fd = pdf.dict(r.obj_num);
            fd.insert(b"Flags".to_vec(), PdfObject::Integer(flags));
            pdf.set_dict(r.obj_num, fd);
        }
        pdf.set_dict(pdf.font, font);
        let codes: HashSet<u16> = codes.iter().copied().collect();
        simple_font_glyph_ids(pdf.font, &codes, program, &pdf.modifier)
    }

    #[test]
    fn test_glyph_ids_of_an_encoding_reference_that_does_not_resolve_keep_the_font() {
        let program = crate::font::test_font::font(10, &[(3, 1, &[(0x48, 3)])], &[]);
        let enc = Some(PdfObject::Reference(IndirectRef {
            obj_num: 999,
            gen_num: 0,
        }));
        assert_eq!(glyph_ids_for(&program, enc, 32, &[0x48]), None);
    }

    #[test]
    fn test_glyph_ids_reach_one_zero_through_the_mac_roman_code() {
        // #118 (a): no Unicode cmap; WinAnsi 0xE9 eacute is MacRoman 0x8E.
        let program = crate::font::test_font::font(10, &[(1, 0, &[(0x8E, 5)])], &[]);
        let enc = Some(PdfObject::Name(b"WinAnsiEncoding".to_vec()));
        let gids = glyph_ids_for(&program, enc, 32, &[0xE9]).unwrap();
        assert!(gids.contains(&5), "{gids:?}");
    }

    #[test]
    fn test_glyph_ids_reach_a_base_encoding_name_only_in_post() {
        // #118 (b): WinAnsi 0x80 is Euro, named only in post.
        let program =
            crate::font::test_font::font(2, &[(3, 1, &[(0x41, 0)])], &[".notdef", "Euro"]);
        let enc = Some(PdfObject::Name(b"WinAnsiEncoding".to_vec()));
        let gids = glyph_ids_for(&program, enc, 32, &[0x80]).unwrap();
        assert!(gids.contains(&1), "{gids:?}");
    }

    #[test]
    fn test_glyph_ids_of_a_symbolic_font_ignore_unresolvable_names() {
        // A symbolic font draws by code through (3,0), whatever /Differences names it.
        let program = crate::font::test_font::font(10, &[(3, 0, &[(0xF048, 3)])], &[]);
        let mut enc = PdfDict::new();
        enc.insert(
            b"Differences".to_vec(),
            PdfObject::Array(vec![
                PdfObject::Integer(72),
                PdfObject::Name(b"g17".to_vec()),
            ]),
        );
        let gids = glyph_ids_for(&program, Some(PdfObject::Dict(enc.clone())), 4, &[72]).unwrap();
        assert!(gids.contains(&3), "{gids:?}");
        // The same name in a non-symbolic font still keeps the font whole.
        assert_eq!(
            glyph_ids_for(&program, Some(PdfObject::Dict(enc)), 32, &[72]),
            None
        );
    }

    #[test]
    fn test_glyph_ids_resolve_a_differences_name_only_the_agl_knows() {
        // #269: Eacute is not in post, but the AGL gives U+00C9, which (3,1) maps.
        let program = crate::font::test_font::font(10, &[(3, 1, &[(0xC9, 7)])], &[]);
        let mut enc = PdfDict::new();
        enc.insert(
            b"Differences".to_vec(),
            PdfObject::Array(vec![
                PdfObject::Integer(72),
                PdfObject::Name(b"Eacute".to_vec()),
            ]),
        );
        let gids = glyph_ids_for(&program, Some(PdfObject::Dict(enc)), 32, &[72]).unwrap();
        assert!(gids.contains(&7), "{gids:?}");
    }

    /// Adds form XObject `/X1` to the page, drawing `content` with `font`
    /// as its `/F1`.
    fn add_form_xobject(pdf: &mut TrueTypePdf, font: PdfObject, content: &[u8]) {
        let mut xobject_fonts = PdfDict::new();
        xobject_fonts.insert(b"F1".to_vec(), font);
        let mut xobject_resources = PdfDict::new();
        xobject_resources.insert(b"Font".to_vec(), PdfObject::Dict(xobject_fonts));
        let (mut form, data) = crate::writer::encode::make_stream(content, false);
        form.insert(b"Type".to_vec(), PdfObject::Name(b"XObject".to_vec()));
        form.insert(b"Subtype".to_vec(), PdfObject::Name(b"Form".to_vec()));
        form.insert(
            b"BBox".to_vec(),
            PdfObject::Array(vec![
                PdfObject::Integer(0),
                PdfObject::Integer(0),
                PdfObject::Integer(612),
                PdfObject::Integer(792),
            ]),
        );
        form.insert(b"Resources".to_vec(), PdfObject::Dict(xobject_resources));
        let form_ref = pdf
            .modifier
            .add_object(PdfObject::Stream { dict: form, data });

        let mut page = pdf.dict(pdf.page);
        let mut resources = match page.get(b"Resources") {
            Some(PdfObject::Dict(d)) => d.clone(),
            other => panic!("unexpected /Resources {other:?}"),
        };
        let mut xobjects = PdfDict::new();
        xobjects.insert(b"X1".to_vec(), PdfObject::Reference(form_ref));
        resources.insert(b"XObject".to_vec(), PdfObject::Dict(xobjects));
        page.insert(b"Resources".to_vec(), PdfObject::Dict(resources));
        pdf.set_dict(pdf.page, page);
    }

    #[test]
    fn test_subset_skips_font_used_by_form_xobject() {
        let mut pdf = TrueTypePdf::new();
        let font = pdf.font_ref();
        add_form_xobject(&mut pdf, font, b"BT /F1 24 Tf (o) Tj ET");
        pdf.set_content(b"BT /F1 24 Tf 72 720 Td (H) Tj ET /X1 Do");

        let (stats, original, subset) = compress_and_fonts(&pdf.build());
        assert_eq!(stats.fonts_subsetted, 0);
        assert_eq!(subset, original);
    }

    #[test]
    fn test_subset_font_in_indirect_page_resources_is_subsetted() {
        let mut pdf = TrueTypePdf::new();
        let mut page = pdf.dict(pdf.page);
        let mut resources = match page.remove(b"Resources") {
            Some(PdfObject::Dict(d)) => d,
            other => panic!("unexpected /Resources {other:?}"),
        };
        let fonts = resources.remove(b"Font").unwrap();
        let fonts_ref = pdf.modifier.add_object(fonts);
        resources.insert(b"Font".to_vec(), PdfObject::Reference(fonts_ref));
        let resources_ref = pdf.modifier.add_object(PdfObject::Dict(resources));
        page.insert(b"Resources".to_vec(), PdfObject::Reference(resources_ref));
        pdf.set_dict(pdf.page, page);
        pdf.set_content(b"BT /F1 24 Tf 72 720 Td (Hello) Tj ET");

        let (stats, original, subset) = compress_and_fonts(&pdf.build());
        assert_eq!(stats.fonts_subsetted, 1);
        assert_char_outline_kept(&original, &subset, 'H');
    }

    /// Page 1 reaches `/F1` only through `/Resources` inherited from the page
    /// tree and draws "o"; page 2 has its own `/Resources` and draws "H" with the
    /// same font object.
    #[test]
    fn test_subset_skips_font_in_inherited_resources() {
        let mut pdf = TrueTypePdf::new();
        let mut page = pdf.dict(pdf.page);
        let resources = page.remove(b"Resources").unwrap();
        pdf.set_dict(pdf.page, page.clone());
        pdf.set_content(b"BT /F1 24 Tf 72 720 Td (o) Tj ET");

        let (content_dict, content_data) =
            crate::writer::encode::make_stream(b"BT /F1 24 Tf 72 720 Td (H) Tj ET", false);
        let content2 = pdf.modifier.add_object(PdfObject::Stream {
            dict: content_dict,
            data: content_data,
        });
        let mut page2 = page;
        page2.insert(b"Contents".to_vec(), PdfObject::Reference(content2));
        page2.insert(b"Resources".to_vec(), resources.clone());
        let page2_ref = pdf.modifier.add_object(PdfObject::Dict(page2));

        let mut pages = pdf.dict(pdf.pages);
        pages.insert(b"Resources".to_vec(), resources);
        let mut kids = match pages.get(b"Kids") {
            Some(PdfObject::Array(k)) => k.clone(),
            other => panic!("unexpected /Kids {other:?}"),
        };
        kids.push(PdfObject::Reference(page2_ref));
        pages.insert(b"Kids".to_vec(), PdfObject::Array(kids));
        pages.insert(b"Count".to_vec(), PdfObject::Integer(2));
        pdf.set_dict(pdf.pages, pages);

        let (stats, original, subset) = compress_and_fonts(&pdf.build());
        assert_eq!(stats.fonts_subsetted, 0);
        assert_eq!(subset, original);
    }

    #[test]
    fn test_subset_skips_font_shown_by_quote_operator() {
        let mut pdf = TrueTypePdf::new();
        pdf.set_content(b"BT /F1 24 Tf 72 720 Td 30 TL (H) Tj 0 0 (o) \" ET");

        let (stats, original, subset) = compress_and_fonts(&pdf.build());
        assert_eq!(stats.fonts_subsetted, 0);
        assert_eq!(subset, original);
    }

    /// Adds `/F2` to the page: a copy of `/F1`'s font dictionary, so both
    /// reach the same FontDescriptor and FontFile2. Returns the copy.
    fn add_font_sharing_program(pdf: &mut TrueTypePdf) -> IndirectRef {
        let font2 = pdf.modifier.add_object(PdfObject::Dict(pdf.dict(pdf.font)));
        let mut page = pdf.dict(pdf.page);
        let mut resources = match page.get(b"Resources") {
            Some(PdfObject::Dict(d)) => d.clone(),
            other => panic!("unexpected /Resources {other:?}"),
        };
        let mut fonts = match resources.get(b"Font") {
            Some(PdfObject::Dict(d)) => d.clone(),
            other => panic!("unexpected /Font {other:?}"),
        };
        fonts.insert(b"F2".to_vec(), PdfObject::Reference(font2.clone()));
        resources.insert(b"Font".to_vec(), PdfObject::Dict(fonts));
        page.insert(b"Resources".to_vec(), PdfObject::Dict(resources));
        pdf.set_dict(pdf.page, page);
        font2
    }

    #[test]
    fn test_subset_shared_program_keeps_glyphs_of_every_font() {
        let mut pdf = TrueTypePdf::new();
        add_font_sharing_program(&mut pdf);
        pdf.set_content(b"BT /F1 24 Tf 72 720 Td (H) Tj /F2 24 Tf (o) Tj ET");

        let (stats, original, subset) = compress_and_fonts(&pdf.build());
        assert!(
            subset.len() < original.len(),
            "shared program was not subsetted"
        );
        assert_char_outline_kept(&original, &subset, 'H');
        assert_char_outline_kept(&original, &subset, 'o');
        assert_eq!(stats.fonts_subsetted, 1);
    }

    #[test]
    fn test_subset_skips_font_that_shows_only_empty_strings() {
        let mut pdf = TrueTypePdf::new();
        pdf.set_content(b"BT /F1 24 Tf 72 720 Td () Tj [()] TJ ET");

        let (stats, original, subset) = compress_and_fonts(&pdf.build());
        assert_eq!(stats.fonts_subsetted, 0);
        assert_eq!(subset, original);
    }

    #[test]
    fn test_subset_shared_program_is_subsetted_when_one_font_shows_only_empty_strings() {
        let mut pdf = TrueTypePdf::new();
        add_font_sharing_program(&mut pdf);
        pdf.set_content(b"BT /F1 24 Tf 72 720 Td (H) Tj /F2 24 Tf () Tj ET");

        let (stats, original, subset) = compress_and_fonts(&pdf.build());
        assert_eq!(stats.fonts_subsetted, 1);
        assert!(subset.len() < original.len());
        assert_char_outline_kept(&original, &subset, 'H');
    }

    #[test]
    fn test_subset_skips_shared_program_when_one_font_is_shown_by_quote_operator() {
        let mut pdf = TrueTypePdf::new();
        add_font_sharing_program(&mut pdf);
        pdf.set_content(b"BT /F1 24 Tf 72 720 Td 30 TL (H) Tj /F2 24 Tf (o) Tj 0 0 (e) \" ET");

        let (stats, original, subset) = compress_and_fonts(&pdf.build());
        assert_eq!(stats.fonts_subsetted, 0);
        assert_eq!(subset, original);
    }

    #[test]
    fn test_subset_skips_shared_program_when_one_font_has_unresolvable_glyph_name() {
        let mut pdf = TrueTypePdf::new();
        let font2 = add_font_sharing_program(&mut pdf);
        let mut font = pdf.dict(font2.obj_num);
        let mut encoding = PdfDict::new();
        encoding.insert(
            b"Differences".to_vec(),
            PdfObject::Array(vec![
                PdfObject::Integer(111),
                PdfObject::Name(b"notAGlyphInThisFont".to_vec()),
            ]),
        );
        font.insert(b"Encoding".to_vec(), PdfObject::Dict(encoding));
        pdf.set_dict(font2.obj_num, font);
        pdf.set_content(b"BT /F1 24 Tf 72 720 Td (H) Tj /F2 24 Tf (o) Tj ET");

        let (stats, original, subset) = compress_and_fonts(&pdf.build());
        assert_eq!(stats.fonts_subsetted, 0);
        assert_eq!(subset, original);
    }

    /// `/F1` draws "H" on the page; a copy of it, sharing its program, draws
    /// "o" only inside a form XObject, so the copy never becomes a candidate.
    #[test]
    fn test_subset_skips_shared_program_also_reached_by_a_non_candidate_font() {
        let mut pdf = TrueTypePdf::new();
        let font2 = pdf.modifier.add_object(PdfObject::Dict(pdf.dict(pdf.font)));
        add_form_xobject(
            &mut pdf,
            PdfObject::Reference(font2),
            b"BT /F1 24 Tf (o) Tj ET",
        );
        pdf.set_content(b"BT /F1 24 Tf 72 720 Td (H) Tj ET /X1 Do");

        let (stats, original, subset) = compress_and_fonts(&pdf.build());
        assert_eq!(stats.fonts_subsetted, 0);
        assert_eq!(subset, original);
    }

    /// `/F2` holds its FontDescriptor inline, and that dictionary points at
    /// `/F1`'s FontFile2.
    #[test]
    fn test_subset_skips_shared_program_reached_through_an_inline_font_descriptor() {
        let mut pdf = TrueTypePdf::new();
        let font2 = add_font_sharing_program(&mut pdf);
        let mut font = pdf.dict(font2.obj_num);
        let descriptor = match font.get(b"FontDescriptor") {
            Some(PdfObject::Reference(r)) => pdf.dict(r.obj_num),
            other => panic!("unexpected /FontDescriptor {other:?}"),
        };
        font.insert(b"FontDescriptor".to_vec(), PdfObject::Dict(descriptor));
        pdf.set_dict(font2.obj_num, font);
        pdf.set_content(b"BT /F1 24 Tf 72 720 Td (H) Tj /F2 24 Tf (o) Tj ET");

        let (stats, original, subset) = compress_and_fonts(&pdf.build());
        assert_eq!(stats.fonts_subsetted, 0);
        assert_eq!(subset, original);
    }

    #[test]
    #[allow(deprecated)]
    fn test_subset_font_restored_by_grestore_keeps_glyphs() {
        let mut doc = DocumentBuilder::new();
        let f1 = doc.embed_truetype_font(NOTO_SANS_REGULAR).unwrap();
        let f1_ref = doc.font_ref(&f1).unwrap();
        let f2 = doc.embed_truetype_font(NOTO_SANS_REGULAR).unwrap();
        let f2_ref = doc.font_ref(&f2).unwrap();
        let mut page = PageBuilder::new(612.0, 792.0);
        page.add_font_ref(&f1, f1_ref);
        page.add_font_ref(&f2, f2_ref);
        doc.add_page(page);
        let pdf = doc.build().unwrap();

        let doc = PdfDocument::from_bytes(pdf).unwrap();
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        let contents = modifier
            .writer()
            .objects
            .iter()
            .find_map(|(_, obj)| match obj {
                PdfObject::Dict(d) if d.get_name(b"Type") == Some(b"Page") => {
                    match d.get(b"Contents") {
                        Some(PdfObject::Reference(r)) => Some(r.obj_num),
                        _ => None,
                    }
                }
                _ => None,
            })
            .unwrap();
        let content = format!(
            "BT /{f1} 24 Tf 72 720 Td (e) Tj ET q BT /{f2} 24 Tf 72 690 Td (o) Tj ET Q BT 72 660 Td (H) Tj ET"
        );
        let (dict, data) = crate::writer::encode::make_stream(content.as_bytes(), false);
        modifier.set_object(contents, PdfObject::Stream { dict, data });
        let pdf = modifier.build().unwrap();

        let (compressed, stats) = compress_pdf(&pdf, &CompressOptions::preset_medium()).unwrap();
        assert_eq!(stats.fonts_subsetted, 2);
        let reparsed = PdfDocument::from_bytes(compressed.clone()).unwrap();
        let pages = crate::page::collect_pages(&reparsed).unwrap();
        let page_dict = match reparsed.resolve(&pages[0].page_ref) {
            Ok(PdfObject::Dict(d)) => d,
            other => panic!("unexpected page {other:?}"),
        };
        let font_dict = match page_dict.get(b"Resources") {
            Some(PdfObject::Dict(r)) => match r.get(b"Font") {
                Some(PdfObject::Dict(f)) => f.clone(),
                other => panic!("unexpected /Font {other:?}"),
            },
            other => panic!("unexpected /Resources {other:?}"),
        };
        let program = |name: &str| -> Vec<u8> {
            let font = match font_dict.get(name.as_bytes()) {
                Some(PdfObject::Reference(r)) => r.clone(),
                other => panic!("unexpected font {other:?}"),
            };
            let resolve_dict = |r: &IndirectRef| match reparsed.resolve(r) {
                Ok(PdfObject::Dict(d)) => d,
                other => panic!("unexpected {other:?}"),
            };
            let fd = match resolve_dict(&font).get(b"FontDescriptor") {
                Some(PdfObject::Reference(r)) => r.clone(),
                other => panic!("unexpected /FontDescriptor {other:?}"),
            };
            let ff2 = match resolve_dict(&fd).get(b"FontFile2") {
                Some(PdfObject::Reference(r)) => r.clone(),
                other => panic!("unexpected /FontFile2 {other:?}"),
            };
            match reparsed.resolve(&ff2) {
                Ok(PdfObject::Stream { dict, data }) => {
                    reparsed.decode_stream(&dict, &data).unwrap()
                }
                other => panic!("unexpected font file {other:?}"),
            }
        };
        assert_char_outline_kept(NOTO_SANS_REGULAR, &program(&f1), 'H');
        assert_char_outline_kept(NOTO_SANS_REGULAR, &program(&f1), 'e');
        assert_char_outline_kept(NOTO_SANS_REGULAR, &program(&f2), 'o');
    }

    /// Create a one-page PDF that draws the glyphs of `text` with the whole of
    /// Noto Sans embedded as an Identity-H CIDFontType2 font, its CIDs in order
    /// of first use and a `/CIDToGIDMap` stream; `edit_cid_font` may change the
    /// descendant CIDFont dictionary, and `content_cids` maps each glyph ID to
    /// the CID written in the content stream.
    fn create_pdf_with_cid_font(
        text: &str,
        content_cids: impl Fn(u16) -> u16,
        edit_cid_font: impl FnOnce(&mut PdfDict, &mut crate::writer::PdfWriter),
        encoding: &[u8],
    ) -> Vec<u8> {
        let face = ttf_parser::Face::parse(NOTO_SANS_REGULAR, 0).unwrap();
        let used: Vec<(char, u16)> = text
            .chars()
            .map(|c| (c, face.glyph_index(c).unwrap().0))
            .collect();

        let mut writer = crate::writer::PdfWriter::new();
        let pages_num = writer.alloc_object_num();
        let program = crate::font::FontProgram::parse(NOTO_SANS_REGULAR.to_vec(), 0).unwrap();
        let mut fonts = crate::font::FontRegistry::new();
        let font = fonts.add_embedded(&mut writer, &program, crate::font::FontEmbedding::Whole);
        font.encode(text);
        fonts.write(&mut writer);
        let font_ref = font.entries()[0].font_ref().clone();

        let type0 = writer
            .objects
            .iter()
            .find_map(|(num, obj)| match obj {
                PdfObject::Dict(d) if *num == font_ref.obj_num => Some(d.clone()),
                _ => None,
            })
            .unwrap();
        let mut type0 = type0;
        type0.insert(b"Encoding".to_vec(), PdfObject::Name(encoding.to_vec()));
        writer.set_object(font_ref.obj_num, PdfObject::Dict(type0.clone()));
        let cid_font_num = match type0.get(b"DescendantFonts") {
            Some(PdfObject::Array(arr)) => match arr.first() {
                Some(PdfObject::Reference(r)) => r.obj_num,
                other => panic!("unexpected descendant {other:?}"),
            },
            other => panic!("unexpected /DescendantFonts {other:?}"),
        };
        let mut cid_font = writer
            .objects
            .iter()
            .find_map(|(num, obj)| match obj {
                PdfObject::Dict(d) if *num == cid_font_num => Some(d.clone()),
                _ => None,
            })
            .unwrap();
        edit_cid_font(&mut cid_font, &mut writer);
        writer.set_object(cid_font_num, PdfObject::Dict(cid_font));

        let hex: String = used
            .iter()
            .map(|&(_, gid)| format!("{:04X}", content_cids(gid)))
            .collect();
        let content = format!("BT /F1 24 Tf 72 720 Td <{hex}> Tj ET");
        let (content_dict, content_data) =
            crate::writer::encode::make_stream(content.as_bytes(), false);
        let content_ref = writer.add_object(PdfObject::Stream {
            dict: content_dict,
            data: content_data,
        });

        let pages_ref = IndirectRef {
            obj_num: pages_num,
            gen_num: 0,
        };
        let mut fonts = PdfDict::new();
        fonts.insert(b"F1".to_vec(), PdfObject::Reference(font_ref));
        let mut resources = PdfDict::new();
        resources.insert(b"Font".to_vec(), PdfObject::Dict(fonts));
        let mut page = PdfDict::new();
        page.insert(b"Type".to_vec(), PdfObject::Name(b"Page".to_vec()));
        page.insert(b"Parent".to_vec(), PdfObject::Reference(pages_ref.clone()));
        page.insert(
            b"MediaBox".to_vec(),
            PdfObject::Array(vec![
                PdfObject::Integer(0),
                PdfObject::Integer(0),
                PdfObject::Integer(612),
                PdfObject::Integer(792),
            ]),
        );
        page.insert(b"Contents".to_vec(), PdfObject::Reference(content_ref));
        page.insert(b"Resources".to_vec(), PdfObject::Dict(resources));
        let page_ref = writer.add_object(PdfObject::Dict(page));

        let mut pages = PdfDict::new();
        pages.insert(b"Type".to_vec(), PdfObject::Name(b"Pages".to_vec()));
        pages.insert(
            b"Kids".to_vec(),
            PdfObject::Array(vec![PdfObject::Reference(page_ref)]),
        );
        pages.insert(b"Count".to_vec(), PdfObject::Integer(1));
        writer.set_object(pages_num, PdfObject::Dict(pages));

        let mut catalog = PdfDict::new();
        catalog.insert(b"Type".to_vec(), PdfObject::Name(b"Catalog".to_vec()));
        catalog.insert(b"Pages".to_vec(), PdfObject::Reference(pages_ref));
        let catalog_ref = writer.add_object(PdfObject::Dict(catalog));
        writer.write_to_bytes(&catalog_ref).unwrap()
    }

    /// Assert that every glyph of `text` keeps its outline at its glyph ID.
    fn assert_gid_outlines_kept(original: &[u8], subset: &[u8], text: &str) {
        let original = ttf_parser::Face::parse(original, 0).unwrap();
        let subset = ttf_parser::Face::parse(subset, 0).unwrap();
        for c in text.chars() {
            let gid = original.glyph_index(c).unwrap().0;
            let expected = glyph_outline_for_gid(&original, gid);
            assert!(expected.is_some(), "fixture has no outline for {c:?}");
            assert_eq!(
                glyph_outline_for_gid(&subset, gid),
                expected,
                "outline for {c:?}"
            );
        }
    }

    #[test]
    fn test_subset_cid_identity_keeps_glyph_outlines() {
        let pdf = create_pdf_with_cid_font(
            "Hello",
            |gid| gid,
            |cid_font, _| {
                cid_font.insert(
                    b"CIDToGIDMap".to_vec(),
                    PdfObject::Name(b"Identity".to_vec()),
                );
            },
            b"Identity-H",
        );

        let (stats, original, subset) = compress_and_fonts(&pdf);
        assert_eq!(stats.fonts_subsetted, 1);
        assert!(subset.len() < original.len());
        assert_gid_outlines_kept(&original, &subset, "Hello");
    }

    #[test]
    fn test_subset_cid_to_gid_map_stream_keeps_glyph_outlines() {
        let face = ttf_parser::Face::parse(NOTO_SANS_REGULAR, 0).unwrap();
        let gids: Vec<u16> = "Helo"
            .chars()
            .map(|c| face.glyph_index(c).unwrap().0)
            .collect();
        let cid_of = move |gid: u16| gids.iter().position(|&g| g == gid).unwrap() as u16 + 1;
        let pdf = create_pdf_with_cid_font("Hello", cid_of, |_, _| {}, b"Identity-H");

        let (stats, original, subset) = compress_and_fonts(&pdf);
        assert_eq!(stats.fonts_subsetted, 1);
        assert_gid_outlines_kept(&original, &subset, "Hello");
    }

    #[test]
    fn test_subset_skips_cid_font_whose_gid_map_is_of_another_generation() {
        let pdf = create_pdf_with_cid_font(
            "Hello",
            |gid| gid,
            |cid_font, writer| {
                let mut map = writer.add_object(encoded("<< >>", vec![0; 0x20000]));
                map.gen_num = 5;
                cid_font.insert(b"CIDToGIDMap".to_vec(), PdfObject::Reference(map));
            },
            b"Identity-H",
        );

        let (stats, original, subset) = compress_and_fonts(&pdf);
        assert_eq!(stats.fonts_subsetted, 0);
        assert_eq!(subset, original);
    }

    #[test]
    fn test_subset_skips_cid_font_with_non_identity_encoding() {
        let pdf = create_pdf_with_cid_font("Hello", |gid| gid, |_, _| {}, b"UniGB-UCS2-H");

        let (stats, original, subset) = compress_and_fonts(&pdf);
        assert_eq!(stats.fonts_subsetted, 0);
        assert_eq!(subset, original);
    }

    /// D-T5: CFF font should be skipped (subset_font returns None for CFF).
    #[test]
    fn test_subset_skips_non_truetype() {
        // Standard fonts are Type1, not TrueType → find_fontfile2 returns None
        let pdf = create_text_pdf(1);

        let options = CompressOptions::preset_high();
        let (compressed, stats) = compress_pdf(&pdf, &options).unwrap();

        // No TrueType fonts to subset
        assert_eq!(stats.fonts_subsetted, 0);
        assert!(compressed.starts_with(b"%PDF"));
    }

    // ── Phase E: Unused resource removal tests ──────────────────────

    /// E-T1: Unused resource removal doesn't break valid PDF.
    #[test]
    fn test_remove_unused_resources_valid() {
        let pdf = create_text_pdf(3);

        let options = CompressOptions::preset_medium();
        let (compressed, _stats) = compress_pdf(&pdf, &options).unwrap();

        assert!(compressed.starts_with(b"%PDF"));

        // Re-parse to verify validity
        let reparsed = PdfDocument::from_bytes(compressed).unwrap();
        let pages = crate::page::collect_pages(&reparsed).unwrap();
        assert_eq!(pages.len(), 3);
    }

    /// E-T2: Text extraction intact after unused resource removal.
    #[test]
    fn test_remove_unused_resources_text_preserved() {
        let pdf = create_text_pdf(2);

        let options = CompressOptions::preset_medium();
        let (compressed, _) = compress_pdf(&pdf, &options).unwrap();

        let reparsed = PdfDocument::from_bytes(compressed).unwrap();
        let pages = crate::page::collect_pages(&reparsed).unwrap();

        for (i, page) in pages.iter().enumerate() {
            let text = crate::text::extract_page_text_string(&reparsed, page).unwrap_or_default();
            assert!(
                text.contains(&format!("Test page {}", i + 1)),
                "Page {} text should be preserved",
                i + 1,
            );
        }
    }

    /// E-T3: Remove unused resources disabled for low preset.
    #[test]
    fn test_remove_unused_resources_disabled_low() {
        let pdf = create_text_pdf(1);
        let options = CompressOptions::preset_low();
        assert!(!options.remove_unused_resources);

        let (_, stats) = compress_pdf(&pdf, &options).unwrap();
        assert_eq!(stats.unused_resources_removed, 0);
    }

    /// E-T4: PDF with images — used images preserved after resource cleanup.
    #[test]
    fn test_remove_unused_resources_images_intact() {
        let pdf = create_pdf_with_jpeg(100, 100, 90);

        let options = CompressOptions::preset_medium();
        let (compressed, _) = compress_pdf(&pdf, &options).unwrap();

        let reparsed = PdfDocument::from_bytes(compressed.clone()).unwrap();
        let pages = crate::page::collect_pages(&reparsed).unwrap();
        assert_eq!(pages.len(), 1);

        // Image should still be there
        let analysis = analyze_pdf(&compressed).unwrap();
        assert!(analysis.images >= 1);
    }

    fn object(source: &str) -> PdfObject {
        crate::object::parse_object(&mut crate::tokenizer::Tokenizer::new(source.as_bytes()))
            .unwrap()
    }

    fn stream(dict: &str, content: &str) -> PdfObject {
        encoded(dict, content.as_bytes().to_vec())
    }

    fn encoded(dict: &str, data: Vec<u8>) -> PdfObject {
        let PdfObject::Dict(mut dict) = object(dict) else {
            panic!("not a dictionary: {dict}")
        };
        dict.insert(b"Length".to_vec(), PdfObject::Integer(data.len() as i64));
        PdfObject::Stream { dict, data }
    }

    fn hex(content: &str) -> String {
        content.bytes().map(|b| format!("{b:02x}")).collect()
    }

    fn pdf_with_pages(pages: &[(&str, &str)], others: Vec<(u32, PdfObject)>) -> Vec<u8> {
        let numbers = 1..=pages.len() as u32;
        let kids: String = numbers
            .clone()
            .map(|n| format!("{} 0 R ", 10 + n))
            .collect();
        let mut objects = BTreeMap::from([
            (1, object("<< /Type /Catalog /Pages 2 0 R >>")),
            (
                2,
                object(&format!(
                    "<< /Type /Pages /Kids [{kids}] /Count {} >>",
                    pages.len()
                )),
            ),
        ]);
        for (num, base_font) in [(5, "Helvetica"), (6, "Courier"), (7, "Times-Roman")] {
            objects.insert(
                num,
                object(&format!(
                    "<< /Type /Font /Subtype /Type1 /BaseFont /{base_font} >>"
                )),
            );
        }
        for (n, (entries, content)) in numbers.zip(pages) {
            objects.insert(
                10 + n,
                object(&format!(
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] \
                     /Contents {} 0 R {entries} >>",
                    20 + n
                )),
            );
            objects.insert(20 + n, stream("<< >>", content));
        }
        objects.extend(others);
        let objects: Vec<(u32, PdfObject)> = objects.into_iter().collect();
        let catalog = IndirectRef {
            obj_num: 1,
            gen_num: 0,
        };
        crate::writer::serialize::serialize_pdf(&objects, (1, 7), &catalog, None).unwrap()
    }

    const THREE_FONTS: &str = "<< /F1 5 0 R /F2 6 0 R /F3 7 0 R >>";
    const DIRECT_FONTS: &str = "<< /Font << /F1 5 0 R /F2 6 0 R /F3 7 0 R >> >>";
    const INDIRECT_FONTS: &str = "<< /Font 4 0 R >>";
    const DRAW_F1: &str = "BT /F1 12 Tf 10 50 Td (A) Tj ET";
    const DRAW_F2: &str = "BT /F2 12 Tf 10 50 Td (A) Tj ET";

    fn nested_operand(depth: usize) -> String {
        format!("{}{} pop\n", "[".repeat(depth), "]".repeat(depth))
    }

    fn add_page(pdf: &mut TrueTypePdf, resources: &str, content: &str) -> u32 {
        let contents = pdf.modifier.add_object(stream("<< >>", content));
        let page = pdf.modifier.add_object(object(&format!(
            "<< /Type /Page /Parent {} 0 R /MediaBox [0 0 100 100] /Contents {} 0 R \
             /Resources {resources} >>",
            pdf.pages, contents.obj_num
        )));
        let mut pages = pdf.dict(pdf.pages);
        let kids = object(&format!("[{} 0 R {} 0 R]", pdf.page, page.obj_num));
        pages.insert(b"Kids".to_vec(), kids);
        pages.insert(b"Count".to_vec(), PdfObject::Integer(2));
        pdf.set_dict(pdf.pages, pages);
        page.obj_num
    }

    fn jpeg_xobject(width: u32, height: u32) -> PdfObject {
        encoded(
            &format!(
                "<< /Type /XObject /Subtype /Image /Width {width} /Height {height} \
                 /BitsPerComponent 8 /ColorSpace /DeviceRGB /Filter /DCTDecode >>"
            ),
            create_test_jpeg(width, height, 95),
        )
    }

    fn compressed_image_width(pdf: &[u8]) -> i64 {
        let (output, _) = compress_pdf(pdf, &CompressOptions::preset_high()).unwrap();
        let doc = PdfDocument::from_bytes(output).unwrap();
        let image = doc.object_refs().find_map(|r| match doc.resolve(&r) {
            Ok(PdfObject::Stream { dict, .. }) if is_image_xobject(&dict) => Some(dict),
            _ => None,
        });
        image.unwrap().get_i64(b"Width").unwrap()
    }

    #[test]
    fn test_subset_keeps_every_font_a_page_that_does_not_parse_reaches() {
        let compress = |depth: usize, resources: &str, show: &str| {
            let mut pdf = TrueTypePdf::new();
            pdf.set_content(b"BT /F1 24 Tf 72 720 Td (H) Tj ET");
            let resources = resources.replace("FONT", &format!("{} 0 R", pdf.font));
            add_page(
                &mut pdf,
                &resources,
                &format!("{}{show}", nested_operand(depth)),
            );
            compress_and_fonts(&pdf.build())
        };
        let in_font = "<< /Font << /F1 FONT >> >>";
        let show = "BT /F1 24 Tf (Q) Tj ET";

        let (stats, original, subset) = compress(64, in_font, show);
        assert_eq!(stats.fonts_subsetted, 1);
        assert_char_outline_kept(&original, &subset, 'H');
        assert_char_outline_kept(&original, &subset, 'Q');

        for (resources, show) in [
            (in_font, show),
            (
                "<< /ExtGState << /G0 << /Font [FONT 24] >> >> >>",
                "/G0 gs BT (Q) Tj ET",
            ),
        ] {
            let (stats, original, subset) = compress(65, resources, show);
            assert_eq!(stats.fonts_subsetted, 0, "{resources}");
            assert_eq!(subset, original, "{resources}");
        }
    }

    #[test]
    fn test_images_a_page_that_does_not_parse_reaches_keep_their_size() {
        const IMAGE: &str = "/XObject << /Im1 8 0 R >>";
        const DRAW: &str = "q 72 0 0 72 0 0 cm /Im1 Do Q";
        let compress = |pages: &[(&str, &str)], others: Vec<(u32, PdfObject)>| {
            compressed_image_width(&pdf_with_pages(pages, others))
        };

        let own = format!("/Resources << {IMAGE} >>");
        let in_form = "/Resources << /XObject << /X1 9 0 R >> >>";
        let in_pattern = "/Resources << /Pattern << /P1 9 0 R >> >>";
        let form = stream(
            &format!(
                "<< /Type /XObject /Subtype /Form /BBox [0 0 99 99] /Resources << {IMAGE} >> >>"
            ),
            DRAW,
        );
        let inherited = object(&format!(
            "<< /Type /Pages /Kids [11 0 R 12 0 R] /Count 2 /Resources << {IMAGE} >> >>"
        ));
        let two_pages = |depth: usize, second: &str| {
            compress(
                &[
                    (&own, DRAW),
                    (second, &format!("{}{DRAW}", nested_operand(depth))),
                ],
                vec![
                    (2, inherited.clone()),
                    (8, jpeg_xobject(600, 600)),
                    (9, form.clone()),
                ],
            )
        };
        for second in [&own, in_form, in_pattern, ""] {
            assert_eq!(two_pages(64, second), 150, "{second}");
            assert_eq!(two_pages(65, second), 600, "{second}");
        }

        let alone = |depth: usize| {
            let content = format!("{}/X1 Do", nested_operand(depth));
            compress(
                &[(in_form, &content)],
                vec![(8, jpeg_xobject(2200, 600)), (9, form.clone())],
            )
        };
        assert_eq!(alone(64), 2100);
        assert_eq!(alone(65), 2200);
    }

    fn remove_unused(pdf: &[u8]) -> (PdfDocument, usize) {
        let (compressed, stats) = compress_pdf(pdf, &CompressOptions::preset_medium()).unwrap();
        (
            PdfDocument::from_bytes(compressed).unwrap(),
            stats.unused_resources_removed,
        )
    }

    fn names_at(doc: &PdfDocument, obj_num: u32, path: &[&str]) -> Vec<String> {
        let follow = |obj: &PdfObject| match obj {
            PdfObject::Reference(r) => doc.resolve(r).unwrap(),
            direct => direct.clone(),
        };
        let entries = |obj: PdfObject| match obj {
            PdfObject::Dict(dict) | PdfObject::Stream { dict, .. } => dict,
            other => panic!("no dictionary in object {obj_num} on {path:?}: {other:?}"),
        };
        let start = PdfObject::Reference(IndirectRef {
            obj_num,
            gen_num: 0,
        });
        let dict = path.iter().fold(entries(follow(&start)), |dict, key| {
            entries(follow(dict.get(key.as_bytes()).unwrap()))
        });
        dict.iter()
            .map(|(name, value)| {
                assert!(!follow(value).is_null(), "{name:?} leads to no object");
                String::from_utf8(name.clone()).unwrap()
            })
            .collect()
    }

    const PAGE_FONTS: &[&str] = &["Resources", "Font"];

    #[test]
    fn test_unused_resources_shared_by_two_pages_keep_what_either_uses() {
        let pdf = pdf_with_pages(
            &[("/Resources 8 0 R", DRAW_F1), ("/Resources 8 0 R", DRAW_F2)],
            vec![(8, object(DIRECT_FONTS))],
        );

        let (doc, removed) = remove_unused(&pdf);
        assert_eq!(names_at(&doc, 11, PAGE_FONTS), ["F1", "F2"]);
        assert_eq!(names_at(&doc, 12, PAGE_FONTS), ["F1", "F2"]);
        assert_eq!(removed, 1);
    }

    #[test]
    fn test_unused_resources_font_dictionary_shared_by_two_resources_is_pruned_once() {
        let pdf = pdf_with_pages(
            &[("/Resources 8 0 R", DRAW_F1), ("/Resources 9 0 R", DRAW_F2)],
            vec![
                (4, object(THREE_FONTS)),
                (8, object(INDIRECT_FONTS)),
                (9, object(INDIRECT_FONTS)),
            ],
        );

        let (doc, removed) = remove_unused(&pdf);
        assert_eq!(names_at(&doc, 11, PAGE_FONTS), ["F1", "F2"]);
        assert_eq!(names_at(&doc, 12, PAGE_FONTS), ["F1", "F2"]);
        assert_eq!(removed, 1);
    }

    #[test]
    fn test_unused_resources_in_a_page_are_pruned_to_what_that_page_uses() {
        let resources = "/Resources << /Font << /F1 5 0 R /F2 6 0 R >> >>";
        let pdf = pdf_with_pages(&[(resources, DRAW_F1), (resources, DRAW_F2)], vec![]);

        let (doc, removed) = remove_unused(&pdf);
        assert_eq!(names_at(&doc, 11, PAGE_FONTS), ["F1"]);
        assert_eq!(names_at(&doc, 12, PAGE_FONTS), ["F2"]);
        assert_eq!(removed, 2);
    }

    #[test]
    fn test_unused_resources_of_every_kind_are_pruned_to_the_union() {
        let form = "<< /Type /XObject /Subtype /Form /BBox [0 0 100 100] >>";
        let pdf = pdf_with_pages(
            &[
                ("/Resources 8 0 R", "/G1 gs /X1 Do"),
                ("/Resources 8 0 R", "/G2 gs /X2 Do"),
            ],
            vec![
                (
                    8,
                    object(
                        "<< /Font << /F1 5 0 R /F2 6 0 R >> \
                         /XObject << /X1 31 0 R /X2 32 0 R /X3 33 0 R >> \
                         /ExtGState << /G1 << /CA 1 >> /G2 << /CA 1 >> /G3 << /CA 1 >> >> >>",
                    ),
                ),
                (
                    31,
                    stream(
                        "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 \
                         /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode >>",
                        "not deflate data",
                    ),
                ),
                (32, stream(form, DRAW_F2)),
                (33, stream(form, DRAW_F1)),
            ],
        );

        let (doc, removed) = remove_unused(&pdf);
        assert_eq!(names_at(&doc, 8, &["Font"]), ["F2"]);
        assert_eq!(names_at(&doc, 8, &["XObject"]), ["X1", "X2"]);
        assert_eq!(names_at(&doc, 8, &["ExtGState"]), ["G1", "G2"]);
        assert_eq!(removed, 3);
    }

    fn assert_shared_fonts_are_left_whole(
        case: &str,
        resources: &str,
        pages: &[(&str, &str)],
        mut others: Vec<(u32, PdfObject)>,
    ) {
        others.extend([(8, object(resources)), (4, object(THREE_FONTS))]);
        let (doc, removed) = remove_unused(&pdf_with_pages(pages, others));
        assert_eq!(
            names_at(&doc, 8, &["Font"]),
            ["F1", "F2", "F3"],
            "{case}, /Resources {resources}"
        );
        assert_eq!(removed, 0, "{case}, /Resources {resources}");
    }

    #[test]
    fn test_unused_resources_shared_with_a_page_not_read_whole_are_left() {
        let second = format!("/Resources 8 0 R /Contents {CONTENTS} 0 R");
        for (case, contents) in contents_not_read_whole(DRAW_F2) {
            for resources in [DIRECT_FONTS, INDIRECT_FONTS] {
                assert_shared_fonts_are_left_whole(
                    case,
                    resources,
                    &[("/Resources 8 0 R", DRAW_F1), (&second, "")],
                    contents.clone(),
                );
            }
        }
    }

    const CONTENTS: u32 = 90;

    const PNG_ROWS: &str = "<< /Predictor 12 /Columns 1 >>";

    fn png_rows(data: &[u8]) -> Vec<u8> {
        data.iter().flat_map(|&b| [0, b]).collect()
    }

    fn contents_read_through_references(
        content: &str,
    ) -> Vec<(&'static str, Vec<(u32, PdfObject)>)> {
        let hex_filter = (92, object("/ASCIIHexDecode"));
        vec![
            (
                "an array",
                vec![
                    (CONTENTS, object("[91 0 R]")),
                    (91, stream("<< >>", content)),
                ],
            ),
            (
                "/Filter",
                vec![
                    (CONTENTS, stream("<< /Filter 92 0 R >>", &hex(content))),
                    hex_filter.clone(),
                ],
            ),
            (
                "a /Filter element",
                vec![
                    (CONTENTS, stream("<< /Filter [92 0 R] >>", &hex(content))),
                    hex_filter,
                ],
            ),
            (
                "/DecodeParms",
                vec![
                    (
                        CONTENTS,
                        encoded(
                            "<< /Filter /FlateDecode /DecodeParms 93 0 R >>",
                            encode_flate(&png_rows(content.as_bytes())).unwrap(),
                        ),
                    ),
                    (93, object(PNG_ROWS)),
                ],
            ),
            (
                "/DecodeParms of another generation",
                vec![
                    (
                        CONTENTS,
                        encoded(
                            "<< /Filter /FlateDecode /DecodeParms 93 5 R >>",
                            encode_flate(content.as_bytes()).unwrap(),
                        ),
                    ),
                    (93, object("<< /Predictor 2 /Columns 7 >>")),
                ],
            ),
        ]
    }

    fn contents_not_read_whole(content: &str) -> Vec<(&'static str, Vec<(u32, PdfObject)>)> {
        let first_of_two = |second: PdfObject| {
            vec![
                (CONTENTS, object("[91 0 R 94 0 R]")),
                (91, stream("<< >>", content)),
                (94, second),
            ]
        };
        let mut no_second = first_of_two(PdfObject::Null);
        no_second.pop();
        let mut unreadable_filter = first_of_two(stream("<< /Filter 96 0 R >>", ""));
        let too_deep = (0..70).fold(PdfObject::Null, |inner, _| PdfObject::Array(vec![inner]));
        unreadable_filter.push((96, too_deep));
        let through_two = |entries: &str| {
            let mut objects = first_of_two(stream(&format!("<< {entries} >>"), ""));
            objects.extend([(92, object("/ASCIIHexDecode")), (97, object("92 0 R"))]);
            objects
        };
        let mut parameter = first_of_two(encoded(
            "<< /Filter /FlateDecode /DecodeParms << /Predictor 98 0 R /Columns 1 >> >>",
            encode_flate(b"").unwrap(),
        ));
        parameter.push((98, object("12")));
        let mut other_generation = first_of_two(stream("<< >>", ""));
        other_generation[0].1 = object("[91 0 R 94 5 R]");
        vec![
            (
                "a stream that does not decode",
                first_of_two(stream("<< /Filter /FlateDecode >>", "not deflate data")),
            ),
            ("an entry that is no stream", first_of_two(object("<< >>"))),
            ("an entry that is missing", no_second),
            ("an entry of another generation", other_generation),
            ("a filter that cannot be read", unreadable_filter),
            (
                "a filter two references away",
                through_two("/Filter 97 0 R"),
            ),
            (
                "a filter element two references away",
                through_two("/Filter [97 0 R]"),
            ),
            ("a filter parameter by reference", parameter),
            (
                "a filter list past the limit",
                first_of_two(stream(
                    &format!("<< /Filter [{}] >>", "95 0 R ".repeat(9)),
                    "",
                )),
            ),
        ]
    }

    #[test]
    fn test_subset_keeps_the_glyphs_of_a_page_read_through_references() {
        for (case, objects) in contents_read_through_references("BT /F1 24 Tf (Q) Tj ET") {
            let (stats, original, subset) = compress_with_second_page(objects);
            assert_eq!(stats.fonts_subsetted, 1, "{case}");
            for c in ['H', 'Q'] {
                assert_char_outline_kept(&original, &subset, c);
            }
        }
    }

    #[test]
    fn test_subset_keeps_every_font_a_page_not_read_whole_reaches() {
        for (case, objects) in contents_not_read_whole("BT /F1 24 Tf (Q) Tj ET") {
            let (stats, original, subset) = compress_with_second_page(objects);
            assert_eq!(stats.fonts_subsetted, 0, "{case}");
            assert_eq!(subset, original, "{case}");
        }
    }

    fn compress_with_second_page(
        contents: Vec<(u32, PdfObject)>,
    ) -> (CompressStats, Vec<u8>, Vec<u8>) {
        let mut pdf = TrueTypePdf::new();
        pdf.set_content(b"BT /F1 24 Tf 72 720 Td (H) Tj ET");
        let resources = format!("<< /Font << /F1 {} 0 R >> >>", pdf.font);
        let page = add_page(&mut pdf, &resources, "");
        let mut dict = pdf.dict(page);
        dict.insert(b"Contents".to_vec(), object(&format!("{CONTENTS} 0 R")));
        pdf.set_dict(page, dict);
        for (num, obj) in contents {
            pdf.modifier.set_object(num, obj);
        }
        compress_and_fonts(&pdf.build())
    }

    #[test]
    fn test_images_of_a_page_read_through_references_are_sized_by_it() {
        const IMAGE: &str = "/Resources << /XObject << /Im1 8 0 R >> >>";
        const ONE_INCH: &str = "q 72 0 0 72 0 0 cm /Im1 Do Q";
        const TWO_INCHES: &str = "q 144 0 0 144 0 0 cm /Im1 Do Q";
        let width_beside = |contents: Vec<(u32, PdfObject)>| {
            let second = format!("{IMAGE} /Contents {CONTENTS} 0 R");
            let mut others = vec![(8, jpeg_xobject(600, 600))];
            others.extend(contents);
            compressed_image_width(&pdf_with_pages(&[(IMAGE, ONE_INCH), (&second, "")], others))
        };
        for (case, contents) in contents_read_through_references(TWO_INCHES) {
            assert_eq!(width_beside(contents), 300, "{case}");
        }
        for (case, contents) in contents_not_read_whole(ONE_INCH) {
            assert_eq!(width_beside(contents), 600, "{case}");
        }
    }

    #[test]
    fn test_unused_resources_of_a_page_read_through_references_are_pruned() {
        let page = format!("/Resources {DIRECT_FONTS} /Contents {CONTENTS} 0 R");
        for (case, contents) in contents_read_through_references(DRAW_F2) {
            let (doc, removed) = remove_unused(&pdf_with_pages(&[(&page, "")], contents));
            assert_eq!(names_at(&doc, 11, PAGE_FONTS), ["F2"], "{case}");
            assert_eq!(removed, 2, "{case}");
        }
    }

    #[test]
    fn test_unused_resources_of_a_form_decoded_through_references_are_kept() {
        const FORM: &str = "/Type /XObject /Subtype /Form /BBox [0 0 99 99]";
        let resources = format!("/Resources << /Font {THREE_FONTS} /XObject << /X1 9 0 R >> >>");
        let pdf = pdf_with_pages(
            &[(&resources, "/X1 Do")],
            vec![
                (
                    9,
                    stream(&format!("<< {FORM} /Filter 92 0 R >>"), &hex(DRAW_F2)),
                ),
                (92, object("/ASCIIHexDecode")),
            ],
        );
        let (doc, removed) = remove_unused(&pdf);
        assert_eq!(names_at(&doc, 11, PAGE_FONTS), ["F2"]);
        assert_eq!(removed, 2);
    }

    fn to_gray(pages: &[(&str, &str)], others: Vec<(u32, PdfObject)>) -> PdfDocument {
        let mut options = CompressOptions::preset_low();
        options.grayscale = true;
        let (output, _) = compress_pdf(&pdf_with_pages(pages, others), &options).unwrap();
        PdfDocument::from_bytes(output).unwrap()
    }

    fn reference(obj_num: u32) -> PdfObject {
        PdfObject::Reference(IndirectRef {
            obj_num,
            gen_num: 0,
        })
    }

    fn contents_array(doc: &PdfDocument, page: u32) -> Vec<PdfObject> {
        let page = doc.resolve(reference(page).as_reference().unwrap());
        let page = page.unwrap().as_dict().unwrap().clone();
        page.get_array(b"Contents").unwrap().to_vec()
    }

    fn page_content_after(doc: &PdfDocument, page: u32) -> String {
        let follow = |obj: &PdfObject| match obj {
            PdfObject::Reference(r) => doc.resolve(r).unwrap(),
            direct => direct.clone(),
        };
        let page = follow(&reference(page));
        let contents = page.as_dict().unwrap().get(b"Contents").unwrap().clone();
        let streams = match follow(&contents) {
            PdfObject::Array(items) => items,
            _ => vec![contents],
        };
        let content: Vec<String> = streams
            .iter()
            .filter_map(|item| match follow(item) {
                PdfObject::Stream { dict, data } => doc.decode_stream(&dict, &data).ok(),
                _ => None,
            })
            .map(|data| String::from_utf8(data).unwrap())
            .collect();
        let words: Vec<&str> = content.iter().flat_map(|c| c.split_whitespace()).collect();
        words.join(" ")
    }

    #[test]
    fn test_grayscale_converts_a_page_read_through_references() {
        let page = format!("/Contents {CONTENTS} 0 R");
        for (case, contents) in contents_read_through_references("1 0 0 rg 0 0 9 9 re f") {
            let doc = to_gray(&[(&page, "")], contents);
            assert_eq!(
                page_content_after(&doc, 11),
                "0.299 g 0 0 9 9 re f",
                "{case}"
            );
        }
    }

    #[test]
    fn test_grayscale_leaves_a_page_not_read_whole_in_colour() {
        const RED: &str = "1 0 0 rg 0 0 9 9 re f";
        let unread = format!("/Contents {CONTENTS} 0 R");
        for (case, contents) in contents_not_read_whole(RED) {
            let doc = to_gray(&[(&unread, ""), ("/Contents [91 0 R]", "")], contents);
            assert_eq!(page_content_after(&doc, 11), RED, "{case}");
            assert_eq!(
                page_content_after(&doc, 12),
                "0.299 g 0 0 9 9 re f",
                "{case}"
            );
        }
    }

    #[test]
    fn test_grayscale_keeps_operands_in_the_stream_before_their_operator() {
        let doc = to_gray(
            &[
                ("/Contents [30 0 R 32 0 R]", ""),
                ("/Contents [31 0 R 32 0 R]", ""),
                ("/Contents [33 0 R 34 0 R]", ""),
            ],
            vec![
                (30, stream("<< >>", "1 0 0 rg 0 0 9 9 re f 1 0 0")),
                (31, stream("<< >>", "1 0 0 rg 0 0 9 9 re f 0 1 0")),
                (32, stream("<< >>", "rg 0 0 5 5 re f")),
                (33, stream("<< >>", "1 0 0 rg BT [(a)")),
                (34, stream("<< >>", "(b)] TJ ET")),
            ],
        );
        for (page, second) in [(11, "0.299"), (12, "0.587")] {
            assert_eq!(
                page_content_after(&doc, page),
                format!("0.299 g 0 0 9 9 re f {second} g 0 0 5 5 re f")
            );
        }
        assert_eq!(page_content_after(&doc, 13), "0.299 g BT [(a) (b)] TJ ET");
    }

    #[test]
    fn test_grayscale_rewrites_a_stream_pages_share_once() {
        let doc = to_gray(
            &[
                ("/Contents [30 0 R 21 0 R]", "0 1 0 rg 0 0 5 5 re f"),
                ("/Contents [30 0 R 22 0 R]", "0 0 5 5 re f"),
                ("/Contents 22 0 R", ""),
            ],
            vec![(30, stream("<< >>", "1 0 0 rg 0 0 9 9 re f"))],
        );
        for page in [11, 12] {
            assert_eq!(contents_array(&doc, page)[0], reference(30));
        }
        assert_eq!(
            page_content_after(&doc, 11),
            "0.299 g 0 0 9 9 re f 0.587 g 0 0 5 5 re f"
        );
        assert_eq!(
            page_content_after(&doc, 12),
            "0.299 g 0 0 9 9 re f 0 0 5 5 re f"
        );
    }

    #[test]
    fn test_grayscale_leaves_a_shared_stream_another_page_shows_as_text() {
        const RED: &str = "1 0 0 rg 0 0 9 9 re f";
        let doc = to_gray(
            &[
                ("/Contents 30 0 R", ""),
                ("/Contents [31 0 R 30 0 R 32 0 R]", ""),
            ],
            vec![
                (30, stream("<< >>", RED)),
                (31, stream("<< >>", "BT (")),
                (32, stream("<< >>", ") Tj ET")),
            ],
        );
        assert_eq!(page_content_after(&doc, 11), "0.299 g 0 0 9 9 re f");
        assert_eq!(page_content_after(&doc, 12), format!("BT ( {RED} ) Tj ET"));
        assert_eq!(contents_array(&doc, 12), [31, 30, 32].map(reference));
    }

    const BLANK_CONTENTS: &[&str] = &["", "/Contents null", "/Contents []"];

    #[test]
    fn test_unused_resources_shared_with_a_blank_page_are_pruned() {
        for contents in BLANK_CONTENTS {
            for resources in [DIRECT_FONTS, INDIRECT_FONTS] {
                let blank = format!("<< /Type /Page /Parent 2 0 R /Resources 8 0 R {contents} >>");
                let pdf = pdf_with_pages(
                    &[("/Resources 8 0 R", DRAW_F1), ("", "")],
                    vec![
                        (4, object(THREE_FONTS)),
                        (8, object(resources)),
                        (12, object(&blank)),
                    ],
                );

                let (doc, removed) = remove_unused(&pdf);
                assert_eq!(names_at(&doc, 8, &["Font"]), ["F1"], "{blank}, {resources}");
                assert_eq!(removed, 2, "{blank}, {resources}");
            }
        }
    }

    #[test]
    fn test_unused_resources_in_a_blank_page_are_removed() {
        for contents in BLANK_CONTENTS {
            let blank =
                format!("<< /Type /Page /Parent 2 0 R /Resources {DIRECT_FONTS} {contents} >>");
            let pdf = pdf_with_pages(&[("", "")], vec![(11, object(&blank))]);

            let (doc, removed) = remove_unused(&pdf);
            assert!(names_at(&doc, 11, PAGE_FONTS).is_empty(), "{blank}");
            assert_eq!(removed, 3, "{blank}");
        }
    }

    #[test]
    fn test_unused_resources_of_a_page_drawing_an_undecodable_form_are_left() {
        let pdf = pdf_with_pages(
            &[
                ("/Resources 8 0 R", DRAW_F1),
                ("/Resources 8 0 R", "/X1 Do"),
            ],
            vec![
                (
                    8,
                    object("<< /Font << /F1 5 0 R /F2 6 0 R >> /XObject << /X1 31 0 R >> >>"),
                ),
                (
                    31,
                    stream(
                        "<< /Type /XObject /Subtype /Form /BBox [0 0 100 100] \
                         /Filter /FlateDecode >>",
                        "not deflate data",
                    ),
                ),
            ],
        );

        let (doc, removed) = remove_unused(&pdf);
        assert_eq!(names_at(&doc, 8, &["Font"]), ["F1", "F2"]);
        assert_eq!(removed, 0);
    }

    #[test]
    fn test_unused_resources_of_a_page_that_does_not_parse_are_left() {
        for (depth, fonts) in [(64, &["F1"][..]), (65, &["F1", "F2", "F3"])] {
            let content = format!("{}{DRAW_F1}", nested_operand(depth));
            let resources = format!("/Resources {DIRECT_FONTS}");
            let (doc, _) = remove_unused(&pdf_with_pages(&[(&resources, &content)], vec![]));
            assert_eq!(names_at(&doc, 11, PAGE_FONTS), fonts, "{depth}");
        }
    }

    #[test]
    fn test_unused_resources_shared_with_the_page_tree_are_left() {
        for resources in [DIRECT_FONTS, INDIRECT_FONTS] {
            assert_shared_fonts_are_left_whole(
                "/Pages /Resources",
                resources,
                &[("/Resources 8 0 R", DRAW_F1), ("", DRAW_F2)],
                vec![(
                    2,
                    object("<< /Type /Pages /Kids [11 0 R 12 0 R] /Count 2 /Resources 8 0 R >>"),
                )],
            );
        }
    }

    #[test]
    fn test_unused_resources_referred_to_outside_pages_are_left() {
        for (resources, referred) in [
            (DIRECT_FONTS, "8 0 R"),
            (INDIRECT_FONTS, "8 0 R"),
            (INDIRECT_FONTS, INDIRECT_FONTS),
        ] {
            assert_shared_fonts_are_left_whole(
                &format!("/DR {referred}"),
                resources,
                &[("/Resources 8 0 R", DRAW_F1), ("/Resources 8 0 R", DRAW_F2)],
                vec![(
                    1,
                    object(&format!(
                        "<< /Type /Catalog /Pages 2 0 R \
                         /AcroForm << /Fields [] /DR {referred} >> >>"
                    )),
                )],
            );
            assert_shared_fonts_are_left_whole(
                &format!("appearance /Resources {referred}"),
                resources,
                &[("/Resources 8 0 R /Annots [30 0 R]", DRAW_F1)],
                vec![
                    (
                        30,
                        object(
                            "<< /Type /Annot /Subtype /Stamp /Rect [0 0 100 100] \
                             /AP << /N 31 0 R >> >>",
                        ),
                    ),
                    (
                        31,
                        stream(
                            &format!(
                                "<< /Type /XObject /Subtype /Form /BBox [0 0 100 100] \
                                 /Resources {referred} >>"
                            ),
                            DRAW_F2,
                        ),
                    ),
                ],
            );
        }
    }

    #[test]
    fn test_unused_resources_font_dictionary_of_a_resources_left_whole_is_left() {
        let pdf = pdf_with_pages(
            &[("/Resources 8 0 R", DRAW_F1), ("/Resources 9 0 R", DRAW_F2)],
            vec![
                (
                    1,
                    object(
                        "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [] /DR 9 0 R >> >>",
                    ),
                ),
                (4, object(THREE_FONTS)),
                (8, object(INDIRECT_FONTS)),
                (9, object(INDIRECT_FONTS)),
            ],
        );

        let (doc, removed) = remove_unused(&pdf);
        assert_eq!(names_at(&doc, 9, &["Font"]), ["F1", "F2", "F3"]);
        assert_eq!(removed, 0);
    }

    // ── Phase F: Metadata/structure removal tests ───────────────────

    /// F-T1: Low preset — no metadata stripped.
    #[test]
    fn test_strip_metadata_low_noop() {
        let pdf = create_text_pdf(1);
        let options = CompressOptions::preset_low();
        assert!(!options.strip_metadata);
        assert!(!options.strip_extras);

        let (_, stats) = compress_pdf(&pdf, &options).unwrap();
        assert_eq!(stats.metadata_items_stripped, 0);
    }

    /// F-T2: High preset — metadata stripped, output valid.
    #[test]
    fn test_strip_metadata_high_valid() {
        let pdf = create_text_pdf(3);
        let options = CompressOptions::preset_high();
        assert!(options.strip_metadata);

        let (compressed, _) = compress_pdf(&pdf, &options).unwrap();
        assert!(compressed.starts_with(b"%PDF"));

        let reparsed = PdfDocument::from_bytes(compressed).unwrap();
        let pages = crate::page::collect_pages(&reparsed).unwrap();
        assert_eq!(pages.len(), 3);
    }

    /// F-T3: Extreme preset — extras stripped too, output valid.
    #[test]
    fn test_strip_extras_extreme_valid() {
        let pdf = create_text_pdf(2);
        let options = CompressOptions::preset_extreme();
        assert!(options.strip_metadata);
        assert!(options.strip_extras);

        let (compressed, _) = compress_pdf(&pdf, &options).unwrap();
        assert!(compressed.starts_with(b"%PDF"));

        let reparsed = PdfDocument::from_bytes(compressed).unwrap();
        let pages = crate::page::collect_pages(&reparsed).unwrap();
        assert_eq!(pages.len(), 2);
    }

    /// F-T4: Text preserved after metadata stripping.
    #[test]
    fn test_strip_metadata_text_preserved() {
        let pdf = create_text_pdf(2);
        let options = CompressOptions::preset_extreme();

        let (compressed, _) = compress_pdf(&pdf, &options).unwrap();

        let reparsed = PdfDocument::from_bytes(compressed).unwrap();
        let pages = crate::page::collect_pages(&reparsed).unwrap();

        for (i, page) in pages.iter().enumerate() {
            let text = crate::text::extract_page_text_string(&reparsed, page).unwrap_or_default();
            assert!(
                text.contains(&format!("Test page {}", i + 1)),
                "Text should survive metadata stripping"
            );
        }
    }

    /// F-T5: Preset strip_metadata/strip_extras config is correct.
    #[test]
    fn test_strip_preset_config() {
        assert!(!CompressOptions::preset_low().strip_metadata);
        assert!(!CompressOptions::preset_low().strip_extras);
        assert!(!CompressOptions::preset_medium().strip_metadata);
        assert!(!CompressOptions::preset_medium().strip_extras);
        assert!(CompressOptions::preset_high().strip_metadata);
        assert!(!CompressOptions::preset_high().strip_extras);
        assert!(CompressOptions::preset_extreme().strip_metadata);
        assert!(CompressOptions::preset_extreme().strip_extras);
    }

    /// F-T6: Image PDF with high preset — images preserved after stripping.
    #[test]
    fn test_strip_metadata_images_preserved() {
        let pdf = create_pdf_with_jpeg(100, 100, 90);
        let options = CompressOptions::preset_high();

        let (compressed, _) = compress_pdf(&pdf, &options).unwrap();

        let analysis = analyze_pdf(&compressed).unwrap();
        assert!(analysis.images >= 1);
        assert_eq!(analysis.pages, 1);
    }

    // ── Phase G: Grayscale conversion tests ─────────────────────────

    /// G-T1: RGB image → grayscale, size reduced.
    #[test]
    fn test_grayscale_conversion_reduces_size() {
        let pdf = create_pdf_with_jpeg(200, 200, 95);
        let original_size = pdf.len();

        let mut options = CompressOptions::preset_extreme();
        options.grayscale = true;

        let (compressed, stats) = compress_pdf(&pdf, &options).unwrap();

        assert!(compressed.starts_with(b"%PDF"));
        if stats.images_grayscaled > 0 {
            assert!(
                compressed.len() < original_size,
                "Grayscale should reduce size: {} >= {}",
                compressed.len(),
                original_size,
            );
        }
    }

    /// G-T2: Grayscale conversion output is valid and re-parseable.
    #[test]
    fn test_grayscale_roundtrip_valid() {
        let pdf = create_pdf_with_jpeg(100, 100, 90);

        let mut options = CompressOptions::preset_medium();
        options.grayscale = true;

        let (compressed, _) = compress_pdf(&pdf, &options).unwrap();

        let reparsed = PdfDocument::from_bytes(compressed).unwrap();
        let pages = crate::page::collect_pages(&reparsed).unwrap();
        assert_eq!(pages.len(), 1);
    }

    /// Replace the JPEG image of a one-image PDF with a Flate image whose
    /// `/ColorSpace` is a reference to `color_space`.
    fn pdf_with_referenced_color_space(color_space: PdfObject, pixels: &[u8]) -> (Vec<u8>, u32) {
        let pdf = create_pdf_with_jpeg(30, 20, 90);
        let doc = PdfDocument::from_bytes(pdf).unwrap();
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        let image_num = modifier
            .writer()
            .objects
            .iter()
            .find(
                |(_, obj)| matches!(obj, PdfObject::Stream { dict, .. } if is_image_xobject(dict)),
            )
            .unwrap()
            .0;
        let color_space_ref = modifier.add_object(color_space);
        let (mut dict, data) = crate::writer::encode::make_stream(pixels, true);
        for (key, value) in [
            (&b"Type"[..], PdfObject::Name(b"XObject".to_vec())),
            (b"Subtype", PdfObject::Name(b"Image".to_vec())),
            (b"Width", PdfObject::Integer(30)),
            (b"Height", PdfObject::Integer(20)),
            (b"BitsPerComponent", PdfObject::Integer(8)),
            (b"ColorSpace", PdfObject::Reference(color_space_ref)),
        ] {
            dict.insert(key.to_vec(), value);
        }
        modifier.set_object(image_num, PdfObject::Stream { dict, data });
        (modifier.build().unwrap(), image_num)
    }

    /// Images whose pixel data does not hold three or four bytes per pixel as
    /// assumed (a referenced Indexed or four-component ICCBased color space)
    /// are left as they are.
    #[test]
    fn test_grayscale_leaves_images_with_referenced_color_space() {
        let indexed = PdfObject::Array(vec![
            PdfObject::Name(b"Indexed".to_vec()),
            PdfObject::Name(b"DeviceRGB".to_vec()),
            PdfObject::Integer(1),
            PdfObject::String(vec![0, 0, 0, 255, 255, 255]),
        ]);
        let mut icc_dict = PdfDict::new();
        icc_dict.insert(b"N".to_vec(), PdfObject::Integer(4));
        let icc = PdfObject::Array(vec![
            PdfObject::Name(b"ICCBased".to_vec()),
            PdfObject::Stream {
                dict: icc_dict,
                data: Vec::new(),
            },
        ]);
        let one_byte: Vec<u8> = (0..30 * 20).map(|i| (i % 2) as u8).collect();
        let four_bytes: Vec<u8> = (0..30 * 20 * 4).map(|i| (i % 251) as u8).collect();

        for (color_space, pixels) in [(indexed, one_byte), (icc, four_bytes)] {
            let (pdf, image_num) = pdf_with_referenced_color_space(color_space, &pixels);
            let mut options = CompressOptions::preset_low();
            options.grayscale = true;
            let (compressed, stats) = compress_pdf(&pdf, &options).unwrap();

            assert_eq!(stats.images_grayscaled, 0);
            let reparsed = PdfDocument::from_bytes(compressed).unwrap();
            let image_ref = crate::object::IndirectRef {
                obj_num: image_num,
                gen_num: 0,
            };
            let Ok(PdfObject::Stream { dict, data }) = reparsed.resolve(&image_ref) else {
                panic!("expected the image stream")
            };
            assert_eq!(crate::stream::decode_stream(&data, &dict).unwrap(), pixels);
        }
    }

    /// Gray values are written as reals that read back as themselves, rounded
    /// to four decimals; non-finite ones as finite reals.
    #[test]
    fn test_gray_values_read_back_as_reals() {
        let max = f64::from(f32::MAX);
        for (gray, expected) in [
            (0.299, 0.299),
            (1.0, 1.0),
            (0.123456, 0.1235),
            (f64::INFINITY, max),
            (f64::NAN, 0.0),
        ] {
            let mut buf = Vec::new();
            write_gray(&mut buf, gray);
            buf.extend_from_slice(b" g");
            let ops = crate::content::parse_content_stream(&buf).unwrap();
            assert_eq!(
                ops[0].operands,
                vec![crate::content::Operand::Real(expected)],
                "gray {gray}"
            );
        }
    }

    /// Grayscale rewrites only the color operators; the rest reads back unchanged.
    #[test]
    fn test_grayscale_keeps_other_operators_unchanged() {
        let mut doc = DocumentBuilder::new();
        let font = doc.add_standard_font("Helvetica");
        let mut page = PageBuilder::new(612.0, 792.0);
        page.set_fill_rgb(1.0, 0.0, 0.0);
        page.begin_text();
        page.set_font(&font, 12.0);
        page.move_to(72.123456, 720.0);
        page.show_text("1) first item");
        page.end_text();
        page.draw_inline_image(2, 1, 8, "DeviceGray", &[0x80, 0xFF]);
        doc.add_page(page);
        let pdf = doc.build().unwrap();

        let content = |bytes: Vec<u8>| {
            let doc = PdfDocument::from_bytes(bytes).unwrap();
            let pages = crate::page::collect_pages(&doc).unwrap();
            let page = doc.resolve(&pages[0].page_ref).unwrap();
            let Some(PdfObject::Reference(r)) = page.as_dict().unwrap().get(b"Contents").cloned()
            else {
                panic!("expected a content reference")
            };
            let PdfObject::Stream { dict, data } = doc.resolve(&r).unwrap() else {
                panic!("expected a stream")
            };
            crate::content::parse_content_stream(
                &crate::stream::decode_stream(&data, &dict).unwrap(),
            )
            .unwrap()
        };
        let original = content(pdf.clone());

        let mut options = CompressOptions::preset_low();
        options.grayscale = true;
        let (compressed, _) = compress_pdf(&pdf, &options).unwrap();
        let rewritten = content(compressed);

        let expected: Vec<_> = original
            .iter()
            .map(|op| match op.operator.as_slice() {
                b"rg" => crate::content::ContentOp {
                    operator: b"g".to_vec(),
                    operands: vec![crate::content::Operand::Real(0.299)],
                },
                _ => op.clone(),
            })
            .collect();
        assert_eq!(rewritten, expected);
    }

    /// G-T3: grayscale=false → no conversion.
    #[test]
    fn test_grayscale_disabled() {
        let pdf = create_pdf_with_jpeg(100, 100, 90);

        let options = CompressOptions::preset_extreme(); // grayscale defaults to false
        assert!(!options.grayscale);

        let (_, stats) = compress_pdf(&pdf, &options).unwrap();
        assert_eq!(stats.images_grayscaled, 0);
    }

    /// G-T4: Text-only PDF with grayscale=true → no crash, no changes.
    #[test]
    fn test_grayscale_text_only_noop() {
        let pdf = create_text_pdf(2);

        let mut options = CompressOptions::preset_low();
        options.grayscale = true;

        let (compressed, stats) = compress_pdf(&pdf, &options).unwrap();

        assert!(compressed.starts_with(b"%PDF"));
        assert_eq!(stats.images_grayscaled, 0);
    }

    // ── Phase H: Object stream packing tests ────────────────────────
    // NOTE: Object stream packing is implemented (pack_object_streams) but is
    // disabled in compress_pdf (see Step 5: xref stream viewer compatibility).
    // These tests verify the packing function works in isolation.

    /// H-T1: pack_object_streams correctly packs eligible objects.
    #[test]
    fn test_pack_object_streams_basic() {
        use crate::object::IndirectRef;

        let objects = vec![
            (
                1,
                PdfObject::Dict({
                    let mut d = PdfDict::new();
                    d.insert(b"Type".to_vec(), PdfObject::Name(b"Catalog".to_vec()));
                    d.insert(
                        b"Pages".to_vec(),
                        PdfObject::Reference(IndirectRef {
                            obj_num: 2,
                            gen_num: 0,
                        }),
                    );
                    d
                }),
            ),
            (
                2,
                PdfObject::Dict({
                    let mut d = PdfDict::new();
                    d.insert(b"Type".to_vec(), PdfObject::Name(b"Pages".to_vec()));
                    d
                }),
            ),
            (3, PdfObject::Integer(42)),               // eligible
            (4, PdfObject::String(b"hello".to_vec())), // eligible
            (5, PdfObject::Integer(99)),               // eligible
        ];

        let packed =
            crate::writer::object_stream::pack_object_streams(&objects, 100, 1, Some(2), None)
                .unwrap();

        // Catalog (1) and Pages (2) should remain unpacked
        // Objects 3, 4, 5 should be packed into an object stream
        assert!(packed.objects.iter().any(|(n, _)| *n == 1)); // catalog
        assert!(packed.objects.iter().any(|(n, _)| *n == 2)); // pages
        // Should have fewer individual objects (3 packed into 1 stream)
        assert!(packed.objects.len() < objects.len());
    }

    /// H-T2: Object stream has correct /Type /ObjStm metadata.
    #[test]
    fn test_pack_object_streams_metadata() {
        let objects = vec![
            (
                1,
                PdfObject::Dict({
                    let mut d = PdfDict::new();
                    d.insert(b"Type".to_vec(), PdfObject::Name(b"Catalog".to_vec()));
                    d
                }),
            ),
            (2, PdfObject::Integer(42)),
            (3, PdfObject::Integer(99)),
        ];

        let packed =
            crate::writer::object_stream::pack_object_streams(&objects, 100, 1, None, None)
                .unwrap();

        // Find the object stream
        let objstm = packed.objects.iter().find(|(_, obj)| {
            if let PdfObject::Stream { dict, .. } = obj {
                dict.get_name(b"Type") == Some(b"ObjStm")
            } else {
                false
            }
        });
        assert!(objstm.is_some(), "Should have created an ObjStm");

        if let Some((_, PdfObject::Stream { dict, .. })) = objstm {
            assert_eq!(dict.get_name(b"Type"), Some(b"ObjStm".as_slice()));
            assert!(dict.get_i64(b"N").unwrap() >= 2); // at least 2 packed objects
            assert!(dict.get_i64(b"First").is_some());
        }
    }

    /// H-T3: Streams are NOT eligible for packing.
    #[test]
    fn test_pack_object_streams_skips_streams() {
        let objects = vec![
            (
                1,
                PdfObject::Dict({
                    let mut d = PdfDict::new();
                    d.insert(b"Type".to_vec(), PdfObject::Name(b"Catalog".to_vec()));
                    d
                }),
            ),
            (
                2,
                PdfObject::Stream {
                    dict: PdfDict::new(),
                    data: vec![1, 2, 3],
                },
            ),
        ];

        let packed =
            crate::writer::object_stream::pack_object_streams(&objects, 100, 1, None, None)
                .unwrap();

        // Both objects should remain (stream is ineligible, catalog is excluded)
        assert_eq!(packed.objects.len(), 2);
    }

    // ── Phase J: DPI precision (CTM-based) tests ────────────────────

    /// J-T1: CTM-based DPI calculation with known display size.
    #[test]
    fn test_ctm_dpi_calculation() {
        let decoded = image::DecodedImage {
            width: 4000,
            height: 4000,
            components: 3,
            bpc: 8,
            data: vec![],
            source_format: image::ImageFormat::Raw,
            color_space: crate::color::ColorSpace::DeviceRGB,
            decode: None,
            soft_mask: None,
        };
        // Image displayed at 200x200 pt → DPI = 4000 / (200/72) = 1440
        let (w, h, scaled) =
            compute_target_dimensions_with_ctm(&decoded, Some(150.0), Some((200.0, 200.0)));

        assert!(scaled, "Should downscale from 1440 DPI to 150 DPI");
        // Expected scale = 150/1440 ≈ 0.104
        assert!(w < 4000);
        assert!(h < 4000);
        // At 150 DPI target: pixels ≈ 150 * (200/72) ≈ 417
        assert!(w > 300 && w < 600, "Width should be ~417, got {}", w);
    }

    /// J-T2: Full-page image DPI calculation.
    #[test]
    fn test_ctm_full_page_image() {
        let decoded = image::DecodedImage {
            width: 2550,  // 300 DPI * 8.5 inches
            height: 3300, // 300 DPI * 11 inches
            components: 3,
            bpc: 8,
            data: vec![],
            source_format: image::ImageFormat::Raw,
            color_space: crate::color::ColorSpace::DeviceRGB,
            decode: None,
            soft_mask: None,
        };
        // Full page: 612x792 pt (8.5x11 in)
        let (w, h, scaled) =
            compute_target_dimensions_with_ctm(&decoded, Some(150.0), Some((612.0, 792.0)));

        assert!(scaled, "Should downscale from 300 DPI to 150 DPI");
        // At 150 DPI: w ≈ 1275, h ≈ 1650
        assert!(w < 2550 && w > 1000, "Width should be ~1275, got {}", w);
        assert!(h < 3300 && h > 1200, "Height should be ~1650, got {}", h);
    }

    /// J-T3: Image already within DPI budget → no downscale.
    #[test]
    fn test_ctm_within_budget() {
        let decoded = image::DecodedImage {
            width: 100,
            height: 100,
            components: 3,
            bpc: 8,
            data: vec![],
            source_format: image::ImageFormat::Raw,
            color_space: crate::color::ColorSpace::DeviceRGB,
            decode: None,
            soft_mask: None,
        };
        // 100px displayed at 100pt → DPI = 100 / (100/72) = 72
        let (w, h, scaled) =
            compute_target_dimensions_with_ctm(&decoded, Some(150.0), Some((100.0, 100.0)));

        assert!(!scaled, "72 DPI is within 150 DPI budget");
        assert_eq!(w, 100);
        assert_eq!(h, 100);
    }

    /// J-T4: No display size → fallback to pixel-budget heuristic.
    #[test]
    fn test_ctm_fallback_no_display_size() {
        let decoded = image::DecodedImage {
            width: 1000,
            height: 500,
            components: 3,
            bpc: 8,
            data: vec![],
            source_format: image::ImageFormat::Raw,
            color_space: crate::color::ColorSpace::DeviceRGB,
            decode: None,
            soft_mask: None,
        };
        // Without CTM, fallback should match old behavior
        let (w1, h1, _) = compute_target_dimensions_with_ctm(&decoded, Some(150.0), None);
        let (w2, h2, _) = compute_target_dimensions(&decoded, Some(150.0));
        assert_eq!(w1, w2);
        assert_eq!(h1, h2);
    }

    /// J-T5: Matrix multiplication correctness.
    #[test]
    fn test_multiply_matrix() {
        // Identity * anything = anything
        let identity = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        let m = [2.0, 0.0, 0.0, 3.0, 10.0, 20.0];
        let result = multiply_matrix(&m, &identity);
        assert!((result[0] - 2.0).abs() < 1e-10);
        assert!((result[3] - 3.0).abs() < 1e-10);
        assert!((result[4] - 10.0).abs() < 1e-10);
        assert!((result[5] - 20.0).abs() < 1e-10);
    }

    // ── Serialization safety: special characters in names ───────────

    /// Regression test: font names with spaces must survive compress roundtrip.
    /// This was the bug that caused Korean text to disappear —
    /// "Pretendard Black" was serialized as `/Pretendard Black` instead of
    /// `/Pretendard#20Black`, breaking the parser.
    #[test]
    fn test_compress_font_name_with_space_roundtrip() {
        // Build a minimal PDF with a font whose BaseFont contains a space
        let mut writer = crate::writer::PdfWriter::new();

        // Font dict with space in name
        let mut font_dict = PdfDict::new();
        font_dict.insert(b"Type".to_vec(), PdfObject::Name(b"Font".to_vec()));
        font_dict.insert(b"Subtype".to_vec(), PdfObject::Name(b"Type1".to_vec()));
        font_dict.insert(
            b"BaseFont".to_vec(),
            PdfObject::Name(b"Pretendard Black".to_vec()),
        );
        let font_ref = writer.add_object(PdfObject::Dict(font_dict));

        // Resources
        let mut font_res = PdfDict::new();
        font_res.insert(b"F1".to_vec(), PdfObject::Reference(font_ref.clone()));
        let mut resources = PdfDict::new();
        resources.insert(b"Font".to_vec(), PdfObject::Dict(font_res));

        // Content stream
        let content = b"BT /F1 12 Tf (Hello) Tj ET";
        let (cs_dict, cs_data) = crate::writer::encode::make_stream(content, true);
        let cs_ref = writer.add_object(PdfObject::Stream {
            dict: cs_dict,
            data: cs_data,
        });

        // Page
        let mut page = PdfDict::new();
        page.insert(b"Type".to_vec(), PdfObject::Name(b"Page".to_vec()));
        page.insert(b"Resources".to_vec(), PdfObject::Dict(resources));
        page.insert(b"Contents".to_vec(), PdfObject::Reference(cs_ref));
        page.insert(
            b"MediaBox".to_vec(),
            PdfObject::Array(vec![
                PdfObject::Integer(0),
                PdfObject::Integer(0),
                PdfObject::Integer(612),
                PdfObject::Integer(792),
            ]),
        );
        let page_ref = writer.add_object(PdfObject::Dict(page));

        // Pages
        let mut pages = PdfDict::new();
        pages.insert(b"Type".to_vec(), PdfObject::Name(b"Pages".to_vec()));
        pages.insert(
            b"Kids".to_vec(),
            PdfObject::Array(vec![PdfObject::Reference(page_ref)]),
        );
        pages.insert(b"Count".to_vec(), PdfObject::Integer(1));
        let pages_ref = writer.add_object(PdfObject::Dict(pages));

        // Catalog
        let mut catalog = PdfDict::new();
        catalog.insert(b"Type".to_vec(), PdfObject::Name(b"Catalog".to_vec()));
        catalog.insert(b"Pages".to_vec(), PdfObject::Reference(pages_ref));
        let catalog_ref = writer.add_object(PdfObject::Dict(catalog));

        let pdf =
            crate::writer::serialize::serialize_pdf(&writer.objects, (1, 7), &catalog_ref, None)
                .unwrap();

        // Compress with low preset (triggers serialize roundtrip)
        let (compressed, _) = compress_pdf(&pdf, &CompressOptions::preset_low()).unwrap();

        // Re-parse and verify the font name survived
        let reparsed = PdfDocument::from_bytes(compressed).unwrap();
        let pages = crate::page::collect_pages(&reparsed).unwrap();
        assert_eq!(pages.len(), 1);

        // Find the font object and check BaseFont
        let page_obj = reparsed.resolve(&pages[0].page_ref).unwrap();
        if let PdfObject::Dict(pd) = &page_obj {
            let res = match pd.get(b"Resources") {
                Some(PdfObject::Dict(d)) => d.clone(),
                Some(PdfObject::Reference(r)) => {
                    if let PdfObject::Dict(d) = reparsed.resolve(r).unwrap() {
                        d
                    } else {
                        panic!()
                    }
                }
                _ => panic!("No Resources"),
            };
            let fonts = match res.get(b"Font") {
                Some(PdfObject::Dict(d)) => d.clone(),
                Some(PdfObject::Reference(r)) => {
                    if let PdfObject::Dict(d) = reparsed.resolve(r).unwrap() {
                        d
                    } else {
                        panic!()
                    }
                }
                _ => panic!("No Font dict"),
            };
            let f1_ref = match fonts.get(b"F1") {
                Some(PdfObject::Reference(r)) => r.clone(),
                _ => panic!("No F1 font"),
            };
            let font = reparsed.resolve(&f1_ref).unwrap();
            if let PdfObject::Dict(fd) = &font {
                let basefont = fd.get_name(b"BaseFont").expect("BaseFont should exist");
                assert_eq!(
                    basefont, b"Pretendard Black",
                    "Font name with space must survive compression roundtrip"
                );
            } else {
                panic!("Font should be Dict");
            }
        }
    }

    /// Compression with string containing parentheses must not corrupt data.
    #[test]
    fn test_compress_string_with_special_chars() {
        let pdf = create_text_pdf(1);
        let (compressed, _) = compress_pdf(&pdf, &CompressOptions::preset_low()).unwrap();

        // Must produce valid PDF
        assert!(compressed.starts_with(b"%PDF"));
        let reparsed = PdfDocument::from_bytes(compressed).unwrap();
        let pages = crate::page::collect_pages(&reparsed).unwrap();
        assert_eq!(pages.len(), 1);
    }

    // ── Preset identity (issue #6) ──────────────────────────────────
    //
    // Each preset promises a tier of behavior to its users. These tests
    // pin those promises down by checking externally-visible effects, not
    // internal flag values, so the tests survive implementation changes.

    /// `low` preset is non-destructive: page count, image count, and text
    /// are preserved, no images re-encoded, no metadata stripped, and the
    /// output stays within a small size envelope of the input.
    #[test]
    fn test_preset_low_identity() {
        let pdf = create_pdf_with_jpeg(200, 200, 95);
        let original_size = pdf.len();
        let original_analysis = analyze_pdf(&pdf).unwrap();

        let (compressed, stats) = compress_pdf(&pdf, &CompressOptions::preset_low()).unwrap();

        assert!(compressed.starts_with(b"%PDF"));
        // Size envelope: low must not blow up the file
        assert!(
            compressed.len() <= original_size * 105 / 100,
            "low must stay within +5% of input ({} vs {})",
            compressed.len(),
            original_size,
        );
        // Page and image count preserved
        let new_analysis = analyze_pdf(&compressed).unwrap();
        assert_eq!(new_analysis.pages, original_analysis.pages);
        assert_eq!(new_analysis.images, original_analysis.images);
        // low does not touch images or metadata
        assert_eq!(
            stats.images_recompressed, 0,
            "low must not re-encode images"
        );
        assert_eq!(
            stats.metadata_items_stripped, 0,
            "low must not strip metadata"
        );
        assert_eq!(stats.images_grayscaled, 0, "low must not grayscale images");
    }

    /// `medium` preset adds image re-encoding on top of low's promises.
    /// Input must be above preset_medium's skip_below_bytes threshold (10_000).
    #[test]
    fn test_preset_medium_identity() {
        let pdf = create_pdf_with_jpeg(1000, 1000, 95);
        let original_size = pdf.len();
        let original_analysis = analyze_pdf(&pdf).unwrap();

        let (compressed, stats) = compress_pdf(&pdf, &CompressOptions::preset_medium()).unwrap();

        assert!(compressed.starts_with(b"%PDF"));
        // Re-encoding must yield a smaller file
        assert!(
            compressed.len() < original_size,
            "medium must shrink the file ({} vs {})",
            compressed.len(),
            original_size,
        );
        // Page and image count preserved
        let new_analysis = analyze_pdf(&compressed).unwrap();
        assert_eq!(new_analysis.pages, original_analysis.pages);
        assert_eq!(new_analysis.images, original_analysis.images);
        // medium's defining promise: at least one image re-encoded
        assert!(
            stats.images_recompressed > 0,
            "medium must re-encode at least one image"
        );
        // medium does not strip metadata or grayscale
        assert_eq!(
            stats.metadata_items_stripped, 0,
            "medium must not strip metadata"
        );
        assert_eq!(
            stats.images_grayscaled, 0,
            "medium must not grayscale images"
        );
    }

    /// Like `create_pdf_with_jpeg` but renders the image at a smaller
    /// display size so its effective DPI exceeds preset_high's 150 DPI cap.
    fn create_pdf_with_jpeg_at(
        image_w: u32,
        image_h: u32,
        quality: u8,
        draw_w_pt: f64,
        draw_h_pt: f64,
    ) -> Vec<u8> {
        let jpeg_data = create_test_jpeg(image_w, image_h, quality);
        let mut doc = DocumentBuilder::new();
        let font = doc.add_standard_font("Helvetica");
        let (_img_name, img_ref) =
            crate::writer::document::embed_jpeg(&mut doc, &jpeg_data).unwrap();
        let mut page = PageBuilder::new(612.0, 792.0);
        #[allow(deprecated)]
        page.add_font(font.resource_name(), "Helvetica");
        page.add_image("Im1", img_ref);
        page.draw_image("Im1", 72.0, 400.0, draw_w_pt, draw_h_pt);
        doc.add_page(page);
        doc.build().unwrap()
    }

    /// `high` preset adds downscaling on top of medium's promises.
    /// Input image is large enough (2000×2000) and rendered at a small display
    /// size (200×200 pt → ~720 DPI effective) so high's 150 DPI cap triggers.
    #[test]
    fn test_preset_high_identity() {
        let pdf = create_pdf_with_jpeg_at(2000, 2000, 95, 200.0, 200.0);
        let original_size = pdf.len();
        let original_analysis = analyze_pdf(&pdf).unwrap();

        let (compressed, stats) = compress_pdf(&pdf, &CompressOptions::preset_high()).unwrap();

        assert!(compressed.starts_with(b"%PDF"));
        assert!(
            compressed.len() < original_size,
            "high must shrink the file ({} vs {})",
            compressed.len(),
            original_size,
        );
        // Page and image count preserved
        let new_analysis = analyze_pdf(&compressed).unwrap();
        assert_eq!(new_analysis.pages, original_analysis.pages);
        assert_eq!(new_analysis.images, original_analysis.images);
        // Re-encoding still happens (carried from medium)
        assert!(stats.images_recompressed > 0);
        // high's defining promise: at least one image downscaled
        assert!(
            stats.images_downscaled > 0,
            "high must downscale at least one image"
        );
    }

    /// Like `create_pdf_with_jpeg` but adds an XMP metadata stream in the
    /// catalog so preset_extreme has something to strip. (The strip pass
    /// targets the catalog `/Metadata` key, not the trailer Info dict.)
    fn create_pdf_with_metadata_and_jpeg(image_w: u32, image_h: u32, quality: u8) -> Vec<u8> {
        let jpeg_data = create_test_jpeg(image_w, image_h, quality);
        let mut doc = DocumentBuilder::new();
        doc.set_xmp_metadata(
            "Identity Test PDF",
            "Compression Test Author",
            "Preset identity verification",
            "compress.rs test suite",
        );
        let font = doc.add_standard_font("Helvetica");
        let (_img_name, img_ref) =
            crate::writer::document::embed_jpeg(&mut doc, &jpeg_data).unwrap();
        let mut page = PageBuilder::new(612.0, 792.0);
        #[allow(deprecated)]
        page.add_font(font.resource_name(), "Helvetica");
        page.add_image("Im1", img_ref);
        page.draw_image("Im1", 72.0, 400.0, image_w as f64, image_h as f64);
        doc.add_page(page);
        doc.build().unwrap()
    }

    /// `extreme` preset adds metadata stripping and/or grayscale conversion
    /// on top of medium's image re-encoding. Either signal is sufficient
    /// because extreme's character is "drop everything non-essential".
    #[test]
    fn test_preset_extreme_identity() {
        let pdf = create_pdf_with_metadata_and_jpeg(1000, 1000, 95);
        let original_size = pdf.len();
        let original_analysis = analyze_pdf(&pdf).unwrap();

        let (compressed, stats) = compress_pdf(&pdf, &CompressOptions::preset_extreme()).unwrap();

        assert!(compressed.starts_with(b"%PDF"));
        assert!(
            compressed.len() < original_size,
            "extreme must shrink the file ({} vs {})",
            compressed.len(),
            original_size,
        );
        // Page and image count preserved
        let new_analysis = analyze_pdf(&compressed).unwrap();
        assert_eq!(new_analysis.pages, original_analysis.pages);
        assert_eq!(new_analysis.images, original_analysis.images);
        // Re-encoding still happens (carried from medium)
        assert!(stats.images_recompressed > 0);
        // extreme's defining promise: aggressive stripping — either metadata
        // items removed or images grayscaled (or both).
        assert!(
            stats.metadata_items_stripped > 0 || stats.images_grayscaled > 0,
            "extreme must strip metadata or grayscale images (got stripped={}, grayscaled={})",
            stats.metadata_items_stripped,
            stats.images_grayscaled,
        );
    }
}
