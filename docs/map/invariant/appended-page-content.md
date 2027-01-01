# Appended page content

## The fact
Content written after a page's own content starts in whatever state that content leaves: the CTM, the clip, an ExtGState's alpha, blend mode and soft mask, a path or a text object not ended, a marked-content section not closed, a `q` not matched. ISO 32000-1 §8.4.2 (read raw, 2026-12-28) asks that `q` and `Q` be balanced within a page's content, and files break it. Whoever appends has to undo that state first, and a `q` in front and a `Q` behind do not do it alone:

- a `Q` without a `q`, which does nothing where it is, ends the added `q`, and what follows it changes the page's own state;
- a `q` left open takes the added `Q`;
- `Q` closes no marked-content section, so an open one whose group is off hides what is appended;
- `Q` ends no path, so points left over are painted with the next path;
- `Q` does not take back a `W` whose path has not ended: the clip takes effect at the next painting operator, wherever that is.

## Why it is cross-cutting
Three functions append to a page's content, in three modules. Two of them share `isolated` (`content/operator.rs`); the third does not parse the content.

## Territories it holds in
- [Redaction](../territory/redaction.md) — `isolated`, before the cover. It holds the parsed operators, so it closes what is open and leaves out the `Q`s that match nothing.
- [Document modifier](../territory/document-modifier.md), *Merging* — `Grafted::isolated_contents`, before the appearance of a signature is drawn over the page. The content is always written again from its operators, closed with the same `isolated`: source streams kept as they are can end in a comment or an unfinished token (`(abc`, `BI /W 1`), which swallows what follows. Content that cannot be read or parsed keeps its streams, between one with `q` and one with a line end and `Q` (`isolated_streams`), so there an extra `Q` or an unfinished token still breaks it (*measured*, `a_signature_stays_drawn_whatever_state_the_content_leaves`, `a_signature_is_drawn_after_the_source_stream_that_cannot_be_parsed`).
- [Form flatten](../territory/form-flatten.md) — `add_drawn_content`. It adds a stream with `q` and one with `Q` around the page's streams without parsing them, so an extra `Q` and an open section still break it (*measured*, its *Known holes*).

## What a violation looks like
The appended content is scaled, cut or missing on some files only. Until #210 the redaction cover for `/Rect [10 95 90 110]` was painted at (5, 47.5, 45, 55) after content that ends under `0.5 0 0 0.5 0 0 cm` (*measured* 2026-12-22 with PDFium, #479), and the area looked untouched.

## Discovery history
#40 found it for flattened forms and put `q` and `Q` around the content. #479 found it again in redaction, and #210 fixed it there and measured what #40 left. #538 added the third site, and moved `isolated` out of redaction for it.

## Where it will recur
**Code that adds drawing to an existing page**: a watermark, a stamp, a flattened annotation. `rg -n 'insert\(b"Contents"' --glob '*.rs'` lists the writers of `/Contents`; the three above are the ones that append to content they did not write (measured 2027-01-01). Test it on painted pixels, with the inputs of `the_cover_is_painted_over_the_area_whatever_state_the_content_leaves` and `the_cover_leaves_what_lies_between_the_quadrilaterals` in `justpdf-render/tests/render_redaction.rs`.
