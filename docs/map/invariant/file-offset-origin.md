# File offset origin

## The fact
An offset written in a PDF (`startxref`, an xref entry, `/Prev`, `/XRefStm`) counts from `Xref::origin`, not from byte 0 of the file. The origin is 0, or the position of the `%PDF-` header where bytes come before it. Code that reads at such an offset slices the file at the origin first, and code that writes one subtracts the origin from the position in its output buffer. **`/ByteRange` is the exception**: it counts from byte 0 of the file, leading bytes included. How the origin is chosen is in [Xref](../territory/xref.md).

## Why it is cross-cutting
The reader of the sections, the reader of the objects and the writer of appended sections each turn an offset into a position or back, and none calls another. Nearly every file has its header at byte 0, where a missed subtraction changes nothing and no test notices.

## Territories it holds in
- [Xref](../territory/xref.md) — `load_xref` passes the file from its origin to `load_xref_at`, which follows `/Prev` and `/XRefStm` in it. Holds (*measured*, `tests/leading_bytes.rs`).
- [Document access](../territory/document-access.md) — every read through `data_from_origin`. Holds (*measured*, the unit tests of `parser.rs` named there).
- [Incremental save](../territory/incremental-save.md), [Signing](../territory/signing.md) — every appended entry and the new `startxref`, in `UpdateSection::append_to` for both; `/Prev` is the old `startxref` as written. Holds (*measured*: leaving the origin out of any one of them failed a named test, 2027-01-01).
- Not subject: a full rewrite and [Linearization](../territory/linearization.md) write no bytes before the header, and [Repair](../territory/repair.md) says what a rebuild counts from. `read_linearization` returns `/H`, `/T`, `/E` and `/L` as the file gives them, and no code reads the file at them (inferred, `git grep -n "hint_offset\|main_xref_offset"`, 2027-01-01).

## What a violation looks like
- Before #545 everything counted from byte 0, and a file with 100 bytes in front whose offsets count from its header was refused (*measured* 2027-01-01).
- A wrong xref entry does not show in what `resolve` returns: the object is found by its header instead ([Document access](../territory/document-access.md)). Only the count of header searches tells (`HEADER_INDEX_BUILDS`).

## Discovery history
2027-01-01, #545: files with bytes before their header, which macOS, MuPDF, PDFium, pdf.js and qpdf open.

## Where it will recur
**Any code that reads the file at a number the file gives, or writes the position of something it appended.** The half a tool can see: `git grep -n "raw_data()\|data_from_origin\|buf.len()" justpdf-core/src/parser.rs justpdf-core/src/sign justpdf-core/src/writer/modify.rs justpdf-core/src/writer/incremental.rs`. The half it cannot: whether a position is then written as an offset or as a `/ByteRange`.
