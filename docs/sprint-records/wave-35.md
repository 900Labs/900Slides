# Wave 35 rich text in table cells

The local 0.4 development build on 2026-12-27 includes Waves 24 through 35.
Local HEAD and GitHub master matched at `5e358f12` before the work. The
package includes local changes beyond that revision.

## Editing and preservation

The [previous Office checks](wave-34.md#office-round-trips) verified cell
values. The PPTX importer still discarded formatting and the writer emitted
a single plain run when rebuilding an edited table. Saving without edits
could hide the problem because 900Slides copies untouched slide parts.

Table cells now carry the same paragraphs and text runs as text boxes.
Select characters in a cell and use the toolbar or **Text** inspector.
The native text area uses uniform typography while focused. Press **Esc**
or move focus out of the cell to see the individual styles. Presenter and
the audience view use the same formatted preview.

The plain string stays synchronized for older snapshots, search and
version previews. Undo and redo restore the text and styles together.
Supported PPTX content includes multiple paragraphs, alignment, lists,
font family, point size, RGB color, emphasis, strikethrough, super/subscript
and external hyperlinks. A monospace font alone no longer turns a cell
into inline code. The writer stores explicit inline code as native app
metadata. Other readers can discard that metadata.

ODP uses paragraph and span styles. The conversion warnings cover
limitations such as indentation, code styling and table headers.
The PPTX reader warns when it encounters unsupported formatting such as
custom list markers, inherited default run properties or theme colors.
Table styles, merged-cell layout and resizing controls remain outside
the scope of this change.

## Regression coverage

The [synthetic test deck](../../crates/slides-fixtures/fixtures/wave-35-table.pptx)
is a copy of the three-slide [Wave 32 workload](wave-32.md#shared-test-deck)
with separate master themes, a taller second row and three styled cells.
Its SHA-256 is
`4e0ffb52d6592c51f88bdac2b08d8bbf26366a2d562723f249c2767f007666c2`.
The original Wave 32 regression input is unchanged.

| Cell on slide 2 | What to check |
| --- | --- |
| Row 2, column 1 | Centered red bold `Rate ` in 11 pt Inter followed by blue italic underlined `42` in 12 pt Source Serif 4 |
| Row 2, column 2 | Right-aligned green bold `Café` above left-aligned purple italic `Δ 2` in 9.5 pt JetBrains Mono |
| Row 3, column 1 | Strikethrough on `Old ` followed by bold green `new` |

Tests exercise the plain and rich edit commands, snapshot compatibility,
Unicode replacements, selection after undo, Presenter snapshots, PPTX
and ODP rewrites, neighboring cells, links, whitespace and empty paragraphs.
Rendering checks cover styled SVG and visible raster text, including two
9 pt lines in a short row and automatic-size text in a 15 pt row.

Independent review identified lost cell focus during history changes,
missing warnings for custom bullets and numbering, and oversized text
in short rows. The fixes retain the cell selection when the grid still
matches, flag unsupported list settings and use an 11 pt table default
for rich text without an explicit size.

## Packaged macOS verification

The first packaged run showed that Presenter cropped the fifth column
and hid the speaker panel at 1100 × 700. The exported 2560 × 1440 PNG
showed all five columns, ten rows and the expected mixed styles. The PNG
export reported a fallback from Liberation Sans to Source Serif 4.

Presenter now fits the slide into the space beside the speaker panel.
The audience view also fits its own stage. Two regression tests exercise
the default Presenter dimensions and a portrait slide in the audience
view. The first retest exposed a second issue. The editor's global text
color left speaker notes almost invisible on their dark panel. Presenter
now sets its own text and background colors.

The final packaged retest used the PowerPoint return after the additional
edit described below. The default 1100 × 700 Presenter window showed all
50 cells, the full lesson 049 note in white on dark gray, the next-slide
preview and the controls. The separate audience display was not visually
tested on a second monitor.

`./scripts/verify-local.sh` passed **597 tests** across the 11-crate
workspace (464), frontend (88), standalone desktop Rust crate (44) and
fixture generator (1). Formatting, strict Clippy, Svelte checks, the
production frontend build and the privacy check passed. The native
development app launched with `npm run tauri:dev --prefix apps/desktop`.

`npm run tauri:build --prefix apps/desktop -- --bundles app` produced an
ad-hoc-signed macOS app. The running package path was checked. Strict
deep signature verification and the 16 MiB executable limit in
`scripts/verify-wave22.sh` passed. The final executable was 16,167,280
bytes with SHA-256
`f88613bc4c9edb105f68faf47f47b0a947092eee4f7933c1baf911b9221d13b5`.

## Office round trips

On arm64 macOS 27.3 (26C62), the packaged editor opened a disposable
copy of the test deck. On slide 2, the tester appended `!` to `42`,
undid and redid the change, then selected just `Week` in the third
header and pressed **Cmd+I**. Both history actions kept focus in the
edited cell. Save As produced a new PPTX. This forced a rewrite of the
table and left the regression input untouched.

For comparison, the same version of Impress opened the source deck and
saved it as PPTX before any 900Slides edits. It replaced Liberation Sans
with Arial in 47 cells, including the header. Each Impress path below
repeated this substitution. The three original mixed-style cells kept
their specified fonts.

| Path | Result against the expected edits |
| --- | --- |
| Packaged 900Slides → PPTX | 50 cells matched, including the new italic range and the underlined exclamation mark |
| PPTX → PowerPoint for Mac 16.118.1 → PPTX | 50 cells matched, three slides with notes, no repair prompt |
| PPTX → headless LibreOfficeDev Impress 26.8.0.0.alpha0 → PPTX | All 50 matched after accounting for the 47 font substitutions |
| Packaged 900Slides → ODP → the same Impress → PPTX | Same result as the Impress PPTX path |

The comparison checked each character's text, bold, italic, underline,
strikethrough, font, point size and RGB color, plus paragraph boundaries
and alignment. It followed package relationships to check slide order,
titles, the matching speaker note on each slide, separate notes and slide
themes, the image checksum, chart values 12, 18 and 24, and internal
relationship targets. The ODP export warned about header and rotation
conversion. These checks cover selected content and formatting on one
fixture. They do not establish pixel-level equivalence or support for
every Office version.

### Returning to the packaged editor

The first package produced the PNG and ODP above. The package with
corrected stage sizing repeated the PPTX edits. The two native PPTX files
had identical slide parts. The final package with the contrast fix
reopened the PowerPoint and Impress PPTX returns and the PPTX that
Impress made from the ODP. Each exposed 50 editable cells. In the first
amount, moving the caret from the end to the start changed the inspector
from underlined italic 12 pt Source Serif 4 to bold 11 pt Inter.

On each direct PPTX return, the tester changed the bottom-right cell from
`55` to `56` and saved another copy. All 50 cells matched their respective
Office input with that one change. PowerPoint and Impress each opened
and saved the final app's rewrite of the PowerPoint return once more.
PowerPoint again matched all cells without repair. Impress repeated only
the 47 font substitutions among the checked character styles.

The direct Impress PPTX return triggered a slide 2 warning about
unsupported formatting. Impress had added explicit 100% line spacing
and a tab stop at zero to all 51 paragraphs. The line spacing triggers
the warning. Rewriting the table omits those settings. The PowerPoint
and ODP-derived returns did not trigger that warning.

Broader Office layouts, versions and platforms remain open under
[LR-09](../LOW_RESOURCE_REQUIREMENTS.md). This run did not qualify
Windows, Linux, low-memory devices, live VoiceOver or notarization.
