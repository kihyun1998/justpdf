<img alt="justpdf" src="https://raw.githubusercontent.com/kihyun1998/justpdf/master/logo/readme/justpdf-readme-light.png" width="320">

# justpdf-wasm

WebAssembly bindings for the justpdf PDF engine.

## Install

```bash
npm install @kihyun1998/justpdf-wasm
```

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
import init, { WasmDocument } from '@kihyun1998/justpdf-wasm';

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

### An unencrypted copy

```javascript
const doc = new WasmDocument(bytes);
doc.authenticate('password');
const copy = doc.unlocked_copy();
```

**The copy is not protected**: it opens without a password, and anyone who has it can read it. An object of the document that cannot be read is left out of the copy.

### One PDF from documents and photos

```javascript
import init, { WasmDocument, WasmMerger } from '@kihyun1998/justpdf-wasm';

await init();

const contract = new WasmDocument(contractBytes);
contract.authenticate('password');

const merger = new WasmMerger();
merger.add_document(contract);
merger.add_image(photoBytes); // JPEG or PNG
merger.add_document(new WasmDocument(otherBytes));
const merged = merger.build();
```

The pages come in the order the inputs are added. An encrypted document has to be opened with its password before it is added. A photo gets a page of its own, a JPEG turned upright by its EXIF orientation, in its own proportions, as large as an A4 sheet holds and without margins. The orientation in a PNG is not read.

**The merged file is not protected either**, also where an input was encrypted. It holds the pages with their annotations, and leaves out:

- outlines (bookmarks)
- form fields: a filled value still shows, but it is no longer a form
- signatures: only what they look like stays
- attached files
- page labels
- named destinations: a link to one leads nowhere
- the structure tree (tags for accessibility)
- layer settings: **what a layer that is off hides in the document shows in the merged file**

Four facts tell beforehand what a document has: `doc.has_outlines`, `doc.has_form_fields`, `doc.has_attachments` and `doc.signatures_append_only`. They throw `encrypted_document` until the document is opened with its password.

### Signed documents

Where `doc.signatures_append_only` is true, the document says its signatures survive only if nothing but an append is made to it. `unlocked_copy` and `build` then throw `signed_document`. To go on without valid signatures, pass `true`:

```javascript
doc.unlocked_copy(true);
merger.build(true);
```

### Errors

Every function that fails throws an `Error` with a `code`:

| `code` | |
|---|---|
| `incorrect_password` | the password does not open the document |
| `encrypted_document` | the document has to be opened with its password first |
| `signed_document` | the signatures would be lost, see above |
| `invalid_image` | the data is no JPEG or PNG that can be shown correctly |
| `empty_merge` | nothing was added to the merger |
| `page_out_of_range` | there is no page at the index |
| `pdf_error` | anything else, such as a damaged file |

An error that one input of a merge caused also has an `index`: the position of the input among everything added, counted from 0. An input that could not be added is not counted, and the merger can go on without it:

```javascript
try {
  merger.add_image(photoBytes);
} catch (error) {
  if (error.code !== 'invalid_image') throw error;
  console.warn(`input ${error.index} was left out: ${error.message}`);
}
```

## License

MIT or Apache-2.0. The `.wasm` file also holds Adobe's predefined CMaps (BSD-3-Clause) and the URW base 35 fonts (SIL OFL 1.1); their licences are in the npm package as `LICENSE-ADOBE-CMAPS.md`, `LICENSE-ADOBE-UCS2-CMAPS.txt` and `LICENSE-URW-FONTS.txt`.
