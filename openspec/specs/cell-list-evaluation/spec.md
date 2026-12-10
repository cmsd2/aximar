# cell-list-evaluation Specification

## Purpose
Running a list of cells in one call, so a client that keeps its notebook itself can rebuild a session's state, and reusing sessions that already ran the same cells.

## Requirements

### Requirement: Evaluate a list of cells

In simple mode, aximar-mcp SHALL offer an `evaluate_cells` tool taking a non-empty list of cells, each with an `id` and `code`. It SHALL run the cells in order in one session, each as a client cell with the cells before it as the cells above, and SHALL return the last cell's result with the same fields `evaluate_expression` returns, plus the ID of the cell it belongs to. Cell IDs SHALL be unique within a call; a repeated ID SHALL fail the call before any cell runs.

#### Scenario: Definitions carry forward (needs Maxima)

- **WHEN** a client calls `evaluate_cells` with cells `a` (`f(x) := x^2$`) and `b` (`f(3);`)
- **THEN** the result SHALL be `9`, for cell `b`

#### Scenario: Labels follow cell order (needs Maxima)

- **WHEN** a client calls `evaluate_cells` with cells `a` (`10;`), `b` (`5;`) and `c` (`%o1 + %;`)
- **THEN** the result SHALL be `15`, with `execution_count` 3

#### Scenario: Repeated ID

- **WHEN** a client calls `evaluate_cells` with two cells whose ID is `a`
- **THEN** the call SHALL fail with an error naming the ID, and no cell SHALL run

### Requirement: The first failing cell stops the list

When a cell before the last fails, `evaluate_cells` SHALL stop, run none of the cells after it, and return that cell's error with its ID.

#### Scenario: An earlier cell fails (needs Maxima)

- **WHEN** a client calls `evaluate_cells` with cells `a` (`1/0;`) and `b` (`2;`)
- **THEN** the result SHALL be the division-by-zero error for cell `a`, and cell `b` SHALL NOT run

### Requirement: Each call starts from a clean state

`evaluate_cells` SHALL give each call the state of a new session that ran only the call's cells, whether or not it reuses a session. State from other calls SHALL NOT leak into it.

#### Scenario: No leak between calls (needs Maxima)

- **WHEN** one call runs cells `a` (`x: 5$`) and `b` (`x;`), then a second call runs one cell `c` (`x;`)
- **THEN** the second call's result SHALL be `x`

### Requirement: Sessions that ran a prefix are reused

aximar-mcp SHALL keep a bounded number of sessions that have run a list of cells, keyed by those cells' IDs and code. A call whose cells begin with exactly a kept session's cells SHALL run only the remaining cells in that session. A kept session SHALL serve one call at a time; a second call with the same prefix while it is in use SHALL get a new session. When the limit is reached, the least recently used session SHALL be closed.

#### Scenario: Appending a cell (needs Maxima)

- **WHEN** a call runs cells `a`, `b` and `c`, then a second call runs `a`, `b`, `c` and `d` with the same code
- **THEN** the second call SHALL run only `d`, and SHALL return the same result as a new session running all four

#### Scenario: Editing an earlier cell (needs Maxima)

- **WHEN** a call runs cells `a` (`x: 1$`) and `b` (`x;`), then a second call runs `a` (`x: 2$`) and `b` (`x;`)
- **THEN** the second call SHALL return `2`

#### Scenario: Limit

- **WHEN** the limit is 2 and calls run three different lists of cells
- **THEN** aximar-mcp SHALL keep no more than 2 sessions, and SHALL have closed the least recently used
