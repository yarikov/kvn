# Key bindings

Press `?` for help with the current screen. On the main screen, `q`
leaves the VPN running, `s` disconnects and `Ctrl+C` stops the daemon.

In sequences such as `Space r`, press the keys in order. Uppercase letters
use `Shift`. Terminals with Kitty keyboard support can use the physical
US key positions across keyboard layouts.

## Navigation

| Key | Action |
|---|---|
| `j` / `↓` | Move down |
| `k` / `↑` | Move up |
| `gg` / `G` | Jump to the first / last item |
| `Ctrl+h` / `Ctrl+←` | Focus Profiles |
| `Ctrl+l` / `Ctrl+→` | Focus Logs |

## Profiles

| Key | Action |
|---|---|
| `Enter` | Connect to the selected profile |
| `p` / `Ctrl+V` | Paste a share link or subscription URL |
| `y` | Copy the selected link or URL |
| `e` | Edit `profiles.json` |
| `d` | Delete the selected profile or subscription |
| `Alt+j` / `Alt+↓` | Move the item down |
| `Alt+k` / `Alt+↑` | Move the item up |
| `u` / `U` | Update the selected subscription / routing lists |
| `i` / `I` | Change the subscription / rule-set update schedule |
| `t` / `T` | Test the selected profile / all profiles |

See [Profiles and subscriptions](profiles.md) for import and update behavior.

## Connection

| Key | Action |
|---|---|
| `r` | Reconnect |
| `s` | Disconnect |
| `Shift+A` | Toggle auto-connect |
| `Shift+K` | Toggle the kill switch |

Auto-connect and the kill switch need [system integration](system-integration.md).

## Settings

| Key | Action |
|---|---|
| `Space` | Open or close Settings |
| `Space c` | Open Connection |
| `Space i` | Open Interface for [themes and icons](themes.md) |
| `Space r` | Open [Routing](routing.md) and [DNS](dns.md) |
| `Space e` | Edit `settings.json` |
| `h` / `l` or `←` / `→` | Change the selected value |
| `Enter` | Open a page or apply changes |
| `Backspace` | Discard changes and return to the settings menu |
| `q` / `Esc` / `Space` | Discard changes and close Settings |

## Routing

| Key | Action |
|---|---|
| `h` / `l` or `←` / `→` | Change mode, DNS or rule action |
| `e` | Edit `routing.json` at the current row |
| `d` | Delete the selected rule from this mode |
| `Alt+j` / `Alt+↓` | Move the rule down |
| `Alt+k` / `Alt+↑` | Move the rule up |
| `Enter` | Apply the mode and save changes across all modes |

The `final` row stays last. Use `e` to change its route.

## Logs

| Key | Action |
|---|---|
| `Shift+L` | Show or hide Logs in terminals at least 90 columns wide |
| `Shift+V` | Start selecting whole log records |
| `j` / `k` | Extend the selection by one record |
| `gg` / `G` | Extend the selection to the start / end of the buffer |
| `y` | Copy the current record or selection |
| `Esc` | Clear the selection |

## Dialogs

Use `h` / `l` to change a value and `Enter` to confirm. In confirmation
dialogs, press `y` to accept or `n` to cancel. `q` or `Esc` closes most
dialogs. Follow the prompts during first-run setup.
