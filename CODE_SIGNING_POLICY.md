# Code signing policy

Windows release files of SPLITFEED are going to be signed through [SignPath.io](https://about.signpath.io) with a certificate by [SignPath Foundation](https://signpath.org). The application to SignPath Foundation is in preparation; **current Windows release files are not signed yet.** This page will be updated when signing starts.

Windows release files of SPLITFEED are built from this repository by GitHub Actions
(`.github/workflows/release.yml`). Only files built from the source code in this repository will be signed.

macOS release files are signed with an Apple Developer ID certificate and notarized by Apple.

## Team roles

| Role | Members |
|---|---|
| Committers and reviewers | [kajisho5](https://github.com/kajisho5) |
| Approvers | [kajisho5](https://github.com/kajisho5) |

Every signing request is approved manually by an approver.
All team members use multi-factor authentication for GitHub and SignPath.

## Privacy policy

This program will not transfer any information to other networked systems unless specifically requested by the user or the person installing or operating it.

SPLITFEED sends the video and audio it receives only to the streaming destinations the user has configured. It has no telemetry and no automatic update check.
