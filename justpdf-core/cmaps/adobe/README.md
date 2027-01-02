# Adobe's predefined CMaps

The CMaps a Type0 font can name as its `/Encoding` without embedding them
(`predefined-cmaps`), one file for each, and their licence, `LICENSE.md`
(BSD 3-Clause, Copyright 1990-2023 Adobe).

Copied from Adobe `cmap-resources` at commit
`f5cf3bca7fdfeaceb77aa82847e974f2306c20b4`
(https://github.com/adobe-type-tools/cmap-resources/tree/f5cf3bca7fdfeaceb77aa82847e974f2306c20b4):
the 189 files under `*/CMap/`, without those in `deprecated/`. Each `<name>.z`
is the file `<name>`, unmodified, as one zlib stream.

`ucs2/` holds the five CMaps that give the CIDs of Adobe-Japan1, -GB1, -CNS1,
-Korea1 and -KR their Unicode text, and their licence, `LICENSE.txt` (the same
terms, Copyright 1990-2019 Adobe). A font cannot name them as its `/Encoding`.
They are the files `pdf2unicode/Adobe-*-UCS2` of Adobe `mapping-resources-pdf`
at commit `2dd5e53fb74a01718b9dfd448a0d1cce6fff2aa5`
(https://github.com/adobe-type-tools/mapping-resources-pdf/tree/2dd5e53fb74a01718b9dfd448a0d1cce6fff2aa5),
unmodified, each as one zlib stream.

`scripts/pack-cmaps.py <cmap-resources checkout> <mapping-resources-pdf checkout>`
writes both. A new encoding CMap also goes into the list in
`src/font/encoding_cmap/predefined.rs`, and a new one of `ucs2/` into
`src/font/encoding_cmap/cid_to_unicode.rs`.
