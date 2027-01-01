# Aggregate — Language bindings

**This note owns no detail.** How the four thin adapters for calling the Rust API from other languages relate.

| Concept | Note |
|---|---|
| C ABI + hand-written header | [ffi-binding](ffi-binding.md) |
| PyO3 / maturin | [python-binding](python-binding.md) |
| wasm-bindgen general-purpose module | [wasm-binding](wasm-binding.md) |
| napi-rs | [node-binding](node-binding.md) |

## Why they sit together
All four wrap **the same narrow core+render subset** — open, authenticate, page count, text extraction, PNG render, page size, a few `/Info` strings — each on its own. They do not call each other and do not use the [Facade](facade.md): each `lib.rs` calls `PdfDocument`, `page::get_page`/`page_count`, `text::extract_*_string` and `justpdf_render::render_page` directly, and Python, Node and WASM each carry their own copy of `get_info_string` (inferred, read 2026-10-30). So a change to the core or render public API has to be fixed four times, and a fix to one binding's decoding or error mapping does not reach the others. [ADR-0002](../../adr/0002-language-bindings-outside-workspace.md) groups these four as general bindings. None of the four has a write path, so the refusal of a full rewrite of a signed file ([ADR 0007](../../adr/0007-a-full-rewrite-of-a-signed-file-is-refused-unless-opted-in.md)) does not reach them; their `JustPdfError` matches end in a wildcard arm (inferred, read 2026-12-03).

## Which side of the workspace each is on
[ADR-0002](../../adr/0002-language-bindings-outside-workspace.md)'s second criterion decides, and the manifests follow it: ffi inside, python, node and wasm outside (*measured* 2027-01-01). The maintainer decided it on #36 (2026-10-02).

Command to check: `grep -n members Cargo.toml; grep -c '^\[workspace\]' justpdf-{ffi,python,wasm,node}/Cargo.toml` gives 0, 1, 1, 1.

## What CI sees
ffi is compiled and tested by the `--workspace` jobs, on the Linux host only. Python, node and wasm have a job each; what those catch and leave out is in [CI](ci.md).

## Page size and rotation
Every binding's page size is the visible box (CropBox, else MediaBox) before `/Rotate`, while rendered output applies the rotation since #54 (a 600×200 `/Rotate 90` page renders 200×600, CHANGELOG). Only Python exposes the rotation (`Page.rotation`, raw `/Rotate`); Node, WASM and FFI have none, so their callers cannot derive the displayed size (read 2026-10-30). Decided in #263 (maintainer, 2026-10-07): keep the stored size, add a rotation accessor to every binding returning the renderer's `normalize_rotation` value (0/90/180/270, Python's `rotation` normalised too), and document the relation. Tracked: #263
