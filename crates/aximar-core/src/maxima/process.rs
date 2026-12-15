use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};

use crate::error::AppError;
use crate::maxima::backend::Backend;
use crate::maxima::debugger::{self, PromptKind};
#[cfg(unix)]
use crate::maxima::envelope::cancel_pipe::{pre_exec_dup_to_fd4, CancelHandle, CancelPipe};
#[cfg(unix)]
use crate::maxima::envelope::events_pipe::{pre_exec_dup_to_fd3, spawn_reader_task, EventsPipe};
#[cfg(unix)]
use crate::maxima::envelope::types::Envelope;
use crate::maxima::messages;
use crate::maxima::noconsole::hide_console_window;
use crate::maxima::output::{OutputEvent, OutputSink};
#[cfg(unix)]
use std::os::fd::AsRawFd;

/// Keeps Maxima's messages in English whatever the user's locale.
///
/// Aximar reads Maxima's output to tell when a cell failed (see
/// `debugger::ERROR_MARKERS` and `legacy::parser`), and Maxima
/// translates those messages: under a Spanish locale "incorrect syntax:"
/// becomes "sintaxis no correcta:". Maxima picks its language from the
/// first of `LANGUAGE`, `LC_ALL`, `LC_MESSAGES` and `LANG` that's set, so
/// setting `LANGUAGE` wins over the rest. It leaves the C library's
/// locale, and so the UTF-8 character set, alone.
const MAXIMA_LANGUAGE: (&str, &str) = ("LANGUAGE", "en");

const READY_SENTINEL: &str = "__AXIMAR_READY__";
const INIT_DONE_SENTINEL: &str = "__AXIMAR_INIT_DONE__";

/// The `:lisp` line that ends an input on the legacy path: it writes
/// `sentinel` on a line of its own to stdout and to stderr, and flushes
/// both.  Each stream then says when it holds everything Maxima wrote
/// before the line, so [`MaximaProcess::read_until_end_marker`] needs no
/// timed reads.  It returns no values, so Maxima prints nothing more, and
/// as Lisp it leaves `%` and the input line numbers alone.  It uses only
/// standard streams, so it works on SBCL and GCL alike.
pub fn end_marker_stdin(sentinel: &str) -> String {
    format!(
        ":lisp (progn (fresh-line) (write-line \"{s}\") (finish-output) \
         (fresh-line *error-output*) (write-line \"{s}\" *error-output*) \
         (finish-output *error-output*) (values))\n",
        s = sentinel
    )
}

/// The next line from `reader`, without its `\n`, or `None` at end of
/// file.  Unlike `read_line` it is cancel-safe: the bytes of a line whose
/// `\n` hasn't arrived yet wait in `partial`, which the caller keeps, so a
/// `select!` that drops this future for the other stream loses nothing.
async fn next_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    partial: &mut Vec<u8>,
) -> std::io::Result<Option<String>> {
    loop {
        // The only await: fill_buf takes nothing out of the reader
        let buf = reader.fill_buf().await?;
        if buf.is_empty() {
            if partial.is_empty() {
                return Ok(None);
            }
            let line = String::from_utf8_lossy(partial).into_owned();
            partial.clear();
            return Ok(Some(line));
        }
        if let Some(i) = buf.iter().position(|&b| b == b'\n') {
            partial.extend_from_slice(&buf[..i]);
            reader.consume(i + 1);
            let line = String::from_utf8_lossy(partial).into_owned();
            partial.clear();
            return Ok(Some(line));
        }
        let n = buf.len();
        partial.extend_from_slice(buf);
        reader.consume(n);
    }
}

/// Keep the text before an end-marker sentinel on its line, if any.  The
/// marker starts its own line with `fresh-line`, but a Lisp stream that
/// lost track of its column could still put the sentinel after a line's
/// last text.
fn push_before_sentinel(lines: &mut Vec<String>, before: &str) {
    let before = before.trim_end();
    if !before.is_empty() {
        lines.push(before.to_string());
    }
}

/// Which streams carry a sentinel the reader waits for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SentinelOn {
    /// A Maxima `print`: stdout only.  Stderr written just before it may
    /// arrive after it, so the reader drains stderr briefly once it has
    /// the sentinel.
    Stdout,
    /// An [`end_marker_stdin`] line: both streams, so the reader stops
    /// when it has the sentinel from each.
    Both,
}

pub struct MaximaProcess {
    child: Child,
    stdin: tokio::process::ChildStdin,
    /// `Some` on the legacy stdout-parsing path (Docker / WSL /
    /// non-Unix / `AXIMAR_KERNEL_EVENTS` unset).  `None` on the
    /// kernel-events-wired path, where the BufReader is owned by a
    /// background drain task — that task pulls bytes off the OS pipe
    /// to prevent backpressure but discards their content; the eval
    /// reader gets text from `output` envelopes instead.  The legacy
    /// reader methods (read_until_sentinel, drain_stderr, etc.) check
    /// for None and return an error — they're not called on the
    /// wired path in normal operation.
    stdout_reader: Option<BufReader<tokio::process::ChildStdout>>,
    stderr_reader: Option<BufReader<tokio::process::ChildStderr>>,
    /// The start of a stdout or stderr line whose `\n` hasn't arrived,
    /// kept across reads (see [`next_line`])
    stdout_partial: Vec<u8>,
    stderr_partial: Vec<u8>,
    backend: Backend,
    container_name: Option<String>,
    output_sink: Arc<dyn OutputSink>,
    /// When true, `read_until_sentinel` uses chunk-based reading and
    /// also detects debugger prompts (`dbm:N>`). When false, uses
    /// simpler line-based reading (sentinel only).
    debug_mode: bool,
    /// How many evaluations `protocol::evaluate` and
    /// `protocol::evaluate_with_packages` have sent, so tests can check
    /// how many a session's setup takes.
    evaluations: u64,
    /// kernel-events envelope stream from the child process's fd 3.
    /// `None` for backends where fd inheritance isn't wired (Docker,
    /// WSL, SSH) and for platforms / configurations where the channel
    /// isn't enabled (`AXIMAR_KERNEL_EVENTS` env var unset/false).
    /// Phase-A: read but not yet consumed by the eval pipeline.
    #[cfg(unix)]
    events_rx: Option<tokio::sync::mpsc::UnboundedReceiver<Envelope>>,

    /// Write end of the cancel pipe (parent side of fd 4 in the
    /// child).  `None` when the events channel isn't enabled or the
    /// backend doesn't support fd inheritance.  Extracted at session
    /// start via [`Self::take_cancel_handle`] so the host can fire a
    /// cancel signal without acquiring the session lock — otherwise
    /// the cancel couldn't fire until the very eval it's meant to
    /// abort released the lock.
    #[cfg(unix)]
    cancel_write: Option<std::os::fd::OwnedFd>,

    /// Set to `true` when this process has been killed. The protocol
    /// layer's timeout fallback calls `kill()` directly without going
    /// through the `Session` state machine, so `Session::Ready { … }`
    /// would otherwise keep pointing at a dead child and `status()`
    /// would keep reporting `Ready` even though every subsequent
    /// stdin write returns `EPIPE`. The session layer reads this flag
    /// in `begin_eval` / `end_eval` to transition state to `Error`
    /// when the process is gone, restoring truthful status reporting.
    dead: AtomicBool,

    /// The language code Maxima's translated messages are in, as last set
    /// by [`Self::use_language`]; empty for English
    language: String,
}

/// Sessions started by this app process, for Docker container names.
static CONTAINER_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A container name no other session in this app shares.  Each notebook has
/// its own session, so the app's process id alone would collide, and
/// `kill()` would remove another notebook's container.
fn next_container_name() -> String {
    let n = CONTAINER_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("aximar-{}-{}", std::process::id(), n)
}

