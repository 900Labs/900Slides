# Wave 30 desktop ODP and document fidelity

Implemented on 2026-12-04 on the local 0.4 development track at base revision
`5e358f12` with the preceding local wave changes.

## Desktop workflows

- **Open** accepts PPTX and OpenDocument Presentation (`.odp`). ODP opens as
  an unsaved, editable presentation and identifies its source file. **Save**
  creates a PPTX and leaves the original ODP intact.
- **Export → ODP** writes a separate copy. When the converter detects a loss,
  the app lists the affected slides and asks the user to confirm the export.
- PNG and PDF preflight report the requested and selected family using the
  same bundled font selector as the raster export. Glyph-level fallback and
  the font choices made by the editor and other applications require separate
  checks.

## Format coverage

- ODP conversion covers editable text and notes, common run formatting,
  embedded raster images and alt text, slide dimensions and solid backgrounds,
  basic tables, and editable single-series, non-stacked 2D bar and column
  charts. Other charts use a labeled placeholder. Complex table formatting,
  master artwork, animations, and other features can be simplified or omitted.
- PPTX preview resolves text placeholder positions and opaque solid
  backgrounds through the slide's layout, master, and theme. Text edits keep
  the native placeholder binding. Moving a placeholder creates a position
  override on that slide. Inherited decorations and text formatting remain
  outside preview coverage. Unsupported backgrounds retain their native XML.
- The native PPTX writer saves slide sizes and writes integer DrawingML
  coordinates. When it creates a notes master, it writes a separate notes
  theme so PowerPoint can open the deck with its notes.

## Office round trips

The macOS checks use Microsoft PowerPoint **16.115.3** and LibreOffice Impress
**26.8.0.0.alpha0** (development build
`2c87e51eeaa2b413ff4ae097b2705eea1995d8e5`). The Impress checks use the actual
application's headless import, export, and PDF rendering filters.

The interoperability deck uses slides 1, 49, and 50 of the generated standard
fixture. It includes a color mosaic with alt text, mixed-style text with a
named missing font, speaker notes, a 10-by-5 table, and a column chart with data
`Prepare 12`, `Practice 18`, and `Share 24`. The first slide inherits a pale
blue master background and the remaining two specify white. A separate
two-slide 4:3 fixture uses the same three layout placeholders on both slides
and gives the second slide its own background.

PowerPoint opened and saved the PPTX created by Impress with all three slides,
the speaker notes, the original PNG and its description, the 10-by-5 table,
and the chart data. Directly opening the Impress-authored ODP in PowerPoint
produced three slides with only their background and default placeholders.
PowerPoint's subsequent PPTX save had no slide content or notes. The same
PowerPoint installation could reopen and render its own ODP export of the
native control deck, including the notes and chart.

| Path | Verified result |
| --- | --- |
| Impress ODP → 900Slides → native PPTX | The packaged app displayed import warnings and offered a new `.pptx` name on first save. PowerPoint opened the saved deck without repair and found notes on all three slides. Impress rendered the saved deck. The source ODP checksum was unchanged. |
| PowerPoint ODP → 900Slides → native PPTX | The packaged app imported the file and saved a PPTX. Impress rendered it, and the original ODP checksum was unchanged. |
| PowerPoint PPTX → 900Slides ODP → PowerPoint | The packaged app showed the master and layout warning. Cancel returned to the native deck. The next export wrote an ODP that PowerPoint opened without repair and saved as PPTX. 900Slides reopened PowerPoint's copy. |
| 900Slides ODP → Impress → ODP and PPTX | Impress rendered and saved both formats. 900Slides reopened the saved ODP and identified its chart as editable. An Impress PDF with notes pages showed all three speaker notes on their matching notes pages. |
| PowerPoint 4:3 PPTX → edit in 900Slides → PowerPoint and Impress | The packaged app displayed the inherited two-column placeholder positions and separate slide backgrounds. A text edit kept its native placeholder and all 25 master, layout, and theme parts byte-identical. PowerPoint opened the saved edit and Impress rendered it at 720 × 540 pt. |

The saved three-slide files retained the text and order, all notes, the PNG
bytes and alt text, the 10-by-5 table, and the exact chart series name,
categories, and values. Impress raster checks verified the inherited
`#E1EEFA` and explicit `#FFFFFF` backgrounds and the mosaic region. On the
4:3 fixture, the edited left column changed while the right column and both
background colors rendered in place.

Provisional PowerPoint checks exposed floating-point EMU coordinates, a notes
master that shared the slide theme, and invalid native chart markup. PowerPoint
opened the corrected generated PPTX without repair. The native chart writer
uses inline chart data. Editing chart data through PowerPoint's workbook
interface was outside this check.

## Packaged macOS verification

The local arm64 checks ran on macOS 27.2 (26B123). The packaged app named
**Wave 30 Missing Font** and **Source Serif 4** in both the PNG and PDF
warning dialogs. The 2560 × 1440 PNG and the first-page image in the three-page
PDF were pixel-identical. The text area retained the colored mixed-style run
and the slide retained its adjacent image. Regression tests also cover font
names with numeric tokens so the SVG renderer passes them to the selector.

The final ad-hoc-signed executable passed `codesign --verify --deep --strict`
and the 16 MiB gate at **16,101,344 bytes**. The round-trip workflow was
tested on the signed build immediately before the final SVG font-name fix.
The final build repeated ODP open, PNG and PDF export, and reopen of the
Office round-trip files.

| Evidence | SHA-256 |
| --- | --- |
| Final executable | `a37149920e82cf5aff49f51943cba6da98dca85e27805e978b2da4b024606e2c` |
| Final changed-source checksum manifest | `35121042cb0db5ec746c1d7ab966fe72a62b98222c54a1b7a3ed008f770cb845` |
| Impress-authored ODP | `e2426842e92ea5a603da39dcad5e7146c6771bef73d969b308647c2c266edf25` |
| PowerPoint-authored ODP | `0d24861748b74ca62252b2c1737dc5d2c780e80bf66db3338285c431a91e08ba` |
| Packaged ODP export | `4f80afe6bcbfa5bfbfa358d1c807552d03ff68bc59b6c4ecf8cc61aa8cf3711d` |
| PowerPoint re-save as PPTX | `1c7c0ca9af7b1d0cb724782c6f67e8f7c55eca18e130c8856dbfd77782700c20` |
| Impress re-save as ODP | `c94f397ccf357a2c8935266241c85ee37457ac224beed0d87200d983b1bc0b1c` |
| Packaged edited layout PPTX | `355fc35287ca84271117a0d257c6969311d68df4ecd0094bba79db601659c742` |
| Packaged missing-font PNG | `1f0dff65f04c8e5a7bbcb54f05c766b59f1e31deae475cda18046cc04b8b012a` |
| Packaged missing-font PDF | `ff758b2f55d1552427adb869d0b1e60f41ccd69f689ec2914c7aaeabe588bc0a` |

## Automated and development checks

`./scripts/verify-local.sh` passed **437 workspace**, **33 desktop Rust**, and
**67 frontend** tests. The desktop typecheck, production build, and privacy
gate passed. `npm run tauri:dev --prefix apps/desktop` started Vite and
launched the native arm64 app. A recovery regression verifies that a restored
ODP import keeps the source file protected.

Compatibility coverage remains open for other Office versions, more complex
documents, and native Windows and Linux builds. Keyboard and screen-reader
audits, localized UI, and RTL and CJK validation follow under the
[roadmap](../ROADMAP.md#proposed-feature-order-before-distribution).
