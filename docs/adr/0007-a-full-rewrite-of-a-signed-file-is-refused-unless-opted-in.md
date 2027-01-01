# A full rewrite of a signed file is refused unless the caller opts in

A writer that rewrites a whole document refuses a document whose `/AcroForm /SigFlags` has AppendOnly (bit 2) set, with `JustPdfError::SignedDocument`, and writes nothing. The caller opts in with `allow_invalidating_signatures`; the output then keeps the signature fields, their `/V` and `/SigFlags` as they were (a merge does not, below), so viewers show the signatures as invalid, and processing that output again is refused again. Decided by the maintainer in the grilling of #463 (2026-12-02).

## The signal

The AppendOnly bit is the only signal: catalog → `/AcroForm` (direct or indirect) → `/SigFlags` (an integer, direct or indirect) `& 2`. ISO 32000-1 Table 219 defines it: "If set, the document contains signatures that may be invalidated if the file is saved (written) in a way that alters its previous contents, as opposed to an incremental update. [...] Conforming readers may use this flag to inform a user requesting a full save that signatures will be invalidated and require explicit confirmation before continuing with the operation." (read raw in Adobe's `PDF32000_2008.pdf`, 2026-12-03). The rule is that sentence carried into a library: the refusal is the information, and the opt-in is the explicit confirmation.

`detect_signatures` is not the signal: it misses an indirect `/Fields` and an inherited `/FT`, and it parses every signature's CMS.

## Where it applies

- `DocumentModifier::build`, `build_with_xref_stream` and `save` (`allow_invalidating_signatures(&mut self)`), and the facade's `Modifier` with the same method. The bit is read once, in `from_document`, so a caller that edits `/AcroForm` before `build` does not change the answer.
- `compress_pdf` (`CompressOptions::allow_invalidating_signatures`, `false` in every preset) and `linearize` (an `allow_invalidating_signatures: bool` argument).
- Merging: `DocumentMerger::build` and `merge_documents`, and the facade's `merge` and `merge_bytes`, with an `allow_invalidating_signatures: bool` argument. One input with the bit refuses the whole merge, and the error names that input. Opted in, the output does not keep the signatures: the merged file is a new document that no signature covers, so a signature's appearance stays as plain drawing, and its widget, its field and its `/V` are left out. The signatures of an input without the bit are treated the same way, without a refusal. Decided by the maintainer on #538.
- `@kihyun1998/justpdf-wasm`: an optional `allow_invalidating_signatures` on `unlocked_copy` and `WasmMerger.build`; `signatures_append_only` lets an app ask its user first.
- CLI `compress`, `clean`, `split`, `merge`, `encrypt` and `decrypt` (`--allow-invalidating-signatures`). Without the flag a signed input exits 1 with an error that names it.
- `@kihyun1998/justpdf-compress-wasm`: a trailing optional `allow_invalidating_signatures` on `compress`, `compress_custom` and `compress_advanced`. `analyze` reports `signatures_append_only`, so an app can ask its user before it compresses.

`incremental_save` and `sign_pdf` append to the file and leave its earlier bytes as they are, so they are not affected.

## Considered options

- **Warn, and return the signatures invalidated.** Rejected: a library has no warning channel a caller is bound to read, and a signature lost in a rewrite cannot be restored from the output.
- **Switch to an incremental save where the operation allows it.** Rejected: compression, redaction and linearization change the earlier bytes by what they do, so they cannot be incremental, and a save that silently changes what it writes is a surprise of its own.
- **Refuse whenever the file holds signatures**, with or without AppendOnly. Rejected: AppendOnly is the bit the standard defines for this question; signature fields alone do not say that the signer asked for append-only saving.

## Out of scope

- `DocumentModifier::writer()` with `PdfWriter::write_to_*`, and the public `serialize_pdf*`: low-level APIs over raw objects, with no source document to read the bit from.
- Files that hold signatures without AppendOnly set pass. How common they are was not checked.
- Refusing `incremental_save` after redactions (#213) is a separate rule with its own field on `DocumentModifier`. When both apply, the opt-in is the only way to save.
