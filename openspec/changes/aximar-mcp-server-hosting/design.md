## Context

See proposal.md for why. The relevant code today:

- `session_ops::spawn_and_init_session` sets a session up with three evaluations: the texput setup, `set_plot_option([plot_format, svg])$`, and the bundled `ax_plotting.mac` (3,137 lines). Between the last two it writes `ax_plotting.lisp` to stdin as `:lisp` lines. `SessionSettings` (backend, Maxima path, timeout) reaches every front end through a provider.
- On the legacy path (no kernel-events channel), `protocol::evaluate` sends the cell, then a block printing the plain and TeX forms, `print("__AXIMAR_LABEL__", linenum)$`, `print("<sentinel>")$` and `%th(4)$` to put `%` back. `read_until_sentinel_line_based` reads stdout and stderr until it sees the sentinel, drains stderr with a 50 ms timeout per line, then waits up to 200 ms for "one more stdout line (the print() return value)", which a `$`-terminated print never produces. Every evaluation pays about 250 ms.
- The kernel-events path (SBCL only, opt-in, cmsd2/aximar#22) finishes on an `eval_end` envelope and doesn't use the sentinel reader.
- `http.rs` builds rmcp 1.8's `StreamableHttpService` with `with_stateful_mode(true)` and a `LocalSessionManager`. Every MCP connection gets a clone of the server, and the clones share one `NotebookRegistry`, so Maxima sessions already outlive MCP sessions.
- Client cells (`evaluate_expression` with `cell_id` and `cells_above`) already follow the window's label rules (label-references spec).
- `release-tools.yml` builds Linux binaries natively on `ubuntu-24.04` and `ubuntu-24.04-arm`, which link against glibc 2.39.

## Goals / Non-Goals

**Goals:**
- A server whose Maxima image already holds its packages pays nothing for them per session.
- Replaying a note costs about the cells' own compute time.
- One aximar-mcp binary serves both a desktop client and a stateless server front.

**Non-Goals:**
- Changing the kernel-events path, beyond measuring it.
- Cross-process caching, or sharing cached sessions between aximar-mcp instances.

## Decisions

### Preloads live in aximar-core's session settings

`SessionSettings` gains `preload: Vec<Preload>`, where `Preload` is `AxPlots` or `Package(String)`. aximar-core resolves `AxPlots` at session start: if `<userdir>/ax-plots/.mxpm.json` exists (userdir as mxpm resolves it: `MAXIMA_USERDIR`, else `~/.maxima`), it loads the package; otherwise it evaluates the bundled copy. aximar-mcp parses `--preload` and `AXIMAR_PRELOAD` into the list; Tauri passes the default (`[AxPlots]`) until a settings row exists. The Lisp helpers (`ax__mktemp` and friends) stay outside the list: the output parser depends on them, they cost nothing measurable, and `plot2d` capture must work with no preloads.

*Alternative:* detect an already-loaded ax-plots and skip. Rejected: it needs a version variable in ax-plots and still can't express "load numerics too", and the operator knows what the image holds.

### Setup is one evaluation, with each preload guarded

Setup sends the Lisp helpers as today, then one evaluation: the texput setup, the plot options, and each preload. aximar-core logs each failure with the package name and Maxima's message, and records it on the session so `get_session_status` can report it. Setup already runs before `start_new_session` numbering, so client cells still start at `execution_count` 1.

As built: a third `:lisp` line defines `ax__preload(name)`, which runs `errcatch(load(name))` and, on failure, prints `aximar-preload-failed: <name> <message>` from Lisp, with the message from `errormsg()` on one line. Printing from Lisp keeps the line from wrapping at Maxima's line width. The output parser drops any line holding `__AXIMAR_`, and a line after an error counts as part of that error, so aximar reads the marker lines from the result's text and error together. The bundled ax-plots goes into the evaluation inline, unguarded, since a `.mac` file of definitions can't sit inside a `block`; Maxima carries on with the next statement after an error, so a failure there doesn't stop the later preloads. `MaximaProcess::evaluations` counts evaluations for the test that setup takes one.

### The sentinel is the last thing written, on both streams

The legacy evaluation input moves the sentinel after `%th(4)$` and emits it from Lisp, so it neither changes `%` nor prints a return value:

```
:lisp (progn (format t "~a~%" "<sentinel>") (format *error-output* "~a~%" "<sentinel>") (finish-output) (finish-output *error-output*) (values))
```

The reader reads stdout until the sentinel and stderr until the sentinel, concurrently, and stops. No timed reads remain: the 200 ms wait and the 50 ms drain go. Stderr lines before its sentinel belong to the evaluation; none can leak into the next one. The same input works on SBCL, GCL and the other Lisps, since it uses only standard streams. The internal-protocol commands (variables, kill) get the same ending.

*Alternative:* keep the order and shorten the timeouts. Rejected: any timeout is either a floor or a race.

*Alternative:* require the kernel-events path. Rejected: it is SBCL-only and opt-in; the Docker and WSL backends use GCL.

### `evaluate_cells` runs in its own sessions, behind a prefix cache

aximar-core gains a cell-list runner. It doesn't use the registry's named sessions: each call works in a session of its own, so no state leaks between calls (spec: each call starts from a clean state), and `list_sessions` doesn't show them.

- **Key:** for cells `c1..cn`, prefix key `k_i = H(k_{i-1}, id_i, code_i)`, computed incrementally (SHA-256).
- **Lookup:** the runner checks `k_{n-1}, k_{n-2}, …, k_1` against its cache and takes the longest match out of the cache, so no other call can use it meanwhile. On a miss it starts a session with the configured preloads.
- **Run:** it runs the remaining cells through the existing client-cell path (`evaluate_expression` with `cell_id` and the IDs above), so labels follow the label-references rules unchanged.
- **Return:** after success, the session goes back into the cache under `k_n`. After an error, or a timeout, the runner closes it.
- **Bound:** an LRU of `--cell-cache-size` sessions (default 4); evicting one closes its Maxima.

Each session is about 40 MB idle on SBCL, so the default costs well under 200 MB. The tool lives in simple mode only; notebook mode has its own notebooks.

*Alternative:* hash only the code, not the IDs. Rejected: labels like `%` resolve through cell IDs, so two lists with the same code and different IDs aren't interchangeable.

### Stateless HTTP is rmcp's stateless mode with JSON responses

`--stateless` sets `with_stateful_mode(false)` and `with_json_response(true)`, and drops the `LocalSessionManager`. Each request gets a server clone, which shares the registry and the cell-list cache, so Maxima state persists exactly as across MCP sessions today. Authentication and the Host check stay as they are; a non-loopback bind already disables the Host allowlist, and the bearer token is the access control.

**Checked (task 4.1): rmcp 1.8 needs no `initialize` in stateless mode.** With `stateful_mode` off, `StreamableHttpService::handle_post` wraps each request in a `OneshotTransport` and starts the server with `serve_directly`, which skips the handshake, so `tools/list` and `tools/call` reach the handler on their own. An `initialize`, if a client sends one, goes to the handler too and gets its usual answer. With `json_response` on, the response is one `application/json` body; without it, an event stream. Notifications get `202 Accepted`, and GET and DELETE get `405`. rmcp still requires `Accept` to name both `application/json` and `text/event-stream`, and checks `MCP-Protocol-Version` when a request sends it. The session manager goes unused, so `--stateless` passes rmcp's `NeverSessionManager`. The integration test `stateless_call_without_initialize` confirms this against the binary, so the risk's mitigation isn't needed.

### Linux releases built against glibc 2.34

Build the Linux targets with `cargo zigbuild --target <triple>.2.34` on the existing runners, then run a check over each binary: `objdump -T` must show no `GLIBC_2.3[5-9]` or later symbol versions. zigbuild keeps the runners and the release layout; it only changes the link step.

*Alternative:* build in an older container (Ubuntu 22.04 has glibc 2.35, too new; manylinux_2_28 has 2.28). Workable, but a container per target adds more to the workflow than zigbuild does.

*Alternative:* musl. Rejected for now: a static musl binary needs a different allocator to avoid slowdowns under threads, and the tools already work against glibc elsewhere.

## Risks / Trade-offs

- [rmcp's stateless mode may need `initialize` before `tools/call`] → Check it first (task 4.1). If it does, aximar-mcp answers `initialize` itself and serves `tools/*` through rmcp's handler directly, or the front sends `initialize` in the same request batch. Checked: it doesn't (see the stateless HTTP decision).
- [A `:lisp` line inside the evaluation input could change how a cell's last error is reported] → The Maxima-backed tests for errors, `%` and labels run against the new input before anything else changes.
- [Cached sessions hold Maxima processes while idle] → The LRU bound and the per-session size keep it small; `--cell-cache-size 0` turns the cache off.
- [A cached session hides state outside Maxima's own variables, such as files a cell wrote] → Accepted: a hit happens only when the identical cells ran in the identical order, which would write the same files. Clients that need a fresh process call with a changed ID.
- [zigbuild may diverge from native builds in subtle ways] → CI runs the binaries' `--help` and the existing smoke tests on the built artifacts.

## Migration Plan

Each group of tasks ships on its own. The defaults keep today's behaviour (`--preload ax-plots`, stateful HTTP), so MCP clients and saved notebooks see no change beyond speed. manicule-cloud adopts the new release with `--http --stateless --preload none` once groups 1 to 5 have shipped.
