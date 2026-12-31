# Wave 27 rich-text speaker notes and recovery

Built and checked 2026-12-03 on an arm64 development Mac running macOS 27.2
(26B123). The build uses base revision
`5e358f12a22dd2a23cf4891ede9c64d9c1ed3ce5` with the local Wave 27 changes
and the preceding waves.

## Rich-text speaker notes

The editor keeps its typed draft until the selected slide or its committed
notes change. Save and recovery serialize supported formatting and line breaks
in the native PPTX notes body. Presenter shows the current note text.
Switching to plain notes keeps the text, and undo restores the formatting.

`rich_notes_round_trip_in_native_notes_without_rewriting_the_slide` checks
styled runs, line breaks, and byte preservation for the slide and an unrelated
notes placeholder. `newly_inserted_slide_notes_get_native_parts_and_reopen_in_rich_mode`
checks that a new slide gets the required notes relationships and reopens in
rich mode. Third-party PowerPoint and Impress checks remain open.

## Saving a restored deck

A successful save retires the exact source snapshot used for the active
restore and clears autosaves for the active deck. An unsuccessful save keeps
both recovery data and current work. Other snapshots are preserved, including
a snapshot whose filename was reused with different contents. Save As rejects
paths reserved for managed recovery snapshots.

Desktop command tests cover failed writes followed by successful saves,
managed destination aliases, switching decks after restore, and a source
filename reused after restore. They verify that the saved PPTX can reopen and
that unrelated snapshots remain intact.

## Automated and development checks

`./scripts/verify-local.sh` passed with **410 workspace**, **28 standalone
desktop Rust**, and **56 frontend** tests. The desktop typecheck, production
build, and privacy gate passed. `npm run tauri:dev --prefix apps/desktop`
launched the native development process.

## Packaged macOS verification

`APPLE_SIGNING_IDENTITY=- npm run tauri:build --prefix apps/desktop -- --bundles app`
built the ad-hoc-signed app. `codesign --verify --deep --strict` passed. The
arm64 executable measured **13,112,832 bytes** and passed
`./scripts/verify-wave22.sh` against a 16 MiB limit.

| File | SHA-256 |
| --- | --- |
| Manifest of changed source and lockfile checksums | `6d3e30f2daaea28dab52bea1d7604e183aee32b919385d643f37b5eb7aebe8f2` |
| `Contents/MacOS/slides-desktop` | `996f119eb224447562804f3b2fa598d9e5b3aac68915a13a5aaac660d26b172d` |
| Generated classroom PPTX | `5372c32a9f84b27622cb16044e57d802387b41fd02b1563f378111a14c6ce5d0` |

### Packaged speaker-note results

On 2026-12-03, the signed build retained text typed in two steps on a new line in
the classroom deck. After applying **Bold** in the notes toolbar, **Save As**
created a separate PPTX. Switching back to the original and reopening the
saved copy showed the existing note and the new line.

A second, unsaved line appeared in the app's recovery snapshot. The test
force-quit the packaged process after verifying the snapshot on disk. On
relaunch, **Restore** showed both added lines in the Notes pane, and **Save As**
wrote a new copy. All three PPTX files contained the expected native notes
paragraphs, kept the first addition explicitly bold, and preserved all 20
slide XML parts byte-for-byte. The original fixture checksum was unchanged.

| Test file | SHA-256 |
| --- | --- |
| Saved speaker-note edit | `fa765365be0e156c1c5599b8a218d058ea169c3dbd0e2a1a2f165bb405cea710` |
| Recovery snapshot captured before forced quit | `96117b3d4806a884f2d9ddf9e0f7666f69b716ac5539c689ecdee9bb74b70230` |
| Saved copy after Restore | `ed06b8c5f93a2fa9bdc591e0fcdc91993bf3d067f1c7608e139bc6baa167974e` |

### Packaged recovery prompt results

On 2026-12-03, the same signed bundle wrote a recovery snapshot containing a
new unsaved note in a disposable copy of the classroom deck. After a forced
quit, the next launch offered **Restore**, and restoring opened the deck with
the expected edit.

- Cancelling **Save As** left the deck dirty and the recovery snapshot
  byte-for-byte unchanged.
- Saving to a disposable HFS+ volume with zero free bytes reported **No space
  left on device (OS error 28)**. The deck stayed dirty, the snapshot checksum
  matched, and the failed destination contained no PPTX or staging file.
- Saving to a writable directory produced a valid PPTX and removed the exact
  snapshot. The saved deck retained the recovered note, the earlier bold note,
  and all 20 slide XML parts. The source deck checksum was unchanged.
- **Quit** ended the saved session. A new process opened directly to the
  untitled editor with no recovery prompt. The saved PPTX reopened with the
  recovered note, and the recovery directory remained empty.

| Test file | SHA-256 |
| --- | --- |
| Source deck before and after the retest | `fa765365be0e156c1c5599b8a218d058ea169c3dbd0e2a1a2f165bb405cea710` |
| Recovery snapshot preserved through cancel and failed save | `f472a98ce652f5a1b9ac10a6f45251ad74b93a1d8a9060bba15be9d0b9f9d6e2` |
| PPTX saved after Restore | `97a0bdf7d4f0457da349e5009822a7b713e5c53dc8b0a5330ffb034c58f65ad2` |

Interrupted replacement, the LR-08 timing target on both device profiles, and
packaged tests on other platforms remain open.
