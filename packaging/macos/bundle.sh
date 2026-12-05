#!/usr/bin/env bash
# macOS 用の SPLITFEED.app を作る（Apple シリコンと Intel の両方で動く形）。
# 出来上がり：target/bundle/SPLITFEED.app と target/bundle/LICENSES.txt
# 署名と公証は、このあと kajisho5/runway の mac-notarize が行う。
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$root"
version="$(packaging/version.sh)"

# 画面のファイルは実行ファイルに埋め込むので、先に組み立てる。
(cd web && npm ci && npm run build)

export MACOSX_DEPLOYMENT_TARGET=11.0
# rust-toolchain.toml に書いたバージョンを入れる
rustup show active-toolchain || rustup toolchain install
rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo build --release --locked -p splitfeed --target aarch64-apple-darwin
cargo build --release --locked -p splitfeed --target x86_64-apple-darwin

app="target/bundle/SPLITFEED.app"
rm -rf target/bundle
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
lipo -create -output "$app/Contents/MacOS/splitfeed" \
  target/aarch64-apple-darwin/release/splitfeed \
  target/x86_64-apple-darwin/release/splitfeed
lipo -info "$app/Contents/MacOS/splitfeed"
sed "s/@VERSION@/$version/g" packaging/macos/Info.plist > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
cp packaging/macos/SPLITFEED.icns "$app/Contents/Resources/SPLITFEED.icns"

packaging/licenses.sh target/bundle/LICENSES.txt

# 組み上がったものが起動して、バージョンを答えること。
[ "$("$app/Contents/MacOS/splitfeed" --version)" = "splitfeed $version" ]

# 常駐で起動して、管理画面が応えることを確かめ、大きさとメモリを測る。
export SPLITFEED_DATA_DIR="${RUNNER_TEMP:-$root/target}/splitfeed-release"
"$app/Contents/MacOS/splitfeed" &
pid=$!
trap 'kill "$pid" 2>/dev/null || true' EXIT
for attempt in $(seq 1 30); do
  if curl --silent --fail --output /dev/null http://127.0.0.1:8765/; then break; fi
  sleep 1
done
curl --silent --fail --output /dev/null http://127.0.0.1:8765/
sleep 30
kill -0 "$pid"
rss_kb="$(ps -o rss= -p "$pid" | tr -d ' ')"
size_bytes="$(stat -f %z "$app/Contents/MacOS/splitfeed")"
kill "$pid"
trap - EXIT
# macOS 標準の bash 3.2 は、"…$(… \"…\" …)…" の入れ子の引用を正しく扱えないので、先に計算しておく。
size_mib="$(awk -v n="$size_bytes" 'BEGIN { printf "%.2f", n / 1048576 }')"
rss_mib="$(awk -v n="$rss_kb" 'BEGIN { printf "%.1f", n / 1024 }')"
[ -n "$size_mib" ] && [ -n "$rss_mib" ]
{
  echo "### macOS の実測（GitHub のランナー、入力なし、起動して30秒後）"
  echo
  echo "- 実行ファイルの大きさ（2つの CPU 向けを合わせたもの）：$size_mib MiB"
  echo "- 使っているメモリ（RSS）：$rss_mib MiB"
} | tee -a "${GITHUB_STEP_SUMMARY:-/dev/null}"
