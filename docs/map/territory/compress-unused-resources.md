# Compress unused resources

## What it is
For each page, collects the `Tf` (font), `Do` (XObject) and `gs` (ExtGState) names its content uses, follows used Form XObjects for more names, and deletes the entries of the `/Font`, `/XObject` and `/ExtGState` resource dictionaries that no page reaching the dictionary uses. The GC that follows removes the objects nothing references any more.

## Governing decisions
**None.** `dev/pdf-compress-wasm-design.md` Phase E describes the stage (collect names from `Tf`/`Do`/`gs`, remove unused entries, let GC collect the orphans). It is a design doc, not a decision record.

## Design model
- **Pages** are found by scanning every object for `/Type /Page`. A page is skipped when its content is not read whole: what [Page content assembly](../invariant/page-content-assembly.md) lists for `/Contents`, a form it draws that does not decode, or content that does not parse. A page with no `/Contents`, or an empty array, is read whole and uses no names (as decided on #138, 2026-10-07; pinned by `test_unused_resources_shared_with_a_blank_page_are_pruned` and `test_unused_resources_in_a_blank_page_are_removed`). A page without its own `/Resources` (inherited from the page tree) is skipped too. A skipped page's inline `/Resources` is left as it is (`page_used_names`, `page_ops`; pinned by `test_unused_resources_shared_with_a_page_not_read_whole_are_left`, `test_unused_resources_of_a_page_drawing_an_undecodable_form_are_left` and, for content that does not parse because an operand is nested past the limit (#122), `test_unused_resources_of_a_page_that_does_not_parse_are_left`).
- Only three subdictionaries are cleaned: `Font`, `XObject` and `ExtGState`. `ColorSpace`, `Pattern`, `Shading` and `Properties` are left alone (no record says why).
- Use is judged from the content of the page and the forms it draws. Annotation appearances, tiling patterns and soft masks are not read.
- **Form recursion** reads each used form's own content into the page's name sets, and looks up a nested `Do` in the page's `/XObject` map, not the form's own `/Resources` (Tracked: #295). Each XObject name is followed once per page, which ends the recursion.
- **Two passes** (maintainer, #420, 2026-12-02). The first reads every page and collects, for each `/Resources` object, the union of the names used by the pages that refer to it. The second prunes each object once against its union, in place. An indirect `/Font`, `/XObject` or `/ExtGState` dictionary is pruned the same way, against the names of every `/Resources` that refers to it. An inline `/Resources` is pruned against its own page's names. `unused_resources_removed` counts each removed name once.
- **An object with a use that is not known is left whole** (maintainer, #420, 2026-12-22). `remove_unused_resources` counts the references it followed to an object and prunes it only when `object_referrers` finds no others. So a `/Resources` object is left when a skipped page, a `/Pages` node, `/AcroForm /DR`, an annotation appearance or a Form XObject also refers to it, and an indirect subdictionary is left when one of those, or a `/Resources` object that is itself left, refers to it. A reference from an object nothing reaches counts too, since GC runs later.
- **Input bounds**: one pass per page plus each form reached by name, each name once per page, and one pass over every object for its references. Nothing bounds a page's content size.

## Code
- `justpdf-core/src/writer/compress.rs` — `remove_unused_resources`, `page_used_names`, `page_ops`, `get_stream_decoded_data`, `prune_object`, `prune_resources`, `remove_unused_names`, `extract_xobject_map`, `object_referrers`, `test_remove_unused_resources_valid`, `test_remove_unused_resources_text_preserved`, `test_remove_unused_resources_disabled_low`, `test_remove_unused_resources_images_intact`, `test_unused_resources_shared_by_two_pages_keep_what_either_uses`, `test_unused_resources_font_dictionary_shared_by_two_resources_is_pruned_once`, `test_unused_resources_in_a_page_are_pruned_to_what_that_page_uses`, `test_unused_resources_of_every_kind_are_pruned_to_the_union`, `test_unused_resources_shared_with_a_page_not_read_whole_are_left`, `test_unused_resources_shared_with_a_blank_page_are_pruned`, `test_unused_resources_in_a_blank_page_are_removed`, `test_unused_resources_of_a_page_drawing_an_undecodable_form_are_left`, `test_unused_resources_of_a_page_that_does_not_parse_are_left`, `test_unused_resources_shared_with_the_page_tree_are_left`, `test_unused_resources_referred_to_outside_pages_are_left`, `test_unused_resources_font_dictionary_of_a_resources_left_whole_is_left`, `test_unused_resources_of_a_page_read_through_references_are_pruned`, `test_unused_resources_of_a_form_decoded_through_references_are_kept`
- `justpdf-render/tests/render_compress.rs` — `pages_sharing_resources_still_draw_their_text`

## Reference behaviour
**None.**

## Cross-cutting invariants
- [Resource scope](../invariant/resource-scope.md) — a name inside a form resolves in the form's `/Resources` first. The form recursion here reads form names into the page's scope instead, which is the violation #295 tracks.
- [Shared object rewrite](../invariant/shared-object-rewrite.md) — `remove_unused_resources` overwrites resource objects other pages and objects may refer to.
- [Page content assembly](../invariant/page-content-assembly.md) — `page_used_names` reads the page through `page_ops`.

## Blast radius
- [Content stream parsing](content-stream-parsing.md) — a name the parser does not return as the first operand of `Tf`/`Do`/`gs` counts as unused, and its resource is deleted.
- [Compress pipeline](compress-pipeline.md) — GC runs after this stage and removes what it unhooked, so a wrongly deleted entry loses its object for good.
- [Optional content](optional-content.md) — `/Properties` (marked-content and OCG names) is kept on purpose or by omission; no record says which.
- [Page tree](page-tree.md) — a page that inherits its `/Resources` is skipped, and the object it inherits is left whole.
- [Compress presets](compress-presets.md) — the `remove_unused_resources` knob is on from `medium` up and has no CLI flag.

## Known holes / open
- The form recursion reads a form's names into the page's sets and looks up a nested `Do` in the page's map. Measured 2026-10-08 on #295: a page `/F2` (Courier) used by nothing survives because a drawn form uses `/F2` for its own Times-Roman; renaming the form's font to `/F3` removes it. Over-keeping is measured; under-keeping is the next item. The shared content interpreter with a form hook it waited for has landed (#207, closed 2026-10-08), and `compress.rs` does not call it yet (grep, 2026-10-30). Tracked: #295.
- **A resource only a stream without its own `/Resources` uses, by name, is removed**, and the page renders differently (*measured* 2026-12-22, #420 check-it, justpdf's renderer before and after `medium`; the same before #420). Seen for a font used by a form nested in another form, a soft mask's `/G` form, an annotation appearance and a tiling pattern. No test. The nested form is tracked: #295; the other three: #295. A blank page loses every entry of its three subdictionaries, so an appearance on it that draws this way loses its font too (inferred).
- The writer API builds no page with an unused font, so the tests write their objects by hand. With the current `Font` API a page's Resources holds only the fonts its content selects (`PageBuilder::write_tf` registers a font when `set_font` draws with it); only the deprecated `PageBuilder::add_font` and `PageBuilder::add_font_ref` register a font without drawing it (read at 88b2a08). An unused test helper in `writer/compress.rs` that tried to build such a page was removed in the clippy cleanup of #189 (old map note, not re-checked).
