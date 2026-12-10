## Context

`safety::check_trust` runs on a cell's raw input before input preparation (`prepare_input`, or `translate_input` for expressions that keep Maxima's labels) turns it into what Maxima receives. Every path that evaluates user input goes through one of the two preparation functions: `evaluate_cell` (window, MCP `run_cell`, run-all), MCP `evaluate_expression` and `evaluate_cells`, and the window's expression command.

## Decisions

**Rewrite, then check the rewritten input.** `safety::quote_package_loads` does the rewrite. `check_trust` calls it before detecting dangerous calls, and `translate_input` calls it first, before Unicode translation and label rewriting. So the gate's `load` rule is unchanged: it never accepts a bare symbol. It accepts the literal that the rewrite put in its place, and the same rewrite runs on the way to Maxima. Rewriting first keeps the later steps as they were, so they can't turn a checked literal back into a symbol.

**The rewrite runs in every mode.** A trusted notebook and `--allow-dangerous` get the rewrite too, so `load(linearalgebra)` means the package everywhere. A notebook that binds a package's name to a path and loads the symbol now gets the package; to load the path, it can call `load` on the string.

**What counts as a bare symbol.** ASCII letters, digits and `_`, not starting with a digit, alone between the parentheses apart from whitespace. `load` must be a whole name: not preceded by a letter, digit, `_`, `%`, `?`, `\` or a non-ASCII byte. A comment inside the call stops the rewrite, and the call stays blocked.

**What stays in aximar-core.** The rewrite, the check and the message text (`safety::blocked_message`, given a remedy sentence). `prepare_input` and `translate_input` take the package catalog. MCP and Tauri pass their catalog and choose the remedy: the window says to trust the notebook, connected MCP says to trust it in the Aximar window, standalone MCP says the server doesn't allow dangerous calls.

## Risks

- The check and the rewrite each read the mxpm user directory, at slightly different times. Installing or removing a package in between could change what runs. Anyone who can write there can already install a package, so this opens no new way in.
- MCP clients that matched the old error text ("Dangerous function(s) blocked") need the new text ("Blocked dangerous call"). The `needs_trust` status and `dangerous_functions` fields are unchanged.
