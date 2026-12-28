# Clip timing

## The fact
`W` and `W*` do not clip anything when they run. They mark the current path to be intersected with the clipping path, and the intersection takes effect **after** the path-painting operator that ends the path (`S`, `f`, `B`, `n`, …), so that painting operator itself is not clipped by its own path. ISO 32000-1 §8.5.4 (read raw, 2026-12-22): "it shall not alter the clipping path at the point where it appears. […] After the path has been painted, the clipping path in the graphics state shall be set to the intersection of the current clipping path and the newly constructed path." The ISO 32000-2 clause was not read. Check: `0 0 100 100 re W S` must stroke the whole outline, including the half of the stroke width that lies outside the rectangle.

## Why it is cross-cutting
Three content executors clip, and none calls another or a shared clip primitive: `RenderInterpreter` builds a tiny-skia mask, `SvgRenderer` writes a `<clipPath>`, and core's content interpreter keeps the box of the clip for redaction (#210). Each decides on its own when `W` takes effect. The bbox device ignores `W`. A fix to the timing in one renderer leaves the other drawing a different picture of the same page.

## Territories it holds in
- [Render clipping](../territory/render-clipping.md) — `W`/`W*` set `RenderInterpreter::pending_clip`; `paint_path`, which every painting operator runs, paints the path and then intersects it into `state.clip` (`justpdf-render/src/interpreter.rs`).
- [SVG renderer](../territory/svg-renderer.md) — the same two names in `SvgRenderer`; `paint_path` calls `apply_clip` after the element is written (`justpdf-render/src/svg_device.rs`).
- [Content interpreter](../territory/content-interpreter.md) — `Interpreter::is_path_clip`; `end_path` reports the path with the clip before it and then narrows it (`justpdf-core/src/content/interpret.rs`).

What happens to a pending clip inside a hidden optional-content section is in [Hidden content keeps its state](hidden-content-state.md), and at the edge of a nested stream in [Content stream recursion](content-stream-recursion.md).

## What a violation looks like
`re W S` loses the outer half of the stroke: the clip is already the rectangle when `S` paints, so only the inner half of the line width shows (measured 2026-10-30 at `88b2a08`, before #418, raster and SVG: under `0 0 1 RG 20 w 50 50 100 100 re W S` the raster's pixel (45, 100) was white and (55, 100) blue at 72 dpi). A path that is filled and then used as a clip (`re W f`) shows no difference, which is why fill-only tests do not catch it; it shows with a stroke, or with `B`/`b`.

## Discovery history
Reported independently for both renderers by the render rewrite of the map on 2026-10-30, and measured there with a hand-made page. Made an invariant on the maintainer's answer the same day. Fixed in both renderers by #418 (2026-12-22).

## Where it will recur
**Code that executes `W`/`W*` and owns a clip state.** Command: `rg -n '"W\*?"' justpdf-*/src`. A new one keeps the rule pending until the path is painted, and is tested with every painting operator on a stroked rectangle: `a_clip_applies_after_the_operator_that_paints_its_path` in `justpdf-render/tests/render_clip_state.rs` (pixels in the outer half of the stroke) and `render_svg_clip.rs` (the clip each element is under).