/// Current time in milliseconds since the Unix epoch.  Used by the
/// background stdout/stderr drain task to timestamp emitted OutputEvents.
#[cfg(unix)]
fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Opt-in env var: when set to a truthy value, the spawn path tries to
/// open the fd-3 events pipe and load kernel-events at session init.
/// Off by default during Phase-A so the legacy pipeline keeps owning
/// behaviour until the envelope path is consuming envelopes for real.
#[cfg(unix)]
fn kernel_events_enabled() -> bool {
    std::env::var("AXIMAR_KERNEL_EVENTS")
        .map(|v| matches!(v.as_str(), "1" | "true" | "yes" | "on"))
        .unwrap_or(false)
}

impl MaximaProcess {
    pub async fn spawn(
        backend: Backend,
        custom_path: Option<String>,
        output_sink: Arc<dyn OutputSink>,
    ) -> Result<Self, AppError> {
        Self::spawn_with_cwd_and_observer(backend, custom_path, output_sink, None, None).await
    }

    pub async fn spawn_with_cwd(
        backend: Backend,
        custom_path: Option<String>,
        output_sink: Arc<dyn OutputSink>,
        cwd: Option<&std::path::Path>,
    ) -> Result<Self, AppError> {
        Self::spawn_with_cwd_and_observer(backend, custom_path, output_sink, cwd, None).await
    }

    /// Full spawn entry point with optional kernel-events observer.
    /// The observer (when provided) is teed inside the fd-3 reader
    /// task and sees every envelope frame as it arrives — used by the
    /// GUI's "Events" log tab.  Pass `None` for headless / MCP / test
    /// paths that don't surface envelope frames anywhere.
    pub async fn spawn_with_cwd_and_observer(
        backend: Backend,
        custom_path: Option<String>,
        output_sink: Arc<dyn OutputSink>,
        cwd: Option<&std::path::Path>,
        envelope_observer: Option<Arc<dyn crate::maxima::envelope::EnvelopeObserver>>,
    ) -> Result<Self, AppError> {
        Self::preflight_check(&backend).await?;

        // The observer is teed into the fd-3 reader task, which only
        // exists on unix; elsewhere there are no envelopes to observe.
        #[cfg(not(unix))]
        drop(envelope_observer);

        // Per-spawn reader-task handle for the kernel-events pipe.
        // Lives in this scope so it survives cmd.spawn() and can be
        // moved into the MaximaProcess struct after the match.  None
        // when the channel isn't enabled or when this backend doesn't
        // wire fd inheritance (Docker/WSL/SSH).
        #[cfg(unix)]
        let mut events_rx_slot: Option<tokio::sync::mpsc::UnboundedReceiver<Envelope>> = None;

        // Per-spawn parent-side write end of the cancel pipe.  Same
        // lifetime shape as events_rx_slot.  None when the cancel
        // transport isn't wired.
        #[cfg(unix)]
        let mut cancel_write_slot: Option<std::os::fd::OwnedFd> = None;

        let (mut child, container_name) = match &backend {
            Backend::Local => {
                let maxima_path =
                    crate::maxima::locate::locate_maxima(custom_path.as_deref()).command();

                let mut cmd = Command::new(&maxima_path);
                cmd.arg("--very-quiet")
                    .env(MAXIMA_LANGUAGE.0, MAXIMA_LANGUAGE.1)
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped())
                    .kill_on_drop(true);
                if let Some(dir) = cwd {
                    cmd.current_dir(dir);
                }
                #[cfg(windows)]
                {
                    cmd.creation_flags(0x00000200); // CREATE_NEW_PROCESS_GROUP
                }
                // Optionally wire an inheritable pipe for kernel-events
                // envelopes (fd 3 in the child).  The write end's raw
                // fd is captured by the pre_exec closure; the OwnedFd
                // stays alive in the parent across spawn() and is
                // dropped here so the parent doesn't keep the pipe
                // open after the child exits (which would prevent the
                // reader task from seeing EOF).
                // OwnedFd of the parent's write-end copy.  Kept alive
                // across cmd.spawn() (so fork inherits a valid fd to
                // dup) and dropped immediately after spawn so the
                // parent doesn't keep the pipe open after the child
                // exits — without that drop the reader task would
                // never see EOF.
                #[cfg(unix)]
                let parent_write_end: Option<std::os::fd::OwnedFd> = if kernel_events_enabled() {
                    match EventsPipe::new() {
                        Ok(pipe) => {
                            let raw_write = pipe.write_end.as_raw_fd();
                            let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Envelope>();
                            spawn_reader_task(pipe.read_end, tx, envelope_observer.clone());
                            events_rx_slot = Some(rx);
                            cmd.env("MAXIMA_EVENTS_FD", "3");
                            // SAFETY: pre_exec_dup_to_fd3 only calls
                            // async-signal-safe libc functions
                            // (dup2/fcntl) on a valid fd.
                            unsafe {
                                cmd.pre_exec(pre_exec_dup_to_fd3(raw_write));
                            }
                            Some(pipe.write_end)
                        }
                        Err(e) => {
                            eprintln!(
                                "[events] failed to open pipe, falling back to legacy: {}",
                                e
                            );
                            None
                        }
                    }
                } else {
                    None
                };

                // Cancel pipe: only wire when the events channel is
                // wired too (kernel-events handles the kernel-side
                // watcher; without it the host has no consumer for the
                // cancel signal).  Parent retains the write end so the
                // host can fire `request_cancel`; child reads from fd 4.
                #[cfg(unix)]
                let parent_cancel_read: Option<std::os::fd::OwnedFd> =
                    if kernel_events_enabled() && parent_write_end.is_some() {
                        match CancelPipe::new() {
                            Ok(pipe) => {
                                let raw_read = pipe.read_end.as_raw_fd();
                                cancel_write_slot = Some(pipe.write_end);
                                cmd.env("MAXIMA_CANCEL_FD", "4");
                                // SAFETY: pre_exec_dup_to_fd4 only calls
                                // async-signal-safe libc functions.
                                unsafe {
                                    cmd.pre_exec(pre_exec_dup_to_fd4(raw_read));
                                }
                                Some(pipe.read_end)
                            }
                            Err(e) => {
                                eprintln!(
                                    "[events] failed to open cancel pipe, cancel disabled: {}",
                                    e
                                );
                                None
                            }
                        }
                    } else {
                        None
                    };
                // Detach from the controlling terminal so SBCL cannot
                // open /dev/tty.  Without this, *debug-io* on Linux
                // writes to /dev/tty (bypassing our piped stdout/stderr)
                // and we never see debugger prompts or some error messages.
                // On macOS /dev/tty typically already fails to open; on
                // Windows SBCL never tries.
                #[cfg(unix)]
                {
                    // SAFETY: setsid() is async-signal-safe and has no
                    // preconditions beyond being called in the child
                    // process before exec, which pre_exec guarantees.
                    unsafe {
                        cmd.pre_exec(|| {
                            libc::setsid();
                            Ok(())
                        });
                    }
                }
                hide_console_window(&mut cmd);
                let child = cmd
                    .spawn()
                    .map_err(|e| AppError::ProcessStartFailed(format!("{}: {}", maxima_path, e)))?;

                // Parent no longer needs the write end now that the
                // child has its own copy as fd 3; dropping it closes
                // the parent's reference so the reader task gets EOF
                // when the child exits.
                #[cfg(unix)]
                drop(parent_write_end);

                // Same dance for the cancel pipe's read end — child
                // has its own copy as fd 4, parent's read end can be
                // closed.  Without this, the in-kernel watcher's
                // blocking read would block forever once the parent
                // never closes the pipe (the child's fd 4 also stays
                // open as long as the process is alive — but it's the
                // *parent's* extra reference that would prevent EOF
                // signalling on shutdown of the watcher).
                #[cfg(unix)]
                drop(parent_cancel_read);

                (child, None)
            }
            Backend::Docker { engine, image } => {
                if image.is_empty() {
                    return Err(AppError::ProcessStartFailed(
                        "Docker image not configured. Set a Docker image in Settings.".into(),
                    ));
                }

                let container_name = next_container_name();

                // Ensure host temp dir exists
                if let Some(host_dir) = backend.host_temp_dir() {
                    std::fs::create_dir_all(&host_dir).map_err(|e| {
                        AppError::ProcessStartFailed(format!(
                            "Failed to create temp directory {}: {}",
                            host_dir.display(),
                            e
                        ))
                    })?;
                }

                let volume_mount = format!(
                    "{}:{}",
                    backend.host_temp_dir().unwrap().to_string_lossy(),
                    Backend::container_temp_dir()
                );

                // GCL (the Lisp runtime Ubuntu's Maxima uses) calls
                // personality(ADDR_NO_RANDOMIZE | READ_IMPLIES_EXEC) which
                // Docker's default seccomp profile blocks. We use a custom
                // profile that adds only these specific personality values
                // rather than disabling seccomp entirely.
                let seccomp_path = Backend::write_seccomp_profile().map_err(|e| {
                    AppError::ProcessStartFailed(format!("Failed to write seccomp profile: {}", e))
                })?;
                let seccomp_opt = format!("seccomp={}", seccomp_path.display());

                let mut docker_cmd = Command::new(engine);
                docker_cmd
                    .args([
                        "run",
                        "--rm",
                        "-i",
                        "--network",
                        "none",
                        "--memory",
                        "512m",
                        "--security-opt",
                        &seccomp_opt,
                        "--name",
                        &container_name,
                        "-e",
                        "LANG=en_US.UTF-8",
                        "-e",
                        "LC_ALL=en_US.UTF-8",
                        "-e",
                        "LANGUAGE=en",
                        "-v",
                        &volume_mount,
                        image,
                        "--very-quiet",
                    ])
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped())
                    .kill_on_drop(true);
                #[cfg(windows)]
                {
                    docker_cmd.creation_flags(0x00000200); // CREATE_NEW_PROCESS_GROUP
                }
                hide_console_window(&mut docker_cmd);
                let child = docker_cmd.spawn().map_err(|e| {
                    AppError::ProcessStartFailed(format!("{} run {}: {}", engine, image, e))
                })?;

                (child, Some(container_name))
            }
            Backend::Wsl { distro } => {
                // Ensure host temp dir exists for plot SVG copies
                if let Some(host_dir) = backend.host_temp_dir() {
                    std::fs::create_dir_all(&host_dir).map_err(|e| {
                        AppError::ProcessStartFailed(format!(
                            "Failed to create temp directory {}: {}",
                            host_dir.display(),
                            e
                        ))
                    })?;
                }

                // Create the temp dir inside WSL for gnuplot output
                let mut mkdir_cmd = Command::new("wsl");
                if !distro.is_empty() {
                    mkdir_cmd.args(["-d", distro]);
                }
                mkdir_cmd.args(["--", "mkdir", "-p", Backend::container_temp_dir()]);
                mkdir_cmd
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
                hide_console_window(&mut mkdir_cmd);
                let _ = mkdir_cmd.status().await;

                let mut cmd = Command::new("wsl");
                if !distro.is_empty() {
                    cmd.args(["-d", distro]);
                }
                cmd.args([
                    "--",
                    "env",
                    "LANG=en_US.UTF-8",
                    "LC_ALL=en_US.UTF-8",
                    "LANGUAGE=en",
                    "maxima",
                    "--very-quiet",
                ]);
                cmd.stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped())
                    .kill_on_drop(true);
                #[cfg(windows)]
                {
                    cmd.creation_flags(0x00000200); // CREATE_NEW_PROCESS_GROUP
                }
                hide_console_window(&mut cmd);

