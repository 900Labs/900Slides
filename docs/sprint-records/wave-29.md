# Wave 29 mixed-style text selection

Implemented on 2026-12-04 on the local 0.4 development track at base revision
`5e358f12` with the preceding local wave changes.

## Editing

- Bold, italic, underline, strikethrough, super/subscript, and inline code
  apply to the selected characters across existing runs and paragraphs.
  Applying a style to a mixed selection enables it throughout the selection.
  Applying it again clears it from that selection. The toolbar shows the
  current selection state.
- A formatting action is one undo step. At a caret, toggles apply to
  subsequently inserted text. Typing and plain-text paste use the native
  selection to retain the style of untouched characters and paragraphs.
- The native editing control uses one type style while focused. Exit
  text editing with **Esc** to see mixed typography in the canvas.
  Heading weight and blockquote slant are inherited from paragraph styles.

## PPTX and exports

Saved text preserves spaces at run boundaries and writes imported soft
line breaks as native DrawingML breaks. Tests cover save and reopen of
formatted paragraphs, and repeat that round trip after Undo and Redo.

The PNG and PDF exporters now share bundled static bold, italic and bold
italic faces for Inter, Source Serif 4 and JetBrains Mono. This fixes the
case where a run had a valid saved bold attribute but rendered identically
to a regular run. SVG keeps the CSS styling and delegates font styling to
the viewer. Some glyphs absent from a styled face can use the regular face
as a fallback. The [font notices](../../crates/slides-render/fonts/LICENSE.md)
record the upstream versions and licenses.

## Automated and development checks

`./scripts/verify-local.sh` passed **421 workspace**, **28 desktop Rust** and
**67 frontend** tests. The desktop typecheck, production build and privacy
gate passed. `npm run tauri:dev --prefix apps/desktop` started Vite and
launched the native app on the arm64 development Mac.

A separate raster comparison used a mixed-style classroom fixture and a
reference PPTX in which only selected characters became bold. Before the
fix, their exported pixels were identical. After the fix, PNG and PDF each
had 17,421 changed pixels inside the edited text region. The neighboring
image pixels were identical, and the modified slide PNG and its PDF page
image matched exactly.

## Packaged macOS verification

The local arm64 package ran on macOS 27.2 (26B123). Using the keyboard in
the editor, the test selected characters across two differently styled
paragraphs and applied Bold. Save As produced a PPTX with the exact selected
characters marked bold and the surrounding fonts, colors, and styles
preserved. One Undo restored the original formatting, and one Redo
reproduced the exact saved PPTX. A reopened copy displayed the mixed styles
in the audience view.

The packaged **Export** menu wrote a PNG and a 20-page PDF from the saved
deck. Comparing the PNG and first-page PDF image with the reference
confirmed that both changed the same 17,421 pixels in the text region and
preserved the neighboring image.

The initial packaged app's custom Edit menu blocked native paste. The final
build adds standard clipboard commands. It passed a paste across two
differently styled runs, then saved the pasted text with the original leading
run's style and preserved every character and style outside the replacement.
The final build also repeated the Bold action with the toolbar and produced
the same slide XML as the keyboard run.

The final package passed `codesign --verify --deep --strict`. Its arm64
executable measured **15,854,400 bytes** and passed the 16 MiB size gate.

| Test file | SHA-256 |
| --- | --- |
| Mixed-style fixture | `dcb4964cd3496e49532d1219ca2d74e378a597bb823d0db8ff5e5d2896497b1f` |
| Saved PPTX after Bold and after Redo | `b17557d308c3d083be6ceb593aebcbd7cdd320bb5eaf4e6199e2c77480c88199` |
| Saved PPTX after Undo | `0577f5bb732ec537d3c1fe92818cbb9b0bb32b0b92d5412bc6a762237e9956fe` |
| Packaged slide PNG | `01d4c630afe188aecd7e195237bf6771874c952cb1bc81f19f1089f8bc7a98b3` |
| Packaged deck PDF | `9673e8e2c8e49e3fd3688ea6aaa175477b04f7975a42c3d311e9c66b8ffc6a5a` |
| Saved PPTX after paste in the final build | `6bc7535a41f4650c89cedb933ce8fd986671628de1750a41ed27c010312347b1` |
| Final package executable | `dcb102838f63dc4ba563123956c91974b969dc061155acd8a14f6caa140e04ef` |
| Final changed-source checksum manifest | `1e534a7cef75ab59b4feebbff1be7810dfb2c3469bedbfc9eae832caaf74745e` |

This run used one development Mac. PowerPoint and Impress round trips,
native Windows and Linux runs, screen-reader audits, and live mixed
typography in the editing field remain open.
