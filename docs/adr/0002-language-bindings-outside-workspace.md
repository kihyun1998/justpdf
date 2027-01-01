# Language binding crates that need their own build tool live outside the workspace

`justpdf-python`, `justpdf-wasm` and `justpdf-node` are **deliberately excluded** from the workspace members in the root `Cargo.toml`, and each declares an empty `[workspace]` block in its own `Cargo.toml` to split itself off as a separate workspace. `justpdf-ffi` and `justpdf-compress-wasm`, by contrast, are inside the workspace.

## Criterion 1: first-class product vs general language binding

- **First-class product → inside the workspace**: `justpdf-compress-wasm`. A finished product: "a PDF compression tool that runs in the browser". It carries CI/tests/versioning along with `core`. Criterion 2 does not apply to it, so being built with wasm-pack does not move it out.
- **General binding → criterion 2**: `ffi/python/wasm/node`. Thin adapters for users of other languages, each with its own registry (crates.io/PyPI/npm).

## Criterion 2, among the general bindings: does it need a binding-specific build tool?

- **Yes → outside the workspace**: `python` (maturin), `wasm` (wasm-pack) and `node` (napi-build). Each has its own build pipeline, and tying it into the workspace makes the lockfile and the feature resolver conflict.
- **No → inside the workspace**: `ffi`. It is a plain `cdylib`/`staticlib` that C callers link as cargo leaves it, so nothing interferes, and its tests run with the workspace's.

## When adding a new crate

Even for the same wasm/cdylib, decide by its identity first.

- "Is this a finished tool that users consume in its own right?" → inside the workspace.
- "Is this a thin adapter for calling the Rust API from another language?" → outside the workspace if it needs a binding-specific build tool, inside if it does not.

## Trade-offs

The alternative of tying everything into the workspace is simpler, with a single lockfile/shared deps, but the per-binding build tools (maturin, napi-build, wasm-pack) interfere with each other during a workspace build. The gain from build isolation was judged to outweigh the cost of more lockfiles.
