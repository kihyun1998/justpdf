# Wasm randomness

## The fact
**Every crate that is built for `wasm32-unknown-unknown` and depends on `justpdf-core` turns on the `js` feature of `getrandom` 0.2 in its own manifest** (`getrandom = { version = "0.2", features = ["js"] }`), though none of its code uses `getrandom`. Core depends on `getrandom` 0.2, directly and through `rsa` ([Object encryption](../territory/object-encryption.md)), and without the feature `getrandom` stops the build for that target with a `compile_error!`: "the wasm*-unknown-unknown targets are not supported by default, you may need to enable the "js" feature" (*measured* 2027-01-01 with 0.2.17, by taking the line out of each of the two manifests below).

## Why it is cross-cutting
The condition comes from core's dependency and is met in the manifests of the crates above it, which do not see each other. Core does not turn the feature on for them (inferred, `justpdf-core/Cargo.toml`), and a build for the host never shows that the line is missing.

## Territories it holds in
- [Compress WASM](../territory/compress-wasm.md) — `justpdf-compress-wasm/Cargo.toml`.
- [WASM binding](../territory/wasm-binding.md) — `justpdf-wasm/Cargo.toml`.

## What a violation looks like
- `cargo check` passes on the host and `cargo check --target wasm32-unknown-unknown` fails with the message above, as `justpdf-wasm` did until #36.
- If core moves to another major version of `getrandom`, the line turns the feature on for a version core no longer uses, and the build fails the same way or as that version requires (inferred).

## Discovery history
`justpdf-compress-wasm` got the line when it was first built with wasm-pack (`dev/pdf-compress-wasm-design.md`, I-3). `justpdf-wasm` never had it, which showed only once its manifest resolved (#36, 2026-10-02).

## Where it will recur
A new crate with a wasm32 build on top of core, and a bump of core's `getrandom`. The crates to check: `git grep -l wasm-bindgen -- '*/Cargo.toml'`, each of which `git grep -l 'getrandom.*"js"' -- '*/Cargo.toml'` should list too. CI sees a violation in `justpdf-wasm` only ([CI](../territory/ci.md)).
