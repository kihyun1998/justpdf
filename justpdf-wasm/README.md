<img alt="justpdf" src="https://raw.githubusercontent.com/kihyun1998/justpdf/master/logo/readme/justpdf-readme-light.png" width="320">

# justpdf-wasm

WebAssembly bindings for the justpdf PDF engine.

## Build

```bash
# Install wasm-pack
cargo install wasm-pack

# Build for web
wasm-pack build --target web

# Build for Node.js
wasm-pack build --target nodejs
```

## Usage (JavaScript)

```javascript
import init, { WasmDocument } from './pkg/justpdf_wasm.js';

await init();

const response = await fetch('document.pdf');
const bytes = new Uint8Array(await response.arrayBuffer());

const doc = new WasmDocument(bytes);
console.log(`Pages: ${doc.page_count}`);
console.log(`Version: ${doc.version}`);

// Extract text
const text = doc.text();
console.log(text);

// Render page to PNG
const png = doc.render_page_png(0, 150.0);
const blob = new Blob([png], { type: 'image/png' });
const url = URL.createObjectURL(blob);
document.getElementById('preview').src = url;

// Page size in points and rotation (0, 90, 180 or 270)
const width = doc.page_width(0);
const height = doc.page_height(0);
const rotation = doc.page_rotation(0);
```

`page_width` and `page_height` are those of the visible box (CropBox, else MediaBox) before rotation. Where `page_rotation` gives 90 or 270, the rendered image is `page_height` wide and `page_width` tall: a 600 × 200 page with a rotation of 90 renders 200 × 600 at 72 dpi.
