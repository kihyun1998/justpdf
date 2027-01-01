# Shared object rewrite

## The fact
An indirect object can have any number of referrers. Code that overwrites one with content cut down to what a page or a font needs must know every use of that object: the new content is built from the uses of all referrers, or, where one referrer is not understood, the object is left as it is.

## Why it is cross-cutting
Each technique in `writer/compress.rs` and `writer/compress/strip.rs` cuts a different kind of object and collects uses its own way. They share the reference index (`object_referrers`, `collect_reference_targets`), not the decision.

## Territories it holds in
- [Font subsetting](../territory/font-subsetting.md) — `subset_embedded_fonts` cuts a FontFile2 stream once, for all the fonts that reach it, and only where every object between them is referenced from inside that chain.
- [Compress stripping](../territory/compress-stripping.md) — `ReferenceStripper::keep_group` removes JavaScript actions and embedded file references from an indirect array or dictionary in place. What it removes goes for every user alike, so no user has to be known; an action other users may share is copied before anything is appended to its `/Next`.
- [Compress unused resources](../territory/compress-unused-resources.md) — `remove_unused_resources` prunes a `/Resources` object or subdictionary against the union of its users, and only where it followed every reference to it. Uses that make no reference are missed (below).
- [Redaction](../territory/redaction.md) — `OriginalRemoval::remove_names` takes the names of an erased original out of every `/Resources` that leads to it, after `Reader` read what each of those pages uses. It removes resource names only: removing every entry that named the original took the `/OC` of kept forms with it, and hidden content showed (*measured* 2027-01-01, #535 check-it).

## Where it does not hold yet
- [Compress images](../territory/compress-images.md) — an image is downscaled to the size pages draw it at, although a form XObject may draw it larger. Tracked: #300
- [Compress unused resources](../territory/compress-unused-resources.md) — a stream without its own `/Resources` uses the page's by name, which no reference shows, so a resource only such a stream uses is removed (its *Known holes*).

## What a violation looks like
- Two fonts sharing one program lost glyphs: [Font subsetting](../territory/font-subsetting.md), #117.
- Two pages sharing `/Resources`, each drawing with its own font: both fonts were removed (*measured* 2026-10-30, #420).
- An image was cut to the size a page draws it at, below what a form needs: [Compress images](../territory/compress-images.md), #139.

## Discovery history
Found four times, once per kind of object: #117, #139, #420 and, before it landed, #535.

## Where it will recur
**Code that overwrites an existing indirect object with less than it held.** Command: `rg -n 'set_object\(|objects\[i\]' justpdf-core/src/writer/compress.rs justpdf-core/src/writer/compress/strip.rs`, and `rg -n 'writer.objects' justpdf-core/src/writer/originals.rs`. Re-encoding a stream to the same content is not subject to this. For each other hit, ask which referrers were read to build the new content, and what happens when another one exists.
