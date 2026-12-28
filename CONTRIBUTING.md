# Contributing to Smith

This guide is for downstream apps and coding agents reporting bugs or requesting features in `smith-lang`.

## Before filing an issue

Read [knowledge/index.md](knowledge/index.md) to verify what is specified vs. unbuilt:

- [knowledge/language/](knowledge/language/index.md) defines every feature in the language (anything not listed is not in Smith).
- [knowledge/library/](knowledge/library/index.md) defines the standard library's modules and effects.

## Filing an issue

Apply the `triage` label together with one of:

- `bug` — a compiler or runtime bug (behavior that disagrees with `knowledge/`).
- `enhancement` — a missing standard library or language feature.

Include:

- A minimal `.smith` reproducer (ideally under 30 lines).
- The target (`native` or `wasm`).
- The output of `smith --version`.
- The exact expected vs. actual output (compiler diagnostic, runtime error, or result).

## How issues are triaged

- **Bugs** are triaged onto the roadmap directly.
- **Language and API changes** are reviewed with the repository owner before updating `knowledge/`.

## Contributing code

If you are working inside this repository, read [AGENTS.md](AGENTS.md) and follow the skills in [.agents/skills/](.agents/skills/).
