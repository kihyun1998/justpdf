# Adobe's predefined CMaps

The CMaps a Type0 font can name as its `/Encoding` without embedding them
(`predefined-cmaps`), one file for each, and their licence, `LICENSE.md`
(BSD 3-Clause, Copyright 1990-2023 Adobe).

Copied from Adobe `cmap-resources` at commit
`f5cf3bca7fdfeaceb77aa82847e974f2306c20b4`
(https://github.com/adobe-type-tools/cmap-resources/tree/f5cf3bca7fdfeaceb77aa82847e974f2306c20b4):
the 189 files under `*/CMap/`, without those in `deprecated/`. Each `<name>.z`
is the file `<name>`, unmodified, as one zlib stream.

`scripts/pack-cmaps.py <cmap-resources checkout>` writes them. A new name also
goes into the list in `src/font/encoding_cmap/predefined.rs`.
