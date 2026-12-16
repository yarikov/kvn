#!/bin/bash
set -euo pipefail

PLUGIN_ID="yarikov.omakvn"
PLUGIN_DIR="$HOME/.config/omarchy/plugins/$PLUGIN_ID"
SHELL_CONFIG="$HOME/.config/omarchy/shell.json"
HYPR_DIR="$HOME/.config/hypr"
HYPR_BINDINGS="$HYPR_DIR/bindings.lua"
HYPR_MAIN="$HYPR_DIR/hyprland.lua"
LEGACY_LAUNCHER="$HOME/.local/bin/omarchy-launch-kvn-tui"
DESKTOP_ENTRY="$HOME/.local/share/applications/kvn.desktop"
LEGACY_DESKTOP_ENTRY="$HOME/.local/share/applications/kvn-tui.desktop"
APP_ICON="$HOME/.local/share/icons/hicolor/scalable/apps/kvn-tui.svg"
changed=0
marker_skipped=0
hypr_dir_unresolved=0

replace_if_changed() {
  local source="$1" target="$2"
  if cmp -s -- "$source" "$target"; then
    rm -- "$source"
    return 1
  fi
  chmod --reference="$target" "$source"
  mv -f -- "$source" "$target"
}

is_omakvn_checkout() {
  local origin
  [[ -d $PLUGIN_DIR/.git ]] || return 1
  origin=$(git -C "$PLUGIN_DIR" remote get-url origin 2>/dev/null || true)
  case "$origin" in
  https://github.com/yarikov/omakvn | https://github.com/yarikov/omakvn.git | git@github.com:yarikov/omakvn.git)
    return 0
    ;;
  esac
  return 1
}

remove_plugin() {
  [[ -e $PLUGIN_DIR || -L $PLUGIN_DIR ]] || return 0
  if command -v omarchy >/dev/null 2>&1 &&
    omarchy plugin remove "$PLUGIN_ID" --yes >/dev/null 2>&1; then
    echo "Removed the $PLUGIN_ID bar plugin."
    changed=1
    return 0
  fi
  [[ -e $PLUGIN_DIR || -L $PLUGIN_DIR ]] || return 0
  if [[ -L $PLUGIN_DIR ]]; then
    rm -f -- "$PLUGIN_DIR"
  elif is_omakvn_checkout; then
    rm -rf -- "$PLUGIN_DIR"
  else
    echo "Warning: $PLUGIN_DIR is not a $PLUGIN_ID checkout; remove it manually." >&2
    return 0
  fi
  echo "Removed the $PLUGIN_ID bar plugin."
  changed=1
}

remove_bar_entry() {
  [[ -f $SHELL_CONFIG ]] || return 0
  command -v jq >/dev/null 2>&1 || {
    echo "Warning: jq is not installed; remove $PLUGIN_ID from $SHELL_CONFIG manually." >&2
    return 0
  }
  local kvn_entry_defs='
    def entry_id: if type == "object" then (.id // "") else tostring end;
    def kvn_entry: entry_id == "kvn-tui" or entry_id == "kvn.tui" or entry_id == "yarikov.omakvn";
  '
  local status=0
  jq -e "$kvn_entry_defs"'
    (.bar.layout | type) == "object"
    and ([.bar.layout[] | arrays | .[] | select(kvn_entry)] | length > 0)
  ' "$SHELL_CONFIG" >/dev/null || status=$?
  case $status in
  0) ;;
  1) return 0 ;;
  *)
    echo "Error: could not read $SHELL_CONFIG; fix it and rerun the cleanup. Backups were kept." >&2
    exit 1
    ;;
  esac
  local tmp
  tmp=$(mktemp "${SHELL_CONFIG}.tmp.XXXXXX")
  jq "$kvn_entry_defs"'
    if (.bar.layout | type) == "object" then
      .bar.layout |= with_entries(
        if (.value | type) == "array" then .value |= map(select(kvn_entry | not)) else . end
      )
    else . end
  ' "$SHELL_CONFIG" >"$tmp"
  jq -e '.version == 1 and (.bar.layout | type == "object")' "$tmp" >/dev/null || {
    rm -- "$tmp"
    echo "Warning: unexpected layout in $SHELL_CONFIG; remove $PLUGIN_ID manually." >&2
    return 0
  }
  if replace_if_changed "$tmp" "$SHELL_CONFIG"; then
    echo "Removed the kvn widget from $SHELL_CONFIG"
    changed=1
  fi
}