                let child = cmd
                    .spawn()
                    .map_err(|e| AppError::ProcessStartFailed(format!("wsl maxima: {}", e)))?;

                (child, None)
            }
        };

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| AppError::ProcessStartFailed("Failed to capture stdin".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| AppError::ProcessStartFailed("Failed to capture stdout".into()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| AppError::ProcessStartFailed("Failed to capture stderr".into()))?;
        let stdout_reader = BufReader::new(stdout);
        let stderr_reader = BufReader::new(stderr);

        let mut proc = MaximaProcess {
            child,
            stdin,
            stdout_reader: Some(stdout_reader),
            stderr_reader: Some(stderr_reader),
            stdout_partial: Vec::new(),
            stderr_partial: Vec::new(),
            backend,
            container_name,
            output_sink,
            debug_mode: false,
            evaluations: 0,
            #[cfg(unix)]
            events_rx: events_rx_slot,
            #[cfg(unix)]
            cancel_write: cancel_write_slot,
            dead: AtomicBool::new(false),
            language: String::new(),
        };

        proc.initialize().await?;

        // After init completes, hand stdout/stderr to a background
        // drain task on the wired path.  Single-source: the eval
        // pipeline reads text content from `output` envelopes, never
        // from the OS pipe.  The drain task pulls bytes off the
        // pipes to prevent Maxima's writes from blocking on a full
        // pipe, and still calls emit_output so the GUI's Maxima-output
        // log channel shows the same raw stream as today.
        #[cfg(unix)]
        if proc.has_events_channel() {
            proc.start_background_drain();
        }

        Ok(proc)
    }

    /// Move stdout_reader and stderr_reader into a background task
    /// that continuously drains both pipes, calling emit_output on
    /// each line (so the GUI log channel is preserved verbatim) and
    /// discarding the content for everything else.  On the wired
    /// path the eval pipeline gets its text from `output` envelopes
    /// instead of these pipes, so the bytes are pure backpressure
    /// management.  Background task exits when read_line returns 0
    /// (child closed its end of the pipe), which happens
    /// automatically when MaximaProcess drops (kill_on_drop = true).
    #[cfg(unix)]
    fn start_background_drain(&mut self) {
        let Some(mut stdout_reader) = self.stdout_reader.take() else {
            return;
        };
        let Some(mut stderr_reader) = self.stderr_reader.take() else {
            return;
        };
        let output_sink_out = self.output_sink.clone();
        let output_sink_err = self.output_sink.clone();

        tokio::spawn(async move {
            let mut line = String::new();
            loop {
                line.clear();
                match stdout_reader.read_line(&mut line).await {
                    Ok(0) => break,
                    Ok(_) => {
                        let trimmed = line.trim_end();
                        output_sink_out.emit(OutputEvent {
                            line: trimmed.to_string(),
                            stream: "stdout".into(),
                            timestamp: now_millis(),
                        });
                    }
                    Err(_) => break,
                }
            }
        });

        tokio::spawn(async move {
            let mut line = String::new();
            loop {
                line.clear();
                match stderr_reader.read_line(&mut line).await {
                    Ok(0) => break,
                    Ok(_) => {
                        let trimmed = line.trim_end();
                        output_sink_err.emit(OutputEvent {
                            line: trimmed.to_string(),
                            stream: "stderr".into(),
                            timestamp: now_millis(),
                        });
                    }
                    Err(_) => break,
                }
            }
        });
    }

    /// Take the kernel-events envelope receiver out of the process
    /// handle, if one was wired at spawn.  Returns `None` if the
    /// channel wasn't enabled, if the backend doesn't support fd
    /// inheritance, or if the receiver has already been taken.
    ///
    /// The eval pipeline uses this in conjunction with
    /// [`Self::restore_events_rx`] to borrow the receiver for the
    /// duration of one evaluation (so the receiver can be polled
    /// concurrently with `read_until_sentinel`, which itself takes
    /// `&mut self`) without splitting the struct.
    #[cfg(unix)]
    pub fn take_events_rx(&mut self) -> Option<tokio::sync::mpsc::UnboundedReceiver<Envelope>> {
        self.events_rx.take()
    }

    /// Put back a receiver previously removed with [`Self::take_events_rx`].
    /// Pass-through; preserves any in-flight envelopes that arrived
    /// while the receiver was outside the process handle.
    #[cfg(unix)]
    pub fn restore_events_rx(
        &mut self,
        rx: Option<tokio::sync::mpsc::UnboundedReceiver<Envelope>>,
    ) {
        self.events_rx = rx;
    }

    /// Non-unix builds expose stub no-ops so call sites can stay
    /// platform-agnostic.  Returns and accepts None unconditionally.
    #[cfg(not(unix))]
    pub fn take_events_rx(&mut self) -> Option<()> {
        None
    }

    #[cfg(not(unix))]
    pub fn restore_events_rx(&mut self, _: Option<()>) {}

    /// True when the kernel-events channel was wired at spawn AND the
    /// receiver hasn't been moved out yet.  Callers route to the
    /// envelope-driven query path when this is true and fall back to
    /// the legacy stdout-scrape otherwise.
    pub fn has_events_channel(&self) -> bool {
        #[cfg(unix)]
        {
            self.events_rx.is_some()
        }
        #[cfg(not(unix))]
        {
            false
        }
    }

    /// Take the cancel-pipe handle out of the process so it can be
    /// stored in the host's session registry separately from the
    /// session lock.  Calling `CancelHandle::request_cancel` then
    /// works concurrently with an in-flight `protocol::evaluate` —
    /// which is the whole point of the cancel transport (firing
    /// cancel from a thread that doesn't hold the session mutex).
    ///
    /// Returns `None` if the cancel channel wasn't wired
    /// (`AXIMAR_KERNEL_EVENTS` off, non-Local backend, non-unix
    /// platform) or if the handle has already been taken.
    #[cfg(unix)]
    pub fn take_cancel_handle(&mut self) -> Option<CancelHandle> {
        self.cancel_write.take().map(CancelHandle::from)
    }

    /// Non-unix stub: cancel transport requires fd inheritance.
    #[cfg(not(unix))]
    pub fn take_cancel_handle(&mut self) -> Option<()> {
        None
    }

    /// Non-unix stub for the envelope-only eval read: the kernel-events
    /// pipe is never wired here (`has_events_channel` is always false),
    /// so callers take the legacy sentinel path and this never runs.
    #[cfg(not(unix))]
    pub async fn read_n_eval_ends_envelope_only(
        &mut self,
        _expected_eval_ends: usize,
        _events_rx: &mut Option<()>,
    ) -> Result<(Vec<String>, Vec<()>), AppError> {
        Err(AppError::CommunicationError(
            "kernel-events envelopes are not available on this platform".to_string(),
        ))
    }

    async fn initialize(&mut self) -> Result<(), AppError> {
        // For Docker/WSL, set maxima_tempdir so gnuplot writes SVGs to a known location
        let tempdir_cmd = match &self.backend {
            Backend::Docker { .. } | Backend::Wsl { .. } => {
                format!("maxima_tempdir:\"{}\"$\n", Backend::container_temp_dir())
            }
            _ => String::new(),
        };

        // When the events channel is wired (fd 3 is live and
        // MAXIMA_EVENTS_FD points at it), load kernel-events and
        // register a fd-3 sink before any user code runs.  The
        // errcatch wrapper makes the snippet a no-op when the
        // package isn't installed, so the session still comes up.
        // The `:lisp` escape is needed because we're writing to a
        // raw fd from Lisp, which has no Maxima-level binding.
        let events_init = self.events_init_snippet();

        // Questions stop the cell with an error instead of waiting for an
        // answer (ax_questions.lisp).  Before kernel-events, so the
        // question's error happens inside its wrapper and it reports it.
        let questions = messages::questions_lisp_stdin();

        // First of all, before kernel-events or anything else loads a
        // package: a file beside the notebook named like a package must not
        // load in its place (ax_file_search.lisp)
        let file_search = messages::file_search_lisp_stdin();

        let init_commands = format!(
            "{}{}{}{}display2d:false$\nset_plot_option([run_viewer, false])$\nset_plot_option([gnuplot_term, svg])$\nset_plot_option([gnuplot_preamble, \"set encoding utf8\"])$\n{}",
            file_search,
            tempdir_cmd,
            questions,
            events_init,
            end_marker_stdin(READY_SENTINEL)
        );

        self.write_stdin(&init_commands).await?;
        self.read_until_end_marker(READY_SENTINEL).await?;

        // Set % to a harmless value so tex(%) after an error in the first
        // cell doesn't render the last init result
        self.write_stdin("0$\n").await?;

        // Marker write: gives the init drain something deterministic to
        // wait for instead of a wall-clock idle timeout.
        self.write_stdin(&end_marker_stdin(INIT_DONE_SENTINEL))
            .await?;

        // Drain the kernel-events channel of every envelope accumulated
        // during init — the bundled ax_plotting.mac alone fires 100+
        // top-level evals (each a defun-equivalent).  Without the
        // drain, the first user cell's envelope summary would
        // attribute them to that cell, and worse, an error envelope
        // from init would overlay onto the user cell as
        // EvalResult.error.  No-op when the channel isn't wired
        // (kernel-events disabled / non-Unix backend).
        #[cfg(unix)]
        self.drain_init_envelopes().await;
        #[cfg(not(unix))]
        self.read_until_end_marker(INIT_DONE_SENTINEL).await?;

        Ok(())
    }

    /// Drain every envelope from the kernel-events channel that was
    /// produced during session init, logging any error envelopes (so
    /// init-time failures are visible) but discarding all of them
    /// instead of letting them spill into the first user evaluation's
    /// envelope vector.
    ///
    /// Robust drain pass: read until the init-done marker, with
    /// concurrent envelope collection.  The marker guarantees we've
    /// waited for *every* init eval to complete on the Maxima side.  A
    /// short idle-timeout follow-up catches envelopes still in flight on
    /// the fd-3 pipe when the marker reaches our reader.
    #[cfg(unix)]
    async fn drain_init_envelopes(&mut self) {
        let mut events_rx = self.events_rx.take();

        let read_fut = self.read_until_end_marker(INIT_DONE_SENTINEL);
        let (_read_result, mut envelopes) =
            crate::maxima::envelope::drain::drive_with_envelope_drain(read_fut, &mut events_rx)
                .await;

        if let Some(rx) = events_rx.as_mut() {
            let idle = std::time::Duration::from_millis(50);
            while let Ok(Some(e)) = tokio::time::timeout(idle, rx.recv()).await {
                envelopes.push(e);
            }
        }

        self.events_rx = events_rx;
        // Init-phase envelope frames (including any error frames) are
        // visible per-frame in the GUI "Events" tab via the observer
        // wired into spawn_reader_task — no separate stderr summary.
        drop(envelopes);
    }

    /// Build the session-init prelude that loads kernel-events and
    /// registers an fd-3 sink, or returns an empty string if the
    /// channel isn't wired for this process.
    ///
    /// Uses a `:lisp` line (the same escape `plotting.rs` uses to push
    /// helper defuns) because the body opens a raw fd, an operation
    /// that has no Maxima surface.  Wrapped in `handler-case` so a
    /// missing kernel-events package or an SBCL incantation failure
    /// logs to stderr but leaves the session usable through the
    /// legacy stdout-parsing pipeline.
    #[cfg(unix)]
    fn events_init_snippet(&self) -> String {
        if self.events_rx.is_none() {
            return String::new();
        }
        // SBCL-specific: sb-sys:make-fd-stream wraps a numeric fd as
        // an output stream.  kernel-events is already SBCL-leaning
        // (its output-stream wrap is #+sbcl-only), so this scope is
        // consistent.  Uses only exported kernel-events symbols
        // (register-sink, envelope-to-json, install-*) — fd-3
        // transport is the host's job per the package's sink-
        // agnostic design.
        //
        // Sink lambda: serialize envelope, write line, force flush so
        // each envelope reaches the parent reader promptly.
        //
        // Hooks: kernel-events ships with eval, debugger, output, and
        // stdin hooks as separate install-* calls (it doesn't fire
        // them on load so test embeddings can opt in selectively).
        // Aximar wants all four so we install the full set up-front;
        // a missing install function is tolerated (a future package
        // might split or rename).
        //
        // Cancel transport (Phase D): when MAXIMA_CANCEL_FD is set in
        // the env, open it as an input byte-stream and start the
        // kernel-events cancel watcher with a read-fn that blocks on
        // read-byte.  Each byte received sets *cancel-flag*; the next
        // (kernel-events:check-cancel) in user code raises the
        // cancellation-requested condition, which the eval-hooks turn
        // into a `cancelled` error envelope.  A small $check_cancel
        // wrapper is also installed so Maxima user code can write
        // `check_cancel()` without resorting to the `?` Lisp escape.
        //
        // $start_session is defined by kernel-events, but ($load
        // "kernel-events") runs in the same compile unit, so SBCL's
        // file-compiler hasn't seen the defmfun by the time it tries
        // to compile (maxima::$start_session) and emits a STYLE-
        // WARNING.  Resolving via find-symbol defers the lookup to
        // runtime (when the symbol IS fbound) and silences the warning
        // — matching the pattern used for the kernel-events symbols
        // already in this snippet.
        let lisp = r#"(handler-case (progn (maxima::$load "kernel-events") (let* ((fd (parse-integer (sb-ext:posix-getenv "MAXIMA_EVENTS_FD"))) (out (sb-sys:make-fd-stream fd :output t :external-format :utf-8 :buffering :line))) (funcall (find-symbol "REGISTER-SINK" "KERNEL-EVENTS") (lambda (env) (write-line (funcall (find-symbol "ENVELOPE-TO-JSON" "KERNEL-EVENTS") env) out) (force-output out)))) (dolist (sym '("INSTALL-EVAL-HOOKS" "INSTALL-DEBUGGER-HOOKS" "INSTALL-OUTPUT-WRAPPING" "INSTALL-STDIN-HOOKS")) (let ((fn (find-symbol sym "KERNEL-EVENTS"))) (when (and fn (fboundp fn)) (funcall fn)))) (let ((cancel-fd-str (sb-ext:posix-getenv "MAXIMA_CANCEL_FD"))) (when cancel-fd-str (let* ((cancel-fd (parse-integer cancel-fd-str)) (cancel-in (sb-sys:make-fd-stream cancel-fd :input t :element-type '(unsigned-byte 8) :buffering :none))) (funcall (find-symbol "START-CANCEL-WATCHER" "KERNEL-EVENTS") (lambda () (handler-case (let ((b (read-byte cancel-in nil :eof))) (cond ((eq b :eof) :stop) ((null b) :stop) (t t))) (error () :stop))))))) (let ((check-cancel-fn (find-symbol "CHECK-CANCEL" "KERNEL-EVENTS"))) (when check-cancel-fn (setf (symbol-function (intern "$CHECK_CANCEL" :maxima)) (lambda () (funcall check-cancel-fn) nil)))) (funcall (find-symbol "$START_SESSION" "MAXIMA"))) (error (e) (format *error-output* "~&kernel-events init failed: ~a~%" e)))"#;
        format!(":lisp {}\n", lisp)
    }

    /// Non-unix stub: kernel-events fd-3 path is unix-only.
    #[cfg(not(unix))]
    fn events_init_snippet(&self) -> String {
        String::new()
    }

    /// Enable debug mode. In debug mode, `read_until_sentinel` uses
    /// chunk-based reading and can detect debugger prompts in addition
    /// to sentinels. Call this after `debugmode(true)$` in Maxima.
    pub fn set_debug_mode(&mut self, enabled: bool) {
        self.debug_mode = enabled;
    }

    /// Count an evaluation sent to Maxima.
    pub(crate) fn count_evaluation(&mut self) {
        self.evaluations += 1;
    }

    /// How many evaluations this process has run, setup included.
    pub fn evaluations(&self) -> u64 {
        self.evaluations
    }

    /// Add a line of aximar's own to the output log, on `stream`.
    pub fn log_line(&self, line: &str, stream: &str) {
        self.emit_output(line, stream);
    }

    fn emit_output(&self, line: &str, stream: &str) {
        self.output_sink.emit(OutputEvent {
            line: line.to_string(),
            stream: stream.to_string(),
            timestamp: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
        });
    }

    /// Put Maxima's translated messages in `language` (`None` for
    /// English), if they aren't already.  Needs `ax_messages.lisp`, which
    /// session start loads.  Writes one `:lisp` line, which prints nothing,
    /// so it can go just before a cell's input.
    pub async fn use_language(&mut self, language: Option<&str>) -> Result<(), AppError> {
        let code = messages::maxima_language_code(language);
        if code != self.language {
            self.write_stdin(&messages::language_lisp_stdin(&code))
                .await?;
            self.language = code;
        }
        Ok(())
    }

    pub async fn write_stdin(&mut self, input: &str) -> Result<(), AppError> {
        for line in input.lines() {
            if !line.is_empty() {
                self.emit_output(line, "stdin");
            }
        }
        self.stdin
            .write_all(input.as_bytes())
            .await
            .map_err(|e| AppError::CommunicationError(e.to_string()))?;
        self.stdin
            .flush()
            .await
            .map_err(|e| AppError::CommunicationError(e.to_string()))?;
        Ok(())
    }

    /// Read stdout/stderr until a sentinel string is found (and, in debug
    /// mode, also until a debugger prompt `(dbm:N)` is encountered).
    ///
    /// For a sentinel a Maxima `print(...)$` writes to stdout.  Input that
    /// ends with [`end_marker_stdin`] reads with
    /// [`Self::read_until_end_marker`] instead, which needs no timed reads.
    ///
    /// Returns the collected lines and a [`PromptKind`] indicating what
    /// terminated the read:
    /// - `PromptKind::Normal` — the sentinel was found (normal completion)
    /// - `PromptKind::Debugger { level }` — a debugger prompt appeared
    ///   (debug mode only; never returned in normal mode)
    ///
    /// In **normal mode** (default), uses line-based reading optimized for
    /// MCP/Tauri — debugger prompts are never expected, so simpler I/O suffices.
    ///
    /// In **debug mode** (set via [`set_debug_mode`]), uses chunk-based reading
    /// that can detect debugger prompts even without a trailing newline.
    pub async fn read_until_sentinel(
        &mut self,
        sentinel: &str,
    ) -> Result<(Vec<String>, PromptKind), AppError> {
        if self.debug_mode {
            self.read_dap_response(Some(sentinel)).await
        } else {
            let lines = self
                .read_until_sentinel_line_based(sentinel, SentinelOn::Stdout)
                .await?;
            Ok((lines, PromptKind::Normal))
        }
    }

    /// Read stdout and stderr until each has the sentinel of an
    /// [`end_marker_stdin`] line, and return the lines before it, in the
    /// order they arrived.  It reads nothing after the sentinels and waits
    /// on no timer, so it returns as soon as Maxima has written them, and
    /// no stderr line of this input can reach the next read.
    pub async fn read_until_end_marker(&mut self, sentinel: &str) -> Result<Vec<String>, AppError> {
        self.read_until_sentinel_line_based(sentinel, SentinelOn::Both)
            .await
    }

    /// Line-based sentinel reader for non-debug mode (MCP/Tauri).
    ///
    /// With [`SentinelOn::Both`] it stops once each stream has given its
    /// sentinel line, which it leaves out of the result.  With
    /// [`SentinelOn::Stdout`] it stops at the stdout sentinel line, which
    /// it keeps, then drains stderr.
    async fn read_until_sentinel_line_based(
        &mut self,
        sentinel: &str,
        on: SentinelOn,
    ) -> Result<Vec<String>, AppError> {
        let mut lines = Vec::new();
        let mut stdout_done = false;
        let mut stderr_done = false;
        let mut stderr_open = true;
        let closed = || AppError::CommunicationError("Maxima process closed unexpectedly".into());

        while !(stdout_done && stderr_done) {
            let stdout = self
                .stdout_reader
                .as_mut()
                .expect("stdout_reader required on this code path");
            let stderr = self
                .stderr_reader
                .as_mut()
                .expect("stderr_reader required on this code path");
            tokio::select! {
                // When both streams have lines waiting, take stderr's first.
                // SBCL writes stderr at once but holds stdout in a buffer,
                // so stderr waiting with stdout was most likely written
                // first (an error message before the output after it).
                biased;
                result = next_line(stderr, &mut self.stderr_partial), if stderr_open && !stderr_done => {
                    let Some(line) = result.map_err(|e| AppError::CommunicationError(e.to_string()))? else {
                        // Stderr closed: the process is exiting
                        if on == SentinelOn::Both {
                            return Err(closed());
                        }
                        stderr_open = false;
                        continue;
                    };
                    let trimmed = line.trim_end().to_string();
                    if trimmed.is_empty() {
                        continue;
                    }
                    self.emit_output(&trimmed, "stderr");
                    match trimmed.find(sentinel) {
                        Some(at) if on == SentinelOn::Both => {
                            push_before_sentinel(&mut lines, &trimmed[..at]);
                            stderr_done = true;
                        }
                        _ => lines.push(trimmed),
                    }
                }
                result = next_line(stdout, &mut self.stdout_partial), if !stdout_done => {
                    let Some(line) = result.map_err(|e| AppError::CommunicationError(e.to_string()))? else {
                        return Err(closed());
                    };
                    let trimmed = line.trim_end().to_string();
                    self.emit_output(&trimmed, "stdout");
                    match trimmed.find(sentinel) {
                        None => lines.push(trimmed),
                        Some(_) if on == SentinelOn::Stdout => {
                            lines.push(trimmed);
                            self.drain_stderr(&mut lines).await;
                            return Ok(lines);
                        }
                        Some(at) => {
                            push_before_sentinel(&mut lines, &trimmed[..at]);
                            stdout_done = true;
                        }
                    }
                }
            };
        }
        Ok(lines)
    }

    /// Collect stderr lines that arrive within 50 ms of each other.  Only
    /// for a stdout-only sentinel (a Maxima `print` or a debugger prompt),
    /// where stderr written just before it can arrive after it.  Input
    /// that ends with [`end_marker_stdin`] doesn't need it.
    async fn drain_stderr(&mut self, lines: &mut Vec<String>) {
        let stderr = self
            .stderr_reader
            .as_mut()
            .expect("stderr_reader required on this code path");
        let mut drained = Vec::new();
        while let Ok(Ok(Some(line))) = tokio::time::timeout(
            std::time::Duration::from_millis(50),
            next_line(stderr, &mut self.stderr_partial),
        )
        .await
        {
            let trimmed = line.trim_end().to_string();
            if !trimmed.is_empty() {
                drained.push(trimmed);
            }
        }
        for line in drained {
            self.emit_output(&line, "stderr");
            lines.push(line);
        }
    }

    /// Extract the error message from collected output lines.
    ///
    /// Scans backwards for an error marker line (e.g. `" -- an error."`)
    /// and includes the preceding line(s) which typically contain the
    /// actual error description (e.g. `"ev: improper argument: 601"`).
    fn extract_error_context(lines: &[String]) -> Option<String> {
        for (i, line) in lines.iter().enumerate().rev() {
            if debugger::ERROR_MARKERS.iter().any(|m| line.contains(m)) {
                // Include the line before the error marker if available —
                // that's typically the actual error message.
                let start = if i > 0 { i - 1 } else { i };
                let context: Vec<&str> = lines[start..=i]
                    .iter()
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .collect();
                if !context.is_empty() {
                    return Some(context.join("\n"));
                }
            }
        }
        None
    }

    /// Send an interrupt signal to the Maxima process.
    /// Unix: SIGINT. Windows: CTRL_BREAK_EVENT (requires CREATE_NEW_PROCESS_GROUP at spawn).
    pub fn interrupt(&self) {
        let Some(pid) = self.child.id() else { return };

        #[cfg(unix)]
        unsafe {
            libc::kill(pid as i32, libc::SIGINT);
        }

        #[cfg(windows)]
        {
            extern "system" {
                fn GenerateConsoleCtrlEvent(dwCtrlEvent: u32, dwProcessGroupId: u32) -> i32;
            }
            const CTRL_BREAK_EVENT: u32 = 1;
            unsafe {
                GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, pid);
            }
        }
    }

    /// Single-source envelope-only eval read.  Used when the kernel-
    /// events channel is wired and the background drain task owns
    /// stdout/stderr — text content comes from `output` envelopes
    /// rather than the OS pipes, so there's no read-coordination
    /// problem at all: termination is one stream (envelopes), text
    /// is one stream (envelopes), no fence needed.
    ///
    /// Reconstructs `Vec<String>` of lines from `output` envelopes'
    /// `text` field so the legacy parser still works on it
    /// (text_output building, sentinel-line stripping, etc.).  The
    /// background drain task continues to populate the GUI's Maxima-
    /// output log channel from the raw OS pipe.
    #[cfg(unix)]
    pub async fn read_n_eval_ends_envelope_only(
        &mut self,
        expected_eval_ends: usize,
        events_rx: &mut Option<tokio::sync::mpsc::UnboundedReceiver<Envelope>>,
    ) -> Result<(Vec<String>, Vec<Envelope>), AppError> {
        let mut envelopes = Vec::new();
        let mut eval_ends_seen: usize = 0;

        while eval_ends_seen < expected_eval_ends {
            let rx = match events_rx {
                Some(rx) => rx,
                None => {
                    return Err(AppError::CommunicationError(
                        "kernel-events channel not available for envelope-only read".into(),
                    ));
                }
            };
            match rx.recv().await {
                Some(e) => {
                    if matches!(e, Envelope::EvalEnd(_)) {
                        eval_ends_seen += 1;
                    }
                    envelopes.push(e);
                }
                None => {
                    return Err(AppError::CommunicationError(
                        "kernel-events channel closed mid-eval".into(),
                    ));
                }
            }
        }

        // Reconstruct lines from output envelopes' text payload.
        // One envelope per print-line on the kernel side (output-wrap
        // flushes on newline).  Trim trailing newline to match the
        // legacy parser's input format (lines are pre-split, no
        // trailing newline).
        let lines: Vec<String> = envelopes
            .iter()
            .filter_map(|e| match e {
                Envelope::Output(o) => Some(o.text.trim_end_matches('\n').to_string()),
                _ => None,
            })
            .collect();

        Ok((lines, envelopes))
    }

    /// Phase A.2: structural two-phase eval read with no wall-clock
    /// timeouts.
    ///
    /// Phase 1 — read stdout until `marker` appears on a line, draining
    /// envelopes concurrently.  `marker` is per-eval unique (caller
    /// generates a fresh token each call) so substring collision with
    /// user output is impossible.  The marker arriving on stdout is
    /// the structural proof that Maxima has processed everything
    /// before it (Maxima evals serially), so all prior `eval_end`
    /// envelopes have already been emitted to the fd-3 pipe.
    ///
    /// Phase 2 — `recv().await` on the envelope channel until
    /// `expected_eval_ends` envelopes have been seen.  They're
    /// already in flight (kernel emitted them serially before the
    /// marker print) so this is bounded; no timeout needed.  This
    /// closes the race between "marker line read from stdout" and
    /// "envelope JSON read from fd-3 by the reader task and pushed
    /// onto the mpsc" without resorting to a wall-clock grace
    /// window.
    ///
    /// Returns collected stdout lines (legacy parser still scans
    /// these) and envelopes (overlays use these).
    #[cfg(unix)]
    pub async fn read_eval_marker_and_count(
        &mut self,
        marker: &str,
        expected_eval_ends: usize,
        events_rx: &mut Option<tokio::sync::mpsc::UnboundedReceiver<Envelope>>,
    ) -> Result<(Vec<String>, Vec<Envelope>), AppError> {
        let mut lines = Vec::new();
        let mut envelopes = Vec::new();
        let mut eval_ends_seen: usize = 0;
        let mut marker_seen = false;
        let mut stdout_line = String::new();
        let mut stderr_line = String::new();

        // ── Phase 1: read stdout (and stderr) until the marker is
        // observed, while concurrently draining envelopes ───────────
        while !marker_seen {
            stdout_line.clear();
            stderr_line.clear();

            tokio::select! {
                env = async {
                    match events_rx {
                        Some(rx) => rx.recv().await,
                        None => std::future::pending().await,
                    }
                } => {
                    match env {
                        Some(e) => {
                            if matches!(e, Envelope::EvalEnd(_)) {
                                eval_ends_seen += 1;
                            }
                            envelopes.push(e);
                        }
                        None => {
                            return Err(AppError::CommunicationError(
                                "kernel-events channel closed mid-eval".into(),
                            ));
                        }
                    }
                }
                result = self.stdout_reader.as_mut().expect("stdout_reader required on this code path").read_line(&mut stdout_line) => {
                    let n = result.map_err(|e| AppError::CommunicationError(e.to_string()))?;
                    if n == 0 {
                        return Err(AppError::CommunicationError(
                            "Maxima process closed unexpectedly".into(),
                        ));
                    }
                    let trimmed = stdout_line.trim_end().to_string();
                    self.emit_output(&trimmed, "stdout");
                    if trimmed.contains(marker) {
                        marker_seen = true;
                    }
                    lines.push(trimmed);
                }
                result = self.stderr_reader.as_mut().expect("stderr_reader required on this code path").read_line(&mut stderr_line) => {
                    let n = result.map_err(|e| AppError::CommunicationError(e.to_string()))?;
                    if n > 0 {
                        let trimmed = stderr_line.trim_end().to_string();
                        self.emit_output(&trimmed, "stderr");
                        lines.push(format!("[STDERR] {}", trimmed));
                    }
                }
            }
        }

        // ── Phase 2: drain remaining envelopes to reach the
        // expected count ────────────────────────────────────────────
        // All eval_ends were already emitted to fd-3 before the
        // marker print Maxima processed (serial eval semantics); the
        // reader task just needs to finish dequeuing them into the
        // mpsc.  Blocking recv() terminates as the envelopes arrive.
        while eval_ends_seen < expected_eval_ends {
            let rx = match events_rx {
                Some(rx) => rx,
                None => break,
            };
            match rx.recv().await {
                Some(e) => {
                    if matches!(e, Envelope::EvalEnd(_)) {
                        eval_ends_seen += 1;
                    }
                    envelopes.push(e);
                }
                None => {
                    return Err(AppError::CommunicationError(
                        "kernel-events channel closed before all eval_ends arrived".into(),
                    ));
                }
            }
        }

        Ok((lines, envelopes))
    }

    /// Like [`Self::interrupt_and_resync`], for input that ends with
    /// [`end_marker_stdin`].
    pub async fn interrupt_and_resync_end_marker(&mut self, sentinel: &str) {
        self.interrupt();
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            self.read_until_end_marker(sentinel),
        )
        .await;
    }

    /// Interrupt a running Maxima computation and drain output to
    /// re-synchronize after a timeout.
    pub async fn interrupt_and_resync(&mut self, sentinel: &str) {
        self.interrupt();

        // Drain output until the sentinel arrives. The sentinel print
        // was already written to stdin before the timeout, so after the
        // interrupt Maxima should process it shortly.
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            self.read_until_sentinel(sentinel),
        )
        .await;
        // If drain also times out, the process is truly stuck.
        // Caller returns the timeout error; user can restart.
    }

    /// Read Maxima output using chunk-based reading.
    ///
    /// Unlike [`read_until_sentinel_line_based`] which uses
    /// `read_line`, this uses `read()` to detect debugger prompts
    /// (`dbm:N>`) that are written without a trailing newline.
    ///
    /// If `sentinel` is provided, also checks complete lines for the
    /// sentinel and returns [`PromptKind::Normal`] when found.
    /// Returns [`PromptKind::Debugger`] when a debugger prompt is detected.
    ///
    /// Also detects error conditions that would otherwise cause a hang:
    /// - SBCL Lisp debugger prompt (`0]`) — Lisp-level crash
    /// - Maxima error markers (`" -- an error."`) followed by silence —
    ///   parse errors that bypass `debugmode(true)` and leave Maxima
    ///   waiting at an invisible prompt (with `--very-quiet`)
    pub async fn read_dap_response(
        &mut self,
        sentinel: Option<&str>,
    ) -> Result<(Vec<String>, PromptKind), AppError> {
        let mut lines = Vec::new();
        let mut partial = String::new();
        let mut read_buf = [0u8; 4096];

        // After seeing a Maxima error marker, we give debugmode 2 seconds
        // to produce a (dbm:N) prompt.  If it doesn't, the error was a
        // parse error (or similar) that bypassed the debugger and Maxima
        // is silently waiting for input — we'll never get a sentinel.
        let error_grace = std::time::Duration::from_secs(2);
        let mut error_deadline = std::pin::pin!(tokio::time::sleep(error_grace));
        let mut saw_error = false;

        loop {
            let stderr = self
                .stderr_reader
                .as_mut()
                .expect("stderr_reader required on this code path");
            tokio::select! {
                result = self.stdout_reader.as_mut().expect("stdout_reader required on this code path").read(&mut read_buf) => {
                    let n = result.map_err(|e| AppError::CommunicationError(e.to_string()))?;
                    if n == 0 {
                        return Err(AppError::CommunicationError(
                            "Maxima process closed unexpectedly".into(),
                        ));
                    }

                    let chunk = String::from_utf8_lossy(&read_buf[..n]);
                    partial.push_str(&chunk);

                    // Extract and process complete lines
                    while let Some(newline_pos) = partial.find('\n') {
                        let line = partial[..newline_pos].trim_end_matches('\r').to_string();
                        partial = partial[newline_pos + 1..].to_string();

                        self.emit_output(&line, "stdout");

                        if let Some(level) = debugger::detect_debugger_prompt(&line) {
                            lines.push(line);
                            self.drain_stderr(&mut lines).await;
                            let error_context = if saw_error {
                                Self::extract_error_context(&lines)
                            } else {
                                None
                            };
                            return Ok((lines, PromptKind::Debugger { level, error_context }));
                        }

                        if let Some(s) = sentinel {
                            if line.contains(s) {
                                lines.push(line);
                                self.drain_stderr(&mut lines).await;
                                return Ok((lines, PromptKind::Normal));
                            }
                        }

                        // Detect Maxima error markers.  Don't return yet —
                        // debugmode may still produce a (dbm:N) prompt.
                        if !saw_error
                            && debugger::ERROR_MARKERS
                                .iter()
                                .any(|m| line.contains(m))
                        {
                            saw_error = true;
                            error_deadline
                                .as_mut()
                                .reset(tokio::time::Instant::now() + error_grace);
                        }

                        lines.push(line);
                    }

                    // Check remaining partial buffer for prompts without
                    // a trailing newline.
                    let trimmed = partial.trim();
                    if !trimmed.is_empty() {
                        if let Some(level) = debugger::detect_debugger_prompt(trimmed) {
                            self.emit_output(trimmed, "stdout");
                            lines.push(trimmed.to_string());
                            partial.clear();
                            self.drain_stderr(&mut lines).await;
                            let error_context = if saw_error {
                                Self::extract_error_context(&lines)
                            } else {
                                None
                            };
                            return Ok((lines, PromptKind::Debugger { level, error_context }));
                        }
                        // SBCL Lisp debugger prompt (e.g. "0]").
                        if debugger::detect_sbcl_debugger_prompt(trimmed) {
                            self.emit_output(trimmed, "stdout");
                            lines.push(trimmed.to_string());
                            partial.clear();
                            self.drain_stderr(&mut lines).await;
                            let context = lines
                                .iter()
                                .rev()
                                .take(5)
                                .collect::<Vec<_>>()
                                .into_iter()
                                .rev()
                                .map(|s| s.as_str())
                                .collect::<Vec<_>>()
                                .join("\n");
                            return Err(AppError::CommunicationError(format!(
                                "Lisp-level error (SBCL debugger entered):\n{}",
                                context
                            )));
                        }
                    }
                }
                result = next_line(stderr, &mut self.stderr_partial) => {
                    let Some(line) = result.map_err(|e| AppError::CommunicationError(e.to_string()))? else {
                        continue;
                    };
                    let trimmed = line.trim_end().to_string();
                    if !trimmed.is_empty() {
                        self.emit_output(&trimmed, "stderr");

                        // Check stderr for error markers too — syntax
                        // errors go to *error-output* (stderr) on SBCL.
                        if !saw_error
                            && debugger::ERROR_MARKERS
                                .iter()
                                .any(|m| trimmed.contains(m))
                        {
                            saw_error = true;
                            error_deadline
                                .as_mut()
                                .reset(tokio::time::Instant::now() + error_grace);
                        }

                        lines.push(trimmed);
                    }
                }
                // Error grace period expired — no debugger prompt arrived
                // after a Maxima error marker.  This is a parse error or
                // similar that left Maxima silently waiting for input.
                _ = &mut error_deadline, if saw_error => {
                    self.drain_stderr(&mut lines).await;
                    let context = lines
                        .iter()
                        .rev()
                        .take(5)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .map(|s| s.as_str())
                        .collect::<Vec<_>>()
                        .join("\n");
                    return Err(AppError::CommunicationError(format!(
                        "Maxima error (no debugger recovery):\n{}",
                        context
                    )));
                }
            }
        }
    }

    pub async fn kill(&mut self) -> Result<(), AppError> {
        // Record intent first so observers see "dead" even if the underlying
        // OS kill fails or the result is discarded by the caller (the
        // protocol layer uses `let _ = process.kill().await`).
        self.dead.store(true, Ordering::Release);

        self.child.kill().await.map_err(AppError::Io)?;

        // For Docker/Podman, also force-remove the container as a safety net
        if let (Backend::Docker { engine, .. }, Some(name)) = (&self.backend, &self.container_name)
        {
            let mut rm_cmd = tokio::process::Command::new(engine);
            rm_cmd.args(["rm", "-f", name]);
            hide_console_window(&mut rm_cmd);
            let _ = rm_cmd.output().await;
        }

        Ok(())
    }

    /// Returns `true` if this process has been killed. The flag is set by
    /// `kill()` before any I/O so it's observable as soon as the kill is
    /// requested, regardless of whether the caller awaits the result. The
    /// session layer consults this to detect mid-flight kills initiated by
    /// the protocol layer's timeout fallback.
    pub fn is_dead(&self) -> bool {
        self.dead.load(Ordering::Acquire)
    }

    pub fn backend(&self) -> &Backend {
        &self.backend
    }

    async fn preflight_check(backend: &Backend) -> Result<(), AppError> {
        match backend {
            Backend::Local => Ok(()),
            Backend::Docker { engine, image } => {
                // Check engine is available
                let mut cmd = tokio::process::Command::new(engine);
                cmd.arg("info")
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::piped());
                hide_console_window(&mut cmd);
                let output = cmd.output().await.map_err(|e| {
                    AppError::ProcessStartFailed(format!(
                        "'{}' not found. Is {} installed and running? {}",
                        engine, engine, e
                    ))
                })?;

                if !output.status.success() {
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    return Err(AppError::ProcessStartFailed(format!(
                        "{} daemon not responding: {}",
                        engine,
                        stderr.trim()
                    )));
                }

                // Check image exists
                if !image.is_empty() {
                    let mut cmd = tokio::process::Command::new(engine);
                    cmd.args(["image", "inspect", image])
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::piped());
                    hide_console_window(&mut cmd);
                    let output = cmd.output().await.map_err(|e| {
                        AppError::ProcessStartFailed(format!(
                            "Failed to check image '{}': {}",
                            image, e
                        ))
                    })?;

                    if !output.status.success() {
                        return Err(AppError::ProcessStartFailed(format!(
                            "Image '{}' not found. Pull it with: {} pull {}",
                            image, engine, image
                        )));
                    }
                }

                Ok(())
            }
            Backend::Wsl { distro } => {
                // Check WSL is available
                let mut cmd = tokio::process::Command::new("wsl");
                cmd.arg("--status")
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::piped());
                hide_console_window(&mut cmd);
                let output = cmd.output().await.map_err(|e| {
                    AppError::ProcessStartFailed(format!(
                        "'wsl' not found. Is WSL installed? {}",
                        e
                    ))
                })?;

                if !output.status.success() {
                    return Err(AppError::ProcessStartFailed(
                        "WSL is not available or not running.".into(),
                    ));
                }

                // Check distro exists if specified
                if !distro.is_empty() {
                    let mut cmd = tokio::process::Command::new("wsl");
                    cmd.args(["-d", distro, "--", "echo", "ok"])
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::piped());
                    hide_console_window(&mut cmd);
                    let output = cmd.output().await.map_err(|e| {
                        AppError::ProcessStartFailed(format!(
                            "Failed to check WSL distro '{}': {}",
                            distro, e
                        ))
                    })?;

                    if !output.status.success() {
                        return Err(AppError::ProcessStartFailed(format!(
                            "WSL distribution '{}' not found.",
                            distro
                        )));
                    }
                }

                // Check maxima is installed in the WSL distro
                {
                    let mut cmd = tokio::process::Command::new("wsl");
                    if !distro.is_empty() {
                        cmd.args(["-d", distro]);
                    }
                    cmd.args(["--", "which", "maxima"]);
                    cmd.stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::piped());
                    hide_console_window(&mut cmd);
                    let output = cmd.output().await.map_err(|e| {
                        AppError::ProcessStartFailed(format!(
                            "Failed to check for maxima in WSL: {}",
                            e
                        ))
                    })?;

                    if !output.status.success() {
                        let distro_hint = if distro.is_empty() {
                            "the default WSL distribution".to_string()
                        } else {
                            format!("WSL distribution '{}'", distro)
                        };
                        return Err(AppError::ProcessStartFailed(format!(
                            "'maxima' not found in {}. Install it with: sudo apt install maxima",
                            distro_hint
                        )));
                    }
                }

                Ok(())
            }
        }
    }
}

