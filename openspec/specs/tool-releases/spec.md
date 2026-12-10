# tool-releases Specification

## Purpose
The platforms the standalone tools' release binaries (aximar-mcp, maxima-lsp, maxima-dap) run on.

## Requirements

### Requirement: Linux binaries run on glibc 2.34

The `tools-v*` release SHALL include x86_64 and aarch64 Linux binaries that run on glibc 2.34 or later, such as Amazon Linux 2023 and Ubuntu 22.04.

#### Scenario: Amazon Linux 2023

- **WHEN** the aarch64 Linux `aximar-mcp` from a tools release runs `--help` on Amazon Linux 2023
- **THEN** it SHALL print its usage and exit 0

#### Scenario: Checked before release

- **WHEN** the release workflow builds the Linux binaries
- **THEN** it SHALL fail if any binary needs a glibc symbol version newer than 2.34
