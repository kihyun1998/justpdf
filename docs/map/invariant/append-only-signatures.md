# Append-only signatures

## The fact
A function that writes a whole file again from a source document changes the file's earlier bytes, and so invalidates every signature in it. When the source's `/AcroForm /SigFlags` has AppendOnly (bit 2, ISO 32000-1 Table 219) set, such a function refuses with `JustPdfError::SignedDocument` and writes nothing, unless the caller opted in with `allow_invalidating_signatures` ([ADR 0007](../../adr/0007-a-full-rewrite-of-a-signed-file-is-refused-unless-opted-in.md)). The rule has one home, `SignedRewrite` in `writer/modify.rs` (`of` reads the bit through `sign::signatures_append_only`, `check` refuses); every site goes through it.

## Why it is cross-cutting
Full rewrites do not share one serializer: `DocumentModifier::build` and `build_with_xref_stream` write through [File serialization](../territory/file-serialization.md), and `linearize` writes its own layout. Compression and the CLI commands reach the modifier through their own entry points and pass the opt-in down. A new writer added beside these does not inherit the check, and nothing fails when it is missing: the output is a valid PDF whose signatures no longer verify.

## Territories it holds in
- [Document modifier](../territory/document-modifier.md) — `build`, `build_with_xref_stream` (and `save` through `build`) call `SignedRewrite::check` first; `from_document` reads the bit. Holds (*measured*, `tests/signed_rewrite.rs`, #463).
- [Linearization](../territory/linearization.md) — `linearize` calls `SignedRewrite::of(doc, allow).check()` first. Holds (*measured*, #463).
- [Compress pipeline](../territory/compress-pipeline.md) — `compress_pdf` passes `CompressOptions::allow_invalidating_signatures` to the modifier; the check is `build`'s. Holds (*measured*, #463).
- [Facade](../territory/facade.md) — `Modifier::allow_invalidating_signatures` forwards to the modifier. Holds (*measured*, #463).
- [CLI](../territory/cli.md) — `split`, `encrypt`, `decrypt`, `clean` and both rewrites of `compress` take the flag to the modifier or to `CompressOptions`. Holds (*measured*, #463).
- [Compress WASM](../territory/compress-wasm.md) — the three compress functions pass their trailing argument to `CompressOptions`. Holds (*measured*, #463).
- Not subject: [Incremental save](../territory/incremental-save.md) and [Digital signing](../territory/signing.md) append to the file; `merge_documents` writes a new document without `/AcroForm`, whose pages keep the signature widgets and their `/V`, not valid there (`a_certification_signature_is_merged_without_the_source_catalog`); `PdfWriter`'s raw serializers and the public `serialize_pdf*` take objects, not a document; the Python, Node, WASM and FFI bindings have no write path ([Language bindings](../territory/language-bindings.md)) (ADR 0007, Out of scope).
- A file that holds signatures without AppendOnly set is rewritten without a refusal: the bit is the only signal (ADR 0007). How common such files are was not checked.
- `incremental_save` refuses a modifier on which `apply_redactions` applied a Redact annotation, with its own field on `DocumentModifier` (`redactions_applied`, #213); a signed document with redactions applied then has no save but a full rewrite with the opt-in (ADR 0007, Out of scope; *measured*, `append_only_with_redactions_applied_saves_only_by_an_opted_in_rewrite`; [Incremental save](../territory/incremental-save.md), [Redaction](../territory/redaction.md)).

## What a violation looks like
Before #463 every site above rewrote a signed file and returned success: a file signed by `sign_pdf` and passed to `build` or `compress_pdf` came out with `/SigFlags 3` still set and its signature no longer covering the bytes (inferred; the tests in `tests/signed_rewrite.rs` failed against the code before the guard, *measured* 2026-12-02).

## Discovery history
2026-11-01, while linking signatures into the document (#37): `sign_pdf` started setting AppendOnly, and a search found no writer reading `/SigFlags`; filed as #463. 2026-12-02, the maintainer chose refusal with an opt-in; #463 put the rule in `SignedRewrite` and checked each site above.

## Where it will recur
**Any new function that writes a whole file from a `PdfDocument` or a `DocumentModifier`** is subject: call `SignedRewrite::check` (or go through `DocumentModifier::build`) before writing, and take the opt-in as an argument or option named `allow_invalidating_signatures`. The half a tool can see: `rg 'fn (build|linearize|save|serialize_writer)' justpdf-core/src/writer` and `rg 'SignedRewrite' justpdf-core/src` — every whole-file writer in the first list that takes a document should appear in the second. The half a tool cannot see: a caller that takes `DocumentModifier::writer()` and serializes the objects itself, outside the modifier.