pub fn find_maxima_binary() -> String {
    crate::maxima::locate::locate_maxima(None).command()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn partial_line_survives_a_cancelled_read() {
        let (mut tx, rx) = tokio::io::duplex(64);
        let mut reader = BufReader::new(rx);
        let mut partial = Vec::new();
        tx.write_all(b"one\ntw").await.unwrap();
        let line = next_line(&mut reader, &mut partial).await.unwrap();
        assert_eq!(line.as_deref(), Some("one"));
        // The read waits for the rest of "two", then a select! drops it
        let wait = std::time::Duration::from_millis(20);
        let cancelled = tokio::time::timeout(wait, next_line(&mut reader, &mut partial)).await;
        assert!(cancelled.is_err());
        tx.write_all(b"o\n").await.unwrap();
        let line = next_line(&mut reader, &mut partial).await.unwrap();
        assert_eq!(line.as_deref(), Some("two"));
        // A last line with no newline comes back at end of file
        tx.write_all(b"three").await.unwrap();
        drop(tx);
        let line = next_line(&mut reader, &mut partial).await.unwrap();
        assert_eq!(line.as_deref(), Some("three"));
        assert_eq!(next_line(&mut reader, &mut partial).await.unwrap(), None);
    }

    #[test]
    fn end_marker_is_one_lisp_line_on_both_streams() {
        let m = end_marker_stdin("__S__");
        assert!(m.starts_with(":lisp (progn "));
        assert!(m.ends_with("(values))\n"));
        assert_eq!(m.lines().count(), 1);
        assert!(m.contains("(write-line \"__S__\")"));
        assert!(m.contains("(write-line \"__S__\" *error-output*)"));
        assert!(m.contains("(finish-output)"));
        assert!(m.contains("(finish-output *error-output*)"));
    }

    #[test]
    fn container_names_are_unique_per_session() {
        let a = next_container_name();
        let b = next_container_name();
        let prefix = format!("aximar-{}-", std::process::id());
        assert!(a.starts_with(&prefix) && b.starts_with(&prefix));
        assert_ne!(a, b);
    }
}
