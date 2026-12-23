# Integers written as reals

## The fact
A number the format defines as an integer may be written in a file as a real (`/Columns 4.0`). `PdfDict::get_i64` and `PdfObject::as_i64` take only `PdfObject::Integer`, so such a value reads as missing and the caller's default is used with no error. Code that matches `PdfObject::Integer(n)` itself drops a real the same way, into whatever its other arm does. A dictionary value in `justpdf-core` that should take a real is read with `PdfDict::get_i64_rounded`, whose rounding is in [Object model](../territory/object-model.md); MuPDF's is in [Stream filters](../territory/stream-filters.md), Reference behaviour.

## Why it is cross-cutting
Each site reads its own value with `get_i64`, `as_i64` or a match and picks its own default; nothing they share reports a real. The sites are in `justpdf-core` and `justpdf-render` (*inferred*, from the command below). The reader does not reach all of them: it is crate-internal, so `justpdf-render` cannot call it, and it takes a dictionary key, so an array element (`/W` of a CID font, an xref stream's `/W`, an Indexed space's `hival`) or a content operand has no such reader.

## Territories it holds in
- [Stream filters](../territory/stream-filters.md) — every `/DecodeParms` number (#442).
- [Object model](../territory/object-model.md) — the reader itself.

## Where it does not hold yet
- [Encryption model](../territory/encryption-model.md) — `EncryptionDict::from_dict` reads `/Length` with `get_i64` (*inferred*). Tracked: #429
- Four sites that match `PdfObject::Integer` themselves (*measured* 2026-12-23, #442's review). No issue tracks them.
  - `object/mod.rs`, a stream's `/Length`: with `endstream` inside the data, `20.0` cuts it to 4 bytes where `20` gives 20.
  - `form/parse.rs`, `/MaxLen`: `10.0` reads as 0, and a parent's value is lost.
  - `font/encoding.rs`, a code in `/Differences`: `[65.0 /A]` gives no entry.
  - `outline/types.rs`, a destination's page number: `[2.0 /Fit]` gives no destination.
- Every other `get_i64` and `as_i64` read, such as an image's `/Width` and `/Height` or a page's `/Rotate` (*inferred*, none run). No issue tracks them.

## What a violation looks like
Flate data with `/DecodeParms << /Predictor 12.0 /Columns 4.0 >>` decoded to `[2,1,2,3,4,2,1,1,1,1]`, its row filter bytes left in, instead of `[1,2,3,4,2,3,4,5]` (*measured* 2026-12-22, before #442).

## Discovery history
- #429 was found in the code while working #410, and #442 while working #412. #442 fixed the filters and added the reader (2026-12-22).

## Where it will recur
**Code that reads an integer from a PDF object.**
- The half a tool can see: `rg -n 'get_i64\(|as_i64\(\)|PdfObject::Integer\(\w+\)\)? *=>' justpdf-*/src`. Its hits in `font/cff.rs` are CFF operands, and those in `journal.rs` and the getters of `object/types.rs` are not such reads.
- The half no tool can see: whether a file writes that value as a real, and a match on the integer in a form the pattern does not have (`if let`, `matches!`).

For a dictionary value in `justpdf-core` a file may write as a real, read it with `get_i64_rounded` and test it with `PdfObject::Real`. Elsewhere there is no reader to call yet. The reader does not resolve a reference, as no `PdfDict` getter does ([Object model](../territory/object-model.md)).
