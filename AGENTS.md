## Agent skills

### Issue tracker

Issues are tracked as GitHub issues on `kihyun1998/justpdf` via the `gh` CLI. See `docs/agents/issue-tracker.md`.

### Triage labels

Uses the canonical five triage roles; the `needs-triage` role is labelled `needs-grill`, the other four (`needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`) keep their names. See `docs/agents/triage-labels.md`.

### Domain docs

Single-context layout — one `GLOSSARY.md` and `docs/adr/` at the repo root. See `docs/agents/domain.md`.

### Map

The repo's dependency map lives in `docs/map/` — start at `docs/map/README.md`.

- **Read before designing a change:** open the territory note for the code you will touch, follow its `## Blast radius` as a checklist and its `## Cross-cutting invariants`.
- **Write after it lands:** the touched notes' `## Code`, blast edges and holes still match the code.
- **Promotion, at the first fix:** when a fix reveals a fact, ask in grep-able form whether it holds at every site that shares the assumption. If it does, the fix lands with an invariant note under `docs/map/invariant/`, or a new site in an existing one.

### Comments

A comment is one of: a license header; behaviour forced by an outside dependency, platform, vendor or protocol we cannot reshape (Rust's `SAFETY:` on `unsafe` is one); a tool directive; a doc comment on a public API; an issue or RFC link for a constraint the code cannot express. Nothing else: a surprise in our own code is fixed, not explained.

A measured value, an outside constraint and the reason behind a design judgement go to the territory note under `docs/map/territory/`. Where none seems to hold it, search the folder and the code symbol first; only then start a new note, named for what the system does there, not for the file. A workaround's reason goes nowhere: the workaround is fixed. History goes to the commit message. Comments written before this rule may still carry what the map keeps: never delete one whose content the map does not yet hold — move it there first.

The refactoring standard is `docs/agents/refactoring.md`; `check-it`'s refactoring reviewer reads it.

### Language

Write everything that lands in the repo or the tracker in English: code comments, `docs/map/`, ADRs, issues, PR bodies, commit messages. Talk with the maintainer in the language they write in. In the map, label each fact *measured* (seen by running something) or *inferred* (read from code).