remove_marker_block() {
  local file="$1" marker="$2" target tmp
  local begin="-- kvn ${marker}: begin" end="-- kvn ${marker}: end"
  local old_begin="-- kvn-tui ${marker}: begin" old_end="-- kvn-tui ${marker}: end"
  local parent="${file%/*}"
  [[ -f $file || -L $file || ( -d $parent && ! -x $parent ) ]] || return 0
  if ! target=$(readlink -e -- "$file") || [[ ! -f $target || ! -r $target ]]; then
    echo "Warning: cannot read the Hyprland config at $file; skipping the kvn $marker." >&2
    marker_skipped=1
    return 0
  fi
  grep -Fxq -e "$begin" -e "$end" -e "$old_begin" -e "$old_end" -- "$target" || return 0
  if [[ ! -w $(dirname -- "$target") ]]; then
    echo "Warning: cannot remove the kvn $marker from $file because its target directory is read-only." >&2
    marker_skipped=1
    return 0
  fi
  if [[ ! -w $target ]]; then
    echo "Warning: cannot remove the kvn $marker from $file because its target file is read-only." >&2
    marker_skipped=1
    return 0
  fi
  tmp=$(mktemp "${target}.tmp.XXXXXX")
  if ! awk -v begin="$begin" -v end="$end" -v old_begin="$old_begin" -v old_end="$old_end" '
    $0 == begin || $0 == old_begin {
      if (skipping) exit 2
      skipping = 1
      expected_end = ($0 == begin ? end : old_end)
      held = 0
      next
    }
    $0 == end || $0 == old_end {
      if (!skipping || $0 != expected_end) exit 2
      skipping = 0
      next
    }
    skipping { next }
    held { print ""; held = 0 }
    $0 == "" { held = 1; next }
    { print }
    END {
      if (skipping) exit 2
      if (held) print ""
    }
  ' "$target" >"$tmp"; then
    rm -- "$tmp"
    echo "Warning: $file has unpaired kvn ${marker} markers; left unchanged, remove the kvn ${marker} manually." >&2
    return 0
  fi
  if replace_if_changed "$tmp" "$target"; then
    echo "Removed the kvn ${marker} from $file"
    changed=1
  fi
}

warn_about_unmanaged_binding() {
  [[ -f $HYPR_BINDINGS && -r $HYPR_BINDINGS ]] || return 0
  if grep -Eq 'omarchy-shell shell (summon|toggle) yarikov[.]omakvn([[:blank:]]|$)' "$HYPR_BINDINGS" ||
    grep -Eq '(^|[^[:alnum:]_-])omarchy-launch-kvn-tui([^[:alnum:]_-]|$)' "$HYPR_BINDINGS"; then
    echo "Warning: $HYPR_BINDINGS still references the kvn launcher; remove the shortcut manually." >&2
  fi
}

remove_launcher_files() {
  local file
  for file in "$LEGACY_LAUNCHER" "$DESKTOP_ENTRY" "$LEGACY_DESKTOP_ENTRY" "$APP_ICON"; do
    if [[ -e $file || -L $file ]]; then
      rm -f -- "$file"
      echo "Removed $file"
      changed=1
    fi
  done
}

remove_plugin
remove_bar_entry
if [[ -L $HYPR_DIR ]] && ! readlink -e -- "$HYPR_DIR" >/dev/null; then
  echo "Warning: cannot resolve the Hyprland config directory at $HYPR_DIR; skipping Hyprland changes." >&2
  hypr_dir_unresolved=1
  marker_skipped=1
else
  remove_marker_block "$HYPR_BINDINGS" "keybinding"
  remove_marker_block "$HYPR_MAIN" "window rule"
  warn_about_unmanaged_binding
fi
remove_launcher_files

if (( ! changed )); then
  if (( ! marker_skipped )); then
    echo "No kvn Omarchy integration found."
  fi
  exit 0
fi
if command -v omarchy-icons-current >/dev/null 2>&1; then
  omarchy-theme-set-icons || echo "Warning: icons will refresh on the next theme switch." >&2
fi
if (( ! hypr_dir_unresolved )) && command -v hyprctl >/dev/null 2>&1; then
  timeout 15 hyprctl reload >/dev/null 2>&1 || true
fi
if command -v omarchy-shell >/dev/null 2>&1; then
  timeout 15 omarchy-shell shell rescanPlugins >/dev/null 2>&1 || true
fi
