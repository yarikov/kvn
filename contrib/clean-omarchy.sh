#!/bin/bash
set -e

BACKUP_SUFFIX=".bak.before-kvn-tui"
FILES=(
  "${HOME}/.config/omarchy/shell.json"
  "${HOME}/.config/hypr/bindings.lua"
  "${HOME}/.config/hypr/hyprland.lua"
  "${HOME}/.config/waybar/config.jsonc"
  "${HOME}/.config/waybar/style.css"
  "${HOME}/.config/hypr/autostart.conf"
  "${HOME}/.config/hypr/bindings.conf"
  "${HOME}/.config/hypr/hyprland.conf"
  "${HOME}/.local/bin/omarchy-launch-kvn-tui"
  "${HOME}/.local/share/applications/kvn.desktop"
  "${HOME}/.local/share/applications/kvn-tui.desktop"
  "${HOME}/.local/share/icons/hicolor/scalable/apps/kvn-tui.svg"
)

removed=0
kept=0
declare -A read_only_directories=()
for file in "${FILES[@]}"; do
  directory="${file%/*}"
  for backup in "${file}${BACKUP_SUFFIX}" "${file}${BACKUP_SUFFIX}."*; do
    if [[ ! -f $backup ]]; then
      continue
    fi
    if [[ $backup != "${file}${BACKUP_SUFFIX}" ]]; then
      suffix=${backup#"${file}${BACKUP_SUFFIX}."}
      [[ $suffix =~ ^[0-9]{14}$ ]] || continue
    fi
    if [[ ! -w $directory ]]; then
      if [[ ! ${read_only_directories[$directory]+present} ]]; then
        echo "Warning: keeping kvn Omarchy backups in $directory because the directory is read-only." >&2
        read_only_directories["$directory"]=1
      fi
      kept=$((kept + 1))
      continue
    fi
    rm -- "$backup"
    echo "Removed $backup"
    removed=$((removed + 1))
  done
done

if (( removed )); then
  echo "Removed $removed kvn Omarchy backup file(s)."
fi
if (( kept )); then
  echo "Kept $kept kvn Omarchy backup file(s)."
elif (( ! removed )); then
  echo "No kvn Omarchy backup files found."
fi
