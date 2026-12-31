//! Deterministic export of slides to standalone SVG, PNG, and multi-page PDF.
//!
//! - [`export_slide_svg`] is a thin wrapper around
//!   [`slides_render::render_slide`], returning the standalone SVG document.
//! - [`export_slide_png`] lays out wrapped text, rasterizes the slide to RGBA
//!   via `resvg`/`usvg`/`tiny-skia`, and encodes the pixels as PNG.
//! - [`export_deck_pdf`] rasterizes each slide and embeds it as a full-page
//!   image in a `printpdf` document, one page per slide.
//!
//! Every export is deterministic: identical inputs yield byte-identical output.
//! PNG bytes depend only on the SVG (resvg, usvg and tiny-skia are pure
//! functions of their input, and the [`image`] encoder writes no timestamps).
//! PDF output depends neither on the wall clock nor on a random generator: the
//! metadata dates are pinned to the Unix epoch and the trailer `/ID`, which
//! `printpdf` fills with random strings, is rewritten to a fixed value via the
//! `lopdf` library that `printpdf` is built on. Fully offline, no network.

use std::io::Cursor;
use std::sync::{Arc, Mutex};

use printpdf::lopdf::{Document as LopdfDocument, Object, StringFormat};
use printpdf::{
    ColorBits, ColorSpace, Image, ImageTransform, ImageXObject, Mm, OffsetDateTime, PdfDocument, Px,
};
use slides_core::{Deck, MediaStore, Slide, Theme};
use slides_render::{bundled_font_database, render_slide, RenderOptions};

/// Boxed dynamic error, the crate's single error type.
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// EMU per CSS pixel at 96 DPI (1 in = 96 px = 914400 EMU).
const EMU_PER_PX: f64 = 9525.0;
/// EMU per PostScript point (1 in = 72 pt = 914400 EMU).
const EMU_PER_PT: f64 = 12700.0;
/// EMU per millimetre (1 in = 25.4 mm = 914400 EMU).
const EMU_PER_MM: f64 = 36000.0;
/// Rasterization scale used for the PDF background image (retina).
const PDF_RASTER_SCALE: f64 = 2.0;
/// DPI assumed by `printpdf`'s image transform (its default).
const PDF_DPI: f32 = 300.0;
/// Fixed value written into the PDF trailer `/ID` array for determinism.
const FIXED_PDF_ID: &[u8] = b"900slides-export";

/// A primary font family substituted by the bundled PNG/PDF rasterizer.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct FontSubstitution {
    /// Slide on which the family is used.
    pub slide_id: String,
    /// First requested family in the rendered font stack.
    pub requested: String,
    /// Canonical family of the selected bundled face.
    pub substitute: String,
}

/// Reports primary font selections for raster exports, optionally for one slide.
///
/// This uses the same bundled database and default selector as PNG and PDF.
/// It does not report per-glyph fallback or predict fonts installed on the host.
pub fn font_substitutions(deck: &Deck, slide_id: Option<&str>) -> Result<Vec<FontSubstitution>> {
    let mut result = Vec::new();
    // Match the desktop PNG/PDF export options: deck dimensions, with the
    // default empty master and layouts. Guide-only text must not produce a
    // warning for text that those exports do not render.
    let mut render_options = RenderOptions::default();
    if let Some(size) = &deck.slide_size {
        render_options.width_emu = size.width_emu;
        render_options.height_emu = size.height_emu;
    }
    for slide in deck
        .slides
        .iter()
        .filter(|slide| slide_id.is_none_or(|id| slide.id == id))
    {
        let selections = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&selections);
        let default_selector = usvg::FontResolver::default_font_selector();
        let options = usvg::Options {
            font_family: "Inter".to_owned(),
            fontdb: bundled_font_database().clone(),
            font_resolver: usvg::FontResolver {
                select_font: Box::new(move |font, db| {
                    let id = default_selector(font, db);
                    if let (Some(requested), Some(face)) =
                        (font.families().first(), id.and_then(|id| db.face(id)))
                    {
                        if let Some((actual, _)) = face.families.first() {
                            let requested = match requested {
                                usvg::FontFamily::Named(name) => name.clone(),
                                other => other.to_string(),
                            };
                            if !requested.eq_ignore_ascii_case(actual) {
                                captured.lock().unwrap().push((requested, actual.clone()));
                            }
                        }
                    }
                    id
                }),
                ..Default::default()
            },
            image_href_resolver: usvg::ImageHrefResolver {
                resolve_data: usvg::ImageHrefResolver::default_data_resolver(),
                resolve_string: Box::new(|_, _| None),
            },
            ..Default::default()
        };
        // Only the final rendered tree contributes selections to the report.
        let svg = render_slide(slide, &deck.theme, &deck.media, &render_options).svg;
        usvg::Tree::from_str(&svg, &options)?;
        for (requested, substitute) in selections.lock().unwrap().drain(..) {
            result.push(FontSubstitution {
                slide_id: slide.id.clone(),
                requested,
                substitute,
            });
        }
    }
    result.sort();
    result.dedup();
    Ok(result)
}

/// Exports a single slide as a standalone SVG document.
///
/// Deterministic: the same inputs always produce the same SVG string.
pub fn export_slide_svg(
    slide: &Slide,
    theme: &Theme,
    media: &MediaStore,
    opts: &RenderOptions,
) -> String {
    render_slide(slide, theme, media, opts).svg
}

