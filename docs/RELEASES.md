# Building and qualifying releases

The source is on the 0.4 development track. The release workflow runs on `v*`
tags and manual dispatch. It uploads Actions artifacts; it does not automatically
publish GitHub Release assets. See successful runs in the
[release workflow](https://github.com/900Labs/900Slides/actions/workflows/release.yml).

## Artifact configuration

| Platform | Artifact | Package command |
| --- | --- | --- |
| macOS | `900Slides-macos`, ad-hoc signed `.app` | `npm run tauri:build --prefix apps/desktop -- --bundles app` |
| Linux | `900Slides-linux-deb`, `900Slides-linux-appimage` | `npm run tauri:build --prefix apps/desktop -- --bundles deb,appimage` |
| Windows | `900Slides-windows-offline`, NSIS `.exe` | `npm run tauri:build --prefix apps/desktop -- --bundles nsis` |

Platform-specific Tauri configuration selects the same bundle targets for a
plain `npm run tauri:build --prefix apps/desktop` invocation.

Build on the target platform after installing Rust 1.92.0, a supported Node.js
version (see README), the Tauri prerequisites, and npm dependencies. End users
installing a qualified package do not need these development tools.

Linux packages are built on Ubuntu 22.04 to reduce accidental glibc requirements.
This is a build baseline, not confirmation that every Linux distribution works.
Windows embeds the offline WebView2 installer; the build needs network access
to obtain it, while installation is intended to work without network access.
This runtime adds substantial size. The configuration follows
[Tauri's installer guidance](https://v2.tauri.app/distribute/windows-installer/).

The `.app` is ad-hoc signed and is not notarized. Use macOS's documented
[Open Anyway flow](https://support.apple.com/en-us/102445) only for a build whose
origin you have verified. The Windows installer is not code signed; installer
warnings and standard-user behavior need clean-machine validation.

For Linux, a `.deb` may need additional installed system packages; download them
in advance for offline use. An AppImage may require FUSE or its documented
extract-and-run option. See [Tauri AppImage guidance](https://v2.tauri.app/distribute/appimage/).

## Required release evidence

1. Run `./scripts/verify-local.sh` and the native development smoke test in
   `AGENTS.md`. CI also builds the production desktop protocol on all platforms.
2. Build fresh platform packages. Missing artifacts fail the release jobs.
3. Run `./scripts/verify-wave22.sh` on the packaged executable. Its 16 MiB budget
   covers executable bytes, not RAM, webviews, downloads or total installation.
4. Record artifact checksums and sizes, supported OS/runtime/architecture,
   clean installation, offline first run and recovery results.
5. Qualify the device/workload checks in
   [LOW_RESOURCE_REQUIREMENTS.md](LOW_RESOURCE_REQUIREMENTS.md). Keep automated
   tests, local smoke tests and target-device qualification separate.

The [Wave 24 sprint record](sprint-records/wave-24.md) records packaged macOS
results for forced-quit recovery, failed saves, and thumbnails.
[Wave 25](sprint-records/wave-25.md) fixed blank PNG and PDF output and verified
visible text and images in both packaged exports. [Wave 26](sprint-records/wave-26.md)
verified body text wrapping in the packaged PNG and the 20-page classroom PDF.
[Wave 27](sprint-records/wave-27.md) fixed rich-note editing and recovery
snapshot retirement. The macOS package passed the notes save, reopen, and
forced-quit recovery checks. Cancelled and failed saves preserved the snapshot,
and saving the restored deck cleared the prompt on the next clean launch.
[Wave 28](sprint-records/wave-28.md) added slide duplication and image alt text
with automated PPTX round-trip coverage and a native macOS development launch.
[Wave 29](sprint-records/wave-29.md) verified mixed-style editing through PPTX
save and reopen, presentation, and PNG and PDF export on packaged macOS.
[Wave 30](sprint-records/wave-30.md) records the desktop ODP workflows, native
PPTX layout and notes fixes, and the PowerPoint and Impress test matrix.
[Wave 31](sprint-records/wave-31.md) records the macOS keyboard and screen-reader
audit, the fixes it prompted, and the accessibility checks still open.
[Wave 32](sprint-records/wave-32.md) records the macOS canvas accessibility
fixes and the shared fixture for the pending Windows and Linux walkthroughs.
[Wave 33](sprint-records/wave-33.md) covers the Text inspector, presentation
and export checks, and saving a separate copy after an external PPTX change.
[Wave 34](sprint-records/wave-34.md#office-round-trips) fixed the
[Wave 33 repair prompt](sprint-records/wave-33.md#office-checks) by
separating shared slide and notes themes on save. PowerPoint 16.118.1
and headless LibreOfficeDev Impress 26.8.0.0.alpha0 each opened and saved
four packaged macOS outputs. All eight copies reopened in 900Slides.
Use **Save As** in the updated app to correct an affected deck while
keeping the original.
[Wave 35](sprint-records/wave-35.md#office-round-trips) checked a table
with mixed styles after editing two cells in the packaged macOS app.
PowerPoint preserved the tested text and styles in all 50 cells.
Impress kept the three original mixed-style cells and replaced Liberation
Sans with Arial elsewhere, as it did with the untouched test deck.
[Wave 36](sprint-records/wave-36.md#office-round-trips) tested edited
paragraph spacing and tab stops on packaged macOS. PowerPoint preserved
the 51 paragraph layouts. Impress matched its own control after a fix
for tab stops resetting to zero. Impress still rounds distances and
converts some relative spacing to points.
[Wave 37](sprint-records/wave-37.md#libreoffice-round-trips) verified
the ODP export on packaged macOS. Reopening the Impress ODP restored
the 15% and 25% paragraph gaps. Its PPTX contained the corresponding
point margins. Both preserved the 18 pt and 36 pt tab intervals.
The table rendered without the unwanted green fill. Default gridlines
differed between the ODP and native PPTX controls.
Live VoiceOver speech and cursor traversal remain open under LR-11.
Clean Windows and Linux installations and the 2 GB/4 GB device profiles still
require evidence on their target setups.
