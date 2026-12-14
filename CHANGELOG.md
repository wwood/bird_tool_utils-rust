# Changelog

## Unreleased

## Version 0.6.0

### Changed
- **Breaking:** `command::finish_command_safely` now takes a `command::SpawnedProcess` (created with `command::spawn_command` or `SpawnedProcess::new`) instead of a `Child`, and returns `()` rather than the already-waited `Child` (it only returns on success). A piped STDERR is now drained on a background thread from spawn time, logged at debug level, and its last 200 lines (each truncated to 1000 bytes) are reported if the process fails. Only the direct child is waited for, so a background descendant holding STDERR open cannot hang `finish_command_safely`; on failure it waits at most 5 seconds for the end of STDERR. This avoids a deadlock when the child fills the STDERR pipe buffer while the caller is blocked reading its STDOUT (https://github.com/wwood/galah/issues/64). To migrate, replace `cmd.spawn()` with `spawn_command(&mut cmd, name)` (or wrap the `Child` with `SpawnedProcess::new` straight after spawning); `SpawnedProcess` dereferences to `Child`, so e.g. `process.stdout` works as before, and drop any `.wait()` chained after `finish_command_safely`

### Fixed
- `finish_command_safely` no longer panics on a failed process whose STDERR or STDOUT was not piped
- Fix clippy warnings

### Development
- Add a GitHub Actions CI workflow (fmt, clippy, test), a `cargo fmt` pre-commit hook (`scripts/pre-commit`), and an LTO release profile
- Tidy up the release scripts

## Version 0.5.2

### Fixed
- clap: Fix genome-fasta-directory for compressed files

## 0.5.1

### Added
- Starting point for CHANGELOG.md