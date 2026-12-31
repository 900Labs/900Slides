# Wave 33 formatting and external changes

The local 0.4 development build on 2026-12-27 includes the preceding waves
on top of `5e358f12`. The branch matched GitHub master at the start of this
work. The build includes local changes beyond that revision.

## Editing

Select a text box for whole-box changes. Inside a box, select a range to
change its family, size or color, or place the caret to style the next text
you type. **Text** offers three bundled families, the theme fonts, and the
current imported family. Enter 1 to 400 points or clear the field for the
default. Choose a color, enter a six-digit hex value, or choose **Auto**.
Mixed selections report **Mixed**. Changing one attribute leaves the others
alone.

Alignment, bullets, numbering, indentation, headings, quotes and code blocks
apply to the affected paragraphs. Increasing and decreasing indent preserves
relative levels within the supported range of 0 through 8. The native text
area uses uniform typography while focused. Move focus to the inspector or
press Escape in the box for the styled preview. The editor loads regular
faces from the built-in renderer and can synthesize emphasis. PNG and PDF
use bundled static faces.

PPTX stores paragraph alignment, list markers and explicit margins. Edited
lists use a bullet or decimal numbers with a period. Custom marker shapes,
numbering schemes and starting values are outside this model. ODP preserves
the supported alignment and list styles. Its export warning covers flattening
of nested indentation.

## Conflict handling

Opening a PPTX or saving successfully establishes the expected file identity
and content digest. Saving checks the destination before staging and again
before replacement. Local edits and recovery stay available on conflict.
**Cancel** stops the save or pending transition. **Save a Copy** asks for a
different destination and subsequent saves follow the copy. ODP import
continues to require a separate native PPTX.

This is save-time detection. There is no background watcher, merge or
exclusive lock. Another writer could still change the file between the
last check and rename. Unix staging starts private and replacement preserves
ordinary permission bits. Extended attributes and ACLs are unqualified.

## Packaged macOS verification

The test ran on arm64 macOS 27.3 (26C62). Each build used a disposable
copy of the [three-slide fixture](../../crates/slides-fixtures/fixtures/wave-32-accessibility.pptx).
The test source SHA-256 was
`0d53761bd38022d2fc0873110b2269c2e512ee96cb8a8170399cb1800a7d1e19`.

The first ad-hoc-signed executable had SHA-256
`02ec0d70ff0aea5571e4e5c4a75f0f975e53f53dbf2c6685d4feef807f8d6066`.
The packaged editor applied Source Serif 4 at 18 pt to three selected body
paragraphs. It switched between bullets and numbering, increased and
decreased indentation, and verified left, center and right alignment with
undo and redo. Only “Observe” changed to red. Automatic color and undo
restored the selected word's color. The whole title used JetBrains Mono.

With the editor dirty, an outside write changed the title from 001 to 002
without changing the inode, length (14,498 bytes) or modification timestamp.
Save raised a conflict. Cancel retained the local changes and Save a Copy
created a separate PPTX. A subsequent caret edit added an italic suffix and
Save updated only the copy. A byte comparison confirmed the original still
matched the outside write, SHA-256
`24a1a9d99df331ef616ec9fc19891815ebf47862fcbb351d61cd177922e3f251`.

After the copy moved, Save raised another conflict. Cancelling the native
picker kept the edits open. Choosing Save during Quit and then cancelling
the conflict also kept the deck open with the new alignment. The absent
path stayed absent. The temporary test edit was then discarded.

After reopen, Presenter showed all three numbered paragraphs and the notes.
The exported SVG, PNG, three-page PDF and ODP were written locally. Visual
inspection of the PNG and rendered first PDF page showed the centered title,
italic suffix, red word, blue continuations and a clear gap before the mosaic.
LibreOfficeDev Impress 26.8.0.0.alpha0 saved the PPTX and the ODP back to
separate PPTX files. Both retained the tested alignment, numbering, family
names, sizes, colors, italic suffix and speaker notes.

The first build also exposed a false inline-code flag on reopen. The PPTX
reader inferred code from the chosen JetBrains Mono family. This triggered
an unnecessary ODP warning on slide 1.

## Follow-up and automated checks

