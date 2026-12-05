#!/usr/bin/env bash
# 配る物に同梱する「ライセンス一覧」を1つのテキストにまとめる。
# 使い方: packaging/licenses.sh <出力ファイル>
# 要るもの: cargo-about（cargo install cargo-about --version 0.9.3 --locked）、web/node_modules
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
out="$1"
mkdir -p "$(dirname "$out")"
cd "$root"
{
  echo "SPLITFEED"
  echo "================================================================================"
  cat LICENSE
  echo
  echo "このアプリに入っている部品とそのライセンス"
  echo "Third-party components included in this app"
  echo "================================================================================"
  echo
  echo "[Rust の部品 / Rust crates]"
  cargo about generate --locked -m crates/app/Cargo.toml packaging/licenses.hbs
  echo
  echo "[管理画面の部品 / Dashboard components]"
  for item in "svelte|web/node_modules/svelte/LICENSE.md" \
              "IBM Plex Sans JP (@fontsource/ibm-plex-sans-jp)|web/node_modules/@fontsource/ibm-plex-sans-jp/LICENSE"; do
    name="${item%%|*}"; file="${item#*|}"
    [ -f "$file" ] || { echo "ライセンスの文面がありません：$file（先に cd web && npm ci）" >&2; exit 1; }
    version="$(node -p "require('./$(dirname "$file")/package.json').version")"
    echo "--------------------------------------------------------------------------------"
    echo "$name $version"
    echo
    cat "$file"
    echo
  done
} > "$out"
# 中身が空の一覧を配らない。
grep -q "rustls" "$out"
wc -c "$out"
