# mcp-http-transport Specification

## Purpose
How aximar-mcp serves MCP over HTTP: with MCP sessions for clients that hold them, or without, for a stateless front that forwards each call on its own.

## Requirements

### Requirement: Stateful HTTP by default

With `--http` and no `--stateless`, aximar-mcp SHALL serve Streamable HTTP with MCP sessions, as today: it SHALL issue an `Mcp-Session-Id` on `initialize` and require it on later requests.

#### Scenario: Session ID required

- **WHEN** a client sends `tools/list` without an `Mcp-Session-Id` to aximar-mcp started with `--http`
- **THEN** the request SHALL be refused

### Requirement: Stateless HTTP

With `--http --stateless`, aximar-mcp SHALL serve each POST on its own: it SHALL NOT issue or require an `Mcp-Session-Id`, SHALL answer requests with a JSON response, and SHALL accept `tools/list` and `tools/call` without a prior `initialize`. Maxima sessions SHALL persist across requests as they do in stateful mode. Authentication SHALL work as in stateful mode.

#### Scenario: A call without initialize

- **WHEN** a client POSTs `tools/call` for `search_functions` with no `Mcp-Session-Id` and no earlier `initialize` to aximar-mcp started with `--http --stateless`
- **THEN** the response SHALL be a JSON-RPC result with the matching functions

#### Scenario: State across requests (needs Maxima)

- **WHEN** two separate POSTs to a stateless server evaluate `y: 3$` and then `y;` in the default session
- **THEN** the second SHALL return `3`

#### Scenario: Token still required

- **WHEN** a stateless server started with `--token abc` receives a request without that bearer token
- **THEN** it SHALL refuse the request
