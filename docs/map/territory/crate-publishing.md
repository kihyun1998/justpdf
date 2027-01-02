# Crate publishing

## What it is
Publishing to crates.io (each crate), npm (compress-wasm, node, wasm) and PyPI (python), plus the version requirements between crates and the CHANGELOG. Three workflows publish through trusted publishing (OIDC, no stored token): `.github/workflows/publish-compress-wasm.yml` sends `justpdf-compress-wasm` to npm on a `compress-wasm-v*` tag, `.github/workflows/publish-wasm.yml` `justpdf-wasm` on a `wasm-v*` tag, and `.github/workflows/publish-crates.yml` sends one of the seven crates.io crates on a `<crate>-v<version>` tag. The Node and Python bindings have never been published, and no procedure exists for them.

## Governing decisions
- [ADR-0006](../../adr/0006-breaking-changes-are-allowed-before-1-0.md) — before 1.0 a public-API break is allowed when it gets the design right; it is recorded under **Changed** in `CHANGELOG.md` and the release bumps the minor version (0.x semver).
- [ADR-0002](../../adr/0002-language-bindings-outside-workspace.md) only says the bindings each have their own registry and pipeline; it sets no version policy.

## Design model
Status: ADR-0006 sets the bump rule; the rest is read from the manifests and the registries.
- Published state (*measured* 2027-01-01): the seven crates.io crates are at 0.2.0, each published by `publish-crates.yml` from its tag. On npm, `@kihyun1998/justpdf-compress-wasm` is at 0.1.4 and `@kihyun1998/justpdf-wasm` at 0.1.3. `justpdf-compress-wasm`, `justpdf-wasm`, `justpdf-node` and `justpdf-python` are not on crates.io, and `justpdf` is not on npm; the PyPI name `justpdf` belongs to an unrelated project (Pujan-Dev/justpdf, 0.0.2, measured 2026-10-30). No `v*` tag exists, so no binary release has been made ([Release](release.md)).
- Each crate has its own version, and the seven crates.io crates went to 0.2.0 together (2027-01-01), since the core release breaks the API (ADR-0006) and a `0.1.x` caret does not accept it. Downstream crates, the bindings included, declare a caret requirement on core and render together with the path (`version = "…", path = …`). Each `Cargo.toml` owns its current value: `git grep -n 'justpdf-[a-z]* = {' -- '*/Cargo.toml'`.
- core 0.1.5 (2026-12-22) is 0.1.4 with the two codecs replaced, released from a branch, tag `justpdf-core-v0.1.5`; master never carried that version (read 2027-01-01).
- `cargo publish --dry-run` given all seven crates with `-p` builds each against the packaged others, so it checks a release before core is on crates.io (*measured* 2027-01-01, cargo 1.97, 1 min).
- `publish-wasm.yml` published 0.1.3 from tag `wasm-v0.1.3` with provenance, which validated its trusted publisher entry on npmjs.com (*measured* 2027-01-01). 0.1.2, the package's first version, was published by hand and has no tag. npm lists a new version before its tarball can be downloaded; until then an install ends in 404. npm publishes by hand only from a terminal, where it opens the browser for the second factor; without one it ends in `EOTP` (*measured* 2027-01-01, npm 11.6.2). A trusted publisher entry made since 2026-09-03 allows only `npm stage publish` unless `npm publish` is allowed too, and the workflow uses `npm publish` (docs.npmjs.com/trusted-publishers, read 2027-01-01).
- `scripts/pack-wasm.sh` builds the npm package of `justpdf-wasm` and adds the licences of the CMaps, the UCS2 CMaps and the fonts its `.wasm` holds; `wasm-pack` alone lists neither them nor the crate's own licence files in `files` with `MIT OR Apache-2.0` as the licence. The package is 4.4 MB packed and 6.3 MB unpacked (*measured* 2027-01-02, `npm pack --dry-run`).
- `justpdf-compress-wasm` depends on core by `path` only, with no `version` and no `publish = false`; `cargo publish --dry-run -p justpdf-compress-wasm` fails: "all dependencies must have a version requirement specified when publishing" (measured 2026-10-30).
- `justpdf-core` has no `include`/`exclude`, so its `tests/fixtures` (a 431 KB font among them) ship in the crate (#66, measured 2026-09-23). Adobe's CMaps ship in it too ([ADR 0008](../../adr/0008-predefined-cmaps-are-bundled-in-core.md)), and its `license` field carries their BSD-3-Clause: the `.crate` went from 1,086,215 bytes (282 files) to 3,573,819 (474) with its predefined CMaps (*measured* 2027-01-01, `cargo package`), and its UCS2 CMaps add 396,705 (*measured* 2027-01-02). No workspace manifest has `include`/`exclude` (read 2026-10-30).
- Binding package metadata is kept apart from the crate version: `justpdf-node/package.json` says `0.1.0` against `Cargo.toml` `0.1.2`; `justpdf-python/pyproject.toml` takes its version from `Cargo.toml` (`dynamic`, [Python binding](python-binding.md)).
- `publish-compress-wasm.yml` (added for #465, read 2026-12-01): a `compress-wasm-v<version>` tag push fails unless the tag matches `justpdf-compress-wasm/Cargo.toml`'s version, builds with `wasm-pack build --target web --release --scope kihyun1998` (the README's target; npm 0.1.3 is the same shape, `"type": "module"`) and runs `npm publish` through npm trusted publishing: OIDC with `id-token: write` and no token, provenance attached because the repository is public. npm's side, the trusted publisher entry naming this repository and workflow file, is set on npmjs.com and is not in the repository. npm requires CLI 11.5.1+ and Node 22.14+, a GitHub-hosted runner, and a first successful publish within 2 days of creating the entry (docs.npmjs.com/trusted-publishers, read 2026-12-01).
- `publish-crates.yml` (read 2026-12-01): a tag `justpdf-v*`, `justpdf-core-v*`, `justpdf-render-v*`, `justpdf-formats-v*`, `justpdf-special-v*`, `justpdf-cli-v*` or `justpdf-ffi-v*` names one crate; the job fails unless that crate's manifest version equals the tag's, then runs `cargo publish -p <crate> --locked` with the 30-minute token `rust-lang/crates-io-auth-action@v1` exchanges for the job's OIDC token. crates.io's side is one trusted publisher entry per crate (crate Settings → Trusted Publishing: owner, repository, workflow file), and crates.io requires a crate's first publish to use an API token (crates.io trusted-publishing docs, source `svelte/src/routes/docs/trusted-publishing/+page.svelte`, read 2026-12-01). One crate per tag because each crate carries its own version.
- `cargo publish` verifies a crate against its dependencies as published on crates.io, not against the workspace: `cargo publish --dry-run -p justpdf-render` at `23b9962` fails with unresolved imports from `justpdf_core::font` and `justpdf_core::annot::placement`, since crates.io's core 0.1.4 predates them (measured 2026-12-01; `--dry-run -p justpdf-core` passes). So core is published first, and each dependent's `version` requirement is raised to the new core in the same change (a breaking core release is 0.2 under ADR-0006).
- The CHANGELOG's `[Unreleased]` collects what has merged since the last release. Which crate a heading belongs to lives only in the parenthetical on the heading (`## [0.1.4] - 2026-05-08 (justpdf-core)`); the 0.1.2 releases of the other crates have no heading of their own (read 2026-10-30).

## Code
- `CHANGELOG.md` — `[Unreleased]` and one heading per release
- `.github/workflows/publish-compress-wasm.yml` — job `publish`
- `.github/workflows/publish-wasm.yml` — job `publish`
- `scripts/pack-wasm.sh` — builds the npm package of `justpdf-wasm`
- `.github/workflows/publish-crates.yml` — job `publish`
- `justpdf-compress-wasm/Cargo.toml` — `justpdf-core` (path only)
- `justpdf-core/Cargo.toml` — `version`
- `justpdf-node/package.json` — `version`
- `justpdf-python/pyproject.toml` — `[project]`

## Reference behaviour
**None.**

## Cross-cutting invariants
**None.**

## Blast radius
- [Compress WASM](compress-wasm.md) — its path-only core dependency makes it unpublishable to crates.io; it is meant for npm.
- [Language bindings](language-bindings.md) — each binding has its own registry, and node's npm version is not tied to the crate version. A version bump of core or render includes updating the lockfiles of python, node and wasm ([CI](ci.md)).
- [Python binding](python-binding.md) — the PyPI name it would publish under is taken.
- [Release](release.md) — the binary's version is the tag, set by hand apart from the crates.
- [Published docs](published-docs.md) — a crate's README becomes its crates.io page, and the install lines in the READMEs name registry packages; a rename or a missing package makes them wrong.
- [Facade](facade.md) — ADR-0006's minor bump on a break applies to the facade's re-exports of core and render too.

## Known holes / open
- The Node and Python bindings have no publishing procedure or workflow, and have never been published.
- `justpdf-compress-wasm` cannot be published to crates.io as it stands (above); whether it should be (or should carry `publish = false`) is an open question for the maintainer.
- The PyPI name `justpdf` is taken; the npm name the Node README uses is unpublished (above). Open question for the maintainer: under which names the Node and Python bindings will be published.
- Test fixtures ship in the core crate. Tracked: #66
