# General-purpose WASM binding

## What it is
Exposes `WasmDocument` (constructor from bytes, authenticate, page count, version, text, PNG render, page size and rotation, Title/Author, an unencrypted copy, and four facts about what a copy or a merge loses) and `WasmMerger` (documents and photos into one PDF) through wasm-bindgen (crate `justpdf-wasm`). A different crate from the compression-only [Compress WASM](compress-wasm.md), which is inside the workspace by ADR-0002's criterion.

## Governing decisions
- [ADR-0002](../../adr/0002-language-bindings-outside-workspace.md) — a general binding that needs wasm-pack, so it is outside the workspace ([aggregate](language-bindings.md#which-side-of-the-workspace-each-is-on)).

## Design model
Status: only from reading the source, except what is marked *measured*. Two test files run the module ([how to run it](language-bindings.md#tests-of-the-bindings-outside-the-workspace)).
- It type-checks for the host and for `wasm32-unknown-unknown` (*measured* 2027-01-01). The direct `getrandom` dependency is there only for its `js` feature ([Wasm randomness](../invariant/wasm-randomness.md)).
- Its `Cargo.lock` was made from the root one, so the versions it shares with the workspace started out the same as those CI tests (#36).
- There is no `js_name` rename, so the class names on the JS side are `WasmDocument` and `WasmMerger`, and method names stay snake_case (`page_text`, `render_page_png`, `page_width`) — the README and mdBook use those names.
- **Errors** (`Thrown`): every function that fails throws a JS `Error` with a `code`: `incorrect_password`, `encrypted_document`, `signed_document`, `invalid_image`, `empty_merge`, `page_out_of_range`, and `pdf_error` for the rest. One that a merge input caused takes the code of its cause, and an `index` from `JustPdfError::MergeInput`. The names are the maintainer's (#538); until then a caller got a string. The package's TypeScript types have them as the interface `JustPdfError` (*measured*, `every error is an Error with a code`).
- **Writing** (#538): `unlocked_copy` is `DocumentModifier::build` without encryption, and `WasmMerger` wraps core's `DocumentMerger` ([Document modifier](document-modifier.md)). Both take the opt-in of [Append-only signatures](../invariant/append-only-signatures.md) as an optional argument.
- **The four facts** (`signatures_append_only`, `has_outlines`, `has_form_fields`, `has_attachments`) throw `encrypted_document` while the document is locked, where a `false` would be a guess (*measured*). They read the same parts a merge leaves out; page labels are left out without a fact.
- `page_width`/`page_height` are the CropBox (else MediaBox) before `/Rotate`, `page_rotation` the rendered rotation ([aggregate](language-bindings.md#page-size-and-rotation)).
- `title`/`author` are read by the binding's own `get_info_string` as lossy UTF-8 — see [Text string encoding](../invariant/text-string-encoding.md).
- Outside input: a byte slice from JS, copied (`data.to_vec()`); the binding adds no size bound and core's limits apply ([Document access](document-access.md)).

## Code
- `justpdf-wasm/Cargo.toml` — `getrandom` (feature `js`)
- `justpdf-wasm/src/lib.rs` — `WasmDocument`, `WasmDocument::new`, `page_count`, `version`, `is_encrypted`, `authenticate`, `text`, `page_text`, `render_page_png`, `page_width`, `page_height`, `page_rotation`, `title`, `author`, `signatures_append_only`, `has_outlines`, `has_form_fields`, `has_attachments`, `unlocked_copy`, `unlocked`, `get_info_string`, `WasmMerger`, `add_document`, `add_image`, `build`
- `justpdf-wasm/src/error.rs` — `Thrown`, `code`, the TypeScript interface `JustPdfError`
- `justpdf-wasm/tests/page_rotation.test.cjs` — page size, rotation and rendered size
- `justpdf-wasm/tests/write.test.cjs` — the unencrypted copy, merging, the facts and the errors

## Reference behaviour
**None.**

## Cross-cutting invariants
- [Append-only signatures](../invariant/append-only-signatures.md) — `unlocked_copy` and `WasmMerger.build`.
- [Text string encoding](../invariant/text-string-encoding.md) — `get_info_string` reads `/Info` values as lossy UTF-8.
- [Wasm randomness](../invariant/wasm-randomness.md) — its `Cargo.toml` turns on `getrandom`'s `js` feature.

## Blast radius
- [Document access](document-access.md), [Text extraction](text-extraction.md), [Render API](render-api.md) — wrapped directly; a signature change there breaks this crate, which only the `check-wasm` job sees ([CI](ci.md)).
- [Document modifier](document-modifier.md) — `DocumentModifier` and `DocumentMerger` are wrapped; a new `JustPdfError` variant reaches JS as `pdf_error` until `code` names it.
- [Language bindings](language-bindings.md) — the same calls wrapped separately in three other bindings.
- [Published docs](published-docs.md) — the README, mdBook and crate README examples use `WasmDocument` and snake_case method names; adding a `js_name` changes all of them.
- [Compress WASM](compress-wasm.md) — the two wasm crates share a target and a toolchain (wasm-bindgen) but sit on opposite sides of the workspace boundary; a workspace-level change for one does not reach the other.
- [CI](ci.md) — `check-wasm` type-checks it for wasm32.

## Known holes / open
- `unlocked_copy` leaves out an object that cannot be read, as `DocumentModifier` does, and JS has no way to ask for `unreadable_objects` (inferred; the package README says so).
- No job runs the built package; CI only type-checks it ([Crate publishing](crate-publishing.md) has how it is published).
