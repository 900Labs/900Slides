# Wave 24: packaged macOS file safety and preview verification

Tested 2026-12-02 on a development Mac running macOS 27.2 (26B123), arm64.
The tested application source was `5e358f12a22dd2a23cf4891ede9c64d9c1ed3ce5`.
Wave 24 records qualification evidence. The application behavior below is
unchanged from that revision.

## Package and workloads

The fresh ad-hoc-signed `.app` was built with
`APPLE_SIGNING_IDENTITY=- npm run tauri:build --prefix apps/desktop -- --bundles app`.
`codesign --verify --deep --strict` passed. The bundled arm64 executable was
**13,013,280 bytes**, under the 16 MiB executable limit checked by
`scripts/verify-wave22.sh`.

| File | SHA-256 |
| --- | --- |
| `Contents/MacOS/slides-desktop` | `6e3bc849704492462afbc948529c5642bf8f62ef7c6a345ab3eef5cb97aacd30` |
| Generated classroom PPTX, 20 slides | `5372c32a9f84b27622cb16044e57d802387b41fd02b1563f378111a14c6ce5d0` |
| Generated standard PPTX, 50 slides | `40b31eda17feb97d0e6f34513dc0a9fc48fb94941eb4b602882d5688c6a0d52e` |

The fixtures came from `scripts/generate-perf-fixtures.py` with the `classroom`
and `standard` workloads. Both use synthetic PNGs. The tests used disposable
copies, a write-denied directory, and a separate 16 MiB HFS+ disk image.

## Packaged test results

| Check | Result | Observed evidence |
| --- | --- | --- |
| Forced quit and restore | Partial pass | Edited the title and first table cell on slide 49 of the standard deck. The recovery file containing both exact markers was observed in **1.60 s** from the start of final table input, polling at 25 ms. Sent `SIGKILL` at **1.62 s**. Relaunched, chose Restore, and verified both markers in the editor and an intact Save As copy. The original PPTX passed a SHA-256 comparison. |
| Rich-text speaker notes | Failed before recovery | After choosing **Use rich-text notes**, typing into the focused notes field left the visible content unchanged on the standard and classroom decks. The recovery copy lacked the standard-deck marker. A normal Save As of the classroom probe retained its original note and lacked the typed marker. This leaves note-edit recovery unqualified. |
| Recovery snapshot retirement | Failed | After successfully saving the restored copy and quitting cleanly, a subsequent launch offered the same recovery snapshot again. The remaining snapshot matched the one captured before Restore. |
| Save with directory write denied | Passed on this setup | A save to the opened copy in a mode-`0555` directory reported permission denied (OS error 13). The original checksum matched, the document stayed dirty, and the intended change appeared in a valid recovery copy. After restoring directory write permission, Save retried successfully to the same path. The resulting PPTX contained the edit. |
| Save with zero free bytes | Passed on this setup | Save on an isolated HFS+ disk image with zero free bytes reported no space left on device (OS error 28). The original checksum matched, the document stayed dirty, and the intended change appeared in a valid recovery copy. After freeing space, Save retried successfully to the same path. The resulting PPTX contained the edit. |
| Classroom slide 1 thumbnail | Historical omission did not reproduce | On the first open from the blank editor and the subsequent open after switching decks, slide 1 showed its image in both the thumbnail and the canvas. Slide 3's thumbnail also showed its image. The [Wave 23 observation](wave-23.md#packaged-macos-smoke-results) remains open for other configurations or reproduction conditions. |
| Sample PNG and PDF export | Failed | The editor displayed the title, body and image on classroom slide 1. Its exported `2560×1440` PNG was entirely white. The 20-page PDF opened successfully, and its rendered first page lacked visible slide content. |

Both failed writes left zero save staging files in their destination directories.
The failed-save cases were checked separately from interruption during file replacement.

## Automated and development checks

`scripts/verify-local.sh` passed, including 405 workspace tests, 25 standalone
desktop Rust tests, 56 frontend unit tests, the production frontend build, the
desktop typecheck, and the public-release privacy gate. The native development
app also launched using `npm run tauri:dev --prefix apps/desktop`.

## Open qualification

- Repair PNG and PDF export and verify rendered text and image content in both
  formats.
- Repair rich notes input and verify exact notes in save, reopen, and force-quit
  recovery. Verify that a successfully saved recovery copy retires its snapshot.
- Run the remaining save-boundary and recovery cases on the target hardware
  profiles, including interruption during replacement.
- Verify clean offline installation and target-device usability separately.
  The macOS run used a locally built package on one development host.
