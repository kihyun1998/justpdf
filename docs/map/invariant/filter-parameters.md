# Filter parameters

## The fact
A stream's `/DecodeParms` belongs to the `/Filter` beside it. Code that encodes a stream's data anew and keeps its dictionary replaces both: it sets `/Filter` and removes `/DecodeParms`, or writes the parameters of the new filter. Parameters left behind are applied to the new encoding, and the stream no longer decodes. This holds for a stream without a `/Filter` too, whose parameters had no effect until one is added.

## Why it is cross-cutting
Each stage of compression writes its own dictionary, and none calls another. The input that shows the mistake is rare: a predictor on a font program, or parameters without a filter.

## Territories it holds in
- [Compress images](../territory/compress-images.md) — `jpeg_image` removes them (#421).
- [Compress grayscale](../territory/compress-grayscale.md) — the content rewrite removes them.
- [Font subsetting](../territory/font-subsetting.md) — `subset_embedded_fonts` removes them (#138).
- [Compress stream recompression](../territory/compress-stream-recompression.md) — `compress_raw_streams` removes them (#138); `recompress_flate_streams` passes over a stream that has them.
- [Object encryption](../territory/object-encryption.md) — `with_identity_crypt_filter` puts the parameters of `/Crypt` first and shifts the others with their filters (*inferred*).

Outside the fact: code that builds the dictionary itself (`make_stream`, object streams, xref streams).

## What a violation looks like
Until #138 a subset font program kept `/Predictor 12` and failed with `unknown PNG filter type: 104`, and a 520-byte stream with `/Predictor 12` and no `/Filter` decoded before compression and failed after it with `unknown PNG filter type: 48` (*measured* 2026-12-28).

## Discovery history
#138 fixed font subsetting, and the search for the same mistake found `compress_raw_streams` (2026-12-28).

## Where it will recur
**Code that sets `/Filter` in a dictionary it did not build.**
- The half a tool can see: `rg -n 'b"Filter"(\.to_vec\(\))?, ' justpdf-core/src`. A hit outside tests whose dictionary comes from a stream of the document must treat `/DecodeParms` too.
- The half no tool can see: a key set through a variable, or a helper that takes the dictionary.
