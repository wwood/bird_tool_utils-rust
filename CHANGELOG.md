# Changelog

## Unreleased

### Added
- `command::StderrDrainer` and `command::finish_command_safely_with_drainer`, which read a child process's piped STDERR on a background thread while its STDOUT is read. This avoids a deadlock when the child fills the STDERR pipe buffer while the parent is blocked reading STDOUT (https://github.com/wwood/galah/issues/64)

## Version 0.5.2

### Fixed
- clap: Fix genome-fasta-directory for compressed files

## 0.5.1

### Added
- Starting point for CHANGELOG.md