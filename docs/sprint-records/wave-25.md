# Wave 25 PNG and PDF export

Tested 2026-12-02 on a development Mac running macOS 27.2 (26B123), arm64.
The build used base revision `5e358f12a22dd2a23cf4891ede9c64d9c1ed3ce5` with
the Wave 25 changes in `crates/slides-pdf` and `crates/slides-render`.

## Changes

- PNG and PDF export scale the SVG viewport from EMU to the requested raster
  dimensions, including the right and bottom of the slide.
- The rasterizer uses the bundled Inter, Source Serif 4, and JetBrains Mono
  fonts and the renderer's family aliases. PNG and PDF skip font CSS in the
  intermediate SVG. Standalone SVG keeps its existing font embedding.
- Raster export loads embedded image data through the SVG parser. Path-based
  image resolution is disabled.

## Regression checks

- `export_slide_png_renders_positioned_text_and_image` decodes the PNG and
  checks the blank control pixel, the exact color of a lower-right image, and
  visible glyph pixels in a separate text region.
- `export_deck_pdf_renders_positioned_text_and_image` reads the image drawn by
  the first PDF page and checks the same three regions at PDF raster resolution.
- Both new tests failed on the image region before the fix. With scaling alone,
  both passed the image check and still failed the glyph check. They passed
  when the rasterizer also loaded the bundled fonts.
- `scripts/verify-local.sh` passed with **407 workspace**, **25 standalone
  desktop Rust**, and **56 frontend** tests. The desktop typecheck, production
  frontend build, and privacy gate passed. `npm run tauri:dev --prefix apps/desktop`
  launched the native development app.

## Packaged macOS verification

The fresh ad-hoc-signed `.app` was built with
`APPLE_SIGNING_IDENTITY=- npm run tauri:build --prefix apps/desktop -- --bundles app`.
`codesign --verify --deep --strict` passed. The bundled arm64 executable measured
**13,030,544 bytes** against the 16 MiB executable limit.

| File | SHA-256 |
| --- | --- |
| Wave 25 source diff for the two changed Rust source files | `2347211ff1aa90449f9c11cf21e30f996c2216e772fdeefeeadc70c13b1a3790` |
| `Contents/MacOS/slides-desktop` | `44ace92a7ef19ee3c8c851120842682fa9569bb546fe65a3ee43110cd8e43673` |
| Generated classroom PPTX, same fixture as Wave 24 | `5372c32a9f84b27622cb16044e57d802387b41fd02b1563f378111a14c6ce5d0` |
| Packaged slide 1 PNG | `355da185bcc17954a7b7e5be602d8cb1227d0758d890358b968d5043a9798910` |
| Packaged 20-page PDF | `5bd1d6857792660c6c5017e155c9dcdb19e7e7902011516b61968ddce73dfb34` |

Opened the classroom fixture and used the packaged app's **Export** menu.
The `2560×1440` PNG of slide 1 had visible title and body text on the left and
the embedded image on the right. Rendered all 20 PDF pages with Poppler and
checked the corresponding title, body, and image regions. All 20 pages had
visible title and body text, and all 10 expected image regions contained their
images. The other 10 image regions were empty as specified by the fixture.
These content checks rejected the blank PNG and the first two rendered PDF
pages from [Wave 24](wave-24.md#packaged-test-results).

## Remaining qualification

- Visual inspection of PNG slide 1 and PDF page 1 showed a long body line
  extending past its text box and under the adjacent image. The shared SVG
  text renderer still emits one line per paragraph. Text wrapping remains an
  export fidelity issue.
- The PDF exports one raster image per page. PPTX interoperability, script
  coverage, and 2 GB/4 GB performance remain open release gates.
