# Key bindings

## Navigation

| Key | Action |
|-----|--------|
| `j` / `↓` | Move or scroll down |
| `k` / `↑` | Move or scroll up |
| `gg` / `G` | Go to the first / last item |
| `Ctrl+h` / `Ctrl+←` | Focus left pane |
| `Ctrl+l` / `Ctrl+→` | Focus right pane |

## Profiles

| Key | Action |
|-----|--------|
| `Enter` | Connect to selected profile |
| `e` | Open `profiles.json` in `$VISUAL` or `$EDITOR` |
| `y` | Yank selected profile or subscription |
| `p` | Paste profile or subscription from clipboard |
| `d` | Delete selected profile or subscription |
| `Alt+j/↓` | Move selected profile or subscription down |
| `Alt+k/↑` | Move selected profile or subscription up |
| `u` / `U` | Update selected subscription / geo |
| `i` / `I` | Cycle subscription / geo auto-update |
| `t` / `T` | Test selected / all profiles |

## Logs

| Key | Action |
|-----|--------|
| `Shift+L` | Hide or show the log pane and save the choice in `settings.json` (requires at least 90 columns) |
| `Shift+V` | Start a record-wise visual selection |
| `y` | Copy the focused log record, or every record in the visual selection |
| `j` / `k` | Extend the visual selection by one complete log record |
| `gg` / `G` | Extend the visual selection to the start / end of the complete log buffer |
| `Esc` | Cancel the visual selection |

## Connection

| Key | Action |
|-----|--------|
| `r` | Reconnect |
| `s` | Disconnect |
| `Shift+A` | Toggle auto-connect |
| `Shift+K` | Toggle kill switch |

## Settings

| Key | Action |
|-----|--------|
| `Space` | Open or close settings |
| `Space e` | Open `settings.json` in `$VISUAL` or `$EDITOR` |
| `Space c` | Connection settings |
| `Space i` | Interface settings |
| `Space r` | Routing settings |

## Routing

Press `Space r` to open **Settings › Routing**.

| Key | Action |
|-----|--------|
| `h` / `l`, `←` / `→` | Change the mode, DNS setting, or rule action on the selected row |
| `e` | Open `routing.json` in the editor at the selected row |
| `d` | Delete the selected rule from the current mode |
| `Alt+j` / `Alt+↓` | Move the selected rule down |
| `Alt+k` / `Alt+↑` | Move the selected rule up |
| `Enter` | Apply the selected mode and save DNS and rule changes across all modes |
| `Backspace` | Discard changes and return to the settings menu |
| `q` / `Esc` / `Space` | Discard changes and close settings |

The `final` rule always stays last. Use `e` to change its route.

## Dialogs

| Key | Action |
|-----|--------|
| `h` / `l`, `←` / `→` | Change selected value |
| `Enter` | Confirm selection or changes |
| `y` / `n` | Confirm / cancel the action |
| `q` / `Esc` | Cancel dialog |

## General

| Key | Action |
|-----|--------|
| `q` / `Esc` | Detach the TUI from the main screen or cancel a dialog (`Esc` clears an active log selection first) |
| `Ctrl+C` | Stop the daemon, disconnect the VPN, and exit completely |
| `?` | Open or close help |

On terminals supporting the Kitty keyboard protocol, letter shortcuts follow
their physical US key positions regardless of the active keyboard layout.
