# Adobe's predefined CMaps are bundled in core, behind a default-on feature

`justpdf-core` carries the 189 CMaps of Adobe's `cmap-resources` outside `deprecated/`, compressed, behind the cargo feature `predefined-cmaps`, which is on by default. A Type0 font that names one of them, in `/Encoding`, `/UseCMap` or `usecmap`, gets its real codes, CIDs and writing mode. With the feature off, a name other than `Identity-H` and `Identity-V` falls back to `Identity-H`. Decided by the maintainer in the triage of #306 (2026-10-11); the feature's name and the licence field on 2027-01-01.

The same feature also carries the five `Adobe-{Japan1,GB1,CNS1,Korea1,KR}-UCS2` CMaps of Adobe's `mapping-resources-pdf`, which give a CID its Unicode text. Decided by the maintainer in the triage of #555 (2027-01-02).

## Why

A PDF names a predefined CMap without embedding it, so the reader has to have it. Without it the text is split into the wrong codes, and widths, glyphs and redaction areas are taken from the wrong CIDs. Nothing in the file says so, and a caller who has to supply the data first finds out from wrong output.

MuPDF is the prior art: it compiles the predefined CMaps into the build and looks them up by name (`source/pdf/pdf-cmap-load.c`, read 2026-10-08), and a `NO_CJK` build leaves them out.

## Cost

Measured 2027-01-01, `cmap-resources` at `f5cf3bca7fdfeaceb77aa82847e974f2306c20b4`:

- 7,122,665 bytes of CMap files, 2,491,016 as one zlib stream each. One stream over all of them would be 2,296,876 bytes, but reading one CMap would then mean inflating every CMap before it.
- The packaged crate grows from 1,086,215 to 3,573,819 bytes.
- A release binary that looks a CMap up by name grows by 2,626,400 bytes. One that never reads a font, such as `justpdf-compress-wasm`, does not hold the data.

`justpdf-core`'s `license` field becomes `(MIT OR Apache-2.0) AND BSD-3-Clause`, since the crate ships Adobe's data. The licence is beside it, in `justpdf-core/cmaps/adobe/LICENSE.md`.

The UCS2 CMaps, measured 2027-01-02, `mapping-resources-pdf` at `2dd5e53fb74a01718b9dfd448a0d1cce6fff2aa5`:

- 1,131,924 bytes, 398,165 as one zlib stream each.
- The packaged crate grows from 3,615,200 to 4,011,905 bytes.
- A release binary that asks for a CID's text grows by 442,928 bytes.

Their licence is BSD-3-Clause too, in `justpdf-core/cmaps/adobe/ucs2/LICENSE.txt`.

## Considered options

- **CMaps the caller supplies.** Rejected for now: text would be wrong until the caller knew to supply them. Such a source can be added beside the bundle later.
- **Only the CMaps seen in practice.** Rejected: which those are was not measured, and a name left out is read wrongly without an error.
- **The `deprecated/` CMaps** (Adobe-Japan2, Hojo). Left out.
- **No UCS2 CMaps, and a better ranking of what the `Uni*-UTF16` CMaps give** (#555). Rejected: 87 CIDs of Japan1 stay compatibility ideographs, and the CIDs those CMaps leave out, the half-width Latin letters among them, still extract as bytes.
- **The UCS2 CMaps only for the CIDs the others leave out** (#555). Rejected: common punctuation and seven common ideographs of Japan1 stay uncommon characters.

## Consequences

- The crates above core depend on it with default features, so the feature is on in each of them, the bindings included. Turning it off there needs a feature of their own, which this decision does not add.
- The data gives codes → CIDs. CIDs → Unicode, for text of a font without `/ToUnicode`, comes from the UCS2 CMaps and from inverting the `Uni*-UTF16` CMaps, whichever gives the character a person types (#555; the rules are in [CID fonts](../map/territory/cid-fonts.md)). A CJK font that is not embedded still needs a substitute (#293).
