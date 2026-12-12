# Background agent automation

[Nekoland](../README.md) / [Documentation](../README.md#documentation)

Use `nekoland-agent` to inspect and control background windows while keeping
the pointer, keyboard focus and current desktop in place.

[Permissions](#permissions) · [CLI](#cli) · [Socket protocol](#socket-protocol) · [MCP server](#mcp-server)

## Permissions

The compositor identifies clients using `SO_PEERCRED`. On the first request from
an unknown client, `nekoland-confirm agent` asks for permission. Nekoland saves the
decision in [`agent_clients`](configuration.md#background-agents). Review or change
access in **Settings › 隱私 › 背景操作 (Agent)**.

The [privacy indicator](sessions.md#privacy-indicators) shows active agents and
lets you stop them. A teal cursor badge, click ripple and border highlight the
target window when `agent_visual_overlay` is enabled. Foreground windows can
cover these indicators.

## CLI

Run `nekoland-agent windows` to list windows. Use
`nekoland-agent state <window-id> --no-screenshot` to inspect the AT-SPI2 tree.
Omit `--no-screenshot` to include a screenshot. The CLI and MCP server support
accessibility actions through element references such as `e1`, compositor input
as a fallback, and bounded retries when the compositor reports `human_busy`.

## Socket protocol

`$NEKOLAND_AGENT_SOCKET` points to `$XDG_RUNTIME_DIR/nekoland-agent-<display>.sock`
with mode `0600`. The socket accepts line-delimited JSON requests for window
listing (`list_windows`), offscreen PNG capture (`screenshot`), client-scoped
input (`pointer_*`, `key_press`, `type_text`) and session control (`pause`,
`resume`, `stop`, `status`). Requests are refused while the screen is locked.

## MCP server

Register the stdio MCP server in Claude Code or Codex with this configuration.

```json
{
  "mcpServers": {
    "nekoland": {
      "command": "nekoland-agent",
      "args": ["mcp"]
    }
  }
}
```
