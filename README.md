A collection of Rust utility functions, implemented as a library.

## Development

Install the `cargo fmt` pre-commit hook once per clone:

```
ln -sf ../../scripts/pre-commit .git/hooks/pre-commit
```

CI (`.github/workflows/ci.yml`) also checks `cargo fmt`, runs `cargo clippy --all-targets --all-features -- -D warnings` and `cargo test` on every push to `main` and every PR.

## Releasing

Add user-facing notes under `## Unreleased` in `CHANGELOG.md` as you go, then release with:

```
python scripts/release_rust.py --version X.Y.Z --library-only
```
