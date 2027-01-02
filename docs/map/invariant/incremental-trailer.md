# Incremental trailer

## The fact
The trailer of a section appended by an incremental update **must restate the document-level keys of the original trailer (`/Root`, `/Info`, `/Encrypt`, `/ID` and so on)**. justpdf's xref reader keeps only the newest trailer and does not merge keys from earlier trailers, so a key missing from the new trailer disappears on the read side. pdf.js and MuPDF also read only the newest trailer — if the write side does not carry a key over, it disappears in other readers too.

Both write sites append their section with `UpdateSection` (`writer/incremental.rs`), which builds the new trailer with `incremental_trailer`, for a table and for the dictionary of an xref stream: it carries over every key of the previous trailer, drops the xref-stream-only keys (`/Type /W /Index /Filter /DecodeParms /Length /F /FFilter /FDecodeParms /DL`) and `/XRefStm`, then writes `/Size` (at least the previous value), `/Root`, `/Info` when needed, and `/Prev`. An xref stream then gets its own `/Type /W /Index /Filter /Length`.

**Maintainer decision (2026-09-23, #26)**: fix only the write side. The reader does not merge. Alternatives offered: reader merging (reads our own files, but they still break in pdf.js and MuPDF, and write omissions get hidden), or both. Facts offered as grounds: pdf.js `xref.js` (`topDict ||= dict`) and MuPDF `pdf_trailer` (newest section) both do not merge. The ISO 32000-2 §7.5.6 wording has not been checked against the spec text.

## Why it is cross-cutting
Two pieces of code write an incremental update (plain incremental save, signing), and neither calls the other; since #559 they share the code that writes the section. And [Xref](../territory/xref.md), which reads the result, is yet another module. Two write sites and one read site share the same assumption without calling each other.

## Territories it holds in
- [Xref](../territory/xref.md) — `load_xref_at`: keeps only the newest trailer ("First trailer wins for main keys", no merging). This is intended (decision above).
- [Incremental save](../territory/incremental-save.md) — writes with `UpdateSection`.
- [Signing](../territory/signing.md) — writes with `UpdateSection`.

## What a violation looks like
- (Before #26) Authenticating an encrypted PDF and running `incremental_save` produced a file that opened with `is_encrypted=false` and had no `/Encrypt` in its trailer. The appended objects were written as decrypted plaintext (reproduced 2026-09-23). The signing side had the same shape (from the code).
- `/Info` disappears after signing (signing side).
- Another reader (one that follows earlier trailers) and justpdf read the same file differently.

## Discovery history
Re-read 2026-10-30 at 88b2a08: `incremental_trailer` (`writer/modify.rs`) is called by `incremental_save` and by `sign/sign_pdf.rs`, and `load_xref_at` (`xref/mod.rs`) still keeps the first trailer's main keys (inferred).

2027-01-02, #559: `incremental_trailer` moved to `writer/incremental.rs`, called by `UpdateSection` alone. After an xref stream both sites keep the keys (*measured*, `test_incremental_save_after_xref_stream_section`, `test_placeholder_after_an_xref_stream_keeps_trailer_keys`).

No recorded incident. On 2026-09-23, while the map was being written, the read-side research agent reported it from the code, and a throwaway probe reproduced the `incremental_save` side the same day (above). `test_incremental_update` only checks that the newest trailer's `/Info` wins.


## Where it will recur
**Any function that writes a trailer with `/Prev` is subject to this invariant.** Append the section with `UpdateSection`. Do not write `<< /Size … /Prev … >>` by hand. If the document is encrypted, appended objects must also be encrypted with the original file key (`incremental_save` does this; `sign_pdf` has no key and rejects encrypted input).
