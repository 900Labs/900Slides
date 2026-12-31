# Wave 36 table paragraph spacing and tab stops

The local 0.4 development build on 2026-12-27 includes Waves 24 through 36.
Local HEAD and GitHub master matched at `5e358f12` before this work.

## Reproduction

The [Wave 35 Impress return](wave-35.md#returning-to-the-packaged-editor)
contained 51 paragraphs in 50 cells. Each had explicit 100% line
spacing and a left tab stop at zero. Changing the bottom-right value
from `55` to `56` in the previous package removed both properties from
all 51 paragraphs on save. The character styles still matched, so a
text-only comparison missed the loss.

The first Wave 36 macOS package opened the same Impress file without
the old warning. The inspector showed 100% and a left stop at 0 pt.
After the identical `55` to `56` edit and Save As, all 51 paragraphs
retained both settings. All 50 cells matched the expected text and
character styles. A subsequent preview change removed incidental
whitespace between styled tab fields.

## Editing and preservation

Click a cell and open **Text**. Line spacing and the gaps before and
after a paragraph accept points and percentages. Clear a value to return
to Auto. The default tab interval and individual stop positions use
points. A stop can align the following text to its left edge, center,
right edge or decimal separator. **Insert tab** places a tab at the
selection. **Tab** continues to navigate. Press **Esc** to preview the
formatted cell. While typing, the native editor shows a single text
style and a repeating tab interval.

The shared paragraph model retains the original spacing units and
distinguishes inherited properties from explicit zeros and cleared
tab lists. Older snapshots load without the new fields. Native PPTX
uses DrawingML paragraph properties. Unsupported inherited list
settings and malformed spacing or tab values still generate warnings.

ODP uses paragraph styles and `text:tab`. Line spacing can use either
unit. Use points for the gaps before and after a paragraph when
exchanging ODP files. The app warns when it omits line-relative gaps
because ODP percentage margins use a different reference.

## Regression deck

The [Wave 36 fixture](../../crates/slides-fixtures/fixtures/wave-36-table.pptx)
extends the [Wave 35 table](wave-35.md#regression-coverage) without
changing the original file. Its SHA-256 is
`25e314af0db44c6a479a50d1ec7049fb9676cbbc6f255858ab3ca12ba710058b`.

| Slide 2 cell | Check |
| --- | --- |
| Row 1, column 1 | 100% line spacing and a left tab stop at zero |
| Row 2, column 2 | Two paragraphs with 12 pt and 120% line spacing, fixed and relative gaps, and an explicit zero |
| Row 2, column 3 | A and 12.5 separated by a tab, 115% line spacing, 2 pt before, 3 pt after, an 18 pt interval and a 44 pt decimal stop |
| Row 2, columns 4 and 5 | Center and right stops at 42 pt and 58 pt |
| Row 3, column 2 | Two left stops at 22 pt and 52 pt |

Tests exercise the model, legacy snapshots, the desktop command and
history, native PPTX and ODP rewrites, the inspector, styled tab fields
and SVG, PNG and PDF positioning. Independent review identified focus
loss after inserting a tab, alignment and wrapping problems in tabbed
lines, and excess vertical movement in a second paragraph with large
line spacing. The fixes restore the caret, position a tabbed line as a
unit, allow long trailing fields to wrap and compute baselines from
adjacent line boxes. Very long tabbed fields can still break at different
words in the webview and raster output.

## Packaged macOS verification

`./scripts/verify-local.sh` passed **618 tests** across the 11-crate
workspace (478), frontend (94), standalone desktop Rust crate (45) and
fixture generator (1). Formatting, strict Clippy, Svelte diagnostics, the
production frontend build and the privacy check passed. The native
development app launched with `npm run tauri:dev --prefix apps/desktop`.

The package command was
`npm run tauri:build --prefix apps/desktop -- --bundles app` on
arm64 macOS 27.3 (26C62). Strict deep signature verification and the
16 MiB executable limit in `scripts/verify-wave22.sh` passed. The two
ad-hoc-signed executables used in the final checks were 16,216,624 bytes
each. Neither was notarized.

| Executable | SHA-256 |
| --- | --- |
| Corrected PPTX writer, used to create the edited Office input | `b5b362fa9130798601e2dda41077c3d632d67a0f1a12cef927071f7b869286cd` |
| Final build with shorter inspector values, used for the edited returns | `e6a377b55ffad22992ac13ee00eef366a4e45824eaa444e76bf7155b237ba2dd` |

On the custom deck, the inspector showed all five original settings
for row 2, column 3. Changing line spacing to `125%` and the decimal
stop to `48` left the 18 pt interval and both paragraph gaps intact.
Undo returned the stop to 44 pt and redo restored 48 pt while retaining
the 125% line spacing. In another cell **Insert tab** followed by
typing `Z` produced `55`, a literal tab and `Z` without refocusing.
Two undos restored `55` before Save As. Presenter and the 2560 × 1440
PNG showed all five columns, both paragraphs and the aligned tab fields.
The PNG export reported the Liberation Sans fallback to Source Serif 4.

## Office round trips

The control runs opened the original fixture in PowerPoint for Mac
16.118.1 and headless LibreOfficeDev Impress 26.8.0.0.alpha0 before any
900Slides edits. PowerPoint kept all 51 paragraph layouts and the text
and styles in all 50 cells. Impress made implicit line spacing explicit,
rounded point values and tab positions, converted the 15% gap before
the second paragraph to 1.42 pt and omitted its zero gap after. As in
Wave 35, Impress replaced Liberation Sans with Arial in 47 cells.

The comparison follows slide relationships, since Office may renumber
parts. It checks each paragraph's spacing units and values, default
interval and ordered tab positions and alignments. It separately compares
the characters, including literal tabs, emphasis, font, point size, RGB
color and paragraph alignment. It also checks slide order, titles,
matching notes, distinct master themes, the image checksum, the three
chart values and internal relationship targets.

### Isolating the Impress tab reset

The first native PPTX with the 125% and 48 pt edits matched the expected
file in 900Slides and PowerPoint. Impress replaced custom stops with a
left stop at zero. To control for rounding, a separate copy of the
original fixture received only the two expected XML value changes.
Impress opened that copy and saved it as PPTX. This was the reference
for the following comparisons.

| Change to the packaged PPTX before the Impress save | Paragraph layouts matching the reference |
| --- | --- |
| None | 1 of 51 |
| Remove only zero left margins | 1 of 51 |
| Omit only the explicit left alignment | 1 of 51 |
| Remove only the no-bullet element | 1 of 51 |
| Remove only the zero first-line indent | 51 of 51 |

The writer now omits `indent="0"` on non-list table paragraphs. The
regression checks the actual XML after an edit, since 900Slides could
read its own output successfully before the fix. Separate checks cover
hanging indents in lists and the explicit zero written for other text
bodies. Independent review confirmed the change is limited to tables.

### Rebuilt package results

The corrected package repeated the 125% spacing and 48 pt decimal-stop
edits on a fresh copy. Both Office apps opened and saved that PPTX.
PowerPoint showed three slides with notes without a repair prompt.
The final package reopened each return with 50 editable cells and no
spacing warning. The inspector displayed 48 pt for PowerPoint and
47.99055 pt for Impress. The underlying positions remained 609,600
and 609,480 EMU respectively. Five decimal places in the inspector
retain enough precision to recover the original whole EMU value.

| File compared | Reference | Paragraph layouts | Cell text and styles |
| --- | --- | --- | --- |
| Corrected 900Slides save | Original plus the two edits | 51/51 | 50/50 |
| PowerPoint return | Corrected 900Slides save | 51/51 | 50/50 |
| Impress return | Independently edited control saved by Impress | 51/51 | 50/50 |
| PowerPoint return edited in the final package | PowerPoint return with 55 changed to 56 | 51/51 | 50/50 |
| Impress return edited in the final package | Impress return with 55 changed to 56 | 51/51 | 50/50 |
| Original Wave 35 return edited in the final package | Original return with 55 changed to 56 | 51/51 | 50/50 |

PowerPoint and Impress each opened and saved the final package's
rewrite of the PowerPoint return once more. Both matched all 51 layouts
and all 50 cells against their respective expectations. The fixture
uses non-list paragraphs. Tabbed lists, inherited styles, very long
fields and other Office versions need broader checks under
[LR-09](../LOW_RESOURCE_REQUIREMENTS.md). This run covers macOS only.

### ODP conversion

The packaged ODP contained five literal tab elements, the 18 pt interval,
all six custom stops including the left stop at zero, and 125% line
spacing. The export warning identified the omitted 15% paragraph gap.
Impress converted that ODP to PPTX and the package reopened all 50 cells.
The converted file retained the explicit stops with the same position
rounding and omitted the 18 pt default interval. The inspector showed
125% and a decimal stop at approximately 47.99 pt.
