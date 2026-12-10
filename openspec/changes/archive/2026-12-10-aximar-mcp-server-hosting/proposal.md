## Why

manicule-cloud, a self-hosted service for a note-taking app's assistant, will run aximar-mcp on a small Linux server behind a stateless MCP front, and replay a note's cells to rebuild Maxima's state for each call. A spike on that server (Amazon Linux 2023, arm64; manicule-cloud's `spikes/maxima-build`) found aximar-mcp the slowest part of the path, and unable to run from its release at all:

- The Linux release binaries need glibc 2.39. Amazon Linux 2023 has 2.34, so the server had to build aximar-mcp from source.
- Every evaluation takes at least 252 ms, whatever it computes. After the sentinel the line reader waits up to 200 ms for one more stdout line, which never comes, then 50 ms draining stderr. Replaying a 20-cell note would spend 5 s waiting.
- A new session takes about 1.8 s to set up. 0.53 s of that (1.2 s on an M-series Mac) is the bundled `ax_plotting.mac`, evaluated for every session even when the Maxima image already holds ax-plots. The rest is the 252 ms floor paid by each of the setup's evaluations.
- Rebuilding a note's state means one call per cell, and nothing reuses a session that already ran the same cells.
- The HTTP transport keeps MCP sessions (`Mcp-Session-Id`), which a stateless front can't hold across calls.

## What Changes

- **Preloads.** A `--preload` switch for aximar-mcp (and `AXIMAR_PRELOAD`) names the packages each new session loads: a comma-separated list, or `none`. The default, `ax-plots`, keeps today's behaviour; `ax-plots` means the installed package when mxpm has installed it, otherwise the bundled copy. A preload that fails is logged, and the session still starts. aximar's plotting Lisp helpers load regardless. The setting lives in aximar-core's session settings, so the desktop app can offer it later.
- **One setup evaluation.** A new session's setup (texput, plot options, preloads) runs as one evaluation, not three.
- **No fixed wait per evaluation.** An evaluation returns as soon as Maxima has written its sentinel and nothing more is due: no timed wait for a line that never comes, and no timed stderr drain.
- **`evaluate_cells`.** A new simple-mode tool takes a list of cells (`id`, `code`), runs them in order and returns the last cell's result, or the first error with the ID of the cell that failed. Labels follow the existing rules for a client's cells. A small cache keeps sessions that have run a prefix of cells, so a call whose earlier cells match reuses one and runs only the rest.
- **Stateless HTTP.** A `--stateless` switch for `--http` serves Streamable HTTP without MCP sessions: each POST stands alone, with JSON responses.
- **Linux releases for older glibc.** The `tools-v*` Linux binaries run on glibc 2.34 and later, checked in CI.

## Capabilities

### New Capabilities

- `session-preloads`: what each new session loads, the `--preload` switch and its default, how failures surface, and setup as one evaluation.
- `cell-list-evaluation`: the `evaluate_cells` tool, its results and errors, and the session cache's rules.
- `mcp-http-transport`: the HTTP transport's stateful and stateless modes.
- `tool-releases`: which platforms and C library versions the tools' release binaries support.

### Modified Capabilities

- `cell-execution`: a new requirement that an evaluation returns without a fixed wait.

## Impact

- **Layers:** core (session setup, the line reader, the cell-list runner and its cache), MCP (the switches, the new tool, the HTTP mode), tools release CI. Tauri and the frontend are untouched; the desktop app gets the faster reader and setup for free.
- **Issues:** relates to cmsd2/aximar#21 (remove the bundled ax-plots copy): preloads make the bundled copy one option among installed packages, and #21 can later drop it as the fallback. Relates to cmsd2/aximar#22 (kernel-events toggle): the kernel-events path doesn't use the sentinel reader, so its latency needs measuring alongside.
- **MCP clients:** a new tool and two new switches; existing tools and defaults behave as before, only faster.
- **Saved notebooks:** no change.
- **Dependencies:** possibly cargo-zigbuild or a manylinux container in the release workflow.

## Non-goals

- Sandboxing Maxima. The host does it (in manicule-cloud: an unprivileged user, no network, memory limits).
- Changes to notebook-mode tools.
- A desktop settings row for preloads.
- Removing the bundled ax-plots copy (cmsd2/aximar#21).
- Persisting cached sessions across restarts of aximar-mcp.
