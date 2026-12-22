# Changelog

All notable changes to this project will be documented in this file.

## [0.1.5] - 2026-12-22 (justpdf-core)

0.1.4 with its two image codecs replaced. Every version of justjp2 0.1 and of
justbig2 up to 0.2 is yanked, so 0.1.4 no longer resolves in a new project.

### Changed
- justpdf-core depends on justbig2 0.3 and justjp2 0.2
- **JPEG 2000 (`JPXDecode`) images decode**: justjp2 0.1 refused standard
  codestreams. Each component is placed on the image's grid and scaled to
  8 bits
- **JBIG2**: a stream that breaks ITU-T T.88, or holds a region justbig2 does
  not decode, is `StreamDecode` instead of an image with parts missing
- A JPX or JBIG2 image whose decode would allocate more than `i32::MAX` bytes,
  or whose size is 0 or needs an RGBA buffer longer than that, is
  `StreamDecode`

## [0.1.4] - 2026-05-08 (justpdf-core)

### Fixed
- **ObjStm `/First` off-by-one** — `load_compressed_object` inferred the
  data-section start from `tokenizer.pos()` after consuming the index
  pairs, which was off by the whitespace padding before the first
  object. Compressed objects' `abs_offset` landed one byte short
  (typically on the previous object's closing `>`), producing an
  `unexpected '>'` parse error. Affected PDFs that use object streams
  with whitespace padding before the data section — common in files
  with incremental updates. Now reads `/First` and `/N` from the dict.

## [0.1.3] - 2026-03-23 (justpdf-core)

### Added
- **Compression engine** — Ghostscript-class PDF compression with 4 presets
  - JPEG re-encoding with quality control
  - Image downscaling with DPI-aware CTM-based calculation
  - Font subsetting (TrueType/CIDFontType2)
  - Stream dedup (SHA-256), Flate re-compression (best level)
  - Unused resource removal, metadata/structure stripping
  - Object stream packing (PDF 1.5+)
  - RGB/CMYK to grayscale conversion
- **Visible signature appearance** — Form XObject generation for digital signatures
- **Signing time attribute** — UTCTime in CMS signed attributes (standard compliance)
- **RFC 3161 timestamp support** — `create_timestamp_request()` / `parse_timestamp_response()` public API
- **OCGState enum methods** — `from_name()` / `to_name()` for type-safe layer state handling

### Changed
- `SigningOptions` now supports `visible`, `appearance_rect`, `timestamp_token` fields
- OCG builder uses `OCGState` enum instead of raw byte literals

## [0.1.0] - 2026-03-20

### Added
- **Phase 0-7**: Complete PDF engine with parsing, rendering, text extraction,
  writing, annotations, forms, encryption, digital signatures, bookmarks,
  layers, ICC color management, font subsetting, CJK support, and PDF repair
- **Phase 8**: Performance optimization — interior mutability (`resolve(&self)`),
  multi-threaded rendering (rayon), tile-based rendering, arena allocator,
  benchmarks
- **Phase 11.1**: High-level API crate (`justpdf`) with `Document`, `Page`,
  `Metadata`, `Modifier`, `merge()` convenience functions
- **Phase 11.2**: CLI tool (`justpdf-cli`) with info, text, render, merge,
  split, encrypt, decrypt, clean, sign subcommands
- **Phase 11.3**: Language bindings — C FFI, Python (PyO3), WASM (wasm-bindgen)
- **Phase 11.4**: Examples, documentation, async support
