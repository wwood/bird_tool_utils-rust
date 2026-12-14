# Changelog

## Unreleased

### Changed
- **Breaking:** `command::finish_command_safely` now takes a `command::SpawnedProcess` (created with `command::spawn_command` or `SpawnedProcess::new`) instead of a `Child`. A piped STDERR is now drained on a background thread from spawn time, logged at debug level, and its last 200 lines are reported if the process fails. This avoids a deadlock when the child fills the STDERR pipe buffer while the caller is blocked reading its STDOUT (https://github.com/wwood/galah/issues/64). To migrate, replace `cmd.spawn()` with `spawn_command(&mut cmd, name)` (or wrap the `Child` with `SpawnedProcess::new` straight after spawning); `SpawnedProcess` dereferences to `Child`, so e.g. `process.stdout` works as before

### Fixed
- `finish_command_safely` no longer panics on a failed process whose STDERR or STDOUT was not piped

## Version 0.5.2

### Fixed
- clap: Fix genome-fasta-directory for compressed files

## 0.5.1

### Added
- Starting point for CHANGELOG.md