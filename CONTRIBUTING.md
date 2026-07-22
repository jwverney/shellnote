# Contributing to Shellnote

Thanks for helping improve Shellnote.

## Before opening a pull request

1. Create a focused branch from `main`.
2. Keep changes small enough to review independently.
3. Add or update tests for behavioural changes.
4. Run the complete local verification suite:

```sh
cargo fmt --check
cargo test
cargo clippy --all-targets --all-features -- -D warnings
```

## Pull requests

Explain the user-facing behaviour, any database or keybinding compatibility
considerations, and how the change was tested. Screenshots are useful for TUI
layout or colour changes.

Please open an issue before beginning a large feature or architectural change
so the intended behaviour can be agreed first.