/// Exports a single slide as a PNG image at the given scale.
///
/// `scale = 1.0` renders at native EMU resolution (96 DPI); `2.0` is retina.
/// Deterministic: the same inputs always produce identical PNG bytes.
pub fn export_slide_png(
    slide: &Slide,
    theme: &Theme,
    media: &MediaStore,
    opts: &RenderOptions,
    scale: f64,
) -> Result<Vec<u8>> {
    let opts = raster_render_options(opts);
    let (width, height, rgba) = rasterize_slide(slide, theme, media, &opts, scale)?;
    let buffer = image::RgbaImage::from_raw(width, height, rgba)
        .ok_or("PNG export: RGBA buffer length does not match the slide dimensions")?;
    let mut out = Vec::new();
    image::DynamicImage::ImageRgba8(buffer)
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)?;
    Ok(out)
}

/// Exports an entire deck as a multi-page PDF.
///
/// Each slide is rasterized at retina resolution and placed as a full-page
/// image on a page sized to the slide dimensions. One page is produced per
/// slide. Deterministic: the same deck always produces identical PDF bytes.
pub fn export_deck_pdf(deck: &Deck, opts: &RenderOptions) -> Result<Vec<u8>> {
    let opts = raster_render_options(opts);
    let width_mm = Mm((opts.width_emu / EMU_PER_MM) as f32);
    let height_mm = Mm((opts.height_emu / EMU_PER_MM) as f32);

    let (doc, first_page, first_layer) = PdfDocument::new("Slides", width_mm, height_mm, "Layer 1");
    // Pin every metadata date to the Unix epoch so output never depends on the
    // current time. (printpdf defaults all three to "now".)
    let epoch = OffsetDateTime::UNIX_EPOCH;
    let doc = doc
        .with_creation_date(epoch)
        .with_mod_date(epoch)
        .with_metadata_date(epoch);

    for (index, slide) in deck.slides.iter().enumerate() {
        let (page_index, layer_index) = if index == 0 {
            (first_page, first_layer)
        } else {
            doc.add_page(width_mm, height_mm, "Layer 1")
        };
        let layer = doc.get_page(page_index).get_layer(layer_index);

        let (px_w, px_h, rgba) =
            rasterize_slide(slide, &deck.theme, &deck.media, &opts, PDF_RASTER_SCALE)?;

        let image = Image::from(ImageXObject {
            width: Px(px_w as usize),
            height: Px(px_h as usize),
            color_space: ColorSpace::Rgb,
            bits_per_component: ColorBits::Bit8,
            interpolate: true,
            image_data: flatten_over_white(&rgba),
            image_filter: None,
            smask: None,
            clipping_bbox: None,
        });

        // Scale the image so its physical size matches the page exactly. The
        // page and the raster share the slide's aspect ratio, so the two scale
        // factors are equal; both are computed for robustness.
        let natural_w_pt = px_w as f32 * 72.0 / PDF_DPI;
        let natural_h_pt = px_h as f32 * 72.0 / PDF_DPI;
        let target_w_pt = (opts.width_emu / EMU_PER_PT) as f32;
        let target_h_pt = (opts.height_emu / EMU_PER_PT) as f32;
        let transform = ImageTransform {
            translate_x: Some(Mm(0.0)),
            translate_y: Some(Mm(0.0)),
            rotate: None,
            scale_x: Some(target_w_pt / natural_w_pt),
            scale_y: Some(target_h_pt / natural_h_pt),
            dpi: Some(PDF_DPI),
        };
        image.add_to_layer(layer, transform);
    }

    let raw = doc.save_to_bytes()?;
    pin_pdf_id(&raw)
}

fn raster_render_options(opts: &RenderOptions) -> RenderOptions {
    // usvg reads the bundled font database directly and ignores @font-face.
    RenderOptions {
        embed_fonts: false,
        ..opts.clone()
    }
}

/// Rasterizes a slide to straight (non-premultiplied) RGBA pixels at the
/// given scale, returning `(width_px, height_px, rgba)`.
///
/// Uses bundled fonts and permits only embedded image data.
fn rasterize_slide(
    slide: &Slide,
    theme: &Theme,
    media: &MediaStore,
    opts: &RenderOptions,
    scale: f64,
) -> Result<(u32, u32, Vec<u8>)> {
    let svg_opts = usvg::Options {
        font_family: "Inter".to_owned(),
        fontdb: bundled_font_database().clone(),
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: usvg::ImageHrefResolver::default_data_resolver(),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    let svg = render_slide(slide, theme, media, opts).svg;
    let tree = usvg::Tree::from_str(&svg, &svg_opts)?;
    let width = emu_to_px(opts.width_emu, scale);
    let height = emu_to_px(opts.height_emu, scale);
    let mut pixmap = tiny_skia::Pixmap::new(width, height)
        .ok_or_else(|| format!("failed to allocate {width}x{height} pixmap"))?;
    // The SVG viewport is expressed in EMU. Fit it to the rounded pixel
    // dimensions so the full slide, including its right and bottom edges, fits.
    let size = tree.size();
    let transform = tiny_skia::Transform::from_scale(
        width as f32 / size.width(),
        height as f32 / size.height(),
    );
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    Ok((width, height, unpremultiply(&pixmap.take())))
}

/// Converts EMU to raster pixels at the given scale, floored to a minimum of 1.
fn emu_to_px(emu: f64, scale: f64) -> u32 {
    ((emu / EMU_PER_PX) * scale).round().max(1.0) as u32
}

/// Converts tiny-skia's premultiplied RGBA into straight RGBA expected by the
/// [`image`] crate and by alpha compositing.
fn unpremultiply(rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len());
    for pixel in rgba.chunks_exact(4) {
        let (r, g, b, a) = (pixel[0], pixel[1], pixel[2], pixel[3]);
        if a == 0 {
            out.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            let af = a as u32;
            let unpre = |c: u8| (((c as u32 * 255 + af / 2) / af).min(255)) as u8;
            out.extend_from_slice(&[unpre(r), unpre(g), unpre(b), a]);
        }
    }
    out
}

