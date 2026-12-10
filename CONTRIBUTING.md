# Contributing to watchgit

Thank you for contributing to `watchgit`!

## Core Principle: Zero External Dependencies

`watchgit` intentionally uses **zero external crates** in `Cargo.toml`—only the Rust standard library and direct POSIX FFI. Please do not add crate dependencies without discussing the rationale first.

## Development Workflow

1. Format code:
   ```bash
   cargo fmt --all
   ```
2. Run Clippy with warnings denied:
   ```bash
   cargo clippy --all-targets -- -D warnings
   ```
3. Run the full test suite:
   ```bash
   cargo test
   ```
4. Verify non-interactive rendering:
   ```bash
   cargo run -- --once --cols 100 --rows 30 > /dev/null
   ```

## Testing Guidelines

- Add unit/integration tests in `src/tests.rs` for any bug fix or new behavior.
- For DAG/lane or folding changes, ensure `lanes_draw_forks_joins_and_crossings_without_dangling_lanes` and `deep_fold_spans_never_leave_dangling_lanes` pass without relaxing assertions.
