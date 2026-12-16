#!/bin/bash
set -euo pipefail

BACKUP_SUFFIX=".bak.before-kvn"
BACKUP_LIMIT=5
OMAKVN_REPO="https://github.com/yarikov/omakvn.git"
LEGACY_LAUNCHER_PATTERN='(^|[^[:alnum:]_-])omarchy-launch-kvn-tui([^[:alnum:]_-]|$)'
PANEL_COMMAND_PATTERN='omarchy-shell shell (summon|toggle) yarikov[.]omakvn([[:blank:]]|$)'
while (( $# )); do
  echo "Error: unknown setup argument: $1" >&2
  exit 1
done

backup_suffixes() {
  local file="$1" candidate
  for candidate in "$file$BACKUP_SUFFIX"{,-tui}{,.*}; do
    [[ -f $candidate || -L $candidate ]] || continue
    [[ ${candidate#"$file$BACKUP_SUFFIX"} =~ ^(-tui)?(\.[0-9]{14})?$ ]] || continue
    printf '%s\n' "${candidate#"$file"}"
  done
}

backup_file() {
  local file="$1" timestamp backup tmp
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

  local backups=()
  mapfile -t backups < <(backup_suffixes "$file" | sort -t. -k4,4)
  while (( ${#backups[@]} > BACKUP_LIMIT )); do
    rm -- "$file${backups[0]}"
    backups=("${backups[@]:1}")
  done
}

remove_legacy_launcher_files() {
  local launcher="$1" bindings="$2" reload_failed="$3"
  local suffix
  local removable=()
  if (( ! reload_failed )) && [[ -f $launcher || -L $launcher ]] &&
    [[ -f $bindings && -r $bindings ]]; then
    local legacy_reference_status=0
    grep -Eq "$LEGACY_LAUNCHER_PATTERN" "$bindings" || legacy_reference_status=$?
    if (( legacy_reference_status == 1 )); then
      removable+=("$launcher")
    elif (( legacy_reference_status == 0 )); then
      echo "Warning: keeping $launcher because $bindings still references a legacy launcher." >&2
    fi
  fi
  while IFS= read -r suffix; do
    removable+=("$launcher$suffix")
  done < <(backup_suffixes "$launcher")
  (( ${#removable[@]} )) || return 0

  local directory="${launcher%/*}"
  if [[ ! -w $directory ]]; then
    echo "Warning: keeping legacy kvn launcher files in $directory because the directory is read-only." >&2
  elif ! rm -f -- "${removable[@]}"; then
    echo "Warning: could not remove all legacy kvn launcher files from $directory." >&2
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

edit_marker_block() {
  local file="$1" target="$2" marker="$3" operation="$4" payload="$5"
  if [[ ! -f $target || ! -r $target ]]; then
    echo "Warning: cannot read the Hyprland config at $file; skipping the kvn $marker." >&2
    return 0
  fi
  local snapshot="$V4_TRANSACTION_DIR/${#V4_FILES[@]}"
  cp -a --remove-destination -- "$target" "$snapshot"
  local begin="-- kvn ${marker}: begin" end="-- kvn ${marker}: end"
  local old_begin="-- kvn-tui ${marker}: begin" old_end="-- kvn-tui ${marker}: end"
  if [[ $operation == append ]] && grep -Fxq -e "$begin" -e "$old_begin" -- "$snapshot"; then
    echo "${marker^} already configured."
    return 0
  fi
  local rendered="$V4_TRANSACTION_DIR/hypr-config"
  if [[ $operation != append ]] && grep -Fxq -e "$begin" -e "$end" -e "$old_begin" -e "$old_end" -- "$snapshot"; then
    if ! KVN_HYPR_PAYLOAD="$payload" gawk -v begin="$begin" -v end="$end" \
      -v old_begin="$old_begin" -v old_end="$old_end" -v operation="$operation" '
      $0 == begin || $0 == old_begin {
        if (found) exit 2
        found = managed = 1
        expected_end = ($0 == begin ? end : old_end)
        if (operation == "migrate") $0 = begin
      }
      operation == "remove" && managed && $0 != end && $0 != old_end {
        block = block $0 RT
        if ($0 == ENVIRON["KVN_HYPR_PAYLOAD"]) legacy_rule = 1
        else if ($0 !~ /^[[:blank:]]*(--|$)/) other_rule = 1
        next
      }
      $0 == end || $0 == old_end {
        if (!managed || $0 != expected_end) exit 2
        managed = 0
        if (operation == "remove") {
          if (!legacy_rule || other_rule) printf "%s%s%s", block, $0, RT
          next
        }
        $0 = end
      }
      operation == "migrate" && managed && /^[[:blank:]]*o[.]bind\(/ &&
        match($0, /[[:blank:]]*\)[[:blank:]]*$/) {
        closing = substr($0, RSTART)
        binding = substr($0, 1, RSTART - 1)
        if (match(binding, /("omarchy-launch-kvn-tui"|\[=\[.*omarchy-shell shell (summon|toggle) yarikov[.]omakvn .*\]=\])$/))
          $0 = substr(binding, 1, RSTART - 1) ENVIRON["KVN_HYPR_PAYLOAD"] closing
      }
      { printf "%s%s", $0, RT }
      END { if (managed) exit 2 }
    ' "$snapshot" >"$rendered"; then
      echo "Error: $file has unpaired or repeated kvn $marker markers." >&2
      return 1
    fi
  elif [[ $operation != append ]]; then
    return 0
  else
    cat -- "$snapshot" >"$rendered"
    printf '\n%s\n' "$payload" >>"$rendered"
  fi
  if cmp -s -- "$snapshot" "$rendered"; then
    [[ $operation == remove ]] || echo "${marker^} already configured."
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
  cp -- "$rendered" "$V4_HYPR_CONFIG_TMP"
  if [[ $(readlink -e -- "$file") != "$target" ]] || ! cmp -s -- "$snapshot" "$target"; then
    echo "Error: $file changed during setup; rerun kvn setup --omarchy." >&2
    return 1
  fi
  V4_FILES+=("$target")
  replace_if_changed "$V4_HYPR_CONFIG_TMP" "$target" "$file"
  V4_HYPR_CONFIG_TMP=""
  if [[ $operation == remove ]]; then
    echo "Removed the legacy kvn $marker from $file."
  fi
}

install_hyprland_keybinding() {
  local file="$1" target="$2"
  if [[ ! -f $target || ! -r $target ]]; then
    echo "Warning: cannot read the Hyprland config at $file; skipping the kvn keybinding." >&2
    return 0
  fi

  local binding_command
  read -r binding_command <<'EOF'
[=[omarchy-shell shell listPlugins 2>/dev/null | jq -e 'any(.[]; .id == "yarikov.omakvn" and .enabled == true)' >/dev/null 2>&1 && omarchy-shell shell toggle yarikov.omakvn '{}' >/dev/null 2>&1 || gio launch "$HOME/.local/share/applications/kvn.desktop"]=]
EOF
  if grep -Exq -- '-- kvn(-tui)? keybinding: (begin|end)' "$target"; then
    edit_marker_block "$file" "$target" "keybinding" migrate "$binding_command"
    return
  fi
  if grep -Eq -e "$PANEL_COMMAND_PATTERN" -e "$LEGACY_LAUNCHER_PATTERN" -- "$target"; then
    echo "Keybinding already configured."
    return 0
  fi

  local binding_answer
  echo
  read -r -p "Add Hyprland keybinding to launch kvn? [y/N] " binding_answer
  if [[ ! $binding_answer =~ ^[Yy]$ ]]; then
    echo "Skipping keybinding."
    return 0
  fi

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
    '-- kvn keybinding: begin' \
    '-- Unbind the selected shortcut before assigning kvn.' \
    "hl.unbind(\"$binding_lua\")" \
    "o.bind(\"$binding_lua\", \"kvn VPN client\", $binding_command)" \
    '-- kvn keybinding: end'
  edit_marker_block "$file" "$target" "keybinding" append "$block"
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
  local legacy_launcher="$HOME/.local/bin/omarchy-launch-kvn-tui"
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

  V4_FILES+=("$desktop_entry" "$legacy_desktop_entry" "$legacy_icon")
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

  rm -f -- "$legacy_icon"
  install_desktop_entry "$desktop_entry"
  if [[ -f $legacy_desktop_entry || -L $legacy_desktop_entry ]]; then
    backup_file "$legacy_desktop_entry"
    rm -f -- "$legacy_desktop_entry"
  fi

  if (( V4_HYPR_DIR_UNRESOLVED )); then
    echo "Warning: cannot resolve the Hyprland config directory at $hypr_dir; skipping Hyprland changes." >&2
  else
    install_hyprland_keybinding "$hypr_bindings" "$hypr_bindings_target"
    edit_marker_block "$hypr_main" "$hypr_main_target" "window rule" remove \
      'o.window("^org\\.omarchy\\.kvn-tui$", { tag = "+floating-window" })'
  fi

  local reload_failed=0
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
      reload_failed=1
      echo "Warning: no live Hyprland session; Lua changes will apply at the next login."
    fi
  fi

  if command -v omarchy-icons-current >/dev/null 2>&1; then
    omarchy-theme-set-icons || echo "Warning: icons will refresh on the next theme switch." >&2
  fi
  V4_TRANSACTION_ACTIVE=0
  rm -rf -- "$V4_TRANSACTION_DIR"
  trap - EXIT
  remove_legacy_launcher_files "$legacy_launcher" "${hypr_bindings_target:-}" "$reload_failed"
}

echo "Installing kvn Omarchy integration..."
omarchy_major=$(detect_omarchy_major)
if (( omarchy_major < 4 )); then
  echo "Error: Omarchy 4 or newer is required; found Omarchy $omarchy_major." >&2
  exit 1
fi
install_omarchy_v4
echo "Done."
