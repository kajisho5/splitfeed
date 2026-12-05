# Windows の署名（SignPath）の申請の下書き

Windows 用のファイルに発行元の署名を付けるための申請です。申請は持ち主が行います（1件ずつ SignPath Foundation が判断します）。決まりは `kajisho5/runway` の `docs/playbook.md` 8章にあります。

- 申請の入口：https://signpath.org/apply
- 条件の原文：https://signpath.org/terms

## 申請の前にそろっていること

| 条件 | いま |
| --- | --- |
| 公開のリポジトリで、OSI 認定のライセンス | 公開、MIT |
| すでにリリースがあり、機能が README に書いてある | バージョン 0.1.0 のリリースが出たあとに申請する |
| 「Code signing policy」が README とリリースから見える | `CODE_SIGNING_POLICY.md` を置き、README からつないである |
| 実行ファイルの製品名がプロジェクト名と同じ | `SPLITFEED`（リリースのたびに自動で確かめている） |
| GitHub と SignPath の両方で2段階認証 | 持ち主が確かめる |

## 申請の欄に入れる文（英語。そのまま写せます）

**Project name**

```
SPLITFEED
```

**Repository URL**

```
https://github.com/kajisho5/splitfeed
```

**Homepage URL**

```
https://github.com/kajisho5/splitfeed
```

**Download URL**

```
https://github.com/kajisho5/splitfeed/releases
```

**License**

```
MIT
```

**Project description**

```
SPLITFEED is a desktop app for live streamers. It receives one RTMP stream from OBS (or a similar encoder) on the same PC and relays it to several streaming destinations at the same time, without re-encoding the video or audio. Each destination has its own bounded queue and reconnect logic, so a problem at one destination does not stop the others. It runs as a tray application and is managed from a local web dashboard that is reachable only from 127.0.0.1. Stream keys are stored with Windows DPAPI and are never shown again or written to logs. The app has no telemetry and no automatic updates. It is written in Rust (dashboard in Svelte), licensed under MIT, and built entirely by GitHub Actions from the public repository.
```

**Why do you need code signing?**

```
The Windows build is a single unsigned executable, so Windows SmartScreen warns every user on first run. The users are streamers, not developers, and the warning makes them unsure whether the download is safe. Signed releases would let them verify that the file was built from this repository.
```

**Code signing policy URL**

```
https://github.com/kajisho5/splitfeed/blob/main/CODE_SIGNING_POLICY.md
```

申請の画面の欄の名前は、上と違うことがあります（2026年12月の時点で画面は確かめていません）。違っていたら、近い欄に入れてください。連絡先の名前とメールアドレスは、持ち主が自分で入れます。

## 通ったあと

1. （持ち主）SignPath の画面でプロジェクトを作る。手順は playbook 8-2 の 2
2. （持ち主、初回だけ）runway の Secrets に `SIGNPATH_API_TOKEN` と `SIGNPATH_ORGANIZATION_ID` を入れる
3. （Claude）`.github/workflows/windows-sign.yml` を置き、リリースに署名済みのファイルを載せる形にする。`CODE_SIGNING_POLICY.md` の「まだ署名していない」の文を直す
