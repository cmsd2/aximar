# Maxima Communication Protocol

How Aximar communicates with the Maxima subprocess.

## Process Lifecycle

```
App Launch → spawn Maxima → init sequence → READY
                                              ↓
User executes cell → send expression → read until sentinel → parse → return result
                                              ↓
                                         (repeat)
                                              ↓
App Close → kill process
```

## Backend Modes

Aximar supports three backends for running Maxima, configured in Settings:

| Backend | How it runs | When to use |
|---------|------------|-------------|
| **Local** (default) | Spawns a local `maxima` process directly | Maxima installed natively |
| **Docker** | Runs Maxima inside a container via `docker run` or `podman run` | Easy setup on Windows/Linux; sandboxed execution |
| **WSL** | Runs Maxima inside a WSL distribution via `wsl -d <distro> -- maxima` | Windows with WSL2 and Maxima installed in a Linux distro |

### Docker backend

- Container engine: `docker` or `podman` (argument-compatible)
- Runs with `--rm -i --network none --memory 512m` for isolation
- A host temp directory is volume-mounted to `/tmp/aximar` inside the container so SVG plots are accessible to the host
- A `maxima_tempdir` command is sent during initialization so gnuplot writes SVGs to the mounted volume
- On process kill, `<engine> rm -f <container>` is run as a safety net

A minimal Docker image is provided in `docker/Dockerfile`:

```bash
docker build -t aximar/maxima docker/
```

It installs `maxima-share` as well as `maxima`: Aximar needs its share packages, such as `stringproc` for `printf`. An image built before this was added lacks them, so rebuild it.

### WSL backend

- Uses `wsl -d <distro> -- maxima --very-quiet`
- If no distro is specified, uses the default WSL distribution
- SVG paths are translated from `/tmp/...` to `\\wsl.localhost\<distro>\tmp\...`

### Preflight checks

Before spawning, each backend runs a preflight check:
- **Docker/Podman**: verifies `<engine> info` succeeds and the configured image exists
- **WSL**: verifies `wsl --status` succeeds and the distro exists (if specified)

## Spawning

```bash
maxima --very-quiet
```

The `--very-quiet` flag suppresses the startup banner and version info.

**Binary detection order** (Local backend):
1. `AXIMAR_MAXIMA_PATH` environment variable
2. Common paths: `/opt/homebrew/bin/maxima`, `/usr/local/bin/maxima`, `/usr/bin/maxima`
3. Windows: `C:\maxima-*\bin\maxima.bat`
4. Fall back to `maxima` (let OS PATH resolve)

## Initialization Sequence

After spawning, send these commands (terminated with `$` for silent execution):

```
display2d:false$
set_plot_option([run_viewer, false])$
set_plot_option([gnuplot_term, svg])$
:lisp (progn (fresh-line) (write-line "__AXIMAR_READY__") ... (values))
```

