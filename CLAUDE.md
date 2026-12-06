# SPLITFEED

OBS などから受けた RTMP を、映像と音声を作り直さずに複数の配信先へ同時に送るアプリ。1か所の不調がほかの配信先を止めないことを最優先にする。

## 最初に読むもの

1. `docs/HANDOFF.md`（引き継ぎ書。決まりと仕様の元）
2. `docs/design.md`（作りながら決めたこと、いまどこか、未確認のこと）
3. `docs/v1-design.md`（配信前チェック・ボタンで開始・配信セット・ひな形の設計）
4. `docs/v2-design.md`（録画・ここ切り抜き・配信レポート・回線チェック・通知の設計）
5. `docs/limits.md`（上限と初期値）

## 守ること

- 画面の見た目は、承認済みの見本（`docs/mockups/relay.html`、`docs/A2-*.png`、`docs/mockups/v1.html`、`docs/v1-mockups/`、`docs/mockups/v2.html`、`docs/v2-mockups/`）と `docs/screen.md` に合わせる。見た目を大きく変えるときは、先に見本を出して承認をもらう
- 映像と音声の中身と時刻を書き換えない。圧縮・伸張の部品を依存に入れない（`crates/core/tests/no_codecs.rs` が見張る）
- キー・URL・認証情報・一回限りのコードを、ログ・URL・診断・画面・テストの出力に出さない。キーは `Secret` 型に入れる
- RTMPS の証明書の検証は必須。無効にする設定は作らない
- 入力と管理の受け口は 127.0.0.1 だけ
- レポート・通知・印のファイルに、キーと接続先のアドレスを入れない
- ごまかさない。テストを通すためだけのエラーの握りつぶし、雑な代用品、型のごまかしは禁止。原因を直す
- 頼まれていない機能を足さない。ついでの手直しを混ぜない
- 性能の数字は、測ったものだけを書く
- テストデータは架空の名前（あおぞら動画、みなと配信、ひかりライブ、こもれびショート）
- 文章では「版」を使わず「バージョン」と書く
- git のコミットの作者メールは `info@seventh-well.com`
- 署名と配布は `kajisho5/runway` の `docs/playbook.md` に従う

## つくり

- `crates/rtmp`：解析だけ（挨拶・チャンク・AMF0・種別の見分け）。通信もファイルも触らない。`fuzz/` に壊れた入力で叩くテスト
- `crates/core`：入力受付、分配、配信先ごとの待ち行列と送信係、再接続、メモリ予算、状態の写し、作り直さない録画（FLV）、配信先への下見。画面も翻訳も呼ばない
- `crates/config`：設定ファイルの読み書き・検査・バックアップと、キーの保存（Windows は DPAPI、macOS はキーチェーン）
- `crates/api`：管理画面の窓口（認証、接続元の検査、設定変更、状態の配信）。配信の見張り（レポート、通知、常駐アイコンの形、録画の自動開始）もここ
- `crates/app`：本体（常駐アイコン、起動と停止、画面ファイルの埋め込み、PC の通知、フォルダを開く）。組み立てる前に `web` を組み立てておく
- `crates/observe`：記録（1行1件の JSON、10 MiB × 10 ファイル、最長7日）と、プロセスのメモリ・CPU の計測、配信レポートの集計と保存、通知の判断、置き場所の空き
- `crates/translate`：コメント翻訳の差し込み口（待ち行列・翻訳係・代役）。実サービスとの連携は無い。本体からは呼ばない
- `web`：管理画面（Svelte）。`e2e` に、本物のアプリを起動して確かめるテスト
- `testkit`：テスト用の偽の配信先、作り物の送り手、ffmpeg の呼び出し
- `docs/mockups`：画面の見本の元
- `packaging`：配る物を作る道具（Mac のアプリの組み立て、Windows のアイコン、ライセンス一覧、仮のアイコンの絵）
- `.github/workflows/release.yml`：main のバージョンが未リリースなら、Windows の zip と Mac の dmg を作ってリリースに載せる

## 確かめ方

- `cd web && npm ci && npm run check && npm run build`（Rust より先。本体が `web/dist` を埋め込む）
- `cargo fmt --all --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test --workspace -- --include-ignored`（ffmpeg が要る。なければ `--include-ignored` を外す）
- `cd crates/rtmp/fuzz && cargo +nightly fuzz run chunk -- -max_total_time=60`（ほかに `amf0`、`message`）
- `cargo build -p splitfeed -p splitfeed-testkit && cd web && npx playwright test --trace off`（画面のテスト。ffmpeg が要る）
- Windows と macOS は GitHub Actions（`.github/workflows/ci.yml`）で確かめる

## リリース

- バージョンを上げるときは、`Cargo.toml` の `version` と `docs/releases/<バージョン>.md` を一緒に変える。main に入ると自動でリリースされる
- 依存を足したら `packaging/licenses.sh <出力先>` が通ることを確かめる（認めるライセンスは `about.toml`）
