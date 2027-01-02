<img alt="justpdf" src="https://raw.githubusercontent.com/kihyun1998/justpdf/master/logo/readme/justpdf-readme-light.png" width="320">

# justpdf-core

Core PDF engine for the [justpdf](https://github.com/kihyun1998/justpdf) project.

Pure Rust PDF library — parsing, writing, text extraction, compression, encryption, digital signatures, and more.

## Usage

Add to your `Cargo.toml`:

```toml
[dependencies]
justpdf-core = "0.2"
```

### Example — Read & Extract

```rust
use justpdf_core::PdfDocument;

let doc = PdfDocument::open(std::path::Path::new("input.pdf"))?;
let pages = justpdf_core::page::collect_pages(&doc)?;
println!("Pages: {}", pages.len());

let text = justpdf_core::text::extract_all_text_string(&doc)?;
println!("{text}");
```

### Example — Compress

```rust
use justpdf_core::writer::compress::{compress_pdf, CompressOptions};

let pdf_data = std::fs::read("input.pdf")?;
let options = CompressOptions::from_preset("high").expect("known preset");
let (compressed, stats) = compress_pdf(&pdf_data, &options)?;

println!(
    "{} → {} bytes ({:.1}% smaller)",
    stats.original_size,
    stats.compressed_size,
    (1.0 - stats.compressed_size as f64 / stats.original_size as f64) * 100.0,
);
std::fs::write("output.pdf", &compressed)?;
```

## Features

- **PDF parsing & writing** — incremental updates, object streams, cross-reference streams
- **Unicode text on pages** — caller-supplied TrueType fonts (`.ttf`, `.ttc` faces) embedded as subset Type0 fonts with fallback chains, so Korean, Japanese, Chinese and Cyrillic text draws and extracts back (no shaping or bidi yet)
- **Text extraction** — Unicode, CJK, ToUnicode CMap support, Adobe's predefined CMaps (`90ms-RKSJ-H`, `UniJIS-UCS2-H`, …) and CJK character collections, for fonts without ToUnicode
- **Compression engine** (`high` strips metadata and `extreme` also embedded files and JavaScript, except what a declared PDF/A, PDF/UA or associated file needs) — JPEG re-encoding, image downscaling, font subsetting, stream dedup, Flate re-compression, unused-resource removal, metadata stripping, grayscale conversion, DPI-aware scaling
- **4 compression presets** — `low`, `medium`, `high`, `extreme` + fully custom options (encrypted input must be decrypted first)
- **Encryption & decryption** — RC4, AES-128, AES-256 (R2–R6)
- **Digital signatures** — sign, detect, verify (PKCS#7/CMS; verification supports RSA with SHA-256/384/512)
- **Visible signature appearance** — Form XObject generation
- **RFC 3161 timestamps** — timestamp request/response helpers
- **Annotations & forms** — AcroForm fields, widget annotations
- **Optional Content Groups (OCG)** — layers, visibility control
- **Font subsetting** — TrueType/CIDFontType2 glyph-level subsetting
- **Linearization** — fast web view detection and writing (hint tables are experimental — #56)

### Optional Features

| Feature | Description |
|---------|-------------|
| `mmap` | Memory-mapped file I/O via `memmap2` |
| `arena` | Arena allocator via `bumpalo` for reduced allocation overhead |
| `predefined-cmaps` (default) | Adobe's 189 predefined CMaps, for Type0 fonts that name one without embedding it, and the Unicode text of the CIDs of its five character collections (about 2.9 MB in all). Without it, a name other than `Identity-H` and `Identity-V` is read as `Identity-H`, and a CID has no Unicode from its Adobe character collection |

## Repository

[https://github.com/kihyun1998/justpdf](https://github.com/kihyun1998/justpdf)

## License

MIT OR Apache-2.0

The CMap files in `cmaps/adobe/` are Adobe's, under the BSD 3-Clause licence in `cmaps/adobe/LICENSE.md`, those in `cmaps/adobe/ucs2/` under the one in `cmaps/adobe/ucs2/LICENSE.txt`.
