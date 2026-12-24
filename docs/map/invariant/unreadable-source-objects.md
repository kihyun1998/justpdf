# Unreadable source objects

## The fact
A function that writes a whole file again from a source document leaves out every object it cannot read, and a reference to it reads as `Null` in the output (ISO 32000-1 §7.3.10). It must say which objects those are: the output is a valid PDF, so nothing else shows the loss (#97). An object the xref lists but the file does not hold is one of them (#109), so the copy loops call `PdfDocument::resolve_held` and not `resolve` ([Document access](../territory/document-access.md)).

## Why it is cross-cutting
Full rewrites do not share one copy loop: `DocumentModifier::from_document` copies through `source_objects`, and `linearize` has its own loop over `object_refs()`. Each product carries the list to its own surface. A surface that does not carry it reports success for a file with objects missing.

## Territories it holds in
- [Document modifier](../territory/document-modifier.md) — `from_document` records, `unreadable_objects` returns. Holds (*measured*, `test_from_document_lists_the_objects_it_could_not_read_by_number`).
- [Compress pipeline](../territory/compress-pipeline.md) — `compress_pdf` copies the list to `CompressStats::unreadable_objects`. Holds (*measured*, `test_compress_reports_the_objects_it_could_not_read`).
- [Facade](../territory/facade.md) — `Modifier::unreadable_objects` forwards. Holds (*measured*, `test_modify_lists_the_objects_it_could_not_read`).
- [CLI](../territory/cli.md) — the five commands that rewrite carry the list to stderr and the exit code. Holds (*measured*, `tests/unreadable.rs`).
- [Compress WASM](../territory/compress-wasm.md) — the result carries it. Holds (*measured*, `compress_counts_the_objects_it_could_not_read`).
- [Linearization](../territory/linearization.md) — **does not hold**: `linearize` skips an object whose `resolve_held` fails and returns only the bytes (*measured* 2026-12-23: object 10 in a corrupt object stream, `Ok`, and `Null` in the output). Noted on #56.
- Not subject: [Incremental save](../territory/incremental-save.md) appends to the source instead of writing it again; `merge_documents` copies through `deep_copy_object`, which returns the error (*measured*, `test_an_object_missing_from_the_file_is_not_copied_as_null`).

## What a violation looks like
Exit 0, no message, and a reference in the output that resolves to `Null`. Before #97 the CLI did this on a catalog whose `/Probe` was in an object stream with corrupt Flate data (*measured* 2026-12-23 with `clean`, `compress`, `encrypt` and `split`).

## Discovery history
2026-09-27, while fixing AES decryption (#32): `decrypt` of a file with encrypted object streams lost the catalog's `/Probe` and `/Info` with exit 0; filed as #97. 2026-10-07, the maintainer chose to continue and report, as qpdf does. 2026-12-23, #97 also covered `compress` of an unencrypted file, which the first list of callers had missed. 2026-12-23, #109 made `resolve` return `Null` for an object found nowhere; with `resolve` left in the copy loop, `test_from_document_lists_the_objects_it_could_not_read_by_number` fails (*measured*).

## Where it will recur
**Any new function that writes a whole file from a `PdfDocument`, and any new product surface over one that exists.** The half a tool can see: `git grep -nE 'object_refs\(\)|from_document\(' -- '*/src/*.rs'` — each copy loop has to call `resolve_held`, not `resolve`, and keep its `Err` side, and each caller that writes a file has to pass the list on. The half a tool cannot see: a caller that writes the output and ignores `unreadable_objects`; nothing marks the list as unread.
