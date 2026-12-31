# Wave 26 PNG and PDF text wrapping

Tested 2026-12-03 on a development Mac running macOS 27.2 (26B123), arm64.
The build used base revision `5e358f12a22dd2a23cf4891ede9c64d9c1ed3ce5` with the
Wave 25 raster export fix and the Wave 26 wrapping changes.

## Changes and regressions

- PNG and PDF export measure text with the same bundled fonts and shaping
  used to draw the slide. Lines wrap at whitespace and split oversized words
  at Unicode grapheme boundaries. Continuing fragments retain their run
  formatting, and subsequent lines advance by the existing line height.
- A horizontal clip contains glyphs that are wider than the box. A box with
  no usable width has no visible text. Vertical overflow and code-block
  stepping use their existing layout rules.
- `export_slide_png_wraps_positioned_text_and_preserves_image` and
  `export_deck_pdf_wraps_positioned_text_and_preserves_image` check for styled
  glyphs on continuation lines, keep them within the text box, and verify
  the adjacent image. Both fail with the prior unwrapped rendering path.
- `png_text_does_not_spill_when_a_single_glyph_cannot_fit` covers the narrow
  and zero-usable-width cases.

## Packaged macOS verification

Built the ad-hoc-signed `.app` with
`APPLE_SIGNING_IDENTITY=- npm run tauri:build --prefix apps/desktop -- --bundles app`.
`codesign --verify --deep --strict` and the executable-size gate passed.
The bundled arm64 executable measured **13,063,440 bytes** against a 16 MiB limit.

| File | SHA-256 |
| --- | --- |
| Combined source and lockfile diff for the two export crates | `2e674540e63cd051df2290607a4ba3e60c8f25e0f4afbe54fe6e68b5254c5aef` |
| `Contents/MacOS/slides-desktop` | `c6498403abafb0457552f97b9d795802fbcdcfaaefa9294e58a0767453dbd06d` |
| Generated classroom PPTX | `5372c32a9f84b27622cb16044e57d802387b41fd02b1563f378111a14c6ce5d0` |
| Packaged slide 1 PNG | `a78ac74bb3edd200413c6a26429f05d3bd18dfe7e037d79945561256085b5ea8` |
| Packaged 20-page PDF | `3b963f885dfa86a35cc527eff8df4ae8cdd23c26d699fb1a192ff0c736cd3169` |

The packaged **Export** menu generated a `2560×1440` slide 1 PNG and a
20-page PDF from the same classroom fixture used in [Wave 25](wave-25.md).
Visual inspection confirmed the full slide 1 body sentences in both formats.
The body wrapped to five visible lines, and the image remained visible to
its right. The PNG and all 20 pages rendered with Poppler had zero stray dark
pixels in the gap between the text box and image region. The [Wave 25
comparison](wave-25.md#remaining-qualification) had three body lines and stray
text pixels in the gap. All 10 expected PDF image regions still had their images.

## Automated and development checks

`scripts/verify-local.sh` passed with **408 workspace**, **25 standalone desktop
Rust**, and **56 frontend** tests. The desktop typecheck, production frontend
build, and privacy gate passed. `npm run tauri:dev --prefix apps/desktop`
launched the native development app. The packaged run was on one development
Mac. Target-device performance and broader PPTX interoperability remain open.
