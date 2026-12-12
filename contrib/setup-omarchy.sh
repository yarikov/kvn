#!/bin/bash
set -euo pipefail

BACKUP_SUFFIX=".bak.before-kvn-tui"
BACKUP_LIMIT=5
OMAKVN_REPO="https://github.com/yarikov/omakvn.git"
while (( $# )); do
  echo "Error: unknown setup argument: $1" >&2
  exit 1
done
declare -A RUN_BACKUPS=()

backup_file() {
  local file="$1" timestamp backup tmp candidate suffix
  [[ -f $file ]] || return 0

  timestamp=$(date +%Y%m%d%H%M%S)
  backup="${file}${BACKUP_SUFFIX}.${timestamp}"
  while [[ -e $backup ]]; do
    sleep 1
    timestamp=$(date +%Y%m%d%H%M%S)
    backup="${file}${BACKUP_SUFFIX}.${timestamp}"
  done

  tmp=$(mktemp "${backup}.tmp.XXXXXX")
  cp -p -- "$file" "$tmp"
  mv -- "$tmp" "$backup"
  RUN_BACKUPS["$file"]=$backup

  local backups=()
  [[ -f $file$BACKUP_SUFFIX ]] && backups+=("$file$BACKUP_SUFFIX")
  for candidate in "${file}${BACKUP_SUFFIX}."*; do
    [[ -f $candidate ]] || continue
    suffix=${candidate#"${file}${BACKUP_SUFFIX}."}
    [[ $suffix =~ ^[0-9]{14}$ ]] && backups+=("$candidate")
  done
  while (( ${#backups[@]} > BACKUP_LIMIT )); do
    rm -- "${backups[0]}"
    backups=("${backups[@]:1}")
  done
}

restore_current_backup() {
  local file="$1"
  local backup=${RUN_BACKUPS["$file"]:-}
  if [[ -n $backup && -f $backup ]]; then
    local tmp
    tmp=$(mktemp "${file}.tmp.XXXXXX")
    cp -p -- "$backup" "$tmp"
    atomic_replace "$tmp" "$file"
  fi
}

atomic_replace() {
  local source="$1" target="$2"
  if [[ -f $target && ! -L $target && ! -L $source ]]; then
    chmod --reference="$target" "$source"
  fi
  sync -f "$source" 2>/dev/null || true
  mv -fT -- "$source" "$target"
  sync -f "$(dirname "$target")" 2>/dev/null || true
}

replace_if_changed() {
  local source="$1" target="$2" backup_path="${3:-$2}"
  if [[ -f $target ]] && cmp -s -- "$source" "$target"; then
    rm -- "$source"
    return
  fi
  backup_file "$backup_path"
  atomic_replace "$source" "$target"
}

append_atomic() {
  local target="$1" content="$2" tmp
  tmp=$(mktemp "${target}.tmp.XXXXXX")
  [[ -f $target ]] && cp -- "$target" "$tmp"
  printf '%s' "$content" >>"$tmp"
  replace_if_changed "$tmp" "$target"
}

install_launcher() {
  local launcher="$HOME/.local/bin/omarchy-launch-kvn-tui"

  echo "Installing or updating launcher script..."
  mkdir -p "$(dirname "$launcher")"
  local tmp
  tmp=$(mktemp "${launcher}.tmp.XXXXXX")
  cat >"$tmp" <<'EOF'
#!/bin/bash
plugin_dir="${XDG_CONFIG_HOME:-$HOME/.config}/omarchy/plugins/yarikov.omakvn"
if [[ -f "$plugin_dir/manifest.json" ]] && command -v omarchy-shell >/dev/null 2>&1; then
  if [[ $(omarchy-shell shell summon yarikov.omakvn '{}' 2>/dev/null) == "ok" ]]; then
    exit 0
  fi
fi
exec omarchy-launch-or-focus-tui --app-id=org.omarchy.kvn-tui kvn
EOF
  chmod 0755 "$tmp"
  replace_if_changed "$tmp" "$launcher"
}

install_desktop_entry() {
  local desktop_entry="$1"
  local source=${KVN_DESKTOP_ENTRY_SOURCE:-$(dirname -- "${BASH_SOURCE[0]}")/kvn.desktop}

  echo "Installing or updating Apps launcher..."
  mkdir -p "$(dirname "$desktop_entry")"
  local tmp
  tmp=$(mktemp "${desktop_entry}.tmp.XXXXXX")
  install -m 0644 -- "$source" "$tmp"
  replace_if_changed "$tmp" "$desktop_entry"
}

detect_omarchy_major() {
  command -v omarchy >/dev/null 2>&1 || {
    echo "Error: omarchy command not found." >&2
    return 1
  }
  local version major
  version=$(omarchy version 2>/dev/null || true)
  major=$(sed -nE 's/^[^0-9]*([0-9]+).*/\1/p' <<<"$version")
  [[ -n $major ]] || {
    echo "Error: could not determine Omarchy version from: ${version:-<empty>}" >&2
    return 1
  }
  printf '%s\n' "$major"
}

append_marker_block() {
  local file="$1" target="$2" marker="$3" block="$4"
  if [[ ! -f $target || ! -r $target ]]; then
    echo "Warning: cannot read the Hyprland config at $file; skipping the kvn $marker." >&2
    return 0
  fi
  local snapshot="$V4_TRANSACTION_DIR/${#V4_FILES[@]}"
  cp -a --remove-destination -- "$target" "$snapshot"
  if grep -Fq -- "-- kvn-tui ${marker}: begin" "$snapshot"; then
    echo "${marker^} already configured."
    return 0
  fi
  if [[ ! -w $(dirname -- "$target") ]]; then
    echo "Warning: cannot update the kvn $marker in $file because its target directory is read-only." >&2
    return 0
  fi
  if [[ ! -w $target ]]; then
    echo "Warning: cannot update the kvn $marker in $file because its target file is read-only." >&2
    return 0
  fi
  if [[ ! -w $(dirname -- "$file") ]]; then
    echo "Warning: cannot update the kvn $marker in $file because its backup directory is read-only." >&2
    return 0
  fi
  if ! V4_HYPR_CONFIG_TMP=$(mktemp "${target}.tmp.XXXXXX"); then
    echo "Error: cannot update the Hyprland config at $file." >&2
    return 1
  fi
  cp -- "$snapshot" "$V4_HYPR_CONFIG_TMP"
  printf '\n%s\n' "$block" >>"$V4_HYPR_CONFIG_TMP"
  if [[ $(readlink -e -- "$file") != "$target" ]] || ! cmp -s -- "$snapshot" "$target"; then
    echo "Error: $file changed during setup; rerun kvn setup --omarchy." >&2
    return 1
  fi
  V4_FILES+=("$target")
  replace_if_changed "$V4_HYPR_CONFIG_TMP" "$target" "$file"
  V4_HYPR_CONFIG_TMP=""
}

plugin_dir_created=0

is_omakvn_origin() {
  local url=${1%/}
  case "${url%.git}" in
  https://github.com/yarikov/omakvn | ssh://git@github.com/yarikov/omakvn | git@github.com:yarikov/omakvn)
    return 0 ;;
  *) return 1 ;;
  esac
}

install_omarchy_v4_plugin() {
  local dir="$HOME/.config/omarchy/plugins/yarikov.omakvn"
  local configured_urls fetch_url

  omarchy plugin add --help >/dev/null 2>&1 || {
    echo "Error: this Omarchy build lacks the shell plugin registry;" >&2
    echo "kvn requires it to install the yarikov.omakvn bar plugin." >&2
    return 1
  }

  if [[ -d $dir/.git ]]; then
    fetch_url=$(git -C "$dir" remote get-url origin) || return 1
    configured_urls=$(git -C "$dir" config --get-all remote.origin.url) || {
      echo "Error: could not read the configured origin URL in $dir." >&2
      return 1
    }
    if is_omakvn_origin "${configured_urls%%$'\n'*}" || is_omakvn_origin "$fetch_url"; then
      echo "Updating the yarikov.omakvn bar plugin from $OMAKVN_REPO..."
      omarchy plugin update yarikov.omakvn --yes || {
        echo "Error: failed to update the yarikov.omakvn bar plugin from $OMAKVN_REPO." >&2
        return 1
      }
      return 0
    fi
  fi

  if [[ -e $dir || -L $dir ]]; then
    echo "Replacing the existing plugin at $dir..."
    rm -rf -- "$dir" || return 1
  fi

  plugin_dir_created=1
  echo "Installing the yarikov.omakvn bar plugin from $OMAKVN_REPO..."
  if omarchy plugin add "$OMAKVN_REPO" --yes; then
    return 0
  fi

  # `omarchy plugin add` may finish cloning and then fail only because no live
  # shell is available for its final rescan. A valid checkout is installed and
  # will be discovered on the next login, so accept that state.
  if [[ -d $dir/.git ]] && omarchy plugin validate "$dir" >/dev/null 2>&1; then
    echo "Plugin installed; Omarchy Shell will discover it at next login."
    return 0
  fi

  echo "Error: failed to install the yarikov.omakvn bar plugin from $OMAKVN_REPO." >&2
  return 1
}


install_omarchy_v4() {
  command -v jq >/dev/null 2>&1 || {
    echo "Error: jq is required for Omarchy Shell integration." >&2
    return 1
  }

  local shell_config="$HOME/.config/omarchy/shell.json"
  local hypr_dir="$HOME/.config/hypr"
  local hypr_bindings="$hypr_dir/bindings.lua"
  local hypr_main="$hypr_dir/hyprland.lua"
  local desktop_entry="$HOME/.local/share/applications/kvn.desktop"
  local legacy_desktop_entry="$HOME/.local/share/applications/kvn-tui.desktop"
  local legacy_icon="$HOME/.local/share/icons/hicolor/scalable/apps/kvn-tui.svg"
  if [[ ! -f $shell_config ]]; then
    echo "Error: required Omarchy 4 config not found: $shell_config" >&2
    return 1
  fi
  local hypr_bindings_target hypr_main_target
  V4_HYPR_DIR_UNRESOLVED=0
  if [[ -L $hypr_dir ]] && ! readlink -e -- "$hypr_dir" >/dev/null; then
    V4_HYPR_DIR_UNRESOLVED=1
  else
    for file in "$hypr_bindings" "$hypr_main"; do
      [[ -f $file || -L $file || ( -d $hypr_dir && ! -x $hypr_dir ) ]] || {
        echo "Error: required Omarchy 4 config not found: $file" >&2
        return 1
      }
    done
    hypr_bindings_target=$(readlink -e -- "$hypr_bindings" || true)
    hypr_main_target=$(readlink -e -- "$hypr_main" || true)
  fi

  local shell_config_target="$shell_config"
  V4_FILES=("$shell_config")
  if [[ -L $shell_config ]]; then
    shell_config_target=$(readlink -e -- "$shell_config")
    if [[ ! -w $(dirname -- "$shell_config_target") ]]; then
      echo "Error: cannot update the linked Omarchy Shell config at $shell_config_target." >&2
      return 1
    fi
    V4_FILES+=("$shell_config_target")
  fi

  V4_FILES+=("$desktop_entry" "$legacy_desktop_entry"
    "$HOME/.local/bin/omarchy-launch-kvn-tui" "$legacy_icon")
  V4_TRANSACTION_ACTIVE=0
  V4_TRANSACTION_DIR=$(mktemp -d)
  V4_SHELL_CONFIG_TMP=""
  V4_HYPR_CONFIG_TMP=""

  rollback_v4() {
    local index snapshot target tmp
    for (( index=${#V4_FILES[@]} - 1; index >= 0; index-- )); do
      target=${V4_FILES[index]}
      snapshot="$V4_TRANSACTION_DIR/$index"
      if [[ -f $snapshot || -L $snapshot ]]; then
        tmp=$(mktemp "${target}.tmp.XXXXXX")
        cp -a --remove-destination -- "$snapshot" "$tmp"
        atomic_replace "$tmp" "$target"
      elif [[ -f $target || -L $target ]]; then
        rm -f -- "$target"
      fi
    done
    if (( plugin_dir_created )); then
      rm -rf -- "$HOME/.config/omarchy/plugins/yarikov.omakvn"
    fi
    if (( ! V4_HYPR_DIR_UNRESOLVED )); then
      hyprctl reload >/dev/null 2>&1 || true
    fi
  }

  cleanup_v4() {
    local status=$?
    trap - EXIT
    if [[ -n $V4_SHELL_CONFIG_TMP ]]; then
      rm -f -- "$V4_SHELL_CONFIG_TMP" || true
    fi
    if [[ -n $V4_HYPR_CONFIG_TMP ]]; then
      rm -f -- "$V4_HYPR_CONFIG_TMP" || true
    fi
    if (( V4_TRANSACTION_ACTIVE && status != 0 )); then
      echo "Rolling back Omarchy 4 integration changes..." >&2
      rollback_v4
    fi
    rm -rf -- "$V4_TRANSACTION_DIR"
    exit "$status"
  }
  trap cleanup_v4 EXIT

  local index
  for index in "${!V4_FILES[@]}"; do
    file=${V4_FILES[index]}
    if [[ -f $file || -L $file ]]; then
      cp -a -- "$file" "$V4_TRANSACTION_DIR/$index"
    fi
  done
  V4_TRANSACTION_ACTIVE=1

  echo "Adding kvn module to Omarchy Shell..."
  local module
  install_omarchy_v4_plugin || return 1
  module='{"id":"yarikov.omakvn"}'
  V4_SHELL_CONFIG_TMP=$(mktemp "${shell_config_target}.tmp.XXXXXX")
  jq --argjson module "$module" '
    def entry_id: if type == "object" then (.id // "") else tostring end;
    def kvn_entry: entry_id == "kvn-tui" or entry_id == "kvn.tui" or entry_id == "yarikov.omakvn";
    def dock_pin_id: if type == "string" then gsub("^\\s+|\\s+$"; "") | rtrimstr(".desktop") else . end;
    def migrate_kvn_pin:
      if any((.dock.pinned? | arrays)[]; dock_pin_id == "kvn-tui") then
        .dock.pinned |= reduce .[] as $pin ([];
          ($pin | dock_pin_id) as $id
          | if $id == "kvn-tui" or $id == "kvn" then
              if index(["kvn"]) == null then . + ["kvn"] else . end
            else
              . + [$pin]
            end)
      else . end;
    migrate_kvn_pin
    | .bar.layout.left = (.bar.layout.left // [])
    | .bar.layout.center = (.bar.layout.center // [])
    | .bar.layout.right = (.bar.layout.right // [])
    | ([.bar.layout.left[], .bar.layout.center[], .bar.layout.right[]]
       | map(select(kvn_entry) | if type == "object" then del(.type, .exec, .interval, .tooltip, .onClick) else . end)
       | first // {}) as $existing
    | ($existing + $module) as $entry
    | .bar.layout.left |= map(select(kvn_entry | not))
    | .bar.layout.center |= map(select(kvn_entry | not))
    | .bar.layout.right |= map(select(kvn_entry | not))
    | (.bar.layout.right | map(entry_id)
       | (index("omarchy.bluetooth") // index("omarchy.network"))) as $index
    | if $index == null then
        .bar.layout.right += [$entry]
      else
        .bar.layout.right = (.bar.layout.right[0:$index] + [$entry] + .bar.layout.right[$index:])
      end
  ' "$shell_config_target" >"$V4_SHELL_CONFIG_TMP"
  jq -e '.version == 1 and (.bar.layout | type == "object")' "$V4_SHELL_CONFIG_TMP" >/dev/null
  replace_if_changed "$V4_SHELL_CONFIG_TMP" "$shell_config_target" "$shell_config"
  V4_SHELL_CONFIG_TMP=""

  # Poke a live shell so the widget appears without a re-login: rescan picks
  # up the freshly installed plugin files, and `bar put` is an idempotent
  # no-op when the watcher already applied the shell.json change above.
  if command -v omarchy-shell >/dev/null 2>&1; then
    timeout 15 omarchy-shell shell rescanPlugins >/dev/null 2>&1 || true
    if timeout 15 omarchy bar put yarikov.omakvn --before omarchy.bluetooth >/dev/null 2>&1; then
      echo "Placed yarikov.omakvn on the bar."
    else
      echo "Note: omarchy-shell is not running; yarikov.omakvn appears on the bar at next login."
    fi
  fi

  install_launcher
  rm -f -- "$legacy_icon"
  install_desktop_entry "$desktop_entry"
  if [[ -f $legacy_desktop_entry || -L $legacy_desktop_entry ]]; then
    backup_file "$legacy_desktop_entry"
    rm -f -- "$legacy_desktop_entry"
  fi

  if (( V4_HYPR_DIR_UNRESOLVED )); then
    echo "Warning: cannot resolve the Hyprland config directory at $hypr_dir; skipping Hyprland changes." >&2
  elif [[ ! -f $hypr_bindings_target || ! -r $hypr_bindings_target ]]; then
    echo "Warning: cannot read the Hyprland config at $hypr_bindings; skipping the kvn keybinding." >&2
  elif grep -Fq -e "-- kvn-tui keybinding: begin" -e "omarchy-launch-kvn-tui" "$hypr_bindings_target"; then
    echo "Keybinding already configured."
  else
    echo
    read -r -p "Add Hyprland keybinding to launch kvn? [y/N] " binding_answer
    if [[ $binding_answer =~ ^[Yy]$ ]]; then
      echo
      echo "Press Enter to accept the default, or type a custom Hyprland keybinding."
      echo "Examples: SUPER CTRL, K    SUPER SHIFT, V    SUPER ALT, K"
      local binding_input modifiers key binding_lua block
      while true; do
        read -r -p "Keybinding (default: SUPER CTRL, K): " binding_input
        binding_input=${binding_input:-SUPER CTRL, K}
        if [[ $binding_input != *,* ]]; then
          echo "Invalid keybinding. Use the format MODIFIERS, KEY (for example: SUPER SHIFT, V)." >&2
          continue
        fi
        modifiers=${binding_input%%,*}
        key=${binding_input#*,}
        modifiers=$(sed -E 's/^[[:space:]]+//; s/[[:space:]]+$//; s/[[:space:]]+/ + /g' <<<"$modifiers")
        key=$(sed -E 's/^[[:space:]]+//; s/[[:space:]]+$//' <<<"$key")
        if [[ $modifiers =~ ^(SUPER|CTRL|SHIFT|ALT)([[:space:]]\+[[:space:]](SUPER|CTRL|SHIFT|ALT))*$ &&
          $key =~ ^[A-Za-z0-9_:.-]+$ ]]; then
          break
        fi
        echo "Invalid keybinding. Allowed modifiers: SUPER, CTRL, SHIFT, ALT." >&2
      done

      binding_lua="$modifiers + $key"
      if [[ $binding_lua == "SUPER + CTRL + K" ]]; then
        echo "Note: SUPER+CTRL+K is currently bound to Herdr keybindings."
      fi
      echo "The selected shortcut will be explicitly replaced with hl.unbind()."
      printf -v block '%s\n%s\n%s\n%s\n%s' \
        '-- kvn-tui keybinding: begin' \
        '-- Unbind the selected shortcut before assigning kvn.' \
        "hl.unbind(\"$binding_lua\")" \
        "o.bind(\"$binding_lua\", \"kvn VPN client\", \"omarchy-launch-kvn-tui\")" \
        '-- kvn-tui keybinding: end'
      append_marker_block "$hypr_bindings" "$hypr_bindings_target" "keybinding" "$block"
    else
      echo "Skipping keybinding."
    fi
  fi

  if (( ! V4_HYPR_DIR_UNRESOLVED )); then
    append_marker_block "$hypr_main" "$hypr_main_target" "window rule" '-- kvn-tui window rule: begin
-- Float, center, and size kvn like other Omarchy TUIs.
o.window("^org\\.omarchy\\.kvn-tui$", { tag = "+floating-window" })
-- kvn-tui window rule: end'
  fi

  if (( ! V4_HYPR_DIR_UNRESOLVED )) && command -v hyprctl >/dev/null 2>&1; then
    local before_errors after_errors
    before_errors=$(hyprctl configerrors 2>/dev/null || true)
    if hyprctl reload >/dev/null 2>&1; then
      after_errors=$(hyprctl configerrors 2>/dev/null || true)
      if [[ -n $after_errors && $after_errors != "$before_errors" ]]; then
        echo "Error: Hyprland reported new config errors:" >&2
        echo "$after_errors" >&2
        return 1
      fi
      if [[ -n $after_errors ]]; then
        echo "Warning: Hyprland still reports pre-existing config errors:" >&2
        echo "$after_errors" >&2
      else
        echo "Hyprland configuration reloaded without errors."
      fi
    else
      echo "Warning: no live Hyprland session; Lua changes will apply at the next login."
    fi
  fi

  if command -v omarchy-icons-current >/dev/null 2>&1; then
    omarchy-theme-set-icons || echo "Warning: icons will refresh on the next theme switch." >&2
  fi
  V4_TRANSACTION_ACTIVE=0
  rm -rf -- "$V4_TRANSACTION_DIR"
  trap - EXIT
}

echo "Installing kvn Omarchy integration..."
omarchy_major=$(detect_omarchy_major)
if (( omarchy_major < 4 )); then
  echo "Error: Omarchy 4 or newer is required; found Omarchy $omarchy_major." >&2
  exit 1
fi
install_omarchy_v4
echo "Done."
