# Background agent automation

[Nekoland](../README.md) / [Documentation](../README.md#documentation)

Use `nekoland-agent` to inspect or control an approved window. See the
[agent configuration](configuration.md#background-agents) and
[privacy indicators](sessions.md#privacy-indicators) for user controls.

[Permissions](#permissions) ·
[Interactive CLI](#interactive-cli) ·
[Socket protocol](#socket-protocol) ·
[Accessibility and isolation](#accessibility-and-isolation) ·
[MCP server](#mcp-server) ·
[Integration tests](#integration-tests)

## Permissions

The first window lookup opens a local chooser. Select a window and grant only the operations
the task needs. Reading accessible controls is checked initially. Activating controls, editing
text, capturing a window and sending keyboard or pointer input are separate permissions.
A grant lasts at most ten minutes on one connection. Closing the window or connection,
locking the screen or revoking the grant ends it. The privacy island shows both recent activity
and idle grants. Each stop button revokes one grant. 全部停止 cancels all grants, including
outstanding approvals. Resume cannot restore them. An action already sent to an application
may finish after stopping.

## Interactive CLI

Run `nekoland-agent interactive` to keep the connection open across commands. Enter `windows`,
then `state <window-id> --no-screenshot`. Use the complete reference from that outline with
`click <window-id> --ref <reference>`. References expire after 30 seconds, another inspection,
an action or a pause. A one-shot CLI command cannot reuse a previous process's references.
The interactive prompt accepts a JSON array of arguments for text containing spaces.

## Socket protocol

The v2 endpoint at `$NEKOLAND_AGENT_SOCKET` uses a private Unix stream and JSON Lines.
Start with `{"request_id":1,"op":"hello","version":2}`, then increment the ID for each request,
waiting for its reply before sending the next. The legacy socket accepts stop only.
Upgrade the compositor, nekoland-confirm and nekoland-agent together.

## Accessibility and isolation

A compositor worker resolves AT-SPI nodes and executes named actions. A failed semantic
action never falls back to coordinates. Raw input and capture require a complete sensitivity
check, so windows without a matching accessibility tree, ambiguous frames and protected
fields may prevent these operations. Additional popups are excluded. Applications can omit
sensitive metadata. These controls govern Nekoland's Agent interface only. A host with its
own access to the accessibility bus or other desktop APIs requires separate isolation.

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

## Integration tests

Run `scripts/test-agent-session.sh` for the isolated Linux socket and GTK tests. They use
Xvfb, dbus-run-session, at-spi2-registryd and system Python with GTK 4 introspection.
