# Shortcuts and commands

[Nekoland](../README.md) / [Documentation](../README.md#documentation)

Change bindings in **Settings › 鍵盤 › 鍵盤快速鍵**. The system menu's
鍵盤快速鍵 entry lists desktop and application shortcuts by group. Selecting
an action there runs it. See the [shortcut definitions](../crates/shortcuts/src/lib.rs)
for the full set of defaults.

[Keyboard shortcuts](#keyboard-shortcuts) ·
[Desktops](#desktops) ·
[Window management](#window-management) ·
[Screenshots](#screenshots) ·
[Global shortcuts](#global-shortcuts) ·
[Compositor commands](#compositor-commands)

## Keyboard shortcuts

| Keys | Action |
| --- | --- |
| Super, Super+Tab or Ctrl+Alt+Up | Open the overview |
| Type in the overview | Search applications |
| Super+A | Browse applications |
| Ctrl+Alt+T or Super+Return | Open the terminal |
| Ctrl+F2 or F10 | Focus the menu bar |
| Ctrl+F3 | Focus the Dock |
| Super+S / Super+V | Open Control Center / Notification Center |
| Super+E | Open Files |
| Ctrl+Shift+Escape | Open Task Manager |
| Ctrl+Space | Switch input methods |
| Super+Space or Alt+F2 | Toggle the [launcher](desktop.md#launcher) |
| Super+1 through Super+9 | Activate a Dock application by position |
| Super+Alt+8 | Toggle screen zoom |
| Super+Alt+= / Super+Alt+- | Zoom the screen in / out |
| Super+L | Lock the screen |
| Ctrl+Alt+F1…F12 | Switch virtual terminals on a console |
| Ctrl+Alt+Backspace | Quit Nekoland |

## Desktops

| Keys | Action |
| --- | --- |
| Ctrl+Alt+Left / Right, Ctrl+Super+Left / Right or Super+PageUp / PageDown | Previous / next desktop |
| Ctrl+Super+D / Ctrl+Super+F4 | Add / close a desktop |
| Super+Shift+PageUp / PageDown | Move the window to the previous / next desktop |
| Super+Shift+Home / End | Move the window to the first / last desktop |

## Window management

| Keys | Action |
| --- | --- |
| Alt+Tab / Alt+Escape | Switch windows / cycle in sequence |
| Alt+F3 | Open the window menu |
| Alt+F7 / Alt+F8 | Move / resize |
| Super+drag | Move a window |
| Super+H | Minimize |
| Alt+F10 | Toggle maximization |
| F11 | Toggle fullscreen |
| Alt+F4 or Super+Q | Close |
| Super+Home | Minimize other windows or restore them |
| Super+M / Super+Shift+M | Minimize all windows / restore them |
| Super+D | Toggle the desktop |
| Hold Super+, | Peek at the desktop |

### Snapping and resizing

| Keys | Action |
| --- | --- |
| Super+Z | Show snap layouts |
| Super+Left / Right | Snap to a half. Repeat toward the edge to move to the opposite half on the next display, wrapping on a single display. Reverse to restore |
| Super+Up / Down | Maximize / restore or minimize. From a half, snap to a top or bottom quarter. Reverse to return to the half |
| Super+Shift+Left / Right | Move to the adjacent display |
| Super+Shift+Up / Down | Maximize height / restore |
| Super+Alt+Up / Down | Top / bottom half. Repeat for two thirds, then one third |
| Super+Alt+U / I / J / K | Top left / top right / bottom left / bottom right quarter |
| Super+Alt+D / F / G | First / center / last third |
| Super+Alt+E / T | First / last two thirds |
| Super+Alt+Return / Super+Alt+Shift+Up | Maximize / maximize height |
| Super+Alt+C | Center |
| Super+Alt+Shift+= / Super+Alt+Shift+- | Enlarge / shrink |
| Super+Alt+Backspace | Restore |
| Drag a maximized or half-screen window | Restore its earlier size |

## Screenshots

| Keys | Action |
| --- | --- |
| Super+Shift+3 | Capture the screen |
| Super+Shift+4 | Capture an area on pointer release |
| Super+Shift+5 or Print | Open screenshot and recording tools |
| Super+Shift+6 | Capture scrolling content |
| Super+Shift+R | Repeat the last capture |
| Super+Shift+O | Extract text |
| Super+Shift+V | Load from the clipboard |
| Super+Shift+D | Delay capture |
| Ctrl+Alt+Shift+R | Record the screen |

Add Ctrl to the screen or area shortcut to copy the capture to the clipboard only.

## Global shortcuts

Applications such as OBS can request bindings through the GlobalShortcuts portal.
Nekoland implements it in the compositor, selected by
[nekoland-portals.conf](../data/system/nekoland-portals.conf) through
[nekoland-shell.portal](../data/system/nekoland-shell.portal). On first use,
approve the request and choose available keys. Permissions are stored by
application ID in `global_shortcuts`. Reassign keys or revoke shortcuts in
鍵盤快速鍵. Applications without a portal identity must ask each time.

## Compositor commands

Run `nekoland msg` inside a Nekoland session. It passes the following arguments
to the running compositor. For example, to inspect the configuration and snap
the active window to the left, run

```sh
nekoland msg config
nekoland msg window left
```

| Arguments after `nekoland msg` | Effect |
| --- | --- |
| `overview`, `apps`, `notification-center` | Toggle the overview, show apps or toggle notifications |
| `lock`, `switch-user`, `sleep`, `quit` | Control the current session |
| `workspace-add`, `workspace-next`, `workspace-previous` | Add or switch desktops |
| `window COMMAND` | Arrange the active window. Examples include `left`, `top-right`, `first-third`, `larger` and `move-left`. See [all arrangements](../src/wm/arrange.rs) |
| `config`, `reload` | Print active settings or reload the file |
| `'set KEY = VALUE'`, `'unset KEY'` | Save and apply one setting, or restore its default, preserving other entries |
| `displays`, `identify` | List displays or show their identifiers |
| `modes`, `display`, `scales` | List current and available modes, inspect preferred mode and scaling, or show default scales by resolution |
| `sun` | Show local sunrise and sunset for today |
| `stream-mode WIDTHxHEIGHT@HZ` | Set the Sunshine streaming mode. Use `stream-mode` alone to end it |
| `stats-names` | List GPU and sensor names, each prefixed by its kind and a tab |
| `stats-panel stats:sensors` | Open the sensors panel in the menu bar |
| `agent-status`, `agent-pause`, `agent-resume`, `agent-stop` | Inspect or control [background agent sessions](automation.md) |
