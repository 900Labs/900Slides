# Wave 37 ODP table paragraph spacing and default tabs

The local 0.4 development build on 2026-12-27 includes Waves 24 through 37.
Local HEAD and GitHub master matched at `5e358f12` before this work.

## Reproduction and fix

The [Wave 36 ODP](wave-36.md#odp-conversion) omitted the 15% gap
above the second paragraph in row 2, column 2. The ODP contained
an 18 pt interval in the next cell, but Impress dropped it when
saving as PPTX. A fresh conversion reproduced both losses.

For table paragraphs the exporter now calculates point margins from
the largest effective run size, as the preview does. An ordinary
unsized run uses 11 pt. A 15% gap on 9.5 pt text gives 1.425 pt,
written as 1.43 pt. ODP percentage margins have a different reference
size, so the exporter writes a fixed gap for other readers. The export
dialog explains this conversion. Percentage line heights stay percentages.

The paragraph style also records the original percentage and the
exported margin in a 900Slides XML namespace. On import, 900Slides
restores the percentage only when the margin matches the exported
value or its equivalent rounded to 0.01 mm by Impress. Changing
the margin to a different value takes priority. Removing the metadata
leaves ordinary point margins.

The exporter writes the default interval to both
`style:tab-stop-distance` and `loext:tab-stop-distance`.
An Impress control with an otherwise plain left-aligned paragraph
kept the interval in ODP but still omitted it from PPTX. Explicit
`fo:line-height="normal"` for Auto fixed that case. The exporter
does not generate custom stops. When Impress writes zero for an
unset extension interval alongside custom stops, the importer
keeps those stops without reporting an invalid interval.

## Regression coverage

The [generated deck](../../crates/slides-fixtures/fixtures/wave-37-table.pptx)
extends the [Wave 36 fixture](wave-36.md#regression-deck) with two changes
on slide 2. Its SHA-256 is
`9932ab46116127295c9c0aa5d11a2d33b5b608d966792bbeadef90ea9dc3e7f8`.

- Row 2, column 3 has a 20% gap after the paragraph, 115% line spacing,
  an 18 pt interval and a decimal stop at 44 pt.
- Row 3, column 3 has A, B and C separated by two tabs. Its 36 pt
  interval has no custom stops and the line spacing is Auto.

The desktop test exports this file, reopens the ODP, saves a new
PPTX and checks the rich text of every cell at both stages. It checks
that the original bytes stay unchanged. Reader and writer tests cover
mixed fonts, empty paragraphs, explicit zero, changed and missing
margins, namespace aliases, Impress rounding, repeated tabs and custom
stops. Independent review identified a 0% line height that could
also lose a valid interval. The tests now cover the Auto fallback
when this unsupported height is omitted.

## Visual control

Impress rendered a bright green background behind the table in the
Wave 36 ODP and the first Wave 37 export. The native PPTX control
had no green background. Adding only `fo:background-color="transparent"`
to unfilled cells removed the green. The final exporter uses this
property for unfilled cells, shares one style for plain cells and
keeps explicit colors and borders. A regression checks both the
style references and the imported result.

In a narrow cell the third field wrapped onto a second line with
the 36 pt interval, as in the native PPTX control. Changing the
interval to 18 pt in a separate control placed all three fields
on one line, 18 pt apart. With the preceding paragraph's after-gap
set to zero, changing the next paragraph's before-gap from zero
to 7.60 pt moved its text down 7.597 pt in Impress's PDF output.
A smaller before-gap can be masked by a larger preceding after-gap.

## Packaged macOS verification

`./scripts/verify-local.sh` passed **622 tests** on the final source.
There were 481 workspace, 94 frontend, 46 standalone desktop Rust and
one fixture generator test. Formatting, strict Clippy, Svelte diagnostics,
the production frontend build and the privacy check passed.
The native smoke test launched with `npm run tauri:dev --prefix apps/desktop`.

The package was built on arm64 macOS 27.3 (26C62) with
`npm run tauri:build --prefix apps/desktop -- --bundles app`.
The final executable was 16,216,640 bytes with SHA-256
`f2aefa5b54080af25ead855ae4ccdccdaf06ab2691a9b2c679cdd808c08248ca`.
It passed strict deep signature verification and the 16 MiB limit in
`scripts/verify-wave22.sh`. The app was signed locally and has no
notarization. The running process path was checked against the tested
bundle.

## LibreOffice round trips

In the final packaged app, the **Text** inspector showed 15% before the
second paragraph of row 2, column 2. In the next cell, **Space after**
was changed from 20% to 25%. The app saved a new PPTX and exported an
ODP after showing the fixed-margin warning. The original fixture was
unchanged. A separate PPTX control received just the same percentage
edit in its XML.

LibreOfficeDev Impress 26.8.0.0.alpha0 ran headless with an isolated
profile on the same Mac. It opened the exported file, saved separate
ODP and PPTX copies, then converted its saved ODP to PPTX again.
The package reopened the direct ODP and both Impress returns. Each
had 50 editable cells. In each, changing the bottom-right value from
`55` to `56` forced a table rewrite before Save As. The package also
exported the edited Impress ODP return again for another Impress save.

| Inspector setting | Direct ODP | Impress ODP | Impress PPTX |
| --- | --- | --- | --- |
| Before the second paragraph | 15% | 15% | 1.42 pt |
| After the decimal field | 25% | 25% | 2.75 pt |
| Default interval with a decimal stop | 18 pt | 18 pt | 18 pt |
| Decimal stop | 44 pt | 43.9937 pt | 43.9937 pt |
| Default interval without custom stops | 36 pt | 36 pt | 36 pt |
| Line height on that repeating-tab row | Auto | 100% | 100% |

The ODP before and after the Impress save contained seven literal tabs
and six custom stops. Impress retained the two percentage markers and
wrote 0.05 cm and 0.097 cm for the margins. The app restored the
percentages, including the explicit zero after the second paragraph.
Impress supplied an empty custom stop list on the 36 pt paragraph.
The rewritten native file retained the empty list.

| Comparison, including the intended edit where applicable | Paragraph layouts | Cell text and styles |
| --- | --- | --- |
| First native save vs independently edited control | 51/51 | 50/50 |
| Direct ODP reopened, edited and saved as PPTX vs control | 51/51 | 50/50 |
| Impress converted directly vs via its saved ODP | 51/51 | 50/50 |
| Edited Impress ODP vs expected rounded values with restored percentages | 51/51 | 50/50 |
| Edited Impress PPTX vs original Impress conversion | 51/51 | 50/50 |
| Second ODP export converted by Impress vs first conversion | 51/51 | 50/50 |

The comparison checked paragraph spacing, intervals and ordered stops,
each character's styling and paragraph alignment. It also checked the
three slide titles and notes, chart values, image checksum, master
themes and internal relationship targets. In the separate direct
PPTX-to-PPTX Impress control, 43 otherwise plain paragraphs had explicit
100% line height where the ODP conversion left Auto. The eight other
layouts matched exactly. Impress substituted Arial for Liberation Sans
in the same 47 cells on both PPTX conversion paths.

The final exported ODP and the Impress ODP return both rendered
without the green background. Impress PDF renders of slide 2 rasterized
at 1200 × 675 with Poppler produced identical PNGs with SHA-256
`0c99e8166ef0635549b15cf6b1733f9dd7b0554c0e49d4c0014479292d93691b`.
The first two fields on the repeating-tab row began exactly 36 pt apart.

## Remaining limits

Other readers use fixed margins. Changing the font size there does
not automatically rescale the gaps. A reader that drops the percentage
metadata leaves only the point values. Impress's native PPTX rendering
also showed default gridlines that were absent in the ODP rendering.
The test did not establish equivalent inherited borders, master
artwork, chart styling, tabbed lists or behavior on other Office
versions and platforms. [LR-09](../LOW_RESOURCE_REQUIREMENTS.md)
remains open for broader coverage.
