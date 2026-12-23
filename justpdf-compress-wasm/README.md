<img alt="justpdf" src="https://raw.githubusercontent.com/kihyun1998/justpdf/master/logo/readme/justpdf-readme-light.png" width="320">

# justpdf-compress-wasm

PDF compression WASM module for the [justpdf](https://github.com/kihyun1998/justpdf) project.

Compress PDFs entirely in the browser — no server required, no data leaves the client.

## Features

- **4 presets** — `low`, `medium`, `high`, `extreme`
- **Image optimization** — JPEG re-encoding, downscaling, grayscale conversion (grayscale via `compress_advanced` only; no preset enables it)
- **Font subsetting** — keep only used glyphs
- **Stream optimization** — Flate re-compression, duplicate dedup
- **Structure cleanup** — unused resource removal, metadata stripping, GC
- **DPI-aware downscaling** — CTM-based effective DPI calculation
- **Detailed stats** — images processed, fonts subsetted, bytes saved, etc.

## Build

```bash
cargo install wasm-pack
wasm-pack build --target web
```

## Usage (JavaScript)

```javascript
import init, { compress, compress_advanced, analyze } from './pkg/justpdf_compress_wasm.js';

await init();

const response = await fetch('document.pdf');
const bytes = new Uint8Array(await response.arrayBuffer());

// Analyze without compressing
const info = analyze(bytes);
console.log(`Pages: ${info.pages}, Images: ${info.images}`);

// A signed PDF is refused unless the user agrees to invalidate its signatures
const allow = info.signatures_append_only
  ? confirm('Compressing invalidates the signatures in this PDF. Continue?')
  : false;
if (info.signatures_append_only && !allow) {
  throw new Error('kept the signed PDF as it is');
}

// Compress with preset
const result = compress(bytes, 'high', allow);
console.log(`${result.original_size} → ${result.compressed_size} (${(result.ratio * 100).toFixed(1)}%)`);

// Download compressed PDF
const blob = new Blob([result.data()], { type: 'application/pdf' });
const url = URL.createObjectURL(blob);

// Compress with full control
const advanced = compress_advanced(
  bytes,
  65,     // jpeg_quality 1-100 (0 = unset; images are still re-encoded at 75 when max_dpi > 0; values are not range-checked — #57)
  150.0,  // max_dpi (0 = no downscaling)
  true,   // font_subsetting
  true,   // remove_unused_resources
  true,   // strip_metadata
  false,  // strip_extras
  false,  // grayscale
  allow,  // allow_invalidating_signatures
);
```

## API

### `compress(data, preset, allow_invalidating_signatures?)`

Compress with a preset (`"low"`, `"medium"`, `"high"`, `"extreme"`). `high` also strips metadata, and `extreme` embedded files and JavaScript as well. What a declared standard needs stays: a PDF that declares PDF/A, or associated files (Factur-X/ZUGFeRD invoices), keeps its XMP, output intents and embedded files, PDF/A level A and PDF/UA keep the structure tree, and PDF/UA the files its structure elements name. `conformance_preserved` on the result says so. The declaration is read, not validated.

Compressing rewrites the whole file, which invalidates its signatures. A PDF whose `/SigFlags` has AppendOnly set (`analyze(data).signatures_append_only`) is refused with an error string unless `allow_invalidating_signatures` is `true`; omitted, it is `false`. The same holds for `compress_custom` and `compress_advanced`.

### `compress_custom(data, jpeg_quality, max_dpi, allow_invalidating_signatures?)`

Compress with custom JPEG quality and DPI settings (`max_dpi` 0 = no downscaling). Other options are fixed: font subsetting and unused-resource removal on, metadata/extras stripping off, images under 5,000 bytes skipped.

### `compress_advanced(data, jpeg_quality, max_dpi, font_subsetting, remove_unused_resources, strip_metadata, strip_extras, grayscale, allow_invalidating_signatures?)`

Control over most compression options. Fixed: structural cleanup and stream recompression on, images under 5,000 bytes skipped.

### `analyze(data)`

Analyze a PDF without compressing. Returns `pages`, `images`, `total_image_bytes`, `is_encrypted`, and `signatures_append_only` (whether compressing is refused unless allowed; `false` for an encrypted PDF that does not open without a password, since its `/AcroForm` cannot be read).

### CompressResult

| Property | Description |
|---|---|
| `data()` | Compressed PDF bytes |
| `original_size` | Original file size |
| `compressed_size` | Compressed file size |
| `ratio` | Compression ratio (0.0~1.0, lower = more compression) |
| `images_found` | Number of images found |
| `images_recompressed` | Images re-encoded |
| `images_downscaled` | Images downscaled |
| `images_skipped` | Images skipped |
| `images_grayscaled` | Images converted to grayscale |
| `duplicates_removed` | Duplicate streams removed |
| `objects_removed_gc` | Objects removed by GC |
| `streams_recompressed` | Streams re-compressed |
| `fonts_subsetted` | Fonts subsetted |
| `unused_resources_removed` | Unused resources removed |
| `metadata_items_stripped` | Places metadata, embedded files or JavaScript were removed from |
| `conformance_preserved` | The declared standards stripping left something in place for, such as `"PDF/A-3B, associated files"`; `undefined` when it held nothing back |
| `unreadable_objects` | How many of the PDF's objects could not be read and are not in the output |

## Repository

[https://github.com/kihyun1998/justpdf](https://github.com/kihyun1998/justpdf)

## License

MIT OR Apache-2.0
