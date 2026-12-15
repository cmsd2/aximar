# MCP Server

Aximar exposes its Maxima CAS capabilities via the [Model Context Protocol](https://modelcontextprotocol.io/), allowing AI assistants (Claude Code, etc.) to search function documentation, manage notebook cells, run Maxima expressions, and inspect session state.

## Two modes of operation

### Headless mode (standalone binary)

The `aximar-mcp` binary runs independently with its own Maxima session, using stdio transport. Suitable for scripted/automated use with Claude Code or other MCP clients.

The `tools-v*` [releases](https://github.com/cmsd2/aximar/releases) carry it for macOS, Windows and Linux. The Linux binaries need glibc 2.34 or later (Amazon Linux 2023, Ubuntu 22.04, Debian 12 and newer); the release workflow builds them with cargo-zigbuild and `scripts/check-glibc.sh` checks each one.

**Setup in Claude Code:**

```json
{
  "mcpServers": {
    "aximar": {
      "command": "/path/to/aximar-mcp"
    }
  }
}
```

**Environment variables:**

| Variable | Default | Description |
|---|---|---|
| `AXIMAR_BACKEND` | `local` | `local`, `docker`, or `wsl` |
| `AXIMAR_MAXIMA_PATH` | (system default) | Path to the Maxima binary |
| `AXIMAR_EVAL_TIMEOUT` | `30` | Evaluation timeout in seconds |
| `AXIMAR_DOCKER_IMAGE` | (empty) | Docker image name (when backend=docker) |
| `AXIMAR_WSL_DISTRO` | (empty) | WSL distribution name (when backend=wsl) |
| `AXIMAR_CONTAINER_ENGINE` | `docker` | `docker` or `podman` |
| `AXIMAR_PRELOAD` | `ax-plots` | Packages each new session loads (see **Preloads** below). `--preload` overrides it |

**Preloads.** Before its first cell, each new Maxima session loads the packages `--preload` names, or `AXIMAR_PRELOAD` when the option is absent: `none`, or a comma-separated list such as `ax-plots,distrib`. The default is `ax-plots`. `ax-plots` loads the package mxpm installed in the Maxima user directory (`$MAXIMA_USERDIR`, else `~/.maxima`) when there is one, and aximar's bundled copy otherwise; with the Docker or WSL backend it always uses the bundled copy. Any other name loads as `load("name")` would, in the order given. A server whose Maxima image already holds its packages passes `--preload none` and pays nothing for them per session. Plot capture (`plot2d` SVG, and Plotly files from any loaded ax-plots) works with any preloads, `none` included.

A preload that fails doesn't stop the session. The server log (`get_server_log`, stream `stderr`) gets a line naming the package and Maxima's error, and `get_session_status` lists it under `failed_preloads`. A new session sets itself up in one evaluation: the TeX and plot settings, then the preloads in order. Sessions for `evaluate_cells` use the same preloads. `aximar-mcp run` reads `AXIMAR_PRELOAD`.

**Tool sets.** By default the standalone binary offers the session-oriented tools ("simple mode"): `evaluate_expression`, `evaluate_cells`, session and log tools, and documentation search. `--notebook` offers the full notebook tool set described under [Available tools](#available-tools-24). The connected mode always offers the full set.

In simple mode, **evaluate_expression(expression, session_id?, cell_id?, cells_above?)** can run the expression as a cell of a notebook the client keeps itself, such as the VS Code extension's. Pass the cell's `cell_id`, which stays the same while the notebook is open, and `cells_above`, the IDs of the code cells above it in order. The server then numbers the runs (`execution_count` in the result, the gutter number), and resolves `%oN` as that notebook's `Out[N]` and a bare `%` as the output of the nearest cell above that has one in this session, as the Aximar window does. Without `cell_id`, the expression keeps Maxima's own labels, as clients that resolve labels themselves expect. Clients detect support from the tool's input schema, which lists `cell_id` and `cells_above` (tools 0.6.0 and later).

**evaluate_cells(cells)**, also in simple mode only, serves a client that keeps its notebook itself and replays the cells a result depends on, such as a front with no Maxima state of its own. `cells` is a non-empty list of `{id, code}`, with IDs unique in the list. The server runs the cells in order in a fresh session of their own, each as `evaluate_expression` runs a cell with `cell_id`, with the cells before it in the list as `cells_above`. So `%oN` means the run numbered N in this list, and a bare `%` the output of the nearest cell above that has one. The result has the fields `evaluate_expression` returns, for the last cell, plus `cell_id` and `reused_cells` (below). The first cell that fails stops the list: the result is that cell's error, with `is_error` set and its `cell_id`, and no cell after it runs. A call with an empty list or a repeated ID fails before any cell runs.

Each call starts from the state of a new Maxima that ran only its cells: nothing from other calls or from the named sessions leaks in, and `list_sessions` doesn't show these sessions. To keep replays cheap, the server keeps the sessions of the lists that succeeded, keyed by an incremental SHA-256 of each cell's ID and code. A call whose list begins with a kept list, and goes on past it, takes that session (the longest such match) and runs only the cells after it; `reused_cells` says how many it skipped. So a client that appends a cell to a list it ran before pays for that cell alone. A kept session serves one call at a time: a second call with the same prefix while it is in use starts a new session. A session that fails or times out closes instead of going back. `--cell-cache-size` sets how many sessions the server keeps (default 4, about 40 MB each on SBCL); past that it closes the least recently used, and `0` keeps none. A kept session also keeps what its cells did outside Maxima, such as files they wrote; a client that needs a new process for the same cells changes a cell's ID.

Every cell gets the dangerous-function check (see [Dangerous functions](#dangerous-functions)) before any runs, so one blocked cell refuses the whole list.

**HTTP.** `--http` serves MCP over Streamable HTTP at `http://<address>:<port>/mcp` instead of stdio. On start it prints `{"port":…,"token":…}` on stdout and the URL and token on stderr.

| Option | Default | Description |
|---|---|---|
| `--http` | off | Serve HTTP instead of stdio |
| `--address` | `127.0.0.1` | Address to bind. On a loopback address the server accepts only loopback `Host` headers, which stops DNS rebinding; on any other address it accepts any `Host` and relies on the token |
| `--port` | `19542` | Port to bind; `0` picks a free one |
| `--token` | (random) | Bearer token every request must send as `Authorization: Bearer <token>`. Without it the server makes a random one |
| `--no-auth` | off | Accept requests with no token |
| `--stateless` | off | Serve without MCP sessions (see below). Needs `--http` |
| `--cell-cache-size` | `4` | Sessions `evaluate_cells` keeps for later calls; `0` keeps none. Applies to stdio too |

By default the server keeps MCP sessions: it issues an `Mcp-Session-Id` on `initialize`, requires it on later requests, and streams responses as server-sent events. Desktop clients such as Claude Code use this mode.

`--stateless` suits a front that forwards each call on its own and can't keep a session ID, such as a serverless function. The server then treats every POST as a whole exchange: it issues and reads no `Mcp-Session-Id`, accepts `tools/list` and `tools/call` with no `initialize` before them, and answers with one `application/json` body. A client can still send `initialize`, and gets the usual answer. Requests must still send `Accept: application/json, text/event-stream`, as the MCP spec says. Only POST is served; GET and DELETE get `405 Method Not Allowed`.

Maxima sessions persist across requests in both modes. Each request, or each MCP session, gets a copy of the server that shares one set of Maxima sessions, so `y: 3$` in one stateless POST leaves `y` set for the next. The copies share `evaluate_cells`' kept sessions too, so a stateless POST that appends a cell to an earlier POST's list runs only that cell. The token and the `Host` check work the same in both modes.

```sh
aximar-mcp --http --stateless --preload none --address 0.0.0.0 --port 8081 --token "$AXIMAR_TOKEN"
```

The token is the only thing between a client and Maxima, and Maxima can run any program as the server's user: the dangerous-function check blocks the calls it can see, but `:lisp` lines and functions passed by name get past it (see `docs/security.md`). So on anything but loopback:

- Give the token only to clients you would let run programs on the server, and to clients that may see each other's state, since they share Maxima sessions.
- Serve it behind TLS (a reverse proxy or the platform's front), since the server speaks plain HTTP and sends the token in every request.
- Run Maxima in a container with `AXIMAR_BACKEND=docker`, which has no network and a memory limit.
- The server prints its token when it starts, and `--token` is on its command line, where other users of the machine can read it with `ps`. Run it where no one else lists its processes, such as a container of its own, and keep its output out of shared logs.

### Connected mode (embedded in Tauri app)

When the Aximar desktop app is running, it can host an MCP streamable HTTP server that shares the GUI's Maxima session and notebook state, so MCP-triggered changes appear live in the app.

A session that MCP starts uses the Maxima backend, Maxima path and evaluation timeout from Settings as they are when the session starts. The environment variables above apply only to standalone mode.

**Enable the MCP server** in the AI assistants section of Settings by toggling the "MCP server" checkbox. A line under it says whether the server is listening, or why it couldn't listen, such as another program holding the port. The listen address, under Advanced, defaults to `127.0.0.1:19542` and can be changed without restarting the app; the server restarts by itself. When the server can't listen, its log entry links to the AI assistants section.

**Opening Settings runs no AI client's program.** Aximar finds each client's command on PATH, and in the folders their installers use (`~/.local/bin`, `~/.claude/local`, `~/.npm-global/bin`, `/opt/homebrew/bin`, `/usr/local/bin`), since an app opened from the macOS Finder gets a short PATH. It reads `~/.codex/config.toml` and `~/.gemini/settings.json` to see whether Codex and Gemini CLI list Aximar, and leaves a file it can't parse alone. Claude Code's CLI is the only supported way to read its configuration, so Aximar runs `claude mcp get aximar` only when you press **Check**, and once after **Configure**, with a 10-second limit.

#### Authentication

The connected-mode server requires a **bearer token** on every HTTP request. A random 256-bit token is generated on first launch and stored in the app config. You can view, copy, or regenerate the token in Settings, under Advanced in the AI assistants section.

#### Configuring Claude Code

The easiest way is the **Configure** button in Settings (next to "Claude Code"). It runs the `claude` Aximar found to register the MCP server with the correct URL and bearer token, then checks the result. Click **Reconfigure** after regenerating the token or changing the listen address.

To configure manually via the CLI:

```bash
claude mcp add --transport http \
  --header "Authorization: Bearer <token>" \
  -- aximar http://localhost:19542/mcp
```

Replace `<token>` with the value shown in Settings. Alternatively, add it to `.mcp.json`:

```json
{
  "mcpServers": {
    "aximar": {
      "type": "http",
      "url": "http://localhost:19542/mcp",
      "headers": {
        "Authorization": "Bearer <token>"
      }
    }
  }
}
```

#### Configuring Codex

Use the **Configure** button in Settings (next to "Codex") to automatically register the MCP server. This writes the server entry to `~/.codex/config.toml` with the correct URL and bearer token.

To configure manually, add the following to `~/.codex/config.toml`:

```toml
[mcp_servers.aximar]
url = "http://localhost:19542/mcp"
http_headers = { "Authorization" = "Bearer <token>" }
```

Replace `<token>` with the value shown in Settings.

#### Configuring Gemini CLI

Use the **Configure** button in Settings (next to "Gemini CLI") to automatically register the MCP server. This writes the server entry to `~/.gemini/settings.json` with the correct URL and bearer token.

To configure manually, add the following to `~/.gemini/settings.json`:

```json
{
  "mcpServers": {
    "aximar": {
      "httpUrl": "http://localhost:19542/mcp",
      "headers": {
        "Authorization": "Bearer <token>"
      }
    }
  }
}
```

Replace `<token>` with the value shown in Settings.

## Dangerous functions

Code that calls `system`, `batch`, `writefile` and similar functions, or loads a file that isn't a known package, can read or change files on your machine. `run_cell`, `run_all_cells`, `evaluate_expression` and `evaluate_cells` all apply one check before running such code (`safety::check_trust` in aximar-core), the same check the desktop window uses:

- **Connected mode:** the notebook's trust flag decides. New notebooks are trusted; notebooks opened from a file are not until the user trusts them. A blocked cell returns `needs_notebook_trust` with its `dangerous_functions`, and the window shows its trust banner so the user can trust the notebook there. A blocked expression returns an error.
- **Standalone mode:** dangerous calls are blocked unless the server was started with `--allow-dangerous`, whatever the notebook's trust flag.

In both modes `load` of a Maxima share package (`load("distrib")`) or of a package installed with mxpm (`load("numerics")`, or a file it ships such as `load("numerics-optimize")`) is not a dangerous call.

`load` evaluates its argument, so the check can't trust a bare symbol by its spelling: `linearalgebra: "/tmp/evil.mac"$ load(linearalgebra)$` would load the file. Instead, input preparation rewrites `load(name)`, where `name` is a bare symbol that names a known package, to `load("name")` before the code runs, and the check reads the rewritten code. `load(linearalgebra)$` therefore loads the share package, whatever value `linearalgebra` holds. A bare symbol that names no known package, such as `load(helpers)`, stays blocked. The rewrite leaves strings and comments alone.

A blocked call's error names each blocked function and what it does. In standalone mode it says the server doesn't allow dangerous calls, since a client can't change the server's switches; `--allow-dangerous` is for whoever runs the server. When `load` is blocked, the error adds that a package loads when its name is quoted, as in `load("linearalgebra")`. In connected mode the error says to trust the notebook in the Aximar window.

The check matches names in the cell text, so it warns about notebooks that use these functions openly but cannot stop one written to get past it (see `docs/security.md`).

`aximar-mcp run <notebook>` does not apply the check: running the command is the decision to run the notebook, so every cell runs. `run --allow-dangerous` is still accepted, with a warning that it is no longer needed.

In `run_all_cells`, a blocked cell stops the run with status `needs_trust`.

## Server instructions

Both servers send `instructions` when a client connects (`crates/aximar-mcp/src/instructions.rs`). Some clients, Claude Code among them, defer loading a server's tools and show the model only these instructions until it searches for a tool. So the instructions lead with when to use Maxima: for exact symbolic or numeric work, before answering, and to check a result worked out by hand. They also cover presenting results, simplifying (cheap routines first, then the fullsimp package when `file_search("fullsimp")` finds it, then a numeric check) and the comma and `float()` pitfalls. How to use each tool, such as notebook cell conventions and plotting, lives in the tool's own description. The `evaluate_expression` description opens with the kinds of computation it does, so that a client's tool search for "integral" or "solve" finds it.

## Available tools (30)

### Documentation

- **search_functions(query, language?)** -- Search the Maxima function catalog by name or description. The catalog's ranked results come first, with a `score`; functions that installed packages match by name follow without one, marked `undocumented: true` when there are no docs for them. The query matches every installed language; each result's `description` is in `language` where there is a translation, and its `language` field names which.
- **get_function_docs(name, language?)** -- Get full documentation for a Maxima function. For a function that only a package provides, it names every such package and how to load it. A misspelt name gets suggestions from the catalog and the packages. With `language` (a BCP 47 tag such as `es`), the result is in that language where there is a translation: `language` and `description_language` name the language of `full_docs` and `description`, `fallback_from` marks a function with nothing in that language, and `stale` with `english_signatures` marks a translation whose signatures differ from the English. Without `language`, both tools answer in English.
- **complete_function(prefix)** -- Autocomplete a function name prefix. Each name appears once, naming every package that provides it.
- **list_deprecated()** -- List Maxima functions that are deprecated, obsolete or superseded, with their replacements where there are any.

These answer from the same core API as the desktop window (`catalog::queries`), so both find the same functions.

### Packages

- **search_packages(query)** -- Search available Maxima packages by name or description.
- **list_packages()** -- List all available Maxima packages that can be loaded with `load("name")`.
- **get_package(name)** -- Get details of a specific package, including its functions.

### Cell management

- **list_cells()** -- List all cells with IDs, types, status, and content preview.
- **get_cell(cell_id)** -- Get full details of a specific cell.
- **add_cell(cell_type?, input?, after_cell_id?)** -- Add a new cell.
- **update_cell(cell_id, input?, cell_type?)** -- Update a cell's content or type.
- **delete_cell(cell_id)** -- Delete a cell (cannot delete the last cell).
- **move_cell(cell_id, direction)** -- Move a cell up or down.

### Execution

- **run_cell(cell_id)** -- Execute a notebook cell (auto-starts session).
- **run_all_cells()** -- Execute all code cells in order. Stops at the first
  cell that errors, fails, or needs notebook trust. Each entry in `results` has
  a `status`: `ok`, `empty`, `error` (with `error` text), `needs_trust` (with
  `dangerous_functions`), `failed` (with `error`), or `not_run`. Top-level
  `success` is true only when every code cell ran cleanly; `stopped_at` and
  `stop_reason` name the cell that stopped the run. `stop_reason` is `error`,
  `needs_trust`, `failed`, or `cancelled` when the user stops the run from the
  desktop window (then `stopped_at` is the first cell not run). The desktop
  window's Run All follows the same rule.
- **evaluate_expression(expression)** -- Quick evaluation without creating a cell. The expression is prepared like a cell: Unicode is translated (see `docs/unicode-input.md`) and `%oN` / `%iN` refer to the cells' gutter numbers. A bare `%` keeps Maxima's meaning, the last result.

`run_cell` and `evaluate_expression` return the run's output: `text_output` (print text), `latex` and `text_plain` (the final value as LaTeX, and in Maxima's one-line form, as `string()` writes it), `plot_svg`, `plot_data` (Plotly JSON), `image_png` (base64), `error` and `is_error`. Notebook files keep `text_plain` as the result's `text/plain` (see `docs/notebook-format.md`).

### Session

- **get_session_status()** -- Get current status (Starting/Ready/Busy/Stopped/Error), and `failed_preloads`: each package the session failed to preload, with Maxima's `message`.
- **restart_session()** -- Kill and restart the Maxima process.
- **list_variables()** -- List user-defined variables.
- **kill_variable(name)** -- Remove a variable from the session.

### Logs

- **get_cell_output_log(cell_id)** -- Raw Maxima I/O for a cell.
- **get_server_log(stream?, limit?)** -- Server-wide output log.

### Notebooks

Each notebook has its own Maxima session, so variables and definitions in one don't reach another. Most tools take an optional `notebook_id` and act on the active notebook without one.

- **list_notebooks()** -- List the open notebooks, with their IDs, titles, recorded paths and which is active.
- **create_notebook()** -- Open a new notebook with its own Maxima session, and return its ID.
- **close_notebook(notebook_id)** -- Close a notebook and stop its session. The last notebook can't be closed. In connected mode the window asks the user first when the notebook has unsaved changes.
- **switch_notebook(notebook_id)** -- Make a notebook the active one.

### Notebook I/O

- **save_notebook(path)** -- Save as Jupyter .ipynb, and record `path` as the notebook's file.
- **open_notebook(path)** -- Open a .ipynb file, and record `path` as the notebook's file.

  Files are read and written as `docs/notebook-format.md` describes, by the same code as the desktop window and the VS Code extension: nbformat 4.5, every cell's `id` kept (a missing, invalid or repeated one is replaced), notebook and cell metadata and raw cells kept, and `error` outputs read back as errors. Outputs read from a file are stale: opening a notebook numbers runs from 1 again, and `%oN` for a stale output reports that it has no value in this session.

  The recorded path shows in `list_notebooks` and, in connected mode, as the window's tab title and save path. Maxima runs in the file's folder, so `load("helpers.mac")` finds a file next to the notebook. A session already running keeps its folder until `restart_session`.
- **list_templates()** -- List available notebook templates.
- **load_template(template_id)** -- Load a template into the notebook. Clears the recorded path, since the notebook no longer matches the file.

## Architecture

All notebook mutations (add/delete/move cell, toggle type, update input, execute, undo/redo) flow through a **command-effect system** in the Rust backend. Both the GUI frontend and MCP tools dispatch `NotebookCommand` variants to `Notebook::apply()`, which returns a `CommandEffect` describing what changed. The backend is the single source of truth; the frontend receives state updates via `notebook-state-changed` Tauri events.

Operations both front ends offer live in aximar-core, and the Tauri commands and MCP tools only translate parameters and results: running a cell and reporting its statuses as they happen (`evaluation::evaluate_cell`), running all cells (`evaluation::run_all`), the trust check (`safety::check_trust`), input preparation (`evaluation::prepare_input`), notebook paths (`NotebookRegistry::set_path`) and catalog queries (`catalog::queries`). `openspec/specs/` holds the requirements they meet.

```
crates/aximar-core/     Shared library
  src/notebook.rs       Notebook state + command application + undo/redo
  src/commands.rs       NotebookCommand and CommandEffect enums
  src/capture.rs        Per-cell output capture (CaptureOutputSink)
  src/log.rs            Server-wide output ring buffer (ServerLog)
  src/session.rs        SessionManager (Maxima process lifecycle)
  src/session_ops.rs    Session start, with SessionSettings
  src/cell_list.rs      Cell-list runner and its cache of sessions (evaluate_cells)
  src/evaluation.rs     evaluate_cell, run_all, prepare_input, check_cell_trust
  src/safety.rs         Dangerous-call detection and the trust check
  src/maxima/unicode.rs Unicode in Maxima code (docs/unicode-input.md)
  src/catalog/queries.rs Function search, docs and completion

crates/aximar-mcp/      MCP server (lib + binary)
  src/lib.rs            Re-exports notebook, commands, capture, log from aximar-core
  src/main.rs           Headless binary entry point (stdio transport)
  src/server.rs         AximarMcpServer and its tools
  src/simple_server.rs  SimpleMcpServer, the simple-mode tools
  src/cell_list.rs      The sessions evaluate_cells runs lists in
  src/config.rs         Environment variable configuration

src-tauri/src/
  commands/notebook.rs  Tauri notebook commands (nb_add_cell, nb_run_cell, etc.)
  mcp/startup.rs        HTTP server startup (StreamableHttpService on localhost)
  gui_events.rs         One ordered channel from MCP changes to the window
  mcp/sync.rs           Event payload helpers (SyncCell, notebook_state_payload)
```

In connected mode, the MCP server shares `SessionManager`, `Catalog`, `Docs`, `Notebook`, and output sinks with the Tauri app via `Arc`. Changes it makes reach the window in order through one channel, drained by a single task (`gui_events.rs`); see `docs/core-tauri-data-transfer.md`. A `MultiOutputSink` broadcasts Maxima I/O to both the Tauri frontend (for the GUI log) and the `CaptureOutputSink` (for MCP cell output capture).
