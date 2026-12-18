# ADR-0004: Dual-era MCP stdio server implemented in-tree

- Status: Accepted
- Date: 2026-12-18
- Phase: 0/1

## Context

MCP is the broadest integration surface across target harnesses. As observed
on 2026-12-18, the protocol is mid-transition:

- `2026-07-28` is stateless: `server/discover` is mandatory, requests carry
  `_meta` protocol version/capabilities, results carry `resultType: "complete"`
  and `_meta` server info, and unsupported versions return error `-32022`.
- `2025-11-25` is the legacy handshake era: `initialize`,
  `notifications/initialized`, optional `ping`.

Most installed clients still speak the handshake era, while newer clients use
stateless discovery. The Rust SDK `rmcp` 3.16 supports both but brings async
`tokio`, a large feature/footprint and a fast-moving 3.x cadence. KERNEL's
Phase 1 MCP server is a small synchronous stdio tool/resource server.

## Decision

Implement the MCP stdio server in `kernel-mcp` directly against the official
specification, supporting both eras and newline-delimited JSON-RPC 2.0:

- `server/discover` plus per-request `_meta` handling for `2026-07-28`.
- `initialize` / `notifications/initialized` / `ping` for `2025-11-25`.
- Tools for context, knowledge, tasks, messages, policy checks and failure
  reporting; resources for overview, architecture, decisions, status, policies,
  knowledge and tasks.
- The stdio loop is synchronous and testable by feeding request lines to the
  handler; stdout carries only protocol messages.
- Tool errors are returned as MCP tool results with `isError: true`; protocol
  errors use JSON-RPC error codes. Notifications never receive responses.

## Consequences

- Positive: zero extra runtime dependencies, deterministic tests without async,
  full control over honest instructions and untrusted-content framing.
- Negative: we own spec compliance for the subset we implement; HTTP transport,
  OAuth, subscriptions and sampling are not provided yet.
- Revisit trigger: when Streamable HTTP MCP transport or MCP client features are
  needed, evaluate adopting `rmcp` + `tokio` behind the same context API.
