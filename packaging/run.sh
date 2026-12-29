#!/bin/sh
# Starts Phosphor. Your deck and settings are kept in ~/.local/share/phosphor, so this folder can be
# replaced with a newer one. Options are passed on: ./run.sh --port 8000 (all of them: ./run.sh --help)
set -e
cd "$(dirname "$(readlink -f "$0")")"
for a in "$@"; do
  case "$a" in --data|--data=*) exec ./bin/phosphor "$@" ;; esac
done
exec ./bin/phosphor --data "${XDG_DATA_HOME:-$HOME/.local/share}/phosphor" "$@"
