# Aggregate — Language bindings

**This note owns no detail.** How the four thin adapters for calling the Rust API from other languages relate.

| Concept | Note |
|---|---|
| C ABI + hand-written header | [ffi-binding](ffi-binding.md) |
| PyO3 / maturin | [python-binding](python-binding.md) |
| wasm-bindgen general-purpose module | [wasm-binding](wasm-binding.md) |
| napi-rs | [node-binding](node-binding.md) |

## Why they sit together
All four wrap **the same narrow core+render subset** — open, authenticate, page count, text extraction, PNG render, page size and rotation, a few `/Info` strings — each on its own. They do not call each other and do not use the [Facade](facade.md): each `lib.rs` calls `PdfDocument`, `page::get_page`/`page_count`, `text::extract_*_string` and `justpdf_render::render_page` directly, and Python, Node and WASM each carry their own copy of `get_info_string` (inferred, read 2026-10-30). So a change to the core or render public API has to be fixed four times, and a fix to one binding's decoding or error mapping does not reach the others. [ADR-0002](../../adr/0002-language-bindings-outside-workspace.md) groups these four as general bindings. Only the WASM binding has a write path, `unlocked_copy` and `WasmMerger` (#538), and it passes the opt-in of the refusal of a full rewrite of a signed file ([ADR 0007](../../adr/0007-a-full-rewrite-of-a-signed-file-is-refused-unless-opted-in.md)) to core; the other three write nothing, so the refusal does not reach them. Their `JustPdfError` matches end in a wildcard arm (inferred, read 2026-12-03).

## Which side of the workspace each is on
[ADR-0002](../../adr/0002-language-bindings-outside-workspace.md)'s second criterion decides, and the manifests follow it: ffi inside, python, node and wasm outside (*measured* 2027-01-01). The maintainer decided it on #36 (2026-10-02).

Command to check: `grep -n members Cargo.toml; grep -c '^\[workspace\]' justpdf-{ffi,python,wasm,node}/Cargo.toml` gives 0, 1, 1, 1.

## What CI sees
ffi is compiled and tested by the `--workspace` jobs, on the Linux host only. Python, node and wasm have a job each; what those catch and leave out is in [CI](ci.md).

## Page size and rotation
Every binding's page size is the visible box (CropBox, else MediaBox) before `/Rotate`, while rendered output applies the rotation (#54), so at 90 or 270 the image is height × width. Each binding gives the rotation beside it, through core's `normalize_rotation`, the function the renderer uses ([Page tree](page-tree.md)): Python `Page.rotation`, Node `pageRotation`, WASM `page_rotation`, C `justpdf_page_rotation`. A 600 × 200 page with `/Rotate 90` gives 600, 200 and 90 and renders 200 × 600 at 72 dpi in all four (*measured* 2027-01-01). The maintainer's decision (#263, 2026-10-07): keep the stored size, as MuPDF's `mutool info` and the facade's boxes do, rather than switch to the displayed size or give both.

## Tests of the bindings outside the workspace
Python, Node and WASM have test files, which load the built module in its own language and need only that language's own test runner: one each, and a second in WASM for what it writes and throws (`write.test.cjs`). No CI job runs these three, and `cargo test --workspace` does not reach them.

They and the FFI crate's test read `justpdf-core/tests/fixtures/rotated_pages.pdf` and, for what each page gives, `rotated_pages.txt`: rotation, image width and image height at 72 dpi, one page a line. `build_rotated_pages` in `generate_fixtures.rs` holds each page beside its expected line and writes both files.

Run in the binding's folder (*measured* 2027-01-01 with debug builds on macOS, Node 24.11.1, CPython 3.12):

- `justpdf-python`: `maturin develop`, then `python tests/test_page_rotation.py`
- `justpdf-node`: `npm install`, `npx napi build`, then `node --test test/*.test.js`
- `justpdf-wasm`: `wasm-pack build --target nodejs`, then `node --test tests/*.test.cjs`
