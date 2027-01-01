# General-purpose WASM binding

## What it is
Exposes `WasmDocument` (constructor from bytes, authenticate, page count, version, text, PNG render, page size and rotation, Title/Author) through wasm-bindgen (crate `justpdf-wasm`). A different crate from the compression-only [Compress WASM](compress-wasm.md), which is inside the workspace by ADR-0002's criterion.

## Governing decisions
- [ADR-0002](../../adr/0002-language-bindings-outside-workspace.md) — a general binding that needs wasm-pack, so it is outside the workspace ([aggregate](language-bindings.md#which-side-of-the-workspace-each-is-on)).

## Design model
Status: only from reading the source, except what is marked *measured*. The one test that runs the module covers page size and rotation ([how to run it](language-bindings.md#tests-of-the-bindings-outside-the-workspace)).
- It type-checks for the host and for `wasm32-unknown-unknown` (*measured* 2027-01-01). The direct `getrandom` dependency is there only for its `js` feature ([Wasm randomness](../invariant/wasm-randomness.md)).
- Its `Cargo.lock` was made from the root one, so the versions it shares with the workspace started out the same as those CI tests (#36).
- There is no `js_name` rename, so the class name on the JS side is `WasmDocument` and method names stay snake_case (`page_text`, `render_page_png`, `page_width`) — the README and mdBook use those names.
- Every error becomes `JsValue::from_str(format!("{e}"))`: callers get a string, with no way to tell an out-of-range index from a damaged file except by its text (inferred).
- `page_width`/`page_height` are the CropBox (else MediaBox) before `/Rotate`, `page_rotation` the rendered rotation ([aggregate](language-bindings.md#page-size-and-rotation)).
- `title`/`author` are read by the binding's own `get_info_string` as lossy UTF-8 — see [Text string encoding](../invariant/text-string-encoding.md).
- Outside input: a byte slice from JS, copied (`data.to_vec()`); the binding adds no size bound and core's limits apply ([Document access](document-access.md)).

## Code
- `justpdf-wasm/Cargo.toml` — `getrandom` (feature `js`)
- `justpdf-wasm/src/lib.rs` — `WasmDocument`, `WasmDocument::new`, `page_count`, `version`, `is_encrypted`, `authenticate`, `text`, `page_text`, `render_page_png`, `page_width`, `page_height`, `page_rotation`, `title`, `author`, `get_info_string`
- `justpdf-wasm/tests/page_rotation.test.cjs` — page size, rotation and rendered size

## Reference behaviour
**None.**

## Cross-cutting invariants
- [Text string encoding](../invariant/text-string-encoding.md) — `get_info_string` reads `/Info` values as lossy UTF-8.
- [Wasm randomness](../invariant/wasm-randomness.md) — its `Cargo.toml` turns on `getrandom`'s `js` feature.

## Blast radius
- [Document access](document-access.md), [Text extraction](text-extraction.md), [Render API](render-api.md) — wrapped directly; a signature change there breaks this crate, which only the `check-wasm` job sees ([CI](ci.md)).
- [Language bindings](language-bindings.md) — the same calls wrapped separately in three other bindings.
- [Published docs](published-docs.md) — the README, mdBook and crate README examples use `WasmDocument` and snake_case method names; adding a `js_name` changes all of them.
- [Compress WASM](compress-wasm.md) — the two wasm crates share a target and a toolchain (wasm-bindgen) but sit on opposite sides of the workspace boundary; a workspace-level change for one does not reach the other.
- [CI](ci.md) — `check-wasm` type-checks it for wasm32.

## Known holes / open
- Not on crates.io or npm (measured 2026-10-30); how it is meant to be published (`wasm-pack`, per its README) is not written down.
