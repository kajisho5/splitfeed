#!/usr/bin/env bash
# Cargo.toml（[workspace.package]）に書いたバージョンを出す。
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
version="$(awk '/^\[workspace\.package\]/{inside=1; next} /^\[/{inside=0} inside && /^version *=/{gsub(/[" ]/, "", $0); sub(/^version=/, "", $0); print; exit}' "$root/Cargo.toml")"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "Cargo.toml のバージョンを読めませんでした：'$version'" >&2; exit 1; }
echo "$version"
