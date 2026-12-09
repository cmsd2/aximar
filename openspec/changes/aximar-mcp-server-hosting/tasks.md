## 1. No fixed wait per evaluation (one PR, lands first)

- [ ] 1.1 Add a benchmark-style Maxima test `trivial_eval_latency` (`#[ignore]`, needs Maxima) that evaluates `1+1;` ten times in a ready session and records the median; verify it reports about 250 ms before the change
- [ ] 1.2 Move the sentinel to the end of `build_eval_input` and `build_internal_input`, emitted by a `:lisp` form on stdout and stderr that returns no values; verify the existing protocol unit tests, updated for the new input, pass
- [ ] 1.3 Read stdout and stderr each until the sentinel in `read_until_sentinel_line_based`, with no timed reads; remove `drain_stderr`'s timeout loop and the 200 ms extra-line read; verify `trivial_eval_latency` has a median under 50 ms
- [ ] 1.4 Add Maxima tests `stderr_warning_stays_with_its_cell` (a cell that writes to `*error-output*` keeps the line, the next cell doesn't get it), `percent_after_an_eval_is_the_result` and `error_cell_reports_its_error`; verify they and the existing `--ignored` suites (label references, notes, run-all, translated errors, unicode input) pass on SBCL, and on GCL through the Docker backend
- [ ] 1.5 Add a CHANGELOG Unreleased entry for faster evaluations; verify `cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets` are clean

## 2. Preloads and one setup evaluation (one PR)

- [ ] 2.1 Add `Preload` and `SessionSettings::preload` (default `[AxPlots]`), with the user directory resolution mxpm uses; verify with unit tests `ax_plots_resolves_to_the_installed_package` and `ax_plots_falls_back_to_the_bundled_copy`, each with a temporary user directory
- [ ] 2.2 Build setup as one evaluation: texput, plot options, then each preload inside `errcatch`, returning the failed ones; log failures and record them on the session; verify with Maxima tests `setup_is_one_evaluation` (counts evaluations through a test hook), `failed_preload_is_logged_and_the_session_starts` and `first_client_cell_is_number_1`
- [ ] 2.3 Add `--preload` and `AXIMAR_PRELOAD` to aximar-mcp (`none`, or a comma-separated list; the option wins), and report failed preloads in `get_session_status`; verify with unit tests `preload_parses_none`, `preload_parses_a_list` and `option_overrides_environment`
- [ ] 2.4 Add Maxima tests for the spec's scenarios: `default_preload_plots`, `no_preloads_leaves_ax_draw2d_undefined`, `preloaded_share_package` (distrib) and `plot2d_works_with_no_preloads`; verify they pass
- [ ] 2.5 Pass the default from the Tauri settings provider; verify `cargo test -p aximar` passes and the desktop app plots as before (by hand, one `ax_draw2d` cell)
- [ ] 2.6 Document `--preload` in `docs/mcp-server.md` and the CHANGELOG; verify fmt and clippy are clean

## 3. evaluate_cells (one PR)

- [ ] 3.1 Add the cell-list runner in aximar-core with incremental prefix keys and an LRU of sessions, taken out while in use; verify with unit tests `prefix_keys_differ_by_id`, `longest_prefix_wins`, `in_use_session_is_not_shared` and `lru_evicts_and_closes`, using a fake session
- [ ] 3.2 Run cells through the client-cell path, stopping at the first error, closing the session on error or timeout, and caching it under the full key on success; verify with Maxima tests `definitions_carry_forward`, `labels_follow_cell_order`, `first_failing_cell_stops`, `no_leak_between_calls`, `appending_a_cell_runs_only_it` and `editing_an_earlier_cell`
- [ ] 3.3 Add the `evaluate_cells` simple-mode tool and `--cell-cache-size` (default 4, 0 disables); reject repeated IDs and an empty list before running anything; verify with unit tests `repeated_id_is_rejected` and `empty_list_is_rejected`, and a tool-schema test
- [ ] 3.4 Run the trust check on each cell as `evaluate_expression` does in standalone mode; verify with a test that a list containing `system("ls")` is refused without `--allow-dangerous` and runs no cell
- [ ] 3.5 Document the tool in `docs/mcp-server.md` and the CHANGELOG; verify fmt and clippy are clean

## 4. Stateless HTTP (one PR)

- [ ] 4.1 Check rmcp 1.8's stateless mode: does `tools/call` without `initialize` work, and are responses JSON with `with_json_response(true)`; record the answer in design.md; verify with a throwaway integration test against `StreamableHttpService`
- [ ] 4.2 Add `--stateless` (requires `--http`), building the service in stateless JSON mode; if 4.1 found `initialize` required, handle it as design.md's risk says; verify with integration tests `stateless_call_without_initialize`, `stateless_state_persists_across_requests` (needs Maxima) and `stateless_still_requires_the_token`, and `stateful_requires_a_session_id` for the default
- [ ] 4.3 Document `--stateless` in `docs/mcp-server.md` and the CHANGELOG; verify fmt and clippy are clean

## 5. Linux releases for glibc 2.34 (one PR)

- [ ] 5.1 Build the Linux targets in `release-tools.yml` with `cargo zigbuild --target <triple>.2.34`; verify on a branch run that both Linux artifacts build
- [ ] 5.2 Add a workflow step that fails when `objdump -T` shows a glibc symbol version newer than 2.34 in any Linux binary, and runs each binary's `--help`; verify it fails on a deliberately native build and passes on the zigbuild one
- [ ] 5.3 Verify the aarch64 `aximar-mcp` from a pre-release runs `--help` on Amazon Linux 2023 (by hand, on manicule-cloud's instance)

## 6. End to end on the server

- [ ] 6.1 On manicule-cloud's instance, with the pre-release binary, `--http --stateless --preload none` and a Maxima core holding the whitelist: measure a new session's first result, `1+1` and a 20-cell `evaluate_cells` replay, and record them in manicule-cloud's `spikes/maxima-build/README.md`; verify the first result is under 0.5 s and the replay costs no fixed wait per cell
