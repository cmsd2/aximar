# session-preloads Specification

## Purpose
What a new Maxima session loads before its first cell, how whoever starts aximar chooses it, and how a failure to load surfaces.

## Requirements

### Requirement: Preloads are configurable

aximar-mcp SHALL accept a `--preload` option and an `AXIMAR_PRELOAD` environment variable naming the packages each new session loads before its first cell: a comma-separated list of package names, or `none` for no packages. The option SHALL take precedence over the variable. With neither, a session SHALL preload `ax-plots`. Each name other than `ax-plots` SHALL load as Maxima's `load("name")` would, in the order given.

#### Scenario: Default preload (needs Maxima)

- **WHEN** aximar-mcp starts with no `--preload` option and no `AXIMAR_PRELOAD`, and a client evaluates `ax_draw2d(explicit(x, x, 0, 1))$`
- **THEN** the result SHALL carry Plotly data

#### Scenario: No preloads (needs Maxima)

- **WHEN** aximar-mcp starts with `--preload none` against Maxima's stock image, and a client evaluates `ax_draw2d(explicit(x, x, 0, 1));`
- **THEN** the result SHALL show `ax_draw2d` unevaluated, and SHALL carry no Plotly data

#### Scenario: A list of packages (needs Maxima)

- **WHEN** aximar-mcp starts with `--preload ax-plots,distrib`, and a client evaluates `pdf_normal(0, 0, 1);` as the session's first cell
- **THEN** the result SHALL be `1/(sqrt(2)*sqrt(%pi))`, not `pdf_normal` unevaluated

#### Scenario: The option overrides the variable

- **WHEN** `AXIMAR_PRELOAD` is `none` and aximar-mcp starts with `--preload ax-plots`
- **THEN** sessions SHALL preload `ax-plots`

### Requirement: ax-plots prefers the installed package

A preload of `ax-plots` SHALL load the ax-plots package from the Maxima user directory when mxpm has installed it there, and aximar's bundled copy otherwise.

#### Scenario: Installed package (needs Maxima)

- **WHEN** mxpm has installed ax-plots in the user directory and a session preloads `ax-plots`
- **THEN** the session SHALL load that package, and SHALL NOT evaluate the bundled copy

#### Scenario: Not installed (needs Maxima)

- **WHEN** the user directory holds no ax-plots and a session preloads `ax-plots`
- **THEN** the session SHALL load the bundled copy

### Requirement: Plot capture needs no preload

A session SHALL capture `plot2d` output and Plotly files from any loaded ax-plots, whatever it preloads, including `none`.

#### Scenario: plot2d with no preloads (needs Maxima)

- **WHEN** a session started with `--preload none` evaluates `plot2d(sin(x), [x, 0, 1])$`
- **THEN** the result SHALL carry the plot as SVG

### Requirement: A failed preload doesn't stop the session

A preload that fails SHALL NOT stop its session from starting. The failure SHALL appear in the server log, naming the package and Maxima's error, and in the session's status.

#### Scenario: Unknown package (needs Maxima)

- **WHEN** aximar-mcp starts with `--preload no_such_package`, and a client evaluates `1+1;`
- **THEN** the result SHALL be `2`, `get_server_log` SHALL include an entry naming `no_such_package`, and `get_session_status` SHALL report the failed preload

### Requirement: Setup is one evaluation

A new session's setup, including its preloads, SHALL run as a single evaluation, so it pays any per-evaluation cost once. Setup SHALL NOT consume output labels a client's cells can see: the first client cell of a session SHALL get `execution_count` 1.

#### Scenario: First cell's number (needs Maxima)

- **WHEN** a client runs its first cell, with a cell ID, in a new session that preloads `ax-plots`
- **THEN** the cell SHALL get `execution_count` 1
