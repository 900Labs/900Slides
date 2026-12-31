# Wave 34 PowerPoint repair prompt on decks with notes

The local 0.4 development build on 2026-12-27 includes Waves 24 through 34.
GitHub master and local HEAD matched at `5e358f12` before this work. The
build includes local changes beyond that revision.

## Reproduction

PowerPoint for Mac 16.118.1 asked to repair the
[original Wave 32 deck](../../crates/slides-fixtures/fixtures/wave-32-accessibility.pptx)
and [two edited copies](wave-33.md#office-checks). The original is the regression
input. Its SHA-256 remains
`0d53761bd38022d2fc0873110b2269c2e512ee96cb8a8170399cb1800a7d1e19`.
All tests used disposable copies. Every repair request was cancelled.

| Input | Notes master theme | PowerPoint result |
| --- | --- | --- |
| Original | Same part as the slide master | Requested repair |
| Separate copy of the theme with its own content type entry | `../theme/theme2.xml` | Opened three slides, each with notes |
| Same two theme parts, with only the notes master target changed back | `../theme/theme1.xml` | Requested repair |

The last two archives had the same entries. The only differing part was
`ppt/notesMasters/_rels/notesMaster1.xml.rels`. The slide master, chart,
presentation, slides, notes and both theme files were identical between
them. The chart and notes text needed no changes.

## Save behavior

Open an affected PPTX in 900Slides and choose **Save As** to keep the
original. No manual edit is needed. **Save** applies the same correction
to the active file. Opening a deck by itself leaves the file alone.

The [native writer](../../crates/slides-pptx/src/save.rs) now checks
[existing master relationships](../../crates/slides-pptx/src/notes.rs)
on every save. When both masters resolve to the same internal theme, it
copies that theme beside the original, registers its content type and
changes the notes master's target. Copying any theme relationships to
the same directory preserves relative references to images and other
dependencies. Separate themes stay separate on later saves. The fix is
specific to F-007. Other causes of damaged or unreadable files remain
outside its scope.

The [fixture generator](../../scripts/generate-perf-fixtures.py) now
creates separate theme parts with identical content. It validates both
references and content types. PowerPoint opened a fresh 50-slide standard
workload without a repair prompt.

## Regression coverage

The [native tests](../../crates/slides-pptx/src/tests.rs) exercise a clean
first save and repeat save, a rich notes edit during the split, alternative
paths and occupied filenames, theme dependencies, and independent,
missing, external or malformed notes relationships. They compare package
entries and verify the reloaded slides and theme.

The [generator test](../../scripts/test_generate_perf_fixtures.py) validates
a classroom deck and then changes only the notes target to reproduce the
defect. The validator rejects it. Run the test with
`python3 -B scripts/test_generate_perf_fixtures.py` or as part of
`./scripts/verify-local.sh`.

## Packaged macOS verification

The local gate passed **576 tests** across the 11-crate Rust workspace
(451), frontend (83), standalone desktop Rust crate (41) and fixture
generator (1). Formatting, strict Clippy, Svelte checks, the production
frontend build and the privacy check passed. The native development
app launched with `npm run tauri:dev --prefix apps/desktop`.

On arm64 macOS 27.3 (26C62), the command
`npm run tauri:build --prefix apps/desktop -- --bundles app` produced an
ad-hoc-signed application. Strict deep signature verification and the
16 MiB limit in `scripts/verify-wave22.sh` passed. The running packaged
executable matched the build at 16,150,784 bytes with SHA-256
`9c10b14afaac016b3ff90b154490688872b72d09fde014a7849203abb04e284b`.

## Office round trips

Each row started with a disposable copy. The packaged app saved a PPTX.
PowerPoint for Mac 16.118.1 and headless LibreOfficeDev Impress
26.8.0.0.alpha0 each opened that PPTX independently and saved a separate
PPTX. PowerPoint showed all three slides with notes and never requested
repair on the four outputs. The packaged app reopened all eight returned
files.

| Source | Action in 900Slides | PowerPoint | Impress |
| --- | --- | --- | --- |
| Wave 32 original | Save As without edits | Passed | Passed |
| Wave 32 original | Append ` verified` to the first title, then Save As | Passed | Passed |
| First affected Wave 33 copy with the title ending in `local` | Save | Passed | Passed |
| Second affected Wave 33 copy with the code block on slide 3 | Save | Passed | Passed |

For the no-edit Save As, every slide, notes page, master, chart, image
and original theme matched the source byte-for-byte. The changed entries
were the notes master relationships, the content types and the package
relationships. The two additions were the duplicate theme and the usual
900Slides manifest. With the title edit, only slide 1 also changed.

Relationship-based comparisons of each returned file against its native
input verified slide order, titles and body text, all three notes bodies,
the mosaic PNG and description, the 10 × 5 table values and the column
chart series, categories and values. All internal targets resolved.
These comparisons followed slide IDs because Office can renumber parts.

For both files with the new title, Presenter showed notes for lessons
001, 049 and 050 in order. The editor exposed the same 50 editable cells
in both files. The chart editor showed “Invented lesson counts” with
Prepare 12, Practice 18 and Share 24.

Some imports still warn that rich table cell text is reduced to plain
text. The checks cover cell values, not full cell styling or pixel-level
layout fidelity. Wider Office versions and decks remain open under
[LR-09](../LOW_RESOURCE_REQUIREMENTS.md). This run did not qualify Windows,
Linux, low-memory hardware, VoiceOver speech or macOS notarization.