/// Composites straight RGBA pixels over an opaque white background, returning
/// opaque RGB bytes suitable for a PDF `DeviceRGB` image.
fn flatten_over_white(rgba: &[u8]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(rgba.len() / 4 * 3);
    for pixel in rgba.chunks_exact(4) {
        let af = pixel[3] as f32 / 255.0;
        let blend = |c: u8| (c as f32 * af + 255.0 * (1.0 - af)).round() as u8;
        rgb.extend_from_slice(&[blend(pixel[0]), blend(pixel[1]), blend(pixel[2])]);
    }
    rgb
}

/// Rewrites the trailer `/ID` array of a serialized PDF to a fixed value.
///
/// `printpdf` fills `/ID` with a random per-document id and a fresh random id
/// on every save, which would make the output non-deterministic. We reload the
/// finished bytes with `lopdf`, overwrite `/ID`, and re-serialize. `lopdf`
/// stores objects in a `BTreeMap`, so its output is a deterministic function
/// of the object graph.
fn pin_pdf_id(raw: &[u8]) -> Result<Vec<u8>> {
    let mut pdf = LopdfDocument::load_from(Cursor::new(raw))?;
    let fixed = Object::String(FIXED_PDF_ID.to_vec(), StringFormat::Literal);
    pdf.trailer
        .set("ID", Object::Array(vec![fixed.clone(), fixed]));
    let mut out = Vec::with_capacity(raw.len());
    pdf.save_to(&mut out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::GenericImageView;
    use slides_core::{
        Color, Fill, GeometricShape, Geometry, ImageShape, ListStyle, MediaEntry, Paragraph,
        ParagraphAlignment, ParagraphStyle, Rect, Run, Shape, Style, TextBox, Transform,
    };

    #[test]
    fn reports_actual_raster_font_selection_per_slide() {
        let (mut deck, _) = make_raster_fixture();
        deck.slides[0].id = "first".into();
        deck.theme.body_font = "Calibri".into();
        let Shape::TextBox(text) = &mut deck.slides[0].shapes[0] else {
            panic!("text fixture")
        };
        text.paragraphs[0].runs[1].font_family = Some("Wave 30 Missing Font".into());
        let mut second = deck.slides[0].clone();
        second.id = "second".into();
        deck.slides.push(second);

        let all = font_substitutions(&deck, None).unwrap();
        for id in ["first", "second"] {
            assert!(
                all.contains(&FontSubstitution {
                    slide_id: id.into(),
                    requested: "Calibri".into(),
                    substitute: "Inter".into()
                }),
                "{all:?}"
            );
            assert!(
                all.contains(&FontSubstitution {
                    slide_id: id.into(),
                    requested: "Wave 30 Missing Font".into(),
                    substitute: "Source Serif 4".into()
                }),
                "{all:?}"
            );
        }
        let selected = font_substitutions(&deck, Some("second")).unwrap();
        assert!(selected.iter().all(|item| item.slide_id == "second"));
        assert_eq!(selected.len(), 2);
        assert!(font_substitutions(&deck, Some("missing"))
            .unwrap()
            .is_empty());
        deck.theme.body_font = "Inter".into();
        let Shape::TextBox(text) = &mut deck.slides[0].shapes[0] else {
            panic!("text fixture")
        };
        text.paragraphs[0].runs[1].font_family = Some("Inter".into());
        assert!(font_substitutions(&deck, Some("first")).unwrap().is_empty());
        // Desktop exports do not include editor layout guide labels.
        deck.slides[0].layout_ref = Some("Title".into());
        deck.layouts.push(slides_core::Layout {
            name: "Title".into(),
            placeholders: vec![slides_core::PlaceholderDef {
                name: "Title".into(),
                frame: Rect::new(0.0, 0.0, 1000000.0, 1000000.0),
            }],
        });
        assert!(font_substitutions(&deck, Some("first")).unwrap().is_empty());
    }

    fn make_raster_fixture() -> (Deck, RenderOptions) {
        let opts = RenderOptions {
            width_emu: 320.0 * EMU_PER_PX,
            height_emu: 180.0 * EMU_PER_PX,
            embed_fonts: true,
            ..Default::default()
        };
        let mut deck = Deck::default();
        let frame = |x, y, w, h| {
            Rect::new(
                x * EMU_PER_PX,
                y * EMU_PER_PX,
                w * EMU_PER_PX,
                h * EMU_PER_PX,
            )
        };
        let image = image::RgbImage::from_pixel(2, 2, image::Rgb([240, 40, 100]));
        let mut png = Cursor::new(Vec::new());
        image.write_to(&mut png, image::ImageFormat::Png).unwrap();
        deck.media.insert(
            "swatch",
            MediaEntry {
                mime: "image/png".to_owned(),
                bytes: png.into_inner(),
                width: 2,
                height: 2,
            },
        );
        let mut slide = Slide::default();
        let mut long_run = Run::new("WWWWWWWWWWWW");
        long_run.color = Some(Color::rgb(192, 16, 16));
        long_run.font_size = Some(18.0 * EMU_PER_PX);
        slide.shapes.push(Shape::TextBox(TextBox {
            id: "text".to_owned(),
            frame: frame(24.0, 16.0, 170.0, 140.0),
            paragraphs: vec![Paragraph {
                runs: vec![Run::new("Export text "), long_run],
                ..Default::default()
            }],
        }));
        slide.shapes.push(Shape::Image(ImageShape {
            id: "image".to_owned(),
            transform: Transform {
                frame: frame(232.0, 112.0, 64.0, 48.0),
                rotation: 0.0,
            },
            media_ref: "swatch".to_owned(),
            crop: None,
            alt_text: None,
        }));
        deck.slides.push(slide);
        (deck, opts)
    }

    fn assert_raster_content(raster: &image::RgbImage, scale: u32) {
        assert_eq!(raster.dimensions(), (320 * scale, 180 * scale));
        assert_eq!(*raster.get_pixel(0, 0), image::Rgb([255; 3]));
        assert_eq!(
            *raster.get_pixel(264 * scale, 136 * scale),
            image::Rgb([240, 40, 100]),
            "embedded PNG should be visible in the lower right"
        );
        assert!(
            image::imageops::crop_imm(raster, 24 * scale, 16 * scale, 170 * scale, 42 * scale)
                .pixels()
                .any(|(_, _, pixel)| pixel.0.iter().all(|&channel| channel < 100)),
            "first-line glyphs should be visible inside the text box"
        );
        let is_styled_text = |pixel: &image::Rgb<u8>| {
            pixel[0] > 170 && pixel[0] < 225 && pixel[1] < 40 && pixel[2] < 40
        };
        assert!(
            image::imageops::crop_imm(raster, 24 * scale, 16 * scale, 170 * scale, 42 * scale)
                .pixels()
                .all(|(_, _, pixel)| !is_styled_text(&pixel)),
            "the first line should break before the long word"
        );
        for top in [72, 110] {
            assert!(
                image::imageops::crop_imm(raster, 24 * scale, top * scale, 170 * scale, 22 * scale)
                    .pixels()
                    .any(|(_, _, pixel)| is_styled_text(&pixel)),
                "wrapped glyphs should retain the run color on each continuation line"
            );
        }
        assert!(
            raster.enumerate_pixels().all(|(x, y, pixel)| {
                !is_styled_text(pixel)
                    || ((24 * scale..194 * scale).contains(&x)
                        && (16 * scale..156 * scale).contains(&y))
            }),
            "wrapped text should stay inside the text box"
        );
    }

    #[test]
    fn export_slide_png_wraps_positioned_text_and_preserves_image() {
        let (deck, opts) = make_raster_fixture();
        let png = export_slide_png(&deck.slides[0], &deck.theme, &deck.media, &opts, 1.0).unwrap();
        let raster = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .unwrap()
            .to_rgb8();
        assert_raster_content(&raster, 1);
    }

    #[test]
    fn export_deck_pdf_wraps_positioned_text_and_preserves_image() {
        let (deck, opts) = make_raster_fixture();
        assert_raster_content(
            &first_pdf_raster(&export_deck_pdf(&deck, &opts).unwrap()),
            2,
        );
    }

    #[test]
    fn png_and_pdf_render_rich_table_runs_inside_cell() {
        let mut table = slides_core::TableShape::default_grid(
            1,
            1,
            Rect::new(
                10.0 * EMU_PER_PX,
                10.0 * EMU_PER_PX,
                180.0 * EMU_PER_PX,
                90.0 * EMU_PER_PX,
            ),
        );
        let paragraph = |text, color| Paragraph {
            runs: vec![Run::new(text)
                .font("JetBrains Mono")
                .font_size(20.0 * EMU_PER_PX)
                .color(color)],
            ..Default::default()
        };
        table.cell_mut(0, 0).unwrap().set_rich_text(vec![
            paragraph("First", Color::rgb(200, 30, 40)),
            paragraph("Second", Color::rgb(30, 70, 200)),
        ]);
        let deck = Deck {
            slides: vec![Slide {
                shapes: vec![Shape::Table(table)],
                ..Default::default()
            }],
            ..Default::default()
        };
        let opts = RenderOptions {
            width_emu: 220.0 * EMU_PER_PX,
            height_emu: 120.0 * EMU_PER_PX,
            ..Default::default()
        };
        let png = export_slide_png(&deck.slides[0], &deck.theme, &deck.media, &opts, 1.0).unwrap();
        let png = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .unwrap()
            .to_rgb8();
        let pdf = first_pdf_raster(&export_deck_pdf(&deck, &opts).unwrap());
        for (raster, scale) in [(png, 1), (pdf, 2)] {
            for color in [[200, 30, 40], [30, 70, 200]] {
                assert!(
                    raster.enumerate_pixels().any(|(x, y, p)| x >= 10 * scale
                        && x < 190 * scale
                        && y >= 10 * scale
                        && y < 100 * scale
                        && p.0 == color),
                    "missing styled table text {color:?}"
                );
                assert!(
                    !raster
                        .enumerate_pixels()
                        .any(|(x, y, p)| (x >= 190 * scale || y >= 100 * scale) && p.0 == color),
                    "table text escaped cell"
                );
            }
        }
    }

    #[test]
    fn rich_cell_tabs_and_paragraph_spacing_position_png_and_pdf_text() {
        use slides_core::{ParagraphSpacing, TabAlignment, TabStop};
        let mut table = slides_core::TableShape::default_grid(
            1,
            1,
            Rect::new(0.0, 0.0, 4_000_000.0, 1_500_000.0),
        );
        let first = Paragraph {
            runs: vec![
                Run::new("A\t").color(Color::rgb(200, 30, 40)),
                Run::new("B").color(Color::rgb(30, 70, 200)),
            ],
            style: ParagraphStyle {
                space_before: Some(ParagraphSpacing::Points(200)),
                space_after: Some(ParagraphSpacing::Points(300)),
                tab_stops: Some(vec![TabStop {
                    position: 1_000_000,
                    alignment: TabAlignment::Left,
                }]),
                ..Default::default()
            },
            ..Default::default()
        };
        let second = Paragraph {
            runs: vec![Run::new("C").color(Color::rgb(30, 150, 40))],
            ..Default::default()
        };
        table
            .cell_mut(0, 0)
            .unwrap()
            .set_rich_text(vec![first, second]);
        let deck = Deck {
            slides: vec![Slide {
                shapes: vec![Shape::Table(table)],
                ..Default::default()
            }],
            ..Default::default()
        };
        let opts = RenderOptions {
            width_emu: 4_000_000.0,
            height_emu: 1_500_000.0,
            ..Default::default()
        };
        let png = export_slide_png(&deck.slides[0], &deck.theme, &deck.media, &opts, 1.0).unwrap();
        let png = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .unwrap()
            .to_rgb8();
        let pdf = first_pdf_raster(&export_deck_pdf(&deck, &opts).unwrap());
        for (raster, scale) in [(png, 1), (pdf, 2)] {
            let first_ink = |color| {
                raster
                    .enumerate_pixels()
                    .filter(|(_, _, p)| p.0 == color)
                    .map(|(x, y, _)| (x, y))
                    .next()
                    .expect("styled ink")
            };
            let red = first_ink([200, 30, 40]);
            let blue = first_ink([30, 70, 200]);
            let green = first_ink([30, 150, 40]);
            assert!(blue.0 > red.0 + 80 * scale, "tab advances to custom stop");
            assert!(
                green.1 > red.1 + 15 * scale,
                "paragraph spacing advances next line"
            );
        }
    }

    #[test]
    fn automatic_bold_header_fits_fifteen_point_cell() {
        let mut table = slides_core::TableShape::default_grid(
            1,
            1,
            Rect::new(0.0, 0.0, 2_000_000.0, 15.0 * 12_700.0),
        );
        table.header_row = true;
        let mut run = Run::new("Header")
            .font("JetBrains Mono")
            .color(Color::rgb(200, 30, 40));
        run.bold = true;
        table.cell_mut(0, 0).unwrap().set_rich_text(vec![Paragraph {
            runs: vec![run],
            ..Default::default()
        }]);
        let deck = Deck {
            slides: vec![Slide {
                shapes: vec![Shape::Table(table)],
                ..Default::default()
            }],
            ..Default::default()
        };
        let opts = RenderOptions {
            width_emu: 2_200_000.0,
            height_emu: 400_000.0,
            ..Default::default()
        };
        let png = export_slide_png(&deck.slides[0], &deck.theme, &deck.media, &opts, 1.0).unwrap();
        let png = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .unwrap()
            .to_rgb8();
        let pdf = first_pdf_raster(&export_deck_pdf(&deck, &opts).unwrap());
        for raster in [png, pdf] {
            assert!(
                raster.pixels().any(|pixel| pixel.0 == [200, 30, 40]),
                "automatic bold header must be visible"
            );
        }
    }

    #[test]
    fn compact_table_cell_shows_two_nine_point_lines_in_png_and_pdf() {
        let mut table = slides_core::TableShape::default_grid(
            1,
            1,
            Rect::new(0.0, 0.0, 2_000_000.0, 360_000.0),
        );
        table.header_row = true;
        let line = |text, color| Paragraph {
            runs: vec![Run::new(text)
                .font("JetBrains Mono")
                .font_size(9.0 * 12_700.0)
                .color(color)],
            ..Default::default()
        };
        table.cell_mut(0, 0).unwrap().set_rich_text(vec![
            line("First", Color::rgb(200, 30, 40)),
            line("Second", Color::rgb(30, 70, 200)),
        ]);
        let deck = Deck {
            slides: vec![Slide {
                shapes: vec![Shape::Table(table)],
                ..Default::default()
            }],
            ..Default::default()
        };
        let opts = RenderOptions {
            width_emu: 2_200_000.0,
            height_emu: 600_000.0,
            ..Default::default()
        };
        let png = export_slide_png(&deck.slides[0], &deck.theme, &deck.media, &opts, 1.0).unwrap();
        let png = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .unwrap()
            .to_rgb8();
        let pdf = first_pdf_raster(&export_deck_pdf(&deck, &opts).unwrap());
        for raster in [png, pdf] {
            for color in [[200, 30, 40], [30, 70, 200]] {
                assert!(
                    raster.pixels().any(|pixel| pixel.0 == color),
                    "missing compact cell line {color:?}"
                );
            }
        }
    }

    #[test]
    fn png_and_pdf_keep_paragraph_alignment_and_hanging_bullets() {
        let paragraph = |text, [r, g, b]: [u8; 3], alignment, list_style, indent_level| Paragraph {
            runs: vec![Run::new(text)
                .font("JetBrains Mono")
                .font_size(20.0 * EMU_PER_PX)
                .color(Color::rgb(r, g, b))],
            list_style,
            style: ParagraphStyle {
                alignment,
                indent_level,
                ..Default::default()
            },
        };
        let green = [23, 120, 54];
        let red = [175, 35, 25];
        let blue = [34, 65, 215];
        let slide = Slide {
            shapes: vec![Shape::TextBox(TextBox {
                id: "paragraphs".into(),
                frame: Rect::new(
                    25.0 * EMU_PER_PX,
                    8.0 * EMU_PER_PX,
                    245.0 * EMU_PER_PX,
                    210.0 * EMU_PER_PX,
                ),
                paragraphs: vec![
                    paragraph(
                        "Center",
                        green,
                        ParagraphAlignment::Center,
                        ListStyle::None,
                        0,
                    ),
                    paragraph("Right", red, ParagraphAlignment::Right, ListStyle::None, 0),
                    paragraph(
                        "WIDE WIDE WIDE WIDE WIDE WIDE WIDE WIDE",
                        blue,
                        ParagraphAlignment::Left,
                        ListStyle::Unordered,
                        1,
                    ),
                ],
            })],
            ..Default::default()
        };
        let deck = Deck {
            slides: vec![slide],
            ..Default::default()
        };
        let opts = RenderOptions {
            width_emu: 295.0 * EMU_PER_PX,
            height_emu: 220.0 * EMU_PER_PX,
            ..Default::default()
        };
        let png = export_slide_png(&deck.slides[0], &deck.theme, &deck.media, &opts, 1.0).unwrap();
        let png = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .unwrap()
            .to_rgb8();
        let pdf = first_pdf_raster(&export_deck_pdf(&deck, &opts).unwrap());
        for (raster, scale) in [(png, 1), (pdf, 2)] {
            let ink_bounds = |top, bottom, color| {
                raster
                    .enumerate_pixels()
                    .filter(|&(_, y, pixel)| {
                        (top * scale..bottom * scale).contains(&y) && pixel.0 == color
                    })
                    .map(|(x, _, _)| x / scale)
                    .fold(None, |bounds, x| {
                        let (left, right) = bounds.unwrap_or((x, x));
                        Some((left.min(x), right.max(x)))
                    })
                    .expect("formatted text should appear on this line")
            };
            let (left, right) = ink_bounds(22, 56, green);
            assert!((145..150).contains(&((left + right) / 2)));
            let (_, right) = ink_bounds(60, 94, red);
            assert!((254..261).contains(&right));
            let (marker_left, _) = ink_bounds(98, 132, blue);
            assert!((72..84).contains(&marker_left));
            for (top, bottom) in [(136, 170), (174, 208)] {
                let (left, right) = ink_bounds(top, bottom, blue);
                assert!((89..96).contains(&left), "continuation starts at {left}");
                assert!(right < 261);
            }
        }
    }

    fn first_pdf_raster(bytes: &[u8]) -> image::RgbImage {
        use printpdf::lopdf::content::Content;

        let pdf = LopdfDocument::load_mem(bytes).unwrap();
        let page = pdf.get_pages()[&1];
        let operations = Content::decode(&pdf.get_page_content(page).unwrap()).unwrap();
        let draw = operations
            .operations
            .iter()
            .find(|operation| operation.operator == "Do")
            .expect("page must draw its slide raster");
        let name = draw.operands[0].as_name().unwrap();
        let raster = pdf
            .get_dictionary(page)
            .unwrap()
            .get_deref(b"Resources", &pdf)
            .unwrap()
            .as_dict()
            .unwrap()
            .get_deref(b"XObject", &pdf)
            .unwrap()
            .as_dict()
            .unwrap()
            .get_deref(name, &pdf)
            .unwrap()
            .as_stream()
            .unwrap();
        assert_eq!(
            raster.dict.get(b"Subtype").unwrap().as_name().unwrap(),
            b"Image"
        );
        assert_eq!(
            raster.dict.get(b"ColorSpace").unwrap().as_name().unwrap(),
            b"DeviceRGB"
        );
        let dimension = |name| raster.dict.get(name).unwrap().as_i64().unwrap() as u32;
        let pixels = if raster.dict.has(b"Filter") {
            // lopdf only decompresses streams that are not marked as images.
            let mut stream = raster.clone();
            stream.dict.remove(b"Subtype");
            stream.decompressed_content().unwrap()
        } else {
            raster.content.clone()
        };
        image::RgbImage::from_raw(dimension(b"Width"), dimension(b"Height"), pixels)
            .expect("PDF slide raster should have one RGB triplet per pixel")
    }

    const STYLE_TEST_FAMILIES: &[&str] = &["Calibri", "Georgia", "Consolas", "Unavailable font"];
    const STYLE_TEST_COLUMN: u32 = 160;
    const STYLE_TEST_ROW: u32 = 40;

    fn make_raster_style_fixture() -> (Deck, RenderOptions) {
        const STYLES: &[(bool, bool)] =
            &[(false, false), (true, false), (false, true), (true, true)];
        let opts = RenderOptions {
            width_emu: STYLE_TEST_FAMILIES.len() as f64 * f64::from(STYLE_TEST_COLUMN) * EMU_PER_PX,
            height_emu: STYLES.len() as f64 * f64::from(STYLE_TEST_ROW) * EMU_PER_PX,
            ..Default::default()
        };
        let shapes = STYLE_TEST_FAMILIES
            .iter()
            .enumerate()
            .map(|(column, &family)| {
                let width = f64::from(STYLE_TEST_COLUMN) * EMU_PER_PX;
                let paragraphs = STYLES
                    .iter()
                    .map(|&(bold, italic)| {
                        let mut sample = Run::new("HÄllo");
                        sample.font_family = Some(family.to_owned());
                        sample.font_size = Some(32.0 * EMU_PER_PX);
                        sample.bold = bold;
                        sample.italic = italic;
                        sample.code = family == "Consolas";
                        Paragraph {
                            runs: vec![Run::new("x "), sample],
                            ..Default::default()
                        }
                    })
                    .collect();
                Shape::TextBox(TextBox {
                    id: family.to_owned(),
                    frame: Rect::new(column as f64 * width, 0.0, width, opts.height_emu),
                    paragraphs,
                })
            })
            .collect();
        let deck = Deck {
            slides: vec![Slide {
                shapes,
                ..Default::default()
            }],
            ..Default::default()
        };
        (deck, opts)
    }

    fn assert_raster_text_styles(raster: &image::RgbImage, scale: u32) {
        for (column, family) in STYLE_TEST_FAMILIES.iter().enumerate() {
            let sample = |row| {
                // Skip the unchanged prefix and compare identically placed runs.
                image::imageops::crop_imm(
                    raster,
                    (column as u32 * STYLE_TEST_COLUMN + 28) * scale,
                    row * STYLE_TEST_ROW * scale,
                    (STYLE_TEST_COLUMN - 28) * scale,
                    STYLE_TEST_ROW * scale,
                )
                .to_image()
            };
            let [regular, bold, italic, bold_italic] = [0, 1, 2, 3].map(sample);
            let ink =
                |patch: &image::RgbImage| patch.pixels().filter(|pixel| pixel[0] < 128).count();
            let differences = |before: &image::RgbImage, after: &image::RgbImage| {
                before
                    .pixels()
                    .zip(after.pixels())
                    .filter(|(left, right)| left[0].abs_diff(right[0]) > 64)
                    .count()
            };
            let minimum = (40 * scale * scale) as usize;
            assert!(
                ink(&regular) > minimum,
                "{family} regular glyphs should be visible"
            );
            assert!(
                ink(&italic) > minimum,
                "{family} italic glyphs should be visible"
            );
            assert!(
                ink(&bold) > ink(&regular) + minimum,
                "{family} bold should add ink"
            );
            assert!(
                ink(&bold_italic) > ink(&italic) + minimum,
                "{family} bold italic should add ink"
            );
            assert!(
                differences(&regular, &italic) > minimum,
                "{family} italic should change glyph pixels"
            );
            assert!(
                differences(&bold, &bold_italic) > minimum,
                "{family} bold italic should change bold glyph pixels"
            );
        }
    }

    #[test]
    fn export_slide_png_preserves_raster_text_styles() {
        let (deck, opts) = make_raster_style_fixture();
        let png = export_slide_png(&deck.slides[0], &deck.theme, &deck.media, &opts, 1.0).unwrap();
        let raster = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .unwrap()
            .to_rgb8();
        assert_raster_text_styles(&raster, 1);
    }

    #[test]
    fn export_deck_pdf_preserves_raster_text_styles() {
        let (deck, opts) = make_raster_style_fixture();
        assert_raster_text_styles(
            &first_pdf_raster(&export_deck_pdf(&deck, &opts).unwrap()),
            2,
        );
    }

    #[test]
    fn png_text_does_not_spill_when_a_single_glyph_cannot_fit() {
        let opts = RenderOptions {
            width_emu: 320.0 * EMU_PER_PX,
            height_emu: 180.0 * EMU_PER_PX,
            ..Default::default()
        };
        let narrow_box = |x: f64, width: f64| {
            let mut glyph = Run::new("W");
            glyph.font_size = Some(64.0 * EMU_PER_PX);
            Shape::TextBox(TextBox {
                id: String::new(),
                frame: Rect::new(x * EMU_PER_PX, 0.0, width * EMU_PER_PX, opts.height_emu),
                paragraphs: vec![Paragraph {
                    runs: vec![glyph],
                    ..Default::default()
                }],
            })
        };
        let slide = Slide {
            shapes: vec![narrow_box(100.0, 30.0), narrow_box(220.0, 10.0)],
            ..Default::default()
        };
        let png = export_slide_png(
            &slide,
            &Theme::default(),
            &MediaStore::default(),
            &opts,
            1.0,
        )
        .unwrap();
        let raster = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .unwrap()
            .to_rgb8();
        let mut ink = raster
            .enumerate_pixels()
            .filter(|(_, _, pixel)| pixel.0 != [255; 3]);
        assert!(
            ink.next().is_some_and(|(x, _, _)| (100..130).contains(&x)),
            "part of the oversized glyph should remain visible"
        );
        assert!(
            ink.all(|(x, _, _)| (100..130).contains(&x)),
            "no text should spill out of either narrow box"
        );
    }

    /// Builds a slide containing a text box and a rectangle.
    fn make_slide(text: &str, index: usize) -> Slide {
        let mut slide = Slide::default();
        slide.shapes.push(Shape::TextBox(TextBox {
            id: String::new(),
            frame: Rect::new(100_000.0, 100_000.0, 8_000_000.0, 1_000_000.0),
            paragraphs: vec![Paragraph {
                runs: vec![Run::new(format!("Slide {index}: {text}"))],
                ..Default::default()
            }],
        }));
        slide.shapes.push(Shape::Geometric(GeometricShape {
            id: String::new(),
            transform: Transform {
                frame: Rect::new(1_000_000.0, 2_000_000.0, 2_000_000.0, 2_000_000.0),
                rotation: 0.0,
            },
            geometry: Geometry::Rectangle,
            style: Style {
                fill: Some(Fill::Solid(Color::rgb(50, 100, 200))),
                outline: None,
                shadow: None,
            },
        }));
        slide
    }

    /// Builds a deck with the requested number of slides.
    fn make_deck(n_slides: usize) -> Deck {
        let mut deck = Deck {
            id: "test-deck".to_string(),
            ..Default::default()
        };
        for i in 0..n_slides {
            deck.slides.push(make_slide("content", i));
        }
        deck
    }

    #[test]
    fn export_slide_svg_produces_valid_svg() {
        let slide = make_slide("Hello SVG", 0);
        let svg = export_slide_svg(
            &slide,
            &Theme::default(),
            &MediaStore::new(),
            &RenderOptions::default(),
        );
        assert!(svg.starts_with("<svg"));
        assert!(svg.contains("Hello SVG"));
    }

    #[test]
    fn export_slide_png_produces_valid_png() {
        let slide = make_slide("PNG text", 0);
        let png = export_slide_png(
            &slide,
            &Theme::default(),
            &MediaStore::new(),
            &RenderOptions::default(),
            1.0,
        )
        .expect("png export should succeed");
        const PNG_MAGIC: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
        assert_eq!(&png[..8], &PNG_MAGIC);
    }

    #[test]
    fn export_uses_each_native_background_and_keeps_high_contrast_override() {
        let media = MediaStore::new();
        let options = RenderOptions::default();
        let mut theme = Theme::default();
        let mut slide = Slide::default();
        for (background, fill, pixel) in [
            (
                Some(Color::rgb(221, 236, 244)),
                "#ddecf4",
                [221, 236, 244, 255],
            ),
            (
                Some(Color::rgb(244, 236, 222)),
                "#f4ecde",
                [244, 236, 222, 255],
            ),
            (None, "#ffffff", [255, 255, 255, 255]),
        ] {
            slide.background = background;
            let svg = export_slide_svg(&slide, &theme, &media, &options);
            assert!(svg.contains(&format!("fill=\"{fill}\"")));
            let png = export_slide_png(&slide, &theme, &media, &options, 0.1).unwrap();
            let image = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
                .unwrap()
                .into_rgba8();
            assert_eq!(image.get_pixel(0, 0).0, pixel);
        }

        slide.background = Some(Color::white());
        theme.background = Color::black();
        theme.high_contrast = true;
        let svg = export_slide_svg(&slide, &theme, &media, &options);
        assert!(svg.contains("fill=\"#000000\""));
        let png = export_slide_png(&slide, &theme, &media, &options, 0.1).unwrap();
        let image = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .unwrap()
            .into_rgba8();
        assert_eq!(image.get_pixel(0, 0).0, [0, 0, 0, 255]);
    }

    #[test]
    fn export_slide_png_deterministic() {
        let slide = make_slide("Same", 0);
        let opts = RenderOptions::default();
        let theme = Theme::default();
        let media = MediaStore::new();
        let first = export_slide_png(&slide, &theme, &media, &opts, 1.5).unwrap();
        let second = export_slide_png(&slide, &theme, &media, &opts, 1.5).unwrap();
        assert_eq!(first, second, "identical input must yield identical PNG");
    }

    #[test]
    fn export_deck_pdf_produces_valid_pdf() {
        let deck = make_deck(3);
        let pdf = export_deck_pdf(&deck, &RenderOptions::default()).expect("pdf export");
        assert!(pdf.starts_with(b"%PDF"));
    }

    #[test]
    fn export_deck_pdf_has_multiple_pages() {
        let opts = RenderOptions::default();
        let single = export_deck_pdf(&make_deck(1), &opts).unwrap();
        let triple = export_deck_pdf(&make_deck(3), &opts).unwrap();
        assert!(
            triple.len() > single.len(),
            "a 3-slide deck should be larger than a 1-slide deck"
        );

        // Precise check: parse the PDF and count page objects.
        let parsed = printpdf::lopdf::Document::load_from(Cursor::new(&triple[..])).unwrap();
        assert_eq!(
            parsed.get_pages().len(),
            3,
            "a 3-slide deck must produce a 3-page PDF"
        );
    }

    #[test]
    fn export_deck_pdf_deterministic() {
        let deck = make_deck(3);
        let opts = RenderOptions::default();
        let first = export_deck_pdf(&deck, &opts).unwrap();
        let second = export_deck_pdf(&deck, &opts).unwrap();
        assert_eq!(first, second, "identical input must yield identical PDF");
    }
}