The revised writer stores an explicit code flag when the imported typeface
heuristic would produce the wrong answer. It also stores heading, blockquote,
code block and stepped ranges in DrawingML extensions. Other editors may
ignore or drop those application-specific extensions. Standard typeface,
size, color, alignment and list attributes use native DrawingML.

The final `./scripts/verify-local.sh` run passed 447 Rust workspace tests,
83 frontend tests and 41 standalone desktop Rust tests. Formatting, strict
Clippy, Svelte and TypeScript checks, the production frontend build and the
privacy gate passed. Regressions include paragraph selection across soft
breaks, caret styles, resets, undo boundaries, alignment and list rendering
in PNG and PDF, PPTX and ODP round trips, replacement and deletion, aliases,
timestamp-only changes, staged writes, permission bits and recovery after
conflict. A preliminary check caught an unnecessary change to native notes
XML. The revised writer leaves unaffected run properties in their prior form.

On the second package the title reopened with Inline code off. Its ODP
warning disappeared. The test also verified the theme and automatic size
resets with two separate undo steps, repeated the same-size conflict and
copy workflow and reopened the edited deck. The selected heading, quote,
stepped code, list and alignment settings survived.

An export inspection caught a separate problem. The inspector still exposed
the title but the live SVG and ODP placed it above the slide. The saved
PPTX retained its previous position. The exact pointer sequence was not
reproducible. The canvas now drops interrupted drags, checks the release
position and rejects drops that would hide the whole shape. The PPTX writer
now saves intentional moves of ordinary text boxes as well as placeholders.
Both cases have regression coverage.

## Final package

The native development app launched via `npm run tauri:dev --prefix apps/desktop`.
The final `npm run tauri:build --prefix apps/desktop -- --bundles app` produced
an ad-hoc-signed macOS application. Its executable measured 16,134,336 bytes
and passed `scripts/verify-wave22.sh` and strict deep signature verification.
The executable SHA-256 was
`c11fe64bacadb1cedefff8824d573676f6e0fa7b9a392d403a10fa514e4afb3a`.

- In Arrange, moving the title from Y 500,000 to 550,000 EMU persisted
  through save and reopen. Its X remained 650,000. Repeating the selection,
  Presenter and export sequence left the document clean. The title stayed
  visible in the PNG and PDF, and its SVG center was X 6,150,000.
- All three rendered PDF pages were inspected. The first showed the title,
  mixed colors and wrapped numbering clear of the mosaic. The second showed
  right-aligned indented bullets next to the table. The third showed the
  quote, heading and highlighted first code line next to the chart.
  Presenter traversed the three slides. The inspector after native reopen
  reported Heading 1, Blockquote and the code range `1|2|3` on slide 3.
- Reimporting the final ODP showed X 650,016 and Y 550,008 EMU after unit
  rounding. The alignment, numbered text, mixed color and right-aligned
  bullets remained editable. Indentation flattened as warned.
- With the control deck dirty, replacing its file with an identical copy
  under the same name triggered the conflict prompt. Cancel retained the
  edits. Save a Copy, ordinary Save and reopen succeeded. A byte comparison
  verified that the outside replacement remained unchanged.

## Office checks

PowerPoint for Mac 16.118.1 requested repair on the **unmodified** Wave 32
fixture and two edited derivatives. Each prompt was cancelled. The original
fixture still matches its recorded checksum. This source remains an open
compatibility case. The part responsible for the prompt is unknown.

A separate control began with the Impress-resaved PPTX. In the packaged
app, the title was set to right-aligned JetBrains Mono with Inline code off,
and the body to 17.5 pt Source Serif 4, teal `#155A58`, with three bullets.
PowerPoint opened this file without a repair prompt and saved a new PPTX.
Reopening it in 900Slides verified those settings and the first slide's
speaker note in Presenter. The three slide and notes parts and first-slide
image were present.

Headless LibreOfficeDev Impress 26.8.0.0.alpha0 also opened and saved the
control, the moved-title PPTX and the final ODP as separate PPTX files.
The resulting XML retained the tested slide 1 font names, sizes, colors,
title alignment, list types, image and note. These are fixture-specific
checks. No notarization, Windows or Linux qualification, low-memory device
test or live VoiceOver speech audit was performed in this wave.
