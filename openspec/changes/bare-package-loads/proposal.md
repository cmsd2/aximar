## Why

Models and people often write `load(linearalgebra)$` with the package name unquoted. The trust check blocks it as an unknown `load` target, so every front end reports "Dangerous function(s) blocked: load", while `load("linearalgebra")$` runs. manicule-cloud, which runs aximar-mcp `--http --stateless` for a notes app's assistant, hit this, and the error told the client to restart the server with `--allow-dangerous`, which a remote client can't do.

The gate can't simply accept a bare symbol whose spelling matches a package. `load` evaluates its argument, so `linearalgebra: "/tmp/evil.mac"$ load(linearalgebra)$` would load the file under the package's name. The gate matters most in the desktop app, where it guards notebooks opened from untrusted files, so the fix has to keep it sound.

## What Changes

- Input preparation rewrites `load(name)` to `load("name")` when `name` is a bare symbol naming a package the trust check already accepts in quotes: one in the package catalog, a file in Maxima's share directory, or a package mxpm installed. The literal ignores any value the symbol holds, so the call loads the package.
- The trust check reads input as preparation will send it, so the rewritten call passes. A bare symbol that names no known package stays as written and stays blocked.
- The rewrite leaves strings and comments alone, as label rewriting does, and skips `?load` and longer names such as `upload`.
- The blocked-call message names each blocked function and what it does, and when `load` is blocked suggests quoting a package name. Standalone MCP says the server doesn't allow the call instead of naming `--allow-dangerous`. Connected MCP and the desktop app still say to trust the notebook.

## Capabilities

### Modified Capabilities

- `cell-execution`: the trust check accepts a known package's bare name, which runs as the quoted name; blocked-call messages name the functions.

## Impact

- **Layers:** core (the rewrite, the check, the message text), MCP and Tauri (pass the package catalog to input preparation, use the core message). The frontend is untouched.
- **Issues:** none filed; reported by manicule-cloud.
- **MCP clients:** `load(name)` of a known package now runs; blocked-call error text changes.
- **Saved notebooks:** no change to the file. A cell with `load(linearalgebra)` now runs in an untrusted notebook instead of asking for trust.

## Non-goals

- Making the check skip strings and comments. It still reads them, so `print("load(foo)")` still needs trust.
- Accepting a bare symbol that names no known package, or a `load` argument that is any other expression.
- Changing what `--allow-dangerous` or notebook trust allow.
