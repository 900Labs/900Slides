# Wave 31 macOS keyboard and screen-reader testing

Implemented on 2026-12-04 on the local 0.4 development track at base revision
`5e358f12` with the preceding local wave changes.

## Findings and fixes

- The Text Box tool stayed armed when the user pressed Return. Return now
  places a text box in the center of the slide and enters editing. A chosen
  shape can also be placed by keyboard. A status message explains placement
  and cancellation while the tool is armed.
- The accessibility tree identified different text boxes by the same name
  and named thumbnails by their package paths. Canvas controls now expose
  identifying text, shape types or image descriptions. Thumbnails report
  slide numbers and the current slide.
- Canvas focus and selection could diverge, so Delete or an arrow key could
  act on the preceding selection. Focus now selects the target shape or
  table, and Escape from text editing returns focus to that text box. Chart
  controls can open the chart editor by keyboard or accessibility activation.
  The chart dialog creates an independent draft from the document state,
  takes initial focus and returns it to the chart when dismissed.
- The Export menu and shape picker manage focus on open and Escape. The
  inspector panel tabs support arrows, Home and End and identify their panels.
- Presenter shortcuts previously handled keys from native controls. Stage
  navigation now leaves buttons, editable fields, sliders and assistive
  key combinations alone. The stage takes initial focus, slide changes
  update a live status, and controls expose names and toggle states.
  A single-display session keeps the audience view windowed and gives
  keyboard focus to Presenter. Escape in Audience returns there. Escape on
  the stage or the End presentation button closes both native windows.
  The Start Presentation menu uses the native Enter accelerator name.
- The editor leaves Control+Option combinations to VoiceOver and avoids
  moving or deleting shapes when a Command, Control or Option modifier is held.

## macOS verification

The audit used the packaged app on arm64 macOS 27.2 (26B123), with a generated
PPTX containing multiple text boxes, an image with alt text, an editable table
and column chart, and speaker notes. The Wave 30 baseline
opened the fixture from the system picker by keyboard. Tab and Shift+Tab
reached the unsaved-changes choices, and Escape cancelled that dialog.

With macOS Keyboard Navigation enabled, the packaged app supported these
keyboard paths during the retest:

- Tab reached the Text Box tool. Space armed it, Return placed the box and
  focused its editor, and Escape focused that same box after a text edit.
- The shape picker focused Rectangle. Return selected it and a second Return
  placed it. After tabbing from the text box into the rectangle, Backspace
  removed the rectangle. The keyboard-saved PPTX contained the new text and
  exactly one shape.
- The Export menu focused its first format. Down and End reached PNG and
  ODP. Escape closed the menu and returned focus to Export.
- The Inspector responded to Right, End, and Left, reaching Text, Animation,
  and Notes in order. The Notes panel exposed the speaker notes of the fixture.
- Return and Space opened the chart editor and focused its Title field. Escape
  discarded a temporary title draft and returned focus to the same chart.
- Activating Present focused the Presenter stage on a single display. Right
  advanced to slide 2 and its notes. Space on Filters opened it without changing
  slides. Right and Left changed and restored brightness, and Escape returned
  focus to Filters. Switching to Audience and pressing Escape returned to
  Presenter on the same slide. Escape on the stage and Space on End
  presentation each returned focus to the editor's Present button.
- Command–Return from the editor opened Presenter with the stage focused on
  the final signed build. Right advanced to slide 2 and its notes, then Escape
  returned to the editor.

## VoiceOver verification

VoiceOver was enabled for the system accessibility inspection. macOS exposed
distinct text box names, the image description, slide numbers, and the named
editor and Presenter controls. The automation sent Control–Option keys to
the app instead of the VoiceOver cursor. The app-window capture excluded
VoiceOver's separate caption panel. Spoken announcements and VoiceOver
cursor traversal remain unverified. [Apple VoiceOver setup and commands](https://support.apple.com/en-euro/guide/voiceover/vo4be8816d70/mac)

For the remaining live check, traverse the slide list, editor canvas, chart
dialog, and Presenter using VoiceOver commands. Verify that focus announces
the slide number, text box text, image description, chart editor title, slide
position after advancing, and the control that regains focus after Escape.

## Automated and distribution checks

`./scripts/verify-local.sh` passed **437 workspace**, **33 desktop Rust**, and
**72 frontend** tests. Type checking reported zero errors and warnings. The
production build and privacy gate passed. `npm run tauri:dev --prefix apps/desktop`
started the local development server and launched the native app.

The final ad-hoc-signed arm64 build passed `codesign --verify --deep --strict`
and the 16 MiB executable limit at **16,101,360 bytes**. The wider keyboard
walkthrough used signed builds during the sprint. The final package repeated
the native Presenter shortcut, slide advance, and return to the editor.
The original macOS Keyboard Navigation and VoiceOver preferences were restored.

| Evidence | SHA-256 |
| --- | --- |
| Final executable | `46bdea4f0fa8f971cdaea2b4e8d5fc4361d9935067929c81392f5935dd3cf970` |
| Final changed-source checksum manifest | `f81a418c65f57a6d0973271c3221ab7ced5e02a2eed3009377e226f3d181142a` |
| Generated PPTX used for the keyboard and accessibility checks | `624e6fca180561266cf3ca71d2ebeddd54f9b2b86e3ce387ab366b3c728ed869` |
| PPTX saved by keyboard after placement, editing, and deletion | `3c5c56d9d44605cd02d20d20c5df6f4428965ba69d622088ec2452f841b71b35` |

Multi-display placement, Windows and Linux assistive technology, contrast and
target-size measurements, localized UI, and RTL and CJK validation remain
open under the [roadmap](../ROADMAP.md#proposed-feature-order-before-distribution).
