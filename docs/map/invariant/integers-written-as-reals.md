# Integers written as reals

## The fact
A number the format defines as an integer may be written in a file as a real (`/Columns 4.0`). The integer getters read it: `PdfObject::as_i64`, `PdfDict::get_i64` and the content operand's `Operand::as_i64`. How they round, and the maintainer decision behind it (#516), are in [Object model](../territory/object-model.md). A site reads such a number with one of them. Code that matches `PdfObject::Integer(n)` or `Operand::Integer(n)` itself drops a real with no error, into whatever its other arm does, and a cast of `as_f64` cuts the fraction off instead of rounding.

## Why it is cross-cutting
Each site reads its own value and picks its own default, and nothing they share reports a value read as missing. The sites are in `justpdf-core` and `justpdf-render`.

Outside the fact: object headers and `N G R`, which take integer tokens only; the operands of a CFF font (`font/cff.rs`), which have their own type; and a reference where an integer is expected, which no `PdfDict` getter resolves ([Indirect dictionary values](indirect-dictionary-values.md)).

## Territories it holds in
- [Object model](../territory/object-model.md) — the getters, and a stream's `/Length`.
- [Stream filters](../territory/stream-filters.md) — every `/DecodeParms` number (#442).
- [Encryption model](../territory/encryption-model.md) — `/V`, `/R`, `/P` and both `/Length` entries.
- [Xref](../territory/xref.md) — `/Prev`, where 0 or less ends the chain.
- [Signature detection](../territory/signature-detection.md) — `/ByteRange`.
- [Append-only signatures](append-only-signatures.md) — `/SigFlags`: until #516 `3.0` read as no flags and a full rewrite went through (*measured* 2026-12-28).
- [AcroForm](../territory/acroform.md) — `/MaxLen`.
- [Font encodings](../territory/font-encodings.md) — the codes in `/Differences`.
- [CID fonts](../territory/cid-fonts.md) — the CIDs in `/W` and `/W2`.
- [Outlines](../territory/outlines.md) — a destination's page number.
- [Page tree](../territory/page-tree.md) — `/Count`.
- Every other `get_i64` and `as_i64` read, such as an image's `/Width`, a page's `/Rotate` or the operand of `Tr` (*inferred* from the getters, none run on its own).

## Where it does not hold yet
**None** known (2026-12-28).

## What a violation looks like
Flate data with `/DecodeParms << /Predictor 12.0 /Columns 4.0 >>` decoded to `[2,1,2,3,4,2,1,1,1,1]`, its row filter bytes left in, instead of `[1,2,3,4,2,3,4,5]` (*measured* 2026-12-22, before #442). An encryption dictionary with `/Length 128.0` gave a 40-bit key, so the right password was refused (*measured* 2026-12-01, before #516).

## Discovery history
- #429 was found in the code while working #410, and #442 while working #412. #442 fixed the filters with a getter of their own (2026-12-22); its review measured four sites that match `PdfObject::Integer` themselves (`/Length`, `/MaxLen`, `/Differences`, a destination's page).
- #516 made the getters take a real and moved those four and `/W2` to them (2026-12-28). `/W2` was a cast of `as_f64`, which the command this note then had does not find.

## Where it will recur
**Code that reads an integer from a PDF object or a content operand.**
- The half a tool can see: `rg -n 'Integer\(\w+\)\)? *=>' justpdf-*/src` and `rg -nU 'as_f64\(\)[^;{}]{0,60}\bas [ui](8|16|32|64|size)\b' justpdf-*/src`. The second finds nothing at #516. The first finds the getters, writers and copies of a value (`journal.rs`, `optional_content.rs`), tokens, CFF operands, and matches that take `Real` in the next arm as an `f64`; another hit is a violation.
- The half no tool can see: a match in a form the pattern does not have (`if let`, `matches!`), or a cast further from its `as_f64`.

Three traps when a site moves to a getter:
- A key whose non-number has a meaning of its own keeps its presence test: `/MaxLen /bad` is 0, and `get_i64` alone would take the parent's value (`a_max_len_written_as_a_real_is_read_and_a_non_number_is_zero`).
- The value may be negative or as large as `i64::MAX`, as an integer always could: an integer token past `i64` is a real too ([Tokenizer](../territory/tokenizer.md)). Check the range before a cast, an addition or an allocation.
- An array whose elements are read one by one is refused whole when one of them is not a number, where leaving it out would shift the others (`/ByteRange`).
