## MODIFIED Requirements

### Requirement: One trust check before dangerous calls

Running a cell, running all cells and evaluating an expression SHALL apply the same check for dangerous calls (such as `system` or loading an unknown file). In the desktop app and in MCP connected to it, a dangerous call SHALL be blocked only while the notebook is untrusted. In standalone MCP, it SHALL be blocked unless the server was started with `--allow-dangerous`. Batch runs (`aximar-mcp run`) SHALL NOT apply the check, since running the command is the decision to run the notebook.

Input preparation SHALL rewrite `load(name)`, where `name` is a bare symbol naming a package the check accepts in quotes, to `load("name")` before evaluation, and the check SHALL read the input as rewritten. A bare symbol that names no known package SHALL stay blocked. The rewrite SHALL leave strings and comments unchanged.

A blocked call's message SHALL name each blocked function. When `load` is blocked, it SHALL suggest quoting a package name. In standalone MCP it SHALL NOT tell the client to restart the server with `--allow-dangerous`.

#### Scenario: Expression in a trusted notebook over connected MCP

- **WHEN** the notebook is trusted and an MCP client in connected mode evaluates an expression that calls `system`
- **THEN** the expression SHALL run

#### Scenario: Cell in an untrusted notebook

- **WHEN** the notebook is untrusted and a cell calls `load("helpers.mac")` with no such package installed, from either front end
- **THEN** the cell SHALL NOT run, and the result SHALL list `load` as needing trust

#### Scenario: Share package written in Lisp

- **WHEN** the notebook is untrusted and a cell calls `load("orthopoly")`, `load("draw")` or `load("ctensor")`, packages shipped in Maxima's share directory
- **THEN** the cell SHALL run

#### Scenario: Batch run

- **WHEN** `aximar-mcp run` runs a notebook whose cell calls `load("helpers.mac")`, without `--allow-dangerous`
- **THEN** the cell SHALL run (needs Maxima)

#### Scenario: Standalone MCP

- **WHEN** standalone MCP without `--allow-dangerous` runs a cell that calls `system`, in a trusted notebook
- **THEN** the cell SHALL NOT run

#### Scenario: Package installed with mxpm

- **WHEN** a batch run without `--allow-dangerous` reaches a cell that calls `load("numerics")` or `load("numerics-optimize")`, and mxpm installed `numerics` (which ships `numerics-optimize.mac`) in the Maxima user directory
- **THEN** the cell SHALL run

#### Scenario: Path into a package folder

- **WHEN** an untrusted notebook's cell calls `load("numerics/numerics")` or `load("../numerics")`
- **THEN** the cell SHALL NOT run, and the result SHALL list `load` as needing trust

#### Scenario: Bare package name

- **WHEN** dangerous calls are blocked and a cell contains `load(linearalgebra)$ jacobian([x*y],[x,y]);`
- **THEN** the cell SHALL run and give `matrix([y,x])` (needs Maxima)

#### Scenario: Bare package name bound to a file

- **WHEN** dangerous calls are blocked and a cell contains `linearalgebra: "<dir>/evil.mac"$ load(linearalgebra)$`, where `evil.mac` sets `pwned: true`
- **THEN** the cell SHALL run, `load` SHALL return the share package's `linearalgebra.mac`, and `pwned` SHALL stay unbound (needs Maxima)

#### Scenario: Bare name of no known package

- **WHEN** standalone MCP without `--allow-dangerous` evaluates `load(no_such_package)$`
- **THEN** it SHALL NOT run, and the error SHALL name `load`, say the server doesn't allow it, suggest `load("linearalgebra")`, and not mention `--allow-dangerous`

#### Scenario: Strings and comments

- **WHEN** a trusted notebook's cell contains `s: "load(linearalgebra)"$ /* load(linearalgebra) */ slength(s);`
- **THEN** the cell SHALL give `19`, the string unchanged (needs Maxima)

#### Scenario: Quoted name

- **WHEN** a cell contains `load("linearalgebra")$`
- **THEN** input preparation SHALL leave it unchanged
