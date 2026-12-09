## ADDED Requirements

### Requirement: Results return without a fixed wait

An evaluation SHALL return as soon as Maxima has finished it and written all of its output, with no fixed delay. Evaluating a constant expression in a ready session SHALL take less than 50 ms in aximar, beyond Maxima's own time.

#### Scenario: A trivial expression (needs Maxima)

- **WHEN** a client evaluates `1+1;` ten times in a ready session
- **THEN** the median time from request to result SHALL be under 50 ms

#### Scenario: Output on stderr is kept (needs Maxima)

- **WHEN** a client evaluates an expression that makes the Lisp write a warning to stderr
- **THEN** the result SHALL include the warning, and the next evaluation's result SHALL NOT
