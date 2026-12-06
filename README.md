# SPLITFEED

OBS などから受けた RTMP を、映像と音声を作り直さずに、複数の配信先へ同時に送るアプリです。
1か所の配信先が不調でも、ほかの配信先を止めないことを最優先にしています。

> **試し用のバージョンです。** 自動のテストは通っていますが、OBS の実機と実際の配信サービスでは、まだ確かめていません。大事な配信には使わないでください。

![中継画面の見本。左に横型と縦型の入力、右に配信先が並び、線でつながっている](docs/A2-normal.png)

<sub>これは設計用の見本です。名前はすべて架空です。</sub>

## できること

- OBS などから受けた RTMP を、映像と音声を作り直さずに、最大8件の配信先へ同時に送る
- 入力は2本（横型・縦型）。配信先ごとに、どちらを送るか選べる
- 1か所の配信先が不調でも、ほかの配信先を止めない。切れた配信先は自動でつなぎ直す
- 通知領域（Mac はメニューバー）に常駐し、ブラウザの管理画面で操作する。管理画面は、その PC の中からだけ開ける
- 配信先のキーは Windows の DPAPI、Mac のキーチェーンに保存する。画面・記録・診断ファイルには出さない
- 届いた映像と音声を、作り直さずにファイルへ録画する（FLV）。「ここ切り抜き」で、あとで切り抜きたい所に印を付けられる
- 配信を終えるたびに、配信先ごとの結果と起きたことをまとめたレポートができる
- 配信の前に、配信先ごとにつながるかを確かめられる
- 配信先が切れたとき、入力が切れたとき、録画が止まったときに、PC の通知と常駐アイコンの形で知らせる
- 日本語と英語

確かめてある方式は、映像が H.264、音声が AAC です。コメントの翻訳は、まだありません。

## 受け取る

[リリースのページ](https://github.com/kajisho5/splitfeed/releases) にあります。

| OS | ファイル | 署名 |
| --- | --- | --- |
| Windows 10 / 11（64ビット） | `SPLITFEED-<バージョン>-windows-x64.zip` | ありません（開くときに警告が出ます） |
| macOS 11 以降 | `SPLITFEED-<バージョン>.dmg` | Apple の署名と公証つき |

使い方は [`docs/user-guide.md`](docs/user-guide.md) にあります。

## 文書

- [`docs/user-guide.md`](docs/user-guide.md)：使い方
- [`docs/try-with-obs.md`](docs/try-with-obs.md)：OBS と実際の配信サービスで試す手順
- [`docs/design.md`](docs/design.md)：設計の記録（確かめたこと・確かめていないこと）
- [`docs/v2-design.md`](docs/v2-design.md)：録画・印・レポート・回線チェック・通知の設計
- [`docs/screen.md`](docs/screen.md)：画面の決まり
- [`docs/limits.md`](docs/limits.md)：上限と初期値
- [`docs/HANDOFF.md`](docs/HANDOFF.md)：元の仕様と決まり

## 自分で組み立てる

Rust（`rust-toolchain.toml` のバージョン）と Node.js 22 が要ります。

```
cd web && npm ci && npm run build && cd ..
cargo build --release -p splitfeed
```

## ライセンス

MIT
