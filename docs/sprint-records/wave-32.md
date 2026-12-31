# Wave 32 desktop accessibility and workflow verification

Wave 32 started on 2026-12-09 on the local 0.4 development track at base
revision `5e358f12` with the preceding local wave changes. The packaged
walkthrough covered macOS. Windows and Linux remain unverified.

## Shared test deck

Use the [synthetic PPTX](../../crates/slides-fixtures/fixtures/wave-32-accessibility.pptx)
as the starting file on all three platforms. It was generated from the standard
performance fixture, using slides 1, 49 and 50. It contains invented text, a
mosaic image with a description, an editable 10 × 5 table, an untitled column
chart with the series “Invented lesson counts” and values 12, 18 and 24, and
speaker notes on all three slides. ZIP integrity and internal relationships
were checked. Its SHA-256 is
`0d53761bd38022d2fc0873110b2269c2e512ee96cb8a8170399cb1800a7d1e19`.

## macOS accessibility

On arm64 macOS 27.2 (26B123), the Wave 31 package opened the fixture through
the native file picker. With VoiceOver enabled, the accessibility tree exposed
distinct text boxes, the image description, all 50 labeled table cells, and
rich-text speaker notes. Return opened the chart editor and focused Title.
The untitled chart had the generic accessible name “Chart” in the editor and
was exposed as a button in read-only Presenter.

The chart now exposes its type and title, or its series names when untitled.
The editor still exposes an edit action. The first signed retest confirmed that
Return and Space opened the chart editor, Escape restored chart focus, and
changing and undoing the title updated the accessible name. The read-only
chart appeared as an image, while nearby text boxes and rectangles still
appeared as buttons. The read-only canvas now exposes text as paragraphs and
charts, shapes, and preserved objects as labeled images.

With VoiceOver enabled, the final signed macOS package exposed all 50 labeled
table cells and the notes field. In the editor, Return on the chart opened the
dialog, focused Title, and Escape returned focus to the chart. Presenter
advanced through all three slides and exposed the full body text, the mosaic
description, both rectangles, and the column chart under their read-only roles.
Escaping Presenter returned to the editor. The original deck stayed intact.

The full automated gate passed 437 workspace, 33 desktop Rust, and 72 frontend
tests. The production build and privacy gate passed, and the native development
app launched. The final ad-hoc-signed executable passed strict signature
verification and the 16 MiB size gate at 16,101,360 bytes. Its SHA-256 is
`2a94498f720c287c13e03772b11894f6470dbca9db3168cfdd70f7faff2ce7cb`.

### Live VoiceOver

Live speech and cursor traversal are open under LR-11. The keyboard check
reached the app window and the capture excluded VoiceOver's separate
caption panel.

At the Mac keyboard, traverse the slide list and canvas with VoiceOver. Check
that it speaks the slide number, text box text, image description, and chart
name. Activate the chart with VoiceOver, confirm the editor context and focus,
then dismiss it and confirm focus returns to the chart. In Presenter, advance
one slide and listen for the slide position, then exit and check the returned
focus. Record the speech or captions alongside any failures.

## Windows and Linux walkthroughs

Both walkthroughs are pending. On each platform, start with a fresh copy of the
shared deck. Change the slide 1 title and notes and one cell and chart value.
Save as a new PPTX, reopen, and check all four edits and the image description.
Present all three slides and export PNG and PDF, checking visible text and the
image in both outputs. Make a separate unsaved edit and force the test app to
exit. Relaunch, recover the edit, save, and relaunch again to verify that the
recovery prompt clears. Record the platform, app revision and package checksum,
fixture checksum, steps passed, and any failures.
