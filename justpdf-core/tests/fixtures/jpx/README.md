# JPEG 2000 fixtures

Copied from kihyun1998/justjp2 at `13fae26` (`tests/fixtures/`, MIT OR Apache-2.0). The codestreams were written by OpenJPEG 2.5.4. The `.ppm`, `.pgm` and `.pgx` files are OpenJPEG's decode of them; a `.pgx` holds one component at its own size. justjp2's `tests/fixtures/README.md` gives the parameters and the commands that made each file.

| Codestream | Reference | What it has |
|---|---|---|
| `rgb_lossless.j2k` | `rgb_lossless.ppm` | 29 × 23, 3 components of 8 bits, 5/3 with RCT |
| `rgb_lossy.j2k` | `rgb_lossy.ppm` | as `rgb_lossless`, 9/7 with ICT, rate 4:1; decodes within 1 of the reference |
| `gray_lossless.jp2` | `gray_lossless.pgm` | 29 × 23, 1 component of 8 bits, in a JP2 box |
| `sub_420.j2k` | `sub_420_{0,1,2}.pgx` | 29 × 23, components sub-sampled 1 × 1, 2 × 2, 2 × 2 |
| `sub_offset_cprl.j2k` | `sub_offset_cprl_{0,1,2}.pgx` | image area (5, 3)–(66, 48), components sub-sampled 1 × 1, 2 × 2, 3 × 2 |
| `depths.j2k` | `depths_{0..3}.pgx` | 29 × 23; 12 bits unsigned, 8 signed, 4 unsigned at 2 × 1, 16 signed at 1 × 2 |
| `cdef_alpha.jp2` | `cdef_alpha_{0..3}.pgx` | 29 × 23, 4 components of 8 bits, sRGB, a channel definition marking the fourth as opacity; copied from justjp2 at `7d69a6b` |