| Command | Purpose |
|---------|---------|
| `display2d:false` | Output expressions in 1D text form instead of 2D ASCII art |
| `set_plot_option([run_viewer, false])` | Don't open gnuplot viewer windows |
| `set_plot_option([gnuplot_term, svg])` | Output plots as SVG |
| `:lisp ...` | The end marker (see [The end marker](#the-end-marker)) with the sentinel `__AXIMAR_READY__` |

Read stdout and stderr until each has `__AXIMAR_READY__`. The process is then ready for evaluations.

### Session setup

aximar then sets the session up (`session_ops::spawn_and_init_session`). It writes three `:lisp` lines: the plotting helpers (`ax_plotting.lisp`, which plot capture needs whatever the session preloads), the message helpers (`ax_messages.lisp`), and `ax__preload`. Then it runs one evaluation (`session_ops::setup_input`): the `texput` calls, `set_plot_option([plot_format, svg])$`, and one line per preload, in order. That evaluation also reads the `:lisp` lines' replies.

`ax-plots` becomes either `ax__preload("ax-plots")$`, when mxpm installed it in the user directory (a local backend only), or the bundled `ax_plotting.mac` inline. Any other package becomes `ax__preload("name")$`. `ax__preload` loads the package inside `errcatch`. When the load fails, it prints one line from Lisp, so the line doesn't wrap: `aximar-preload-failed: <name> <Maxima's error>`. aximar reads these lines from the evaluation's text and error, logs each failure on stderr, and keeps them on the session for `get_session_status`. The marker can't hold `__AXIMAR_`, because the output parser drops such lines.

## Evaluation Protocol

This section describes the legacy path, used without kernel-events (the default, and always on Docker and WSL). With kernel-events the input is the expression alone, and envelopes on fd 3 carry the result; see [kernel-events-phases.md](kernel-events-phases.md).

### Sending

For each cell execution, write this sequence to Maxima's stdin (`protocol::build_eval_input`), with the last `;` of the expression changed to `$`:

```
<user_expression>
block([ax__r: %], printf(true, "__AXIMAR_PLAIN__~a__AXIMAR_PLAIN_END__~%", string(ax__r)), tex(ax__r));
print("__AXIMAR_LABEL__", linenum)$
%th(3)$
:lisp (progn (fresh-line) (write-line "__AXIMAR_EVAL_END_<n>__") (finish-output) (fresh-line *error-output*) (write-line "__AXIMAR_EVAL_END_<n>__" *error-output*) (finish-output *error-output*) (values))
```

| Line | Purpose |
|------|---------|
| `<user_expression>` | The user's Maxima code |
| `block(...)` | The result's one-line form between markers, then its LaTeX |
| `print("__AXIMAR_LABEL__", linenum)` | The line number, from which the parser works out the `%o` label |
| `%th(3)` | Sets `%` back to the expression's result, which the two lines above changed |
| `:lisp ...` | The end marker, with a sentinel unique to this evaluation |

### The end marker

The end marker is a `:lisp` line (`process::end_marker_stdin`). It writes the sentinel on a line of its own to stdout and to stderr, and flushes both. As Lisp, it prints no value and leaves `%` and the line numbers alone. It uses only standard streams, so it works the same on SBCL and GCL.

Internal commands (the variables query, `kill`) and session start end with the same marker.

### Receiving

Read stdout and stderr together until each has given its sentinel line (`MaximaProcess::read_until_end_marker`). Everything Maxima wrote for this input comes before its sentinel on each stream, so the reader waits on no timer, and no line of this evaluation reaches the next. The sentinel lines themselves are left out.

Two details keep the lines intact and in order:

- The reader keeps the start of a line whose newline hasn't arrived yet, so switching between the two streams loses nothing.
- When both streams have lines waiting, it takes stderr's first. SBCL writes stderr at once but holds stdout in a buffer, so an error message on stderr comes before the output Maxima wrote after it.

### Example Session

**Input** (sent to stdin):
```
integrate(x^2, x)$
block([ax__r: %], printf(true, "__AXIMAR_PLAIN__~a__AXIMAR_PLAIN_END__~%", string(ax__r)), tex(ax__r));
print("__AXIMAR_LABEL__", linenum)$
%th(3)$
:lisp (progn ... "__AXIMAR_EVAL_END_0000000000000007__" ... (values))
```

**Output** (stdout):
```
__AXIMAR_PLAIN__x^3/3__AXIMAR_PLAIN_END__   ← the one-line form
$${{x^3}\over{3}}$$                          ← LaTeX from tex()
false                                        ← return value of the block
__AXIMAR_LABEL__ 12                          ← line number
__AXIMAR_EVAL_END_0000000000000007__         ← sentinel
```

**Output** (stderr):
```
__AXIMAR_EVAL_END_0000000000000007__         ← sentinel
```

## Output Parsing Rules

Given the collected lines:

1. **LaTeX extraction**: Lines matching regex `^\$\$.*\$\$$` → extract content between `$$` delimiters
2. **Error detection**: Lines containing ` -- an error.` or starting with `incorrect syntax:`
3. **Filter out**:
   - The line `false` immediately after a LaTeX line (return value of `tex()`)
   - Lines holding an `__AXIMAR_` marker, after reading the one-line form and the label from them
4. **Plot detection**: After parsing, scan `text_output` for SVG file path patterns matching `["/path/to/file.svg"]`. Extract the first `.svg` path, read the file, populate `plot_svg`, and strip the path line from `text_output`. Also suppress any LaTeX that just wraps the file path.
5. **Remaining lines**: plain text result

## Parsed Result Structure

```rust
pub struct EvalResult {
    pub cell_id: String,
    pub text_output: String,            // Filtered text lines
    pub latex: Option<String>,          // LaTeX without $$ delimiters
    pub plot_svg: Option<String>,       // SVG file content if plot was produced
    pub error: Option<String>,          // Raw error message if detected
    pub error_info: Option<ErrorInfo>,  // Structured error (title, explanation, did-you-mean)
    pub is_error: bool,
    pub duration_ms: u64,
    pub output_label: Option<String>,   // Maxima output label (e.g. "%o6")
}
```

## Error Examples

### Division by zero
```
expt: undefined: 0 to a negative exponent.
 -- an error. To debug this try: debugmode(true);
```

### Syntax error
```
incorrect syntax: Premature termination of input at ;.
```

### Unbound variable
```
- Loss of 14 significant digits
```

## Timeout Handling

- Default timeout: 30 seconds per evaluation
- If the sentinels don't arrive within the timeout:
  1. Send an interrupt signal to the Maxima process (SIGINT on Unix, CTRL_BREAK_EVENT on Windows)
  2. Read output until both sentinels arrive (5 second timeout for this read)
  3. Return an error result: "Evaluation timed out after 30 seconds"
  4. The session remains synchronized and ready for the next evaluation
- If the drain also times out, the process is truly stuck and the user should restart the session

## Crash Recovery

- Periodically check `child.try_wait()` to detect unexpected exit
- On crash: restart process, send init sequence, notify frontend
- Frontend should show "Session restarted" in status bar

## Concurrency

Maxima is single-threaded. Evaluations are serialized via a Mutex on the process handle. If the user queues multiple cells:

1. First cell acquires the lock, evaluates
2. Subsequent cells wait for the lock
3. Frontend shows "queued" status for waiting cells

## Interrupting Evaluation

When a computation exceeds the timeout, Aximar interrupts and resynchronizes:

1. Send SIGINT to the Maxima process (Unix) or CTRL_BREAK_EVENT (Windows, requires `CREATE_NEW_PROCESS_GROUP` at spawn)
2. Read stdout and stderr until both sentinel lines arrive (5 second timeout)
3. Return a timeout error to the caller

This keeps the protocol synchronized so subsequent evaluations work correctly, avoiding the need to restart the session after every timeout.

If the drain itself times out (Maxima completely unresponsive to interrupt), the session is left in a desynchronized state and the user should restart it manually.

## LaTeX Preprocessing for KaTeX

Maxima's `tex()` output needs minor adjustments for KaTeX:

| Maxima output | KaTeX-compatible |
|---------------|-----------------|
| `\over` | Works in KaTeX (keep as-is) |
| `\it ` | Replace with `\mathit{` |
| `\pmatrix{...}` | Replace with `\begin{pmatrix}...\end{pmatrix}` |

Build up the preprocessing function as edge cases are discovered during testing.
