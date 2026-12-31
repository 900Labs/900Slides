//! Deterministic slide rendering to SVG.
//!
//! The renderer is pure: it takes immutable references to a slide, theme, and
//! media store and produces an SVG string plus a stable hash. It performs no
//! I/O or network calls and measures text with bundled fonts, so the same
//! inputs always produce byte-identical output (`PRODUCT_SPEC.md` §6.5).
//!
//! SVG user units are EMU directly: the `viewBox` width and height are the
//! slide dimensions in EMU, so all coordinates and sizes below are in EMU
//! (`PRODUCT_SPEC.md` §7.3).

use std::hash::Hasher;
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use base64::Engine as _;
use slides_core::{
    CellAlign, ChartShape, Color, DashStyle, Fill, GeometricShape, Geometry, HeadingLevel,
    ImageShape, Layout, ListStyle, Master, MediaStore, Outline, Paragraph, ParagraphAlignment,
    PassthroughObject, PlaceholderDef, Rect, Run, Shadow, Shape, Style, TableBorders, TableCell,
    TableShape, TextBox, Theme, Transform, VerticalAlign,
};
use unicode_segmentation::UnicodeSegmentation as _;
use usvg::fontdb;

/// Horizontal padding inside a text box, in EMU (0.1 inch).
const TEXT_PADDING_EMU: f64 = 91_440.0;
/// Table cell padding and automatic font size match the editor and ODP defaults.
const TABLE_TEXT_PADDING_EMU: f64 = 38_100.0;
const TABLE_TEXT_FONT_SIZE_EMU: f64 = 139_700.0;
/// Gap between the list marker and the body text, in EMU.
const LIST_MARKER_GAP_EMU: f64 = 57_150.0;
/// Body font size, in EMU (18 pt = 18 * 12700).
const TEXT_FONT_SIZE_EMU: f64 = 228_600.0;
/// Constant estimated line height between paragraphs, in EMU (~0.4 inch).
const TEXT_LINE_HEIGHT_EMU: f64 = 360_000.0;
/// Horizontal indent per level, in EMU (~0.25 inch).
const INDENT_EMU: f64 = 360_000.0;
/// Extra left indent for blockquote paragraphs, in EMU.
const BLOCKQUOTE_INDENT_EMU: f64 = 180_000.0;
/// Width of the blockquote left border, in EMU.
const BLOCKQUOTE_BORDER_WIDTH_EMU: f64 = 30_000.0;
/// Color of the blockquote left border.
const BLOCKQUOTE_BORDER_COLOR: &str = "#cccccc";
/// Font stack used for code blocks and inline code.
const CODE_BLOCK_FONT: &str = "Courier New, monospace";
/// Background color for code blocks.
const CODE_BLOCK_BACKGROUND: &str = "#f5f5f5";
/// Relative font size for superscript/subscript runs.
const SCRIPT_FONT_SIZE: &str = "0.7em";
/// Fill color used for the header row when a header cell has no explicit fill.
const TABLE_HEADER_FILL: &str = "#d9e1f2";
/// Stroke color of placeholder layout guide rectangles (light gray).
const PLACEHOLDER_GUIDE_STROKE: &str = "#cccccc";
/// Dash pattern of placeholder layout guide rectangles.
const PLACEHOLDER_GUIDE_DASH: &str = "4 4";
/// Stroke width of placeholder layout guide rectangles.
const PLACEHOLDER_GUIDE_STROKE_WIDTH: &str = "1";
/// Fill color of placeholder layout guide labels (light gray).
const PLACEHOLDER_GUIDE_LABEL_COLOR: &str = "#999999";
/// Font size of placeholder layout guide labels, in EMU.
const PLACEHOLDER_GUIDE_LABEL_SIZE: &str = "150000";
/// CSS class tagging placeholder layout guide elements, so the editor can show
/// them and export/presenter can hide them via CSS.
const PLACEHOLDER_GUIDE_CLASS: &str = "layout-guide";
/// Bundled SIL Open Font License sans family, embedded in the binary so
/// rendered SVGs display identically in any viewer without external fonts.
const INTER_REGULAR: &[u8] = include_bytes!("../fonts/Inter-Regular.ttf");
/// Bundled SIL Open Font License serif family.
const SOURCE_SERIF_REGULAR: &[u8] = include_bytes!("../fonts/SourceSerif4-Regular.ttf");
/// Bundled SIL Open Font License monospace family.
const JETBRAINS_MONO_REGULAR: &[u8] = include_bytes!("../fonts/JetBrainsMono-Regular.ttf");
const INTER_FAMILIES: &[&str] = &["Inter", "Calibri", "Helvetica", "Verdana", "Arial"];
const SOURCE_SERIF_FAMILIES: &[&str] = &["Source Serif 4", "Georgia"];
const JETBRAINS_MONO_FAMILIES: &[&str] = &["JetBrains Mono", "Courier New", "Consolas"];

/// Bundled TrueType faces and their CSS family names, canonical name first.
pub const BUNDLED_FONTS: &[(&[u8], &[&str])] = &[
    (INTER_REGULAR, INTER_FAMILIES),
    (SOURCE_SERIF_REGULAR, SOURCE_SERIF_FAMILIES),
    (JETBRAINS_MONO_REGULAR, JETBRAINS_MONO_FAMILIES),
];

/// Bundled faces for raster export, including static bold, italic and bold italic.
pub fn bundled_raster_fonts() -> impl Iterator<Item = (&'static [u8], &'static [&'static str])> {
    const INTER_STYLES: [&[u8]; 3] = [
        include_bytes!("../fonts/Inter-Bold.ttf"),
        include_bytes!("../fonts/Inter-Italic.ttf"),
        include_bytes!("../fonts/Inter-BoldItalic.ttf"),
    ];
    const SOURCE_SERIF_STYLES: [&[u8]; 3] = [
        include_bytes!("../fonts/SourceSerif4-Bold.otf"),
        include_bytes!("../fonts/SourceSerif4-It.otf"),
        include_bytes!("../fonts/SourceSerif4-BoldIt.otf"),
    ];
    const JETBRAINS_MONO_STYLES: [&[u8]; 3] = [
        include_bytes!("../fonts/JetBrainsMono-Bold.ttf"),
        include_bytes!("../fonts/JetBrainsMono-Italic.ttf"),
        include_bytes!("../fonts/JetBrainsMono-BoldItalic.ttf"),
    ];
    let styled = [
        (INTER_STYLES, INTER_FAMILIES),
        (SOURCE_SERIF_STYLES, SOURCE_SERIF_FAMILIES),
        (JETBRAINS_MONO_STYLES, JETBRAINS_MONO_FAMILIES),
    ];
    // Keep the existing regular-face fallback order for unsupported glyphs.
    BUNDLED_FONTS.iter().copied().chain(
        styled
            .into_iter()
            .flat_map(|(faces, families)| faces.into_iter().map(move |data| (data, families))),
    )
}

/// Shared database for measuring and rasterizing slide text without scanning
/// system fonts. Each bundled face includes the family aliases used by decks.
pub fn bundled_font_database() -> &'static Arc<fontdb::Database> {
    static DATABASE: OnceLock<Arc<fontdb::Database>> = OnceLock::new();
    DATABASE.get_or_init(|| {
        let mut db = fontdb::Database::new();
        for (data, families) in bundled_raster_fonts() {
            for id in db.load_font_source(fontdb::Source::Binary(Arc::new(data))) {
                let Some(mut face) = db.face(id).cloned() else {
                    continue;
                };
                let Some(&(_, language)) = face.families.first() else {
                    continue;
                };
                for &family in families {
                    if !face.families.iter().any(|(name, _)| name == family) {
                        face.families.push((family.to_owned(), language));
                    }
                }
                db.remove_face(id);
                db.push_face_info(face);
            }
        }
        db.set_sans_serif_family("Inter");
        db.set_serif_family("Source Serif 4");
        db.set_monospace_family("JetBrains Mono");
        Arc::new(db)
    })
}

/// MIME type used for embedded TrueType font data URIs.
const FONT_TTF_MIME: &str = "font/ttf";
/// Background color applied to code lines in the active step.
const CODE_STEP_HIGHLIGHT: &str = "#fff3cd";
/// Opacity applied to code lines not in the active step (dimmed).
const CODE_STEP_DIM_OPACITY: &str = "0.4";

/// Options controlling the dimensions of a rendered slide.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderOptions {
    /// Slide width, in EMU.
    pub width_emu: f64,
    /// Slide height, in EMU.
    pub height_emu: f64,
    /// Deck slide master whose background layers are painted behind every
    /// slide's content. Defaults to an empty master so call sites that do not
    /// set it render identically to before (acceptance criterion: old decks
    /// are visually unchanged).
    pub master: Master,
    /// The deck's named layouts. When a slide's `layout_ref` matches one of
    /// these, that layout's placeholder frames are painted as light dashed
    /// guides above the master background and below the slide content.
    /// Defaults to empty so no guides are painted.
    pub layouts: Vec<Layout>,
    /// When true, embeds bundled fonts as base64 `@font-face` declarations in
    /// the SVG `<defs>` so the output renders identically in any viewer.
    /// Defaults to false for editor performance; set true on export.
    pub embed_fonts: bool,
    /// Which code-step range is active (0-indexed) for stepped code
    /// highlighting. Lines in the active step are highlighted; others dimmed.
    pub code_active_step: usize,
}

impl Default for RenderOptions {
    /// The PPTX default 16:9 slide: 12,192,000 x 6,858,000 EMU, with no master
    /// and no layouts (so rendering matches the pre-template behavior).
    fn default() -> Self {
        Self {
            width_emu: 12_192_000.0,
            height_emu: 6_858_000.0,
            master: Master::default(),
            layouts: Vec::new(),
            embed_fonts: false,
            code_active_step: 0,
        }
    }
}

/// A rendered slide: its SVG markup and a stable hash of that markup.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderedSlide {
    /// The SVG markup for the slide, as a single `<svg>` document.
    pub svg: String,
    /// Stable 64-bit hash of the `svg` bytes (see [`render_slide`]).
    pub hash: u64,
}

/// Renders a single slide to deterministic SVG.
///
/// The output is one `<svg viewBox="0 0 W H" xmlns="http://www.w3.org/2000/svg">`
/// element where `W` and `H` are the slide dimensions in EMU. The theme
/// background is painted first, then shapes are emitted in `slide.shapes`
/// order. Shadow filters are defined in a `<defs>` block with stable ids
/// `sh0`, `sh1`, ... assigned by shape render order.
///
/// The `hash` is computed with [`twox_hash::XxHash64`] seeded with `0` over
/// the final `svg` bytes. xxHash is a fixed, seed-documented algorithm (unlike
/// `std::collections::hash_map::DefaultHasher`, whose output is not stable
/// across Rust versions), so the same inputs yield the same `svg` and `hash`
/// across runs and machines.
pub fn render_slide(
    slide: &slides_core::Slide,
    theme: &Theme,
    media: &MediaStore,
    opts: &RenderOptions,
) -> RenderedSlide {
    let options = usvg::Options {
        font_family: "Inter".to_owned(),
        fontdb: bundled_font_database().clone(),
        ..Default::default()
    };
    render_slide_with_text_wrapping(slide, theme, media, opts, &|text| {
        measure_text(text, &options)
    })
}

/// Renders a slide with width-constrained text lines using a supplied measurer.
/// `measure_text` measures a standalone SVG text element in EMU with the
/// same fonts and layout engine used to draw the slide.
pub fn render_slide_with_text_wrapping(
    slide: &slides_core::Slide,
    theme: &Theme,
    media: &MediaStore,
    opts: &RenderOptions,
    measure_text: &dyn Fn(&str) -> f64,
) -> RenderedSlide {
    let slide_theme = slide
        .background
        .filter(|_| !theme.high_contrast)
        .map(|background| Theme {
            background,
            ..theme.clone()
        });
    let theme = slide_theme.as_ref().unwrap_or(theme);
    let width = opts.width_emu;
    let height = opts.height_emu;

    let mut defs = String::new();
    let mut body = String::new();
    let mut shadow_counter: usize = 0;

    // When a slide has a build-in animation, wrap each step's target shape in a
    // `<g>` tagged with the step and effect CSS classes, and collect the effects
    // so a `<style>` block of `@keyframes` can be emitted. The classes are inert
    // in the static editor SVG; the presenter activates them via CSS.
    let mut build_style = String::new();
    let mut used_effects: Vec<slides_core::BuildEffect> = Vec::new();
    let mut build_map: std::collections::BTreeMap<usize, (usize, slides_core::BuildEffect)> =
        std::collections::BTreeMap::new();
    if let Some(anim) = &slide.animation {
        for (step_index, step) in anim.steps.iter().enumerate() {
            if !used_effects.contains(&step.effect) {
                used_effects.push(step.effect);
            }
            // First step wins per shape; later steps (e.g. disappear) are
            // handled by the presenter timeline.
            build_map
                .entry(step.shape_index)
                .or_insert((step_index, step.effect));
        }
    }

    // Paint the master's background layers behind all slide content, but after
    // the theme background rect (which is emitted directly into the SVG before
    // `body`). A background shape with a drop shadow gets its own stable filter
    // id, continuing the same counter the slide shapes use below so ids stay
    // unique and deterministic.
    for bg in &opts.master.background_shapes {
        let filter_id = bg.style.shadow.as_ref().map(|shadow| {
            let id = shadow_counter;
            shadow_counter += 1;
            push_shadow_filter(id, shadow, &mut defs);
            id
        });
        render_geometry(bg.geometry, &bg.style, bg.transform, filter_id, &mut body);
    }

    // Paint placeholder layout guides (editor overlays) for the slide's layout,
    // if any. These render above the master background but below the slide
    // content so the slide's text appears on top of the guides.
    render_layout_guides(slide, &opts.master, &opts.layouts, &mut body);

    for (shape_index, shape) in slide.shapes.iter().enumerate() {
        let mut frag = String::new();
        match shape {
            Shape::TextBox(text_box) => {
                let frame = text_box.frame;
                // Protect adjacent content when an indivisible glyph is wider
                // than the box. Vertical overflow keeps the original policy.
                let clip_id = format!("text-width-{shape_index}");
                defs.push_str(&format!(
                    "<clipPath id=\"{clip_id}\"><rect x=\"{}\" y=\"0\" width=\"{}\" height=\"{}\"/></clipPath>",
                    fnum(frame.x), fnum(frame.width.max(0.0)), fnum(height),
                ));
                render_text_box(
                    text_box,
                    theme,
                    opts.code_active_step,
                    false,
                    &TextWrapping {
                        measure: measure_text,
                        clip_id,
                    },
                    &mut frag,
                );
            }
            Shape::Passthrough(object) => render_passthrough(object, &mut frag),
            Shape::Image(image) => render_image(image, media, &mut frag),
            Shape::Geometric(geometric) => {
                let filter_id = geometric.style.shadow.as_ref().map(|shadow| {
                    let id = shadow_counter;
                    shadow_counter += 1;
                    push_shadow_filter(id, shadow, &mut defs);
                    id
                });
                render_geometric(geometric, filter_id, &mut frag);
            }
            Shape::Table(table) => render_table(
                table,
                theme,
                shape_index,
                measure_text,
                &mut defs,
                &mut frag,
            ),
            Shape::Chart(chart) => render_chart(chart, &mut frag),
        }

        let shape_id = shape.id();
        if let Some((step_index, effect)) = build_map.get(&shape_index) {
            let mut class = format!(
                "build-{step_index} {}",
                slides_animation::css_class(*effect)
            );
            if !shape_id.is_empty() {
                class.push_str(" shape-");
                class.push_str(&escape_xml(shape_id));
            }
            body.push_str(&format!("<g class=\"{class}\">"));
            body.push_str(&frag);
            body.push_str("</g>");
        } else if !shape_id.is_empty() {
            let escaped = escape_xml(shape_id);
            body.push_str(&format!(
                "<g class=\"shape-{escaped}\" data-shape-id=\"{escaped}\">"
            ));
            body.push_str(&frag);
            body.push_str("</g>");
        } else {
            body.push_str(&frag);
        }
    }

    if !used_effects.is_empty() {
        build_style.push_str("<style>");
        for effect in &used_effects {
            build_style.push_str(slides_animation::keyframes(*effect));
        }
        build_style.push_str("</style>");
    }

    let mut svg = String::new();
    svg.push_str(&format!(
        "<svg viewBox=\"0 0 {w} {h}\" xmlns=\"http://www.w3.org/2000/svg\">",
        w = fnum(width),
        h = fnum(height)
    ));
    svg.push_str(&format!(
        "<rect width=\"{w}\" height=\"{h}\" fill=\"{fill}\"/>",
        w = fnum(width),
        h = fnum(height),
        fill = hex_color(&theme.background)
    ));
    if opts.embed_fonts {
        defs.push_str(&embedded_font_styles());
    }
    if !defs.is_empty() {
        svg.push_str("<defs>");
        svg.push_str(&defs);
        svg.push_str("</defs>");
    }
    if !build_style.is_empty() {
        svg.push_str(&build_style);
    }
    svg.push_str(&body);
    svg.push_str("</svg>");

    let mut hasher = twox_hash::XxHash64::default();
    hasher.write(svg.as_bytes());
    let hash = hasher.finish();

    RenderedSlide { svg, hash }
}

/// Measures text advance and right-side ink overhang with the same shaping
/// and fallback as the PNG and PDF rasterizer.
fn measure_text(text: &str, options: &usvg::Options<'_>) -> f64 {
    let svg = format!("<svg xmlns=\"http://www.w3.org/2000/svg\">{text}</svg>");
    usvg::Tree::from_str(&svg, options)
        .ok()
        .and_then(|tree| {
            tree.root().children().iter().find_map(|node| match node {
                usvg::Node::Text(text) => Some(f64::from(
                    text.bounding_box()
                        .right()
                        .max(text.flattened().bounding_box().right()),
                )),
                _ => None,
            })
        })
        .unwrap_or(0.0)
}

/// Cached base64-encoded font data, computed once and reused across all
/// renders and aliases (avoids re-encoding ~2.3MB of fonts per export).
fn font_base64(data: &'static [u8]) -> &'static str {
    static INTER_B64: OnceLock<String> = OnceLock::new();
    static SERIF_B64: OnceLock<String> = OnceLock::new();
    static MONO_B64: OnceLock<String> = OnceLock::new();
    let cell = if std::ptr::eq(data, INTER_REGULAR) {
        &INTER_B64
    } else if std::ptr::eq(data, SOURCE_SERIF_REGULAR) {
        &SERIF_B64
    } else {
        &MONO_B64
    };
    cell.get_or_init(|| base64::engine::general_purpose::STANDARD.encode(data))
}

/// Builds a single `@font-face` rule binding the CSS font-family `name` to the
/// base64-encoded font `data`. The same font data can be bound under several
/// names (aliases) so the theme's existing `font-family` attributes resolve to
/// the bundled fonts without changing the render logic.
fn font_face_css(name: &str, data: &'static [u8]) -> String {
    let b64 = font_base64(data);
    format!(
        "@font-face {{ font-family: '{name}'; src: url(data:{mime};base64,{b64}) format('truetype'); }}",
        mime = FONT_TTF_MIME
    )
}

/// Builds the `<style>` block of `@font-face` declarations for the three bundled
/// fonts, including aliases for the common theme font-family names so existing
/// `font-family` attributes resolve to the bundled families. Output is fully
/// deterministic (fixed alias order, deterministic base64 encoding).
fn embedded_font_styles() -> String {
    let mut css = String::from("<style>");
    for (data, families) in BUNDLED_FONTS {
        for name in *families {
            css.push_str(&font_face_css(name, data));
        }
    }
    css.push_str("</style>");
    css
}

/// Renders a chart by delegating to [`slides_chart::render_chart_svg`] and
/// embedding the result as a nested `<svg>` positioned at the chart's frame.
///
/// The chart crate emits a standalone `<svg viewBox="0 0 W H">` document sized
/// to the dimensions it is given. To place it on the slide without it expanding
/// to fill the entire viewport, the `x`, `y`, `width`, and `height` attributes
/// are injected into the root tag, turning it into a nested viewport. This is
/// safe because the chart output contains exactly one `<svg` token (its root);
/// every chart primitive is a `<rect>`/`<text>`/`<path>`/`<circle>`/`<polyline>`.
fn render_chart(chart: &ChartShape, out: &mut String) {
    let frame = &chart.transform.frame;
    let mut svg = slides_chart::render_chart_svg(chart, frame.width, frame.height);
    let header = format!(
        "<svg x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\" ",
        x = fnum(frame.x),
        y = fnum(frame.y),
        w = fnum(frame.width),
        h = fnum(frame.height),
    );
    svg = svg.replacen("<svg ", &header, 1);
    out.push_str(&svg);
}

/// Formats an EMU/coordinate value as a deterministic string.
///
/// Whole numbers render without a decimal point (e.g. `12192000`); fractional
/// values use Rust's shortest round-trip representation. The output depends
/// only on the input value, never on locale or formatting flags.
fn fnum(value: f64) -> String {
    format!("{value}")
}

/// Formats a [`Color`] as an opaque `#rrggbb` hex string (alpha is ignored).
fn hex_color(color: &Color) -> String {
    format!(
        "#{r:02x}{g:02x}{b:02x}",
        r = color.r,
        g = color.g,
        b = color.b
    )
}

/// Escapes the five XML special characters (`& < > " '`) for use in text
/// content or attribute values.
fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Quote family names that cannot be parsed as CSS identifiers, retaining
/// generic families and commas separating fallback families.
fn escape_font_family(input: &str) -> String {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut quote = None;
    let mut escaped = false;
    for (index, ch) in input.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && quote.is_some() {
            escaped = true;
        } else if Some(ch) == quote {
            quote = None;
        } else if quote.is_none() && (ch == '\'' || ch == '"') {
            quote = Some(ch);
        } else if quote.is_none() && ch == ',' {
            parts.push(&input[start..index]);
            start = index + 1;
        }
    }
    parts.push(&input[start..]);
    let value = parts
        .into_iter()
        .map(|part| {
            let part = part.trim();
            let quoted = part.starts_with('\'') || part.starts_with('"');
            let valid = part.split_whitespace().all(|word| {
                let mut chars = word.chars();
                chars
                    .next()
                    .is_some_and(|c| c.is_alphabetic() || c == '_' || c == '-')
                    && chars.all(|c| c.is_alphanumeric() || c == '_' || c == '-')
            });
            if quoted || valid || part.is_empty() {
                part.to_owned()
            } else if !part.contains('\'') {
                format!("'{part}'")
            } else {
                format!("\"{}\"", part.replace('"', "\\\""))
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    escape_xml(&value)
}

#[cfg(test)]
mod font_family_serialization_tests {
    use super::escape_font_family;

    #[test]
    fn quotes_invalid_family_names_but_preserves_fallbacks() {
        assert_eq!(
            escape_font_family("Wave 30 Missing Font, sans-serif"),
            "&apos;Wave 30 Missing Font&apos;, sans-serif"
        );
        assert_eq!(
            escape_font_family("'Family, 30', monospace"),
            "&apos;Family, 30&apos;, monospace"
        );
        assert_eq!(
            escape_font_family("Courier New, monospace"),
            "Courier New, monospace"
        );
    }
}

/// Checks whether a URL is safe to emit as an SVG `href` attribute. Only
/// `http(s)`, `mailto`, `tel`, and fragment (`#`) links are emitted as
/// clickable; dangerous schemes (`javascript:`, `data:`, `vbscript:`,
/// protocol-relative `//`) are neutralized (the `<a>` is emitted without
/// an href so the link is visually present but not clickable).
fn is_safe_href(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.starts_with('#') {
        return true;
    }
    let lowered = trimmed.to_ascii_lowercase();
    const SAFE_SCHEMES: &[&str] = &["https:", "http:", "mailto:", "tel:"];
    if SAFE_SCHEMES.iter().any(|s| lowered.starts_with(s)) {
        return true;
    }
    if trimmed.starts_with("//") {
        return false;
    }
    if let Some(colon) = lowered.find(':') {
        let before = &lowered[..colon];
        if !before.contains('/') {
            return false;
        }
    }
    true
}

/// Pushes a drop-shadow `<filter>` definition with the given stable id.
fn push_shadow_filter(id: usize, shadow: &Shadow, out: &mut String) {
    let sid = format!("sh{id}");
    let dx = fnum(shadow.offset_x);
    let dy = fnum(shadow.offset_y);
    let blur = fnum(shadow.blur);
    let color = hex_color(&shadow.color);
    let opacity = fnum(shadow.opacity);
    out.push_str(&format!(
        "<filter id=\"{sid}\" x=\"-50%\" y=\"-50%\" width=\"200%\" height=\"200%\">"
    ));
    out.push_str(&format!(
        "<feDropShadow dx=\"{dx}\" dy=\"{dy}\" stdDeviation=\"{blur}\" flood-color=\"{color}\" flood-opacity=\"{opacity}\"/>"
    ));
    out.push_str("</filter>");
}

/// Pushes a `transform="rotate(rot, cx, cy)"` attribute when rotation is non-zero.
fn push_transform(out: &mut String, rotation: f64, cx: f64, cy: f64) {
    if rotation != 0.0 {
        let rot = fnum(rotation);
        let cx = fnum(cx);
        let cy = fnum(cy);
        out.push_str(&format!(" transform=\"rotate({rot},{cx},{cy})\""));
    }
}

/// Pushes a `filter="url(#shN)"` attribute when a shadow filter was assigned.
fn push_filter(out: &mut String, filter_id: Option<usize>) {
    if let Some(id) = filter_id {
        out.push_str(&format!(" filter=\"url(#sh{id})\""));
    }
}

/// Pushes the shared style attributes (fill, stroke, stroke-width,
/// stroke-dasharray) in a fixed order.
fn push_style(out: &mut String, style: &Style) {
    match &style.fill {
        Some(Fill::Solid(color)) => {
            let fill = hex_color(color);
            out.push_str(&format!(" fill=\"{fill}\""));
            if color.a < 255 {
                out.push_str(&format!(
                    " fill-opacity=\"{}\"",
                    fnum(color.a as f64 / 255.0)
                ));
            }
        }
        None => out.push_str(" fill=\"none\""),
    }
    if let Some(outline) = &style.outline {
        push_outline(out, outline);
    }
}

/// Pushes `stroke`, `stroke-width`, and (optionally) `stroke-dasharray`.
fn push_outline(out: &mut String, outline: &Outline) {
    let stroke = hex_color(&outline.color);
    let width = fnum(outline.width_emu);
    out.push_str(&format!(" stroke=\"{stroke}\" stroke-width=\"{width}\""));
    push_dash_array(out, &outline.dash);
}

/// Pushes a `stroke-dasharray` attribute for a non-solid dash style.
fn push_dash_array(out: &mut String, dash: &DashStyle) {
    match dash {
        DashStyle::Solid => {}
        DashStyle::Dash => out.push_str(" stroke-dasharray=\"300000,150000\""),
        DashStyle::Dot => out.push_str(" stroke-dasharray=\"60000,60000\""),
        DashStyle::DashDot => out.push_str(" stroke-dasharray=\"300000,150000,60000,150000\""),
    }
}

/// Render state of a code line relative to the active step.
enum CodeStepState {
    /// The line belongs to the active step and is highlighted.
    Active,
    /// The line is not in the active step (or in no step at all) and is dimmed.
    Dimmed,
    /// No stepping applies; the line renders normally.
    Neutral,
}

/// Parses a stepped code range string (e.g. `"1-3|4|5,7"`) into one step per
/// pipe-separated segment. Within a step, comma-separated entries are either a
/// single line number (`"5"`) or an inclusive range (`"1-3"`). Whitespace is
/// tolerated and malformed entries are skipped. An empty (or all-whitespace)
/// input yields no steps.
fn parse_code_steps(ranges: &str) -> Vec<Vec<std::ops::RangeInclusive<usize>>> {
    let trimmed = ranges.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let mut steps = Vec::new();
    for segment in trimmed.split('|') {
        let mut step_ranges = Vec::new();
        for entry in segment.split(',') {
            let entry = entry.trim();
            if entry.is_empty() {
                continue;
            }
            let range = match entry.split_once('-') {
                Some((start, end)) => {
                    match (start.trim().parse::<usize>(), end.trim().parse::<usize>()) {
                        (Ok(start), Ok(end)) => start..=end,
                        _ => continue,
                    }
                }
                None => match entry.parse::<usize>() {
                    Ok(n) => n..=n,
                    Err(_) => continue,
                },
            };
            step_ranges.push(range);
        }
        steps.push(step_ranges);
    }
    steps
}

/// Returns the render state for a 1-based `line` given a parsed `steps` table
/// and the `active_step` index (0-based). When `steps` is empty no stepping
/// applies. A line in the active step is [`CodeStepState::Active`]; otherwise it
/// is [`CodeStepState::Dimmed`] (covering lines in other steps and lines in no
/// step at all).
fn line_step_state(
    steps: &[Vec<std::ops::RangeInclusive<usize>>],
    active_step: usize,
    line: usize,
) -> CodeStepState {
    if steps.is_empty() {
        return CodeStepState::Neutral;
    }
    let in_active = steps
        .get(active_step)
        .is_some_and(|ranges| ranges.iter().any(|r| r.contains(&line)));
    if in_active {
        CodeStepState::Active
    } else {
        CodeStepState::Dimmed
    }
}

struct TextWrapping<'a> {
    measure: &'a dyn Fn(&str) -> f64,
    clip_id: String,
}

fn render_text_box(
    text_box: &TextBox,
    theme: &Theme,
    code_active_step: usize,
    compact_table: bool,
    wrapping: &TextWrapping<'_>,
    out: &mut String,
) {
    let background = theme.background;
    let dark_background =
        (0.299 * background.r as f64 + 0.587 * background.g as f64 + 0.114 * background.b as f64)
            < 140.0;
    let foreground = if theme.high_contrast || dark_background {
        "#ffffff"
    } else {
        "#202637"
    };
    out.push_str(&format!("<g fill=\"{foreground}\">"));
    let padding = if compact_table {
        TABLE_TEXT_PADDING_EMU
    } else {
        TEXT_PADDING_EMU
    };
    let base_x = text_box.frame.x + padding;
    let mut baseline = text_box.frame.y;
    let mut first_line = true;
    let mut previous_descent = 0.0;
    let mut list_number = 0;
    for (index, paragraph) in text_box.paragraphs.iter().enumerate() {
        let style = &paragraph.style;
        let logical_x = base_x + style.indent_level as f64 * INDENT_EMU;
        let left = logical_x
            + if style.blockquote {
                BLOCKQUOTE_INDENT_EMU
            } else {
                0.0
            };
        let right = text_box.frame.x + text_box.frame.width - padding;
        let (anchor, alignment) = match style.alignment {
            ParagraphAlignment::Left => ("start", 0.0),
            ParagraphAlignment::Center => ("middle", 0.5),
            ParagraphAlignment::Right => ("end", 1.0),
        };
        let default_size = if compact_table && paragraph.style.heading.is_none() {
            TABLE_TEXT_FONT_SIZE_EMU
        } else {
            paragraph_font(paragraph, theme).1
        };
        let largest_run = if compact_table {
            paragraph
                .runs
                .iter()
                .map(|run| {
                    run.font_size
                        .filter(|size| size.is_finite() && *size > 0.0)
                        .unwrap_or(default_size)
                })
                .fold(0.0_f64, f64::max)
                .max(if paragraph.runs.is_empty() {
                    default_size
                } else {
                    0.0
                })
        } else {
            paragraph
                .runs
                .iter()
                .filter_map(|run| run.font_size)
                .filter(|size| size.is_finite() && *size > 0.0)
                .fold(default_size, f64::max)
        };
        let default_line_height = if compact_table {
            largest_run * 1.25
        } else {
            TEXT_LINE_HEIGHT_EMU.max(largest_run * 1.25)
        };
        let line_height = if compact_table {
            style.line_spacing.map_or(default_line_height, |spacing| {
                spacing_emu(spacing, default_line_height)
            })
        } else {
            default_line_height
        };
        if compact_table {
            baseline += style
                .space_before
                .map_or(0.0, |spacing| spacing_emu(spacing, largest_run));
        }

        // Stepped-code highlighting applies only to code blocks carrying a
        // non-empty `code_step_ranges`; everything else renders normally so old
        // decks are byte-identical. Lines are 1-based by paragraph order.
        let step_state = if style.code_block {
            match &style.code_step_ranges {
                Some(ranges) if !ranges.trim().is_empty() => {
                    let steps = parse_code_steps(ranges);
                    line_step_state(&steps, code_active_step, index + 1)
                }
                _ => CodeStepState::Neutral,
            }
        } else {
            CodeStepState::Neutral
        };
        let highlight = matches!(step_state, CodeStepState::Active);
        let dim = matches!(step_state, CodeStepState::Dimmed);

        let text = ParagraphText::new(paragraph, theme, compact_table);
        let marker = list_marker(paragraph, &mut list_number);
        let marker_space = marker.as_ref().map_or(0.0, |marker| {
            let mut svg = String::new();
            text.push_marker(marker, 0.0, 0.0, "start", &mut svg);
            (wrapping.measure)(&svg) + LIST_MARKER_GAP_EMU
        });
        let text_left = left + marker_space;
        let width = right - text_left;
        let x = text_left + width * alignment;
        let lines = if style.code_block {
            std::iter::once(0..0).collect()
        } else {
            if width <= 0.0 {
                // There is no drawable area after padding, indentation and marker.
                baseline += line_height;
                continue;
            }
            text.wrap(width, wrapping.measure, compact_table.then_some(style))
        };
        if dim {
            out.push_str(&format!("<g opacity=\"{CODE_STEP_DIM_OPACITY}\">"));
        } else if !style.code_block {
            out.push_str(&format!("<g clip-path=\"url(#{})\">", wrapping.clip_id));
        }
        for (line, range) in lines.into_iter().enumerate() {
            if compact_table {
                // Split additional leading around the glyphs. The next paragraph
                // starts after the previous line box, rather than adding its full
                // line height to the preceding baseline.
                let ascent = largest_run * 0.9 + (line_height - default_line_height) / 2.0;
                baseline += if first_line {
                    ascent
                } else if line == 0 {
                    previous_descent + ascent
                } else {
                    line_height
                };
                previous_descent = line_height - ascent;
            } else {
                baseline += line_height;
            }
            first_line = false;
            if style.code_block {
                render_code_block_background(
                    text_box,
                    logical_x,
                    baseline,
                    line_height,
                    highlight,
                    out,
                );
            }
            if style.blockquote {
                render_blockquote_border(logical_x, baseline, line_height, out);
            }
            let fields =
                if compact_table && !style.code_block && text.content[range.clone()].contains('\t')
                {
                    Some(text.tab_fields(range.clone(), style, wrapping.measure))
                } else {
                    None
                };
            let extent = if let Some(fields) = &fields {
                fields.last().map_or(0.0, |(field, field_x)| {
                    field_x + text.line_width(field.clone(), wrapping.measure)
                })
            } else if alignment != 0.0 {
                text.line_width(range.clone(), wrapping.measure)
            } else {
                0.0
            };
            let line_start = x - extent * alignment;
            if let Some(marker) = marker.as_ref().filter(|_| line == 0) {
                text.push_marker(
                    marker,
                    line_start - LIST_MARKER_GAP_EMU,
                    baseline,
                    "end",
                    out,
                );
            }
            if let Some(fields) = fields {
                for (field, field_x) in fields {
                    text.push_line(Some(field), line_start + field_x, baseline, "start", out);
                }
            } else {
                text.push_line(
                    (!style.code_block).then_some(range),
                    x,
                    baseline,
                    anchor,
                    out,
                );
            }
        }

        if dim || !style.code_block {
            out.push_str("</g>");
        }
        if compact_table {
            baseline += style
                .space_after
                .map_or(0.0, |spacing| spacing_emu(spacing, largest_run));
        }
    }
    out.push_str("</g>");
}

fn spacing_emu(spacing: slides_core::ParagraphSpacing, line_height: f64) -> f64 {
    match spacing {
        slides_core::ParagraphSpacing::Points(value) => f64::from(value) * 127.0,
        slides_core::ParagraphSpacing::Percent(value) => line_height * f64::from(value) / 100_000.0,
    }
}

struct ParagraphText<'a> {
    paragraph: &'a Paragraph,
    font_attributes: String,
    high_contrast: bool,
    content: String,
    // A word can span several runs. Map byte ranges in the assembled text
    // back to the original runs so each fragment keeps its formatting.
    run_starts: Vec<usize>,
}

impl<'a> ParagraphText<'a> {
    fn new(paragraph: &'a Paragraph, theme: &Theme, compact_table: bool) -> Self {
        let (font, mut size, weight, style) = paragraph_font(paragraph, theme);
        if compact_table && paragraph.style.heading.is_none() {
            size = TABLE_TEXT_FONT_SIZE_EMU;
        }
        let font_attributes = format!(
            "font-family=\"{}\" font-size=\"{}\" font-weight=\"{weight}\" font-style=\"{style}\"",
            escape_font_family(font),
            fnum(size),
        );
        let mut content = String::new();
        let mut run_starts = Vec::new();
        if !paragraph.style.code_block {
            run_starts.reserve(paragraph.runs.len() + 1);
            for run in &paragraph.runs {
                run_starts.push(content.len());
                content.push_str(&run.text);
            }
            run_starts.push(content.len());
        }
        Self {
            paragraph,
            font_attributes,
            high_contrast: theme.high_contrast,
            content,
            run_starts,
        }
    }

    fn push_text_start(
        &self,
        x: f64,
        y: f64,
        anchor: &str,
        preserve_space: bool,
        out: &mut String,
    ) {
        let space = if preserve_space {
            " xml:space=\"preserve\""
        } else {
            ""
        };
        out.push_str(&format!(
            "<text x=\"{}\" y=\"{}\" text-anchor=\"{anchor}\" {}{space}>",
            fnum(x),
            fnum(y),
            self.font_attributes,
        ));
    }

    fn push_marker(&self, marker: &Run, x: f64, y: f64, anchor: &str, out: &mut String) {
        self.push_text_start(x, y, anchor, false, out);
        push_run(marker, out, self.high_contrast);
        out.push_str("</text>");
    }

    fn push_line(
        &self,
        range: Option<Range<usize>>,
        x: f64,
        y: f64,
        anchor: &str,
        out: &mut String,
    ) {
        self.push_text_start(x, y, anchor, range.is_some(), out);
        if let Some(range) = range {
            let first_run = self
                .run_starts
                .partition_point(|&start| start <= range.start)
                .saturating_sub(1);
            for (i, run) in self.paragraph.runs.iter().enumerate().skip(first_run) {
                let start = self.run_starts[i];
                let end = self.run_starts[i + 1];
                if start >= range.end {
                    break;
                }
                let fragment =
                    &run.text[range.start.max(start) - start..range.end.min(end) - start];
                push_run_fragment(run, fragment, out, self.high_contrast);
            }
        } else {
            for run in &self.paragraph.runs {
                push_run(run, out, self.high_contrast);
            }
        }
        out.push_str("</text>");
    }

    fn line_width(&self, range: Range<usize>, measure: &dyn Fn(&str) -> f64) -> f64 {
        let mut svg = String::new();
        self.push_line(Some(range), 0.0, 0.0, "start", &mut svg);
        measure(&svg)
    }

    // Positions are relative to the paragraph's left edge. Each field retains
    // its original byte range, so styling survives tabs that cross run boundaries.
    fn tab_fields(
        &self,
        range: Range<usize>,
        style: &slides_core::ParagraphStyle,
        measure: &dyn Fn(&str) -> f64,
    ) -> Vec<(Range<usize>, f64)> {
        let mut fields = Vec::new();
        let mut cursor = 0.0_f64;
        let mut start = range.start;
        let mut after_tab = false;
        for end in self.content[range.clone()]
            .match_indices('\t')
            .map(|(i, _)| range.start + i)
            .chain(std::iter::once(range.end))
        {
            let field = start..end;
            let width = self.line_width(field.clone(), measure);
            let x = if after_tab {
                let custom = style
                    .tab_stops
                    .as_deref()
                    .unwrap_or(&[])
                    .iter()
                    .filter(|stop| stop.position >= 0 && (stop.position as f64) > cursor)
                    .min_by_key(|stop| stop.position);
                let (stop, alignment) = if let Some(stop) = custom {
                    (stop.position as f64, stop.alignment)
                } else {
                    let interval =
                        f64::from(style.default_tab_size.filter(|v| *v > 0).unwrap_or(457_200));
                    (
                        ((cursor / interval).floor() + 1.0) * interval,
                        slides_core::TabAlignment::Left,
                    )
                };
                let adjustment = match alignment {
                    slides_core::TabAlignment::Left => 0.0,
                    slides_core::TabAlignment::Center => width / 2.0,
                    slides_core::TabAlignment::Right => width,
                    slides_core::TabAlignment::Decimal => {
                        let prefix_end = self.content[field.clone()]
                            .find(['.', ','])
                            .map_or(field.end, |i| field.start + i);
                        self.line_width(field.start..prefix_end, measure)
                    }
                };
                (stop - adjustment).max(cursor)
            } else {
                cursor
            };
            cursor = x + width;
            fields.push((field, x));
            start = end.saturating_add(1);
            after_tab = true;
        }
        fields
    }

    fn wrap(
        &self,
        width: f64,
        measure: &dyn Fn(&str) -> f64,
        table_style: Option<&slides_core::ParagraphStyle>,
    ) -> Vec<Range<usize>> {
        let mut lines = Vec::new();
        let mut offset = 0;
        for hard_line in self.content.split_inclusive('\n') {
            let text = hard_line.strip_suffix('\n').unwrap_or(hard_line);
            let text = text.strip_suffix('\r').unwrap_or(text);
            let graphemes: Vec<usize> = text
                .grapheme_indices(true)
                .map(|(index, _)| index)
                .chain(std::iter::once(text.len()))
                .collect();
            let mut start = 0;
            while start + 1 < graphemes.len() {
                let current = graphemes[start];
                let fits = |end: usize| {
                    let range = offset + current..offset + graphemes[end];
                    if let Some(style) =
                        table_style.filter(|_| self.content[range.clone()].contains('\t'))
                    {
                        self.tab_fields(range, style, measure)
                            .last()
                            .map_or(0.0, |(field, x)| {
                                x + self.line_width(field.clone(), measure)
                            })
                            <= width
                    } else {
                        self.line_width(range, measure) <= width
                    }
                };
                let limit = graphemes.len() - 1;
                let fit = if start == 0 && limit <= 256 && fits(limit) {
                    limit
                } else {
                    last_fitting_grapheme(start, limit, fits)
                };
                let mut end = fit;
                let mut next = fit;
                if fit < limit {
                    // Prefer a boundary at breaking whitespace. Keep the
                    // whitespace within a line and consume it at a wrap.
                    if let Some((before, after)) = (start + 1..=fit)
                        .rev()
                        .find(|&i| is_wrap_space(&text[graphemes[i]..graphemes[i + 1]]))
                        .map(|i| {
                            let before = (start + 1..i)
                                .rev()
                                .find(|&j| !is_wrap_space(&text[graphemes[j]..graphemes[j + 1]]))
                                .map_or(start + 1, |j| j + 1);
                            let after = (i + 1..limit)
                                .find(|&j| !is_wrap_space(&text[graphemes[j]..graphemes[j + 1]]))
                                .unwrap_or(limit);
                            (before, after)
                        })
                    {
                        end = before;
                        next = after;
                    }
                }
                lines.push(offset + current..offset + graphemes[end]);
                start = next;
            }
            if text.is_empty() {
                lines.push(offset..offset);
            }
            offset += hard_line.len();
        }
        if self.content.is_empty() || self.content.ends_with('\n') {
            lines.push(offset..offset);
        }
        lines
    }
}

fn is_wrap_space(grapheme: &str) -> bool {
    grapheme
        .chars()
        .all(|c| c.is_whitespace() && !matches!(c, '\u{a0}' | '\u{2007}' | '\u{202f}'))
}

fn last_fitting_grapheme(start: usize, limit: usize, fits: impl Fn(usize) -> bool) -> usize {
    // Probe nearby candidates first so a very long paragraph in a narrow box
    // does not require shaping most of the remaining paragraph on every line.
    let mut low = start;
    let mut high = (start + 1).min(limit);
    while fits(high) {
        low = high;
        if low == limit {
            return low;
        }
        high = low.saturating_add(low - start).min(limit);
    }
    while low + 1 < high {
        let middle = low + (high - low) / 2;
        if fits(middle) {
            low = middle;
        } else {
            high = middle;
        }
    }
    // Always consume one grapheme, even when it is wider than the whole box.
    low.max(start + 1)
}

/// Returns the font family, size, weight, and style for a paragraph.
fn paragraph_font<'a>(
    paragraph: &'a Paragraph,
    theme: &'a Theme,
) -> (&'a str, f64, &'static str, &'static str) {
    if paragraph.style.code_block {
        return (CODE_BLOCK_FONT, TEXT_FONT_SIZE_EMU, "normal", "normal");
    }
    match paragraph.style.heading {
        Some(level) => {
            let size = heading_size(level);
            (&theme.heading_font, size, "bold", "normal")
        }
        None => {
            let style = if paragraph.style.blockquote {
                "italic"
            } else {
                "normal"
            };
            (&theme.body_font, TEXT_FONT_SIZE_EMU, "normal", style)
        }
    }
}

/// Font size for a heading level, in EMU.
fn heading_size(level: HeadingLevel) -> f64 {
    match level {
        HeadingLevel::H1 => TEXT_FONT_SIZE_EMU * 2.0,
        HeadingLevel::H2 => TEXT_FONT_SIZE_EMU * 1.5,
        HeadingLevel::H3 => TEXT_FONT_SIZE_EMU * 1.25,
        HeadingLevel::H4 => TEXT_FONT_SIZE_EMU * 1.1,
        HeadingLevel::H5 => TEXT_FONT_SIZE_EMU,
        HeadingLevel::H6 => TEXT_FONT_SIZE_EMU * 0.9,
    }
}

/// Renders a light background rectangle behind a code-block paragraph. When
/// `highlight` is true (the line is in the active code step) the highlight color
/// is used instead of the default code background.
fn render_code_block_background(
    text_box: &TextBox,
    logical_x: f64,
    y: f64,
    line_height: f64,
    highlight: bool,
    out: &mut String,
) {
    let rect_x = logical_x - TEXT_PADDING_EMU / 2.0;
    let rect_y = y - line_height * 0.8;
    let width = text_box.frame.width - (logical_x - text_box.frame.x) - TEXT_PADDING_EMU / 2.0;
    let height = line_height;
    let fill = if highlight {
        CODE_STEP_HIGHLIGHT
    } else {
        CODE_BLOCK_BACKGROUND
    };
    let rect_x = fnum(rect_x);
    let rect_y = fnum(rect_y);
    let width = fnum(width);
    let height = fnum(height);
    out.push_str(&format!(
        "<rect x=\"{rect_x}\" y=\"{rect_y}\" width=\"{width}\" height=\"{height}\" fill=\"{fill}\" stroke=\"none\"/>"
    ));
}

/// Renders a vertical left border for a blockquote paragraph.
fn render_blockquote_border(logical_x: f64, y: f64, line_height: f64, out: &mut String) {
    let rect_x = logical_x;
    let rect_y = y - line_height * 0.8;
    let width = BLOCKQUOTE_BORDER_WIDTH_EMU;
    let height = line_height;
    let rect_x = fnum(rect_x);
    let rect_y = fnum(rect_y);
    let width = fnum(width);
    let height = fnum(height);
    out.push_str(&format!(
        "<rect x=\"{rect_x}\" y=\"{rect_y}\" width=\"{width}\" height=\"{height}\" fill=\"{BLOCKQUOTE_BORDER_COLOR}\" stroke=\"none\"/>"
    ));
}

/// Builds the marker for this paragraph and advances its contiguous list.
fn list_marker(paragraph: &Paragraph, list_number: &mut usize) -> Option<Run> {
    if paragraph.list_style != ListStyle::Ordered || paragraph.style.code_block {
        *list_number = 0;
    }
    if paragraph.style.code_block {
        return None;
    }
    let mut marker = match paragraph.list_style {
        ListStyle::None => return None,
        ListStyle::Unordered => Run::new("•"),
        ListStyle::Ordered => {
            *list_number += 1;
            Run::new(format!("{list_number}."))
        }
    };
    if let Some(first) = paragraph.runs.iter().find(|run| !run.text.is_empty()) {
        marker.font_family.clone_from(&first.font_family);
        marker.font_size = first.font_size;
        marker.color = first.color;
        marker.bold = first.bold;
        marker.italic = first.italic;
    }
    Some(marker)
}

/// Pushes a run as a `<tspan>` with run-level formatting.
fn push_run(run: &Run, out: &mut String, high_contrast: bool) {
    push_run_fragment(run, &run.text, out, high_contrast);
}

fn push_run_fragment(run: &Run, text: &str, out: &mut String, high_contrast: bool) {
    if let Some(link) = &run.link {
        let href = escape_xml(&link.url);
        if is_safe_href(&link.url) {
            out.push_str(&format!("<a href=\"{href}\">"));
        } else {
            out.push_str("<a>");
        }
    }

    out.push_str("<tspan");
    if run.bold {
        out.push_str(" font-weight=\"bold\"");
    }
    if run.italic {
        out.push_str(" font-style=\"italic\"");
    } else if run.code {
        out.push_str(" font-style=\"normal\"");
    }
    match (run.underline, run.strikethrough) {
        (true, true) => out.push_str(" text-decoration=\"underline line-through\""),
        (true, false) => out.push_str(" text-decoration=\"underline\""),
        (false, true) => out.push_str(" text-decoration=\"line-through\""),
        (false, false) => {}
    }
    if let Some(color) = run.color.as_ref().filter(|_| !high_contrast) {
        out.push_str(&format!(" fill=\"{}\"", hex_color(color)));
        if color.a < 255 {
            out.push_str(&format!(
                " fill-opacity=\"{}\"",
                fnum(color.a as f64 / 255.0)
            ));
        }
    }
    let explicit_size = run.font_size.filter(|size| size.is_finite() && *size > 0.0);
    if let Some(size) = explicit_size {
        let size = if run.vertical_align == VerticalAlign::Baseline {
            size
        } else {
            size * 0.7
        };
        out.push_str(&format!(" font-size=\"{}\"", fnum(size)));
    }
    match run.vertical_align {
        VerticalAlign::Baseline => {}
        VerticalAlign::Superscript => {
            out.push_str(" baseline-shift=\"super\"");
            if explicit_size.is_none() {
                out.push_str(&format!(" font-size=\"{SCRIPT_FONT_SIZE}\""));
            }
        }
        VerticalAlign::Subscript => {
            out.push_str(" baseline-shift=\"sub\"");
            if explicit_size.is_none() {
                out.push_str(&format!(" font-size=\"{SCRIPT_FONT_SIZE}\""));
            }
        }
    }
    if run.code {
        let family = run.font_family.as_deref().unwrap_or(CODE_BLOCK_FONT);
        let family = escape_font_family(family);
        out.push_str(&format!(" font-family=\"{family}\""));
    } else if let Some(family) = &run.font_family {
        let family = escape_font_family(family);
        out.push_str(&format!(" font-family=\"{family}\""));
    }
    out.push('>');
    out.push_str(&escape_xml(text));
    out.push_str("</tspan>");

    if run.link.is_some() {
        out.push_str("</a>");
    }
}

/// Renders a geometric shape based on its [`Geometry`].
fn render_geometric(geometric: &GeometricShape, filter_id: Option<usize>, out: &mut String) {
    render_geometry(
        geometric.geometry,
        &geometric.style,
        geometric.transform,
        filter_id,
        out,
    );
}

/// Renders a geometric primitive (fill, outline, rotation) from its parts.
///
/// This is the shared core used by both slide [`GeometricShape`]s and master
/// [`BackgroundShape`](slides_core::BackgroundShape)s, which carry the same
/// `geometry`, `style`, and `transform` fields.
fn render_geometry(
    geometry: Geometry,
    style: &Style,
    transform: Transform,
    filter_id: Option<usize>,
    out: &mut String,
) {
    let frame = transform.frame;
    let cx = frame.x + frame.width / 2.0;
    let cy = frame.y + frame.height / 2.0;
    let rotation = transform.rotation;

    match geometry {
        Geometry::Rectangle => {
            push_rect_open(out, frame.x, frame.y, frame.width, frame.height, None);
            push_style(out, style);
            push_transform(out, rotation, cx, cy);
            push_filter(out, filter_id);
            out.push_str("/>");
        }
        Geometry::RoundedRectangle { radius } => {
            push_rect_open(
                out,
                frame.x,
                frame.y,
                frame.width,
                frame.height,
                Some(radius),
            );
            push_style(out, style);
            push_transform(out, rotation, cx, cy);
            push_filter(out, filter_id);
            out.push_str("/>");
        }
        Geometry::Ellipse => {
            let cx_s = fnum(cx);
            let cy_s = fnum(cy);
            let rx = fnum(frame.width / 2.0);
            let ry = fnum(frame.height / 2.0);
            out.push_str(&format!(
                "<ellipse cx=\"{cx_s}\" cy=\"{cy_s}\" rx=\"{rx}\" ry=\"{ry}\""
            ));
            push_style(out, style);
            push_transform(out, rotation, cx, cy);
            push_filter(out, filter_id);
            out.push_str("/>");
        }
        Geometry::Triangle => {
            let x1 = fnum(frame.x);
            let y1 = fnum(frame.y + frame.height);
            let x2 = fnum(frame.x + frame.width);
            let y2 = fnum(frame.y + frame.height);
            let x3 = fnum(frame.x + frame.width / 2.0);
            let y3 = fnum(frame.y);
            out.push_str(&format!(
                "<polygon points=\"{x1},{y1} {x2},{y2} {x3},{y3}\""
            ));
            push_style(out, style);
            push_transform(out, rotation, cx, cy);
            push_filter(out, filter_id);
            out.push_str("/>");
        }
        Geometry::Line => {
            // Line creation uses a local horizontal surface and records its
            // user-drawn direction in the shape transform rotation.
            let (x1, y1, x2, y2) = (frame.x, cy, frame.x + frame.width, cy);
            let x1 = fnum(x1);
            let y1 = fnum(y1);
            let x2 = fnum(x2);
            let y2 = fnum(y2);
            out.push_str(&format!(
                "<line x1=\"{x1}\" y1=\"{y1}\" x2=\"{x2}\" y2=\"{y2}\""
            ));
            push_style(out, style);
            push_transform(out, rotation, cx, cy);
            push_filter(out, filter_id);
            out.push_str("/>");
        }
        Geometry::Arrow => {
            let d = arrow_path(frame);
            out.push_str(&format!("<path d=\"{d}\""));
            push_style(out, style);
            push_transform(out, rotation, cx, cy);
            push_filter(out, filter_id);
            out.push_str("/>");
        }
        Geometry::RightArrowCallout => {
            let d = right_arrow_callout_path(frame);
            out.push_str(&format!("<path d=\"{d}\""));
            push_style(out, style);
            push_transform(out, rotation, cx, cy);
            push_filter(out, filter_id);
            out.push_str("/>");
        }
        Geometry::Star5 => {
            let d = star5_path(frame);
            out.push_str(&format!("<path d=\"{d}\""));
            push_style(out, style);
            push_transform(out, rotation, cx, cy);
            push_filter(out, filter_id);
            out.push_str("/>");
        }
    }
}

/// Paints placeholder layout guides for the slide's layout, if any.
///
/// When `slide.layout_ref` names a layout present in `layouts`, that layout's
/// placeholder frames are drawn as light dashed rectangles with a label. A
/// layout that carries no placeholder overrides inherits the master's
/// placeholder definitions. These are editor-only overlays: they are tagged
/// with the [`PLACEHOLDER_GUIDE_CLASS`] CSS class so export and presenter views
/// can hide them.
fn render_layout_guides(
    slide: &slides_core::Slide,
    master: &Master,
    layouts: &[Layout],
    out: &mut String,
) {
    let Some(layout_name) = slide.layout_ref.as_deref() else {
        return;
    };
    let Some(layout) = layouts
        .iter()
        .find(|candidate| candidate.name == layout_name)
    else {
        return;
    };
    // A layout may override the master's placeholders; when it has none of its
    // own it inherits the master's definitions.
    let placeholders = if layout.placeholders.is_empty() {
        &master.placeholders
    } else {
        &layout.placeholders
    };
    for placeholder in placeholders {
        render_placeholder_guide(placeholder, out);
    }
}

/// Renders a single placeholder as a dashed guide rectangle with its name.
fn render_placeholder_guide(placeholder: &PlaceholderDef, out: &mut String) {
    let frame = placeholder.frame;
    let x = fnum(frame.x);
    let y = fnum(frame.y);
    let width = fnum(frame.width);
    let height = fnum(frame.height);
    out.push_str(&format!(
        "<rect x=\"{x}\" y=\"{y}\" width=\"{width}\" height=\"{height}\" fill=\"none\" stroke=\"{PLACEHOLDER_GUIDE_STROKE}\" stroke-width=\"{PLACEHOLDER_GUIDE_STROKE_WIDTH}\" stroke-dasharray=\"{PLACEHOLDER_GUIDE_DASH}\" class=\"{PLACEHOLDER_GUIDE_CLASS}\"/>"
    ));
    let label = escape_xml(&placeholder.name);
    let label_x = fnum(frame.x + TEXT_PADDING_EMU);
    let label_y = fnum(frame.y + TEXT_LINE_HEIGHT_EMU);
    out.push_str(&format!(
        "<text x=\"{label_x}\" y=\"{label_y}\" font-family=\"sans-serif\" font-size=\"{PLACEHOLDER_GUIDE_LABEL_SIZE}\" fill=\"{PLACEHOLDER_GUIDE_LABEL_COLOR}\" class=\"{PLACEHOLDER_GUIDE_CLASS}\">{label}</text>"
    ));
}

/// Pushes the opening of a `<rect>` element up to (but not including) the
/// style/transform/filter attributes.
fn push_rect_open(out: &mut String, x: f64, y: f64, width: f64, height: f64, radius: Option<f64>) {
    let x = fnum(x);
    let y = fnum(y);
    let width = fnum(width);
    let height = fnum(height);
    out.push_str(&format!(
        "<rect x=\"{x}\" y=\"{y}\" width=\"{width}\" height=\"{height}\""
    ));
    if let Some(radius) = radius {
        let radius = fnum(radius);
        out.push_str(&format!(" rx=\"{radius}\" ry=\"{radius}\""));
    }
}

/// Builds a simple right-pointing block-arrow path filling `frame`.
///
/// The arrow has a rectangular shaft occupying the middle third of the height
/// and a triangular head spanning the full frame height.
fn arrow_path(frame: Rect) -> String {
    let x = frame.x;
    let y = frame.y;
    let w = frame.width;
    let h = frame.height;
    let shaft_top = fnum(y + h / 3.0);
    let shaft_bot = fnum(y + 2.0 * h / 3.0);
    let head_base = fnum(x + 2.0 * w / 3.0);
    let tip = fnum(x + w);
    let mid = fnum(y + h / 2.0);
    let left = fnum(x);
    let top = fnum(y);
    let bottom = fnum(y + h);
    format!(
        "M {left},{shaft_top} L {head_base},{shaft_top} L {head_base},{top} L {tip},{mid} L {head_base},{bottom} L {head_base},{shaft_bot} L {left},{shaft_bot} Z"
    )
}

/// Builds a right-arrow callout path: a rectangle body filling the left
/// two-thirds of `frame`, with a triangular point on the right edge.
fn right_arrow_callout_path(frame: Rect) -> String {
    let x = frame.x;
    let y = frame.y;
    let w = frame.width;
    let h = frame.height;
    let body_right = fnum(x + 2.0 * w / 3.0);
    let tip = fnum(x + w);
    let mid = fnum(y + h / 2.0);
    let q1 = fnum(y + h / 4.0);
    let q3 = fnum(y + 3.0 * h / 4.0);
    let left = fnum(x);
    let top = fnum(y);
    let bottom = fnum(y + h);
    format!(
        "M {left},{top} L {body_right},{top} L {body_right},{q1} L {tip},{mid} L {body_right},{q3} L {body_right},{bottom} L {left},{bottom} Z"
    )
}

/// Builds a five-pointed star path filling `frame` using the canonical
/// outer/inner radius ratio (inner = outer * 0.381966, the golden-ratio
/// complement).
fn star5_path(frame: Rect) -> String {
    let cx = frame.x + frame.width / 2.0;
    let cy = frame.y + frame.height / 2.0;
    let outer = frame.width.min(frame.height) / 2.0;
    let inner = outer * 0.381_966_011_250_105_1;
    let mut d = String::from("M");
    for i in 0..10 {
        let angle = (-90.0 + i as f64 * 36.0).to_radians();
        let radius = if i % 2 == 0 { outer } else { inner };
        let px = fnum(cx + radius * angle.cos());
        let py = fnum(cy + radius * angle.sin());
        d.push_str(&format!(" {px},{py}"));
    }
    d.push_str(" Z");
    d
}

/// Renders an image, embedding its bytes as a base64 data URI. Missing media
/// renders a labelled placeholder instead of panicking.
fn render_image(image: &ImageShape, media: &MediaStore, out: &mut String) {
    let frame = image.transform.frame;
    let cx = frame.x + frame.width / 2.0;
    let cy = frame.y + frame.height / 2.0;

    let Some(entry) = media.get(&image.media_ref) else {
        render_missing_image(&image.media_ref, frame, out);
        return;
    };

    let b64 = base64::engine::general_purpose::STANDARD.encode(&entry.bytes);
    let href = format!("data:{mime};base64,{b64}", mime = entry.mime);
    let native_w = fnum(entry.width as f64);
    let native_h = fnum(entry.height as f64);

    match &image.crop {
        Some(crop) => {
            let left_px = fnum(crop.left * entry.width as f64);
            let top_px = fnum(crop.top * entry.height as f64);
            let vis_w = fnum((1.0 - crop.left - crop.right) * entry.width as f64);
            let vis_h = fnum((1.0 - crop.top - crop.bottom) * entry.height as f64);
            let x = fnum(frame.x);
            let y = fnum(frame.y);
            let width = fnum(frame.width);
            let height = fnum(frame.height);
            out.push_str(&format!(
                "<svg x=\"{x}\" y=\"{y}\" width=\"{width}\" height=\"{height}\" viewBox=\"{left_px} {top_px} {vis_w} {vis_h}\" preserveAspectRatio=\"none\""
            ));
            push_transform(out, image.transform.rotation, cx, cy);
            out.push('>');
            out.push_str(&format!(
                "<image x=\"0\" y=\"0\" width=\"{native_w}\" height=\"{native_h}\" href=\"{href}\"/>"
            ));
            out.push_str("</svg>");
        }
        None => {
            let x = fnum(frame.x);
            let y = fnum(frame.y);
            let width = fnum(frame.width);
            let height = fnum(frame.height);
            out.push_str(&format!(
                "<image x=\"{x}\" y=\"{y}\" width=\"{width}\" height=\"{height}\" href=\"{href}\""
            ));
            push_transform(out, image.transform.rotation, cx, cy);
            out.push_str(" preserveAspectRatio=\"none\"/>");
        }
    }
}

/// Renders a placeholder for an image whose `media_ref` is absent from the store.
fn render_missing_image(media_ref: &str, frame: Rect, out: &mut String) {
    let x = fnum(frame.x);
    let y = fnum(frame.y);
    let width = fnum(frame.width);
    let height = fnum(frame.height);
    out.push_str(&format!(
        "<rect x=\"{x}\" y=\"{y}\" width=\"{width}\" height=\"{height}\" fill=\"#cccccc\" stroke=\"#666666\" stroke-width=\"20000\"/>"
    ));
    let label = escape_xml(media_ref);
    let text_x = fnum(frame.x + TEXT_PADDING_EMU);
    let text_y = fnum(frame.y + TEXT_LINE_HEIGHT_EMU);
    out.push_str(&format!(
        "<text x=\"{text_x}\" y=\"{text_y}\" font-family=\"sans-serif\" font-size=\"150000\">Missing image: {label}</text>"
    ));
}

/// Renders a passthrough object as a dashed bounding-box `<rect>` with its label.
fn render_passthrough(object: &PassthroughObject, out: &mut String) {
    let frame = object
        .frame
        .unwrap_or(Rect::new(0.0, 0.0, 1_000_000.0, 500_000.0));
    let x = fnum(frame.x);
    let y = fnum(frame.y);
    let width = fnum(frame.width);
    let height = fnum(frame.height);
    out.push_str(&format!(
        "<rect x=\"{x}\" y=\"{y}\" width=\"{width}\" height=\"{height}\" fill=\"none\" stroke=\"#999999\" stroke-width=\"20000\" stroke-dasharray=\"60000,60000\"/>"
    ));
    let label = escape_xml(&object.label);
    let text_x = fnum(frame.x + TEXT_PADDING_EMU);
    let text_y = fnum(frame.y + TEXT_LINE_HEIGHT_EMU);
    out.push_str(&format!(
        "<text x=\"{text_x}\" y=\"{text_y}\" font-family=\"sans-serif\" font-size=\"150000\">{label}</text>"
    ));
}

/// Renders a table as a grid of `<rect>` cells, one per cell, plus per-cell
/// border lines and a `<text>` element for each non-empty cell.
///
/// Cells are laid out from the table frame's origin using `column_widths` and
/// each row's `height`. The first row is rendered bold with a distinct fill
/// when `header_row` is set. Cell-level fills and borders override the table
/// defaults.
fn render_table(
    table: &TableShape,
    theme: &Theme,
    shape_index: usize,
    measure_text: &dyn Fn(&str) -> f64,
    defs: &mut String,
    out: &mut String,
) {
    let frame = table.transform.frame;
    let cx = frame.x + frame.width / 2.0;
    let cy = frame.y + frame.height / 2.0;

    out.push_str("<g");
    push_transform(out, table.transform.rotation, cx, cy);
    out.push('>');

    if table.rows.is_empty() {
        let x = fnum(frame.x);
        let y = fnum(frame.y);
        let width = fnum(frame.width);
        let height = fnum(frame.height);
        out.push_str(&format!(
            "<rect x=\"{x}\" y=\"{y}\" width=\"{width}\" height=\"{height}\" fill=\"none\" stroke=\"none\"/>"
        ));
        out.push_str("</g>");
        return;
    }

    // Left x of each column, accumulated from the frame origin.
    let mut col_x = Vec::with_capacity(table.column_widths.len() + 1);
    let mut acc = frame.x;
    for &w in &table.column_widths {
        col_x.push(acc);
        acc += w;
    }
    col_x.push(acc);

    // Top y of each row, accumulated from the frame origin.
    let mut row_y = Vec::with_capacity(table.rows.len() + 1);
    let mut acc = frame.y;
    for row in &table.rows {
        row_y.push(acc);
        acc += row.height;
    }
    row_y.push(acc);

    for (ri, row) in table.rows.iter().enumerate() {
        let is_header = table.header_row && ri == 0;
        let top = row_y[ri];
        let bottom = row_y[ri + 1];
        for (ci, cell) in row.cells.iter().enumerate() {
            let left = col_x[ci];
            let right = col_x[ci + 1];
            let cell_rect = Rect::new(left, top, right - left, bottom - top);
            render_cell_rect(cell, cell_rect, is_header, out);
            render_cell_borders(cell, &table.default_borders, cell_rect, out);
            if let Some(paragraphs) = cell.rich_paragraphs() {
                let clip_id = format!("table-cell-{shape_index}-{ri}-{ci}");
                defs.push_str(&format!(
                    "<clipPath id=\"{clip_id}\"><rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"/></clipPath>",
                    fnum(left), fnum(top), fnum(cell_rect.width.max(0.0)), fnum(cell_rect.height.max(0.0)),
                ));
                let text_box = TextBox {
                    id: String::new(),
                    frame: cell_rect,
                    paragraphs: paragraphs.to_vec(),
                };
                out.push_str(&format!("<g clip-path=\"url(#{clip_id})\">"));
                render_text_box(
                    &text_box,
                    theme,
                    0,
                    true,
                    &TextWrapping {
                        measure: measure_text,
                        clip_id,
                    },
                    out,
                );
                out.push_str("</g>");
            } else {
                render_cell_text(cell, cell_rect, is_header, theme, out);
            }
        }
    }

    out.push_str("</g>");
}

/// Renders the background `<rect>` for a single cell.
fn render_cell_rect(cell: &TableCell, cell_rect: Rect, is_header: bool, out: &mut String) {
    let x = fnum(cell_rect.x);
    let y = fnum(cell_rect.y);
    let width = fnum(cell_rect.width);
    let height = fnum(cell_rect.height);
    let fill = cell_fill(cell, is_header);
    out.push_str(&format!(
        "<rect x=\"{x}\" y=\"{y}\" width=\"{width}\" height=\"{height}\" fill=\"{fill}\" stroke=\"none\"/>"
    ));
}

/// Returns the fill color string for a cell, honoring cell-level fill, then the
/// header default, then `none`.
fn cell_fill(cell: &TableCell, is_header: bool) -> String {
    if let Some(Fill::Solid(color)) = &cell.fill {
        return hex_color(color);
    }
    if is_header {
        return TABLE_HEADER_FILL.to_string();
    }
    "none".to_string()
}

/// Renders the four border edges of a cell as `<line>` elements. A cell with no
/// explicit `borders` inherits the table `default_borders`.
fn render_cell_borders(
    cell: &TableCell,
    default_borders: &TableBorders,
    cell_rect: Rect,
    out: &mut String,
) {
    let borders = cell.borders.as_ref().unwrap_or(default_borders);
    let left = cell_rect.x;
    let top = cell_rect.y;
    let right = cell_rect.x + cell_rect.width;
    let bottom = cell_rect.y + cell_rect.height;
    if let Some(edge) = &borders.top {
        push_border_line(out, edge, left, top, right, top);
    }
    if let Some(edge) = &borders.bottom {
        push_border_line(out, edge, left, bottom, right, bottom);
    }
    if let Some(edge) = &borders.left {
        push_border_line(out, edge, left, top, left, bottom);
    }
    if let Some(edge) = &borders.right {
        push_border_line(out, edge, right, top, right, bottom);
    }
}

/// Pushes a single border `<line>` with color, width, and dash style.
fn push_border_line(
    out: &mut String,
    edge: &slides_core::BorderEdge,
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
) {
    let x1 = fnum(x1);
    let y1 = fnum(y1);
    let x2 = fnum(x2);
    let y2 = fnum(y2);
    let stroke = hex_color(&edge.color);
    let width = fnum(edge.width_emu);
    out.push_str(&format!(
        "<line x1=\"{x1}\" y1=\"{y1}\" x2=\"{x2}\" y2=\"{y2}\" stroke=\"{stroke}\" stroke-width=\"{width}\""
    ));
    push_dash_array(out, &edge.dash);
    out.push_str("/>");
}

/// Renders the cell's text, horizontally aligned per [`CellAlign`] and vertically
/// centered. Empty cells emit no `<text>` element.
fn render_cell_text(
    cell: &TableCell,
    cell_rect: Rect,
    is_header: bool,
    theme: &Theme,
    out: &mut String,
) {
    if cell.text.is_empty() {
        return;
    }
    let (anchor, tx) = match cell.align {
        CellAlign::Left => ("start", cell_rect.x + TEXT_PADDING_EMU),
        CellAlign::Center => ("middle", cell_rect.x + cell_rect.width / 2.0),
        CellAlign::Right => ("end", cell_rect.x + cell_rect.width - TEXT_PADDING_EMU),
    };
    let ty = cell_rect.y + cell_rect.height / 2.0;
    let font_size = fnum(TEXT_FONT_SIZE_EMU);
    let font = escape_font_family(&theme.body_font);
    let weight = if is_header { "bold" } else { "normal" };
    let tx = fnum(tx);
    let ty = fnum(ty);
    out.push_str(&format!(
        "<text x=\"{tx}\" y=\"{ty}\" text-anchor=\"{anchor}\" dominant-baseline=\"central\" font-family=\"{font}\" font-size=\"{font_size}\" font-weight=\"{weight}\">"
    ));
    out.push_str(&escape_xml(&cell.text));
    out.push_str("</text>");
}

#[cfg(test)]
mod tests {
    use super::*;
    use slides_core::{
        Animation, BackgroundShape, BorderEdge, BuildEffect, BuildStep, CategorySeries, CellAlign,
        ChartData, ChartType, GeometricShape, HeadingLevel, ImageShape, Layout, Master, MediaEntry,
        ParagraphStyle, PlaceholderDef, Run, TableBorders, TableShape, TextBox, Transform,
    };

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect::new(x, y, w, h)
    }

    fn render(slide: &slides_core::Slide) -> RenderedSlide {
        render_slide(
            slide,
            &Theme::default(),
            &MediaStore::new(),
            &RenderOptions::default(),
        )
    }

    /// Renders a slide with a custom master and layouts via RenderOptions.
    fn render_with_master(
        slide: &slides_core::Slide,
        master: &Master,
        layouts: &[Layout],
    ) -> RenderedSlide {
        let opts = RenderOptions {
            master: master.clone(),
            layouts: layouts.to_vec(),
            ..RenderOptions::default()
        };
        render_slide(slide, &Theme::default(), &MediaStore::new(), &opts)
    }

    #[test]
    fn text_box_renders_run_formatting_and_escapes_xml() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::TextBox(TextBox {
            id: String::new(),
            frame: rect(100_000.0, 100_000.0, 4_000_000.0, 1_000_000.0),
            paragraphs: vec![Paragraph {
                runs: vec![
                    Run {
                        text: "Bold & <tag>".to_string(),
                        bold: true,
                        italic: false,
                        underline: false,
                        ..Default::default()
                    },
                    Run {
                        text: "italic".to_string(),
                        bold: false,
                        italic: true,
                        underline: false,
                        ..Default::default()
                    },
                    Run {
                        text: "under".to_string(),
                        bold: false,
                        italic: false,
                        underline: true,
                        ..Default::default()
                    },
                ],
                list_style: ListStyle::None,
                ..Default::default()
            }],
        }));

        let out = render(&slide);
        assert!(out.svg.contains("font-weight=\"bold\""));
        assert!(out.svg.contains("font-style=\"italic\""));
        assert!(out.svg.contains("text-decoration=\"underline\""));
        assert!(out.svg.contains("Bold &amp; &lt;tag&gt;"));
        assert!(!out.svg.contains("<tag>"));
    }

    #[test]
    fn rectangle_renders_fill() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::Geometric(GeometricShape {
            id: String::new(),
            transform: Transform {
                frame: rect(100_000.0, 100_000.0, 2_000_000.0, 1_000_000.0),
                rotation: 0.0,
            },
            geometry: Geometry::Rectangle,
            style: Style {
                fill: Some(Fill::Solid(Color::rgb(255, 0, 0))),
                outline: None,
                shadow: None,
            },
        }));

        let out = render(&slide);
        assert!(out.svg.contains("<rect "));
        assert!(out.svg.contains("fill=\"#ff0000\""));
    }

    #[test]
    fn translucent_shape_fill_emits_svg_opacity() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::Geometric(GeometricShape {
            id: String::new(),
            transform: Transform {
                frame: rect(0.0, 0.0, 1_000_000.0, 1_000_000.0),
                rotation: 0.0,
            },
            geometry: Geometry::Rectangle,
            style: Style {
                fill: Some(Fill::Solid(Color {
                    r: 20,
                    g: 40,
                    b: 60,
                    a: 128,
                })),
                outline: None,
                shadow: None,
            },
        }));

        let out = render(&slide);
        assert!(out.svg.contains("fill=\"#14283c\""));
        assert!(out.svg.contains("fill-opacity=\"0.5019607843137255\""));
    }

    #[test]
    fn thin_vertical_line_renders_on_its_vertical_axis() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::Geometric(GeometricShape {
            id: String::new(),
            transform: Transform {
                frame: rect(100_000.0, 200_000.0, 800_000.0, 76_200.0),
                rotation: 90.0,
            },
            geometry: Geometry::Line,
            style: Style::default(),
        }));

        let out = render(&slide);
        assert!(out
            .svg
            .contains("<line x1=\"100000\" y1=\"238100\" x2=\"900000\" y2=\"238100\""));
        assert!(out.svg.contains("transform=\"rotate(90,500000,238100)\""));
    }

    #[test]
    fn ellipse_renders() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::Geometric(GeometricShape {
            id: String::new(),
            transform: Transform {
                frame: rect(0.0, 0.0, 1_000_000.0, 1_000_000.0),
                rotation: 0.0,
            },
            geometry: Geometry::Ellipse,
            style: Style::default(),
        }));

        let out = render(&slide);
        assert!(out.svg.contains("<ellipse "));
    }

    #[test]
    fn image_renders_data_uri_and_missing_placeholder() {
        let mut media = MediaStore::new();
        media.insert(
            "present",
            MediaEntry {
                mime: "image/png".to_string(),
                bytes: vec![0x89, 0x50, 0x4e, 0x47],
                width: 10,
                height: 10,
            },
        );

        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::Image(ImageShape {
            id: String::new(),
            transform: Transform {
                frame: rect(0.0, 0.0, 1_000_000.0, 1_000_000.0),
                rotation: 0.0,
            },
            media_ref: "present".to_string(),
            crop: None,
            alt_text: None,
        }));
        slide.shapes.push(Shape::Image(ImageShape {
            id: String::new(),
            transform: Transform {
                frame: rect(0.0, 0.0, 1_000_000.0, 1_000_000.0),
                rotation: 0.0,
            },
            media_ref: "absent".to_string(),
            crop: None,
            alt_text: None,
        }));

        let out = render_slide(&slide, &Theme::default(), &media, &RenderOptions::default());
        assert!(out.svg.contains("data:image/png;base64,"));
        assert!(out.svg.contains("Missing image: absent"));
        assert!(out.svg.contains("fill=\"#cccccc\""));
    }

    #[test]
    fn chart_renders_positioned_and_deterministic() {
        let chart = ChartShape::new(
            Transform {
                frame: rect(500_000.0, 500_000.0, 6_000_000.0, 3_000_000.0),
                rotation: 0.0,
            },
            ChartType::Column,
            ChartData::Category {
                categories: vec!["Q1".to_string(), "Q2".to_string(), "Q3".to_string()],
                series: vec![CategorySeries {
                    name: "Sales".to_string(),
                    values: vec![10.0, 20.0, 30.0],
                }],
            },
            Some("Quarterly Sales".to_string()),
        )
        .expect("valid chart");

        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::Chart(chart));

        let out = render(&slide);

        // The chart is embedded as a nested `<svg>` positioned at its frame,
        // not stretched across the whole slide viewport.
        assert!(
            out.svg
                .contains("<svg x=\"500000\" y=\"500000\" width=\"6000000\" height=\"3000000\""),
            "chart must be positioned at its frame via a nested svg"
        );
        // Column charts render bars as rectangles.
        assert!(out.svg.contains("<rect"), "column chart should render bars");
        // Title text is rendered.
        assert!(out.svg.contains("Quarterly Sales"));
        // Deterministic: same input yields identical svg and hash.
        let again = render(&slide);
        assert_eq!(out.svg, again.svg);
        assert_eq!(out.hash, again.hash);
    }

    #[test]
    fn build_animation_wraps_target_shapes_and_emits_keyframes() {
        // Two text boxes; shape index 1 gets a fade build step.
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::TextBox(TextBox {
            id: String::new(),
            frame: rect(0.0, 0.0, 1_000_000.0, 500_000.0),
            paragraphs: vec![],
        }));
        slide.shapes.push(Shape::TextBox(TextBox {
            id: String::new(),
            frame: rect(0.0, 600_000.0, 1_000_000.0, 500_000.0),
            paragraphs: vec![],
        }));
        slide.animation = Some(Animation::new(vec![BuildStep::new(
            1,
            BuildEffect::Fade,
            500,
        )]));

        let out = render(&slide);

        // Shape 1 is wrapped in a tagged group carrying the step and effect class.
        assert!(
            out.svg.contains("class=\"build-0 build-fade\""),
            "animated shape must be wrapped in a tagged <g>"
        );
        // The fade @keyframes are emitted in a <style> block.
        assert!(
            out.svg.contains("@keyframes build-fade"),
            "animation <style> block must be emitted"
        );
        // Shape 0 (no build step) is NOT wrapped in a build group.
        assert!(
            !out.svg.contains("build-fade")
                || out.svg.matches("class=\"build-0 build-fade\"").count() == 1,
            "only the animated shape should carry the build class"
        );
        // Deterministic: same input -> identical output.
        assert_eq!(out.svg, render(&slide).svg);
        assert_eq!(out.hash, render(&slide).hash);
    }

    #[test]
    fn master_background_shapes_appear_in_svg() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::TextBox(TextBox {
            id: String::new(),
            frame: rect(0.0, 0.0, 1_000_000.0, 500_000.0),
            paragraphs: vec![],
        }));
        let master = Master {
            background_shapes: vec![BackgroundShape {
                geometry: slides_core::Geometry::Rectangle,
                style: slides_core::Style {
                    fill: Some(slides_core::Fill::Solid(slides_core::Color::rgb(
                        26, 26, 46,
                    ))),
                    ..Default::default()
                },
                transform: Transform {
                    frame: rect(0.0, 0.0, 12_192_000.0, 6_858_000.0),
                    rotation: 0.0,
                },
            }],
            placeholders: Vec::new(),
        };
        let out = render_with_master(&slide, &master, &[]);
        assert!(
            out.svg.contains("fill=\"#1a1a2e\""),
            "master background shape must be rendered"
        );
    }

    #[test]
    fn slide_content_renders_on_top_of_master() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::TextBox(TextBox {
            id: String::new(),
            frame: rect(100_000.0, 100_000.0, 1_000_000.0, 500_000.0),
            paragraphs: vec![Paragraph {
                runs: vec![Run::new("Hello")],
                ..Default::default()
            }],
        }));
        let master = Master {
            background_shapes: vec![BackgroundShape {
                geometry: slides_core::Geometry::Rectangle,
                style: slides_core::Style {
                    fill: Some(slides_core::Fill::Solid(slides_core::Color::rgb(
                        26, 26, 46,
                    ))),
                    ..Default::default()
                },
                transform: Transform {
                    frame: rect(0.0, 0.0, 12_192_000.0, 6_858_000.0),
                    rotation: 0.0,
                },
            }],
            placeholders: Vec::new(),
        };
        let out = render_with_master(&slide, &master, &[]);
        let bg_pos = out.svg.find("fill=\"#1a1a2e\"").unwrap();
        let text_pos = out.svg.find("Hello").unwrap();
        assert!(
            bg_pos < text_pos,
            "master background must render before slide content"
        );
    }

    #[test]
    fn placeholder_guides_render_for_matching_layout() {
        let slide = slides_core::Slide {
            layout_ref: Some("Title and Content".to_string()),
            ..slides_core::Slide::default()
        };
        let master = Master::default();
        let layouts = vec![Layout {
            name: "Title and Content".to_string(),
            placeholders: vec![PlaceholderDef {
                name: "title".to_string(),
                frame: rect(100_000.0, 100_000.0, 9_000_000.0, 1_000_000.0),
            }],
        }];
        let out = render_with_master(&slide, &master, &layouts);
        assert!(
            out.svg.contains("stroke-dasharray"),
            "placeholder guides must render as dashed rects"
        );
    }

    #[test]
    fn no_placeholder_guides_without_layout_ref() {
        let slide = slides_core::Slide::default();
        let master = Master::default();
        let layouts = vec![Layout {
            name: "Title and Content".to_string(),
            placeholders: vec![PlaceholderDef {
                name: "title".to_string(),
                frame: rect(100_000.0, 100_000.0, 9_000_000.0, 1_000_000.0),
            }],
        }];
        let out = render_with_master(&slide, &master, &layouts);
        assert!(
            !out.svg.contains("stroke-dasharray"),
            "no placeholder guides without layout_ref"
        );
    }

    #[test]
    fn empty_master_renders_no_extra_shapes() {
        let slide = slides_core::Slide::default();
        let empty_out = render_with_master(&slide, &Master::default(), &[]);
        let default_out = render(&slide);
        assert_eq!(empty_out.svg, default_out.svg);
    }

    #[test]
    fn shape_with_id_emits_data_attribute() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::TextBox(TextBox {
            id: "abc123".to_string(),
            frame: rect(0.0, 0.0, 1_000_000.0, 500_000.0),
            paragraphs: vec![],
        }));
        let out = render(&slide);
        assert!(
            out.svg.contains("data-shape-id=\"abc123\""),
            "shape with id must carry data-shape-id"
        );
    }

    #[test]
    fn shape_without_id_emits_no_data_attribute() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::TextBox(TextBox {
            id: String::new(),
            frame: rect(0.0, 0.0, 1_000_000.0, 500_000.0),
            paragraphs: vec![],
        }));
        let out = render(&slide);
        assert!(
            !out.svg.contains("data-shape-id"),
            "shape without id must not carry data-shape-id"
        );
    }

    #[test]
    fn slide_without_animation_emits_no_build_hooks() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::TextBox(TextBox {
            id: String::new(),
            frame: rect(0.0, 0.0, 1_000_000.0, 500_000.0),
            paragraphs: vec![],
        }));

        let out = render(&slide);

        assert!(!out.svg.contains("@keyframes"));
        assert!(!out.svg.contains("class=\"build-"));
    }

    #[test]
    fn passthrough_renders_labelled_placeholder() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::Passthrough(PassthroughObject {
            id: "obj-1".to_string(),
            label: "Chart X".to_string(),
            source_part: "ppt/slides/slide1.xml".to_string(),
            raw_bytes: Vec::new(),
            frame: Some(rect(0.0, 0.0, 1_000_000.0, 500_000.0)),
        }));

        let out = render(&slide);
        assert!(out.svg.contains("stroke-dasharray=\"60000,60000\""));
        assert!(out.svg.contains("Chart X"));
    }

    #[test]
    fn rendering_is_deterministic() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::TextBox(TextBox {
            id: String::new(),
            frame: rect(0.0, 0.0, 1_000_000.0, 500_000.0),
            paragraphs: vec![Paragraph {
                runs: vec![Run::new("hello")],
                list_style: ListStyle::Unordered,
                ..Default::default()
            }],
        }));
        slide.shapes.push(Shape::Geometric(GeometricShape {
            id: String::new(),
            transform: Transform {
                frame: rect(0.0, 0.0, 500_000.0, 500_000.0),
                rotation: 0.0,
            },
            geometry: Geometry::Star5,
            style: Style {
                fill: Some(Fill::Solid(Color::rgb(0, 0, 0))),
                outline: None,
                shadow: None,
            },
        }));

        let first = render(&slide);
        let second = render(&slide);
        assert_eq!(first.svg, second.svg);
        assert_eq!(first.hash, second.hash);
    }

    #[test]
    fn theme_background_is_painted_first() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::Geometric(GeometricShape {
            id: String::new(),
            transform: Transform {
                frame: rect(100_000.0, 100_000.0, 500_000.0, 500_000.0),
                rotation: 0.0,
            },
            geometry: Geometry::Rectangle,
            style: Style {
                fill: Some(Fill::Solid(Color::rgb(255, 0, 0))),
                outline: None,
                shadow: None,
            },
        }));

        let out = render(&slide);
        let bg = out.svg.find("<rect width=").expect("background rect");
        let shape = out.svg.find("<rect x=").expect("shape rect");
        assert!(bg < shape);
    }

    #[test]
    fn rotation_emits_transform() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::Geometric(GeometricShape {
            id: String::new(),
            transform: Transform {
                frame: rect(0.0, 0.0, 1_000_000.0, 1_000_000.0),
                rotation: 45.0,
            },
            geometry: Geometry::Rectangle,
            style: Style::default(),
        }));

        let out = render(&slide);
        assert!(out.svg.contains("transform=\"rotate(45,"));
    }

    #[test]
    fn shadow_emits_filter_def_and_reference() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::Geometric(GeometricShape {
            id: String::new(),
            transform: Transform {
                frame: rect(0.0, 0.0, 1_000_000.0, 1_000_000.0),
                rotation: 0.0,
            },
            geometry: Geometry::Rectangle,
            style: Style {
                fill: Some(Fill::Solid(Color::rgb(0, 0, 0))),
                outline: None,
                shadow: Some(Shadow {
                    offset_x: 50_000.0,
                    offset_y: 50_000.0,
                    blur: 80_000.0,
                    color: Color::rgb(0, 0, 0),
                    opacity: 0.5,
                }),
            },
        }));

        let out = render(&slide);
        assert!(out.svg.contains("<filter id=\"sh0\""));
        assert!(out.svg.contains("<feDropShadow"));
        assert!(out.svg.contains("filter=\"url(#sh0)\""));
    }

    #[test]
    fn default_options_are_pptx_16by9() {
        let opts = RenderOptions::default();
        assert_eq!(opts.width_emu, 12_192_000.0);
        assert_eq!(opts.height_emu, 6_858_000.0);
    }

    #[test]
    fn strikethrough_renders() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::TextBox(TextBox {
            id: String::new(),
            frame: rect(0.0, 0.0, 1_000_000.0, 500_000.0),
            paragraphs: vec![Paragraph {
                runs: vec![Run {
                    text: "deleted".to_string(),
                    strikethrough: true,
                    ..Default::default()
                }],
                list_style: ListStyle::None,
                ..Default::default()
            }],
        }));

        let out = render(&slide);
        assert!(out.svg.contains("text-decoration=\"line-through\""));
    }

    #[test]
    fn underline_and_strikethrough_combine() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::TextBox(TextBox {
            id: String::new(),
            frame: rect(0.0, 0.0, 1_000_000.0, 500_000.0),
            paragraphs: vec![Paragraph {
                runs: vec![Run {
                    text: "both".to_string(),
                    underline: true,
                    strikethrough: true,
                    ..Default::default()
                }],
                list_style: ListStyle::None,
                ..Default::default()
            }],
        }));

        let out = render(&slide);
        assert!(out
            .svg
            .contains("text-decoration=\"underline line-through\""));
    }

    #[test]
    fn explicit_run_size_and_color_survive_svg_rendering() {
        let run = Run::new("Large colored text")
            .font_size(457_200.0)
            .color(Color::rgb(20, 80, 120));
        let mut output = String::new();
        super::push_run(&run, &mut output, false);
        assert!(output.contains("font-size=\"457200\""));
        assert!(output.contains("fill=\"#145078\""));
        assert!(output.contains("Large colored text"));
    }

    #[test]
    fn superscript_renders() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::TextBox(TextBox {
            id: String::new(),
            frame: rect(0.0, 0.0, 1_000_000.0, 500_000.0),
            paragraphs: vec![Paragraph {
                runs: vec![Run::new("x").superscript()],
                list_style: ListStyle::None,
                ..Default::default()
            }],
        }));

        let out = render(&slide);
        assert!(out.svg.contains("baseline-shift=\"super\""));
        assert!(out.svg.contains("font-size=\"0.7em\""));
    }

    #[test]
    fn subscript_renders() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::TextBox(TextBox {
            id: String::new(),
            frame: rect(0.0, 0.0, 1_000_000.0, 500_000.0),
            paragraphs: vec![Paragraph {
                runs: vec![Run::new("2").subscript()],
                list_style: ListStyle::None,
                ..Default::default()
            }],
        }));

        let out = render(&slide);
        assert!(out.svg.contains("baseline-shift=\"sub\""));
        assert!(out.svg.contains("font-size=\"0.7em\""));
    }

    #[test]
    fn link_renders_anchor() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::TextBox(TextBox {
            id: String::new(),
            frame: rect(0.0, 0.0, 1_000_000.0, 500_000.0),
            paragraphs: vec![Paragraph {
                runs: vec![Run::new("click").link("#slide-2").unwrap()],
                list_style: ListStyle::None,
                ..Default::default()
            }],
        }));

        let out = render(&slide);
        assert!(out.svg.contains("<a href=\"#slide-2\">"));
        assert!(out.svg.contains("click"));
        assert!(out.svg.contains("</a>"));
    }

    #[test]
    fn link_url_is_escaped() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::TextBox(TextBox {
            id: String::new(),
            frame: rect(0.0, 0.0, 1_000_000.0, 500_000.0),
            paragraphs: vec![Paragraph {
                runs: vec![Run::new("params")
                    .link("mailto:a@b.com?subject=1&2")
                    .unwrap()],
                list_style: ListStyle::None,
                ..Default::default()
            }],
        }));

        let out = render(&slide);
        assert!(out.svg.contains("href=\"mailto:a@b.com?subject=1&amp;2\""));
        assert!(!out.svg.contains("subject=1&2\""));
    }

    #[test]
    fn javascript_link_is_neutralized() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::TextBox(TextBox {
            id: String::new(),
            frame: rect(0.0, 0.0, 1_000_000.0, 500_000.0),
            paragraphs: vec![Paragraph {
                runs: vec![Run {
                    text: "x".to_string(),
                    link: Some(slides_core::Link::new_unchecked("javascript:alert(1)")),
                    ..Default::default()
                }],
                ..Default::default()
            }],
        }));
        let out = render(&slide);
        assert!(
            !out.svg.contains("javascript:"),
            "javascript: scheme must not appear in href"
        );
        assert!(
            !out.svg.contains("href="),
            "dangerous link must emit <a> without href"
        );
    }

    #[test]
    fn https_link_is_clickable() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::TextBox(TextBox {
            id: String::new(),
            frame: rect(0.0, 0.0, 1_000_000.0, 500_000.0),
            paragraphs: vec![Paragraph {
                runs: vec![Run::new("link").link("https://example.com").unwrap()],
                ..Default::default()
            }],
        }));
        let out = render(&slide);
        assert!(out.svg.contains("href=\"https://example.com\""));
    }

    #[test]
    fn inline_code_renders_monospace() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::TextBox(TextBox {
            id: String::new(),
            frame: rect(0.0, 0.0, 1_000_000.0, 500_000.0),
            paragraphs: vec![Paragraph {
                runs: vec![Run::new("code").code()],
                list_style: ListStyle::None,
                ..Default::default()
            }],
        }));

        let out = render(&slide);
        assert!(out.svg.contains("font-family=\"Courier New, monospace\""));
    }

    #[test]
    fn inline_code_uses_run_font_family() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::TextBox(TextBox {
            id: String::new(),
            frame: rect(0.0, 0.0, 1_000_000.0, 500_000.0),
            paragraphs: vec![Paragraph {
                runs: vec![Run::new("code").font("Fira Code").code()],
                list_style: ListStyle::None,
                ..Default::default()
            }],
        }));

        let out = render(&slide);
        assert!(out.svg.contains("font-family=\"Fira Code\""));
    }

    #[test]
    fn heading_renders_larger_bold_font() {
        let mut slide = slides_core::Slide::default();
        let style = ParagraphStyle {
            heading: Some(HeadingLevel::H1),
            ..Default::default()
        };
        slide.shapes.push(Shape::TextBox(TextBox {
            id: String::new(),
            frame: rect(0.0, 0.0, 1_000_000.0, 500_000.0),
            paragraphs: vec![Paragraph {
                runs: vec![Run::new("Title")],
                list_style: ListStyle::None,
                style,
            }],
        }));

        let out = render(&slide);
        assert!(out.svg.contains("font-weight=\"bold\""));
        assert!(out.svg.contains("font-size=\"457200\""));
        assert!(out.svg.contains("font-family=\"Calibri\""));
    }

    #[test]
    fn blockquote_renders_border_and_italic() {
        let mut slide = slides_core::Slide::default();
        let style = ParagraphStyle {
            blockquote: true,
            ..Default::default()
        };
        slide.shapes.push(Shape::TextBox(TextBox {
            id: String::new(),
            frame: rect(0.0, 0.0, 1_000_000.0, 500_000.0),
            paragraphs: vec![Paragraph {
                runs: vec![Run::new("quote")],
                list_style: ListStyle::None,
                style,
            }],
        }));

        let out = render(&slide);
        assert!(out.svg.contains("font-style=\"italic\""));
        assert!(out.svg.contains("fill=\"#cccccc\""));
        assert!(out.svg.contains("<rect"));
    }

    #[test]
    fn code_block_renders_background_and_monospace() {
        let mut slide = slides_core::Slide::default();
        let style = ParagraphStyle {
            code_block: true,
            ..Default::default()
        };
        slide.shapes.push(Shape::TextBox(TextBox {
            id: String::new(),
            frame: rect(0.0, 0.0, 1_000_000.0, 500_000.0),
            paragraphs: vec![Paragraph {
                runs: vec![Run::new("fn main() {}")],
                list_style: ListStyle::Unordered,
                style,
            }],
        }));

        let out = render(&slide);
        assert!(out.svg.contains("font-family=\"Courier New, monospace\""));
        assert!(out.svg.contains("fill=\"#f5f5f5\""));
        assert!(!out.svg.contains("\u{2022}"));
    }

    #[test]
    fn indent_level_shifts_paragraph() {
        let mut slide = slides_core::Slide::default();
        let style = ParagraphStyle {
            indent_level: 2,
            ..Default::default()
        };
        slide.shapes.push(Shape::TextBox(TextBox {
            id: String::new(),
            frame: rect(0.0, 0.0, 1_000_000.0, 500_000.0),
            paragraphs: vec![Paragraph {
                runs: vec![Run::new("indented")],
                list_style: ListStyle::None,
                style,
            }],
        }));

        let out = render(&slide);
        // x = TEXT_PADDING_EMU + 2 * INDENT_EMU = 91440 + 720000 = 811440
        assert!(out.svg.contains("x=\"811440\""));
    }

    #[test]
    fn svg_aligns_paragraphs_and_restarts_ordered_lists() {
        let paragraph = |text, list_style, alignment| Paragraph {
            runs: vec![Run::new(text)],
            list_style,
            style: ParagraphStyle {
                alignment,
                ..Default::default()
            },
        };
        let slide = slides_core::Slide {
            shapes: vec![Shape::TextBox(TextBox {
                id: String::new(),
                frame: rect(0.0, 0.0, 3_000_000.0, 4_000_000.0),
                paragraphs: vec![
                    paragraph("Center", ListStyle::None, ParagraphAlignment::Center),
                    paragraph("First", ListStyle::Ordered, ParagraphAlignment::Left),
                    paragraph("Second", ListStyle::Ordered, ParagraphAlignment::Right),
                    paragraph("Plain", ListStyle::None, ParagraphAlignment::Left),
                    paragraph("Restart", ListStyle::Ordered, ParagraphAlignment::Left),
                    paragraph("Bullet", ListStyle::Unordered, ParagraphAlignment::Left),
                ],
            })],
            ..Default::default()
        };
        let svg = render(&slide).svg;
        let lines: Vec<_> = svg
            .split("<text ")
            .skip(1)
            .map(|line| line.split("</text>").next().unwrap())
            .collect();
        assert!(lines[0].starts_with("x=\"1500000\""));
        assert!(lines[0].contains("text-anchor=\"middle\""));
        assert!(lines[4].starts_with("x=\"2908560\""));
        assert!(lines[4].contains("text-anchor=\"end\""));
        assert_eq!(
            lines
                .iter()
                .filter_map(|line| ["1.", "2.", "•"]
                    .into_iter()
                    .find(|marker| line.ends_with(&format!(">{marker}</tspan>"))))
                .collect::<Vec<_>>(),
            ["1.", "2.", "1.", "•"],
        );
    }

    #[test]
    fn svg_wraps_styled_list_items_with_a_hanging_indent() {
        let slide = slides_core::Slide {
            shapes: vec![Shape::TextBox(TextBox {
                id: String::new(),
                frame: rect(0.0, 0.0, 1_850_000.0, 3_000_000.0),
                paragraphs: vec![Paragraph {
                    runs: vec![Run::new("WIDE WIDE WIDE WIDE WIDE WIDE WIDE WIDE")
                        .font("JetBrains Mono")
                        .font_size(190_500.0)
                        .color(Color::rgb(34, 65, 215))],
                    list_style: ListStyle::Unordered,
                    style: ParagraphStyle {
                        indent_level: 1,
                        ..Default::default()
                    },
                }],
            })],
            ..Default::default()
        };
        let svg = render(&slide).svg;
        assert_eq!(svg.matches(">•</tspan>").count(), 1);
        let mut lines = svg
            .split("<text ")
            .skip(2)
            .map(|line| line.split("</text>").next().unwrap());
        let first = lines.next().unwrap();
        let x = first.split_whitespace().next().unwrap();
        let remaining: Vec<_> = lines.collect();
        assert!(!remaining.is_empty());
        for line in std::iter::once(first).chain(remaining) {
            assert!(line.starts_with(x), "{line}");
            assert!(line.contains("font-size=\"190500\""), "{line}");
            assert!(line.contains("font-family=\"JetBrains Mono\""), "{line}");
            assert!(line.contains("fill=\"#2241d7\""), "{line}");
        }
    }

    /// Builds a 2x2 table at the origin filling a 2,000,000 x 1,000,000 frame.
    fn sample_table() -> TableShape {
        let mut table = TableShape::default_grid(2, 2, rect(0.0, 0.0, 2_000_000.0, 1_000_000.0));
        table.cell_mut(0, 0).unwrap().text = "A".to_string();
        table.cell_mut(0, 1).unwrap().text = "B".to_string();
        table.cell_mut(1, 0).unwrap().text = "C".to_string();
        table.cell_mut(1, 1).unwrap().text = "D".to_string();
        table
    }

    #[test]
    fn table_renders_rect_per_cell_and_text() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::Table(sample_table()));

        let out = render(&slide);
        // One background rect + one rect per cell (4).
        assert_eq!(out.svg.matches("<rect ").count(), 5);
        assert!(out.svg.contains(">A<"));
        assert!(out.svg.contains(">B<"));
        assert!(out.svg.contains(">C<"));
        assert!(out.svg.contains(">D<"));
    }

    #[test]
    fn rich_table_cell_renders_runs_and_clips_to_cell() {
        let mut table = TableShape::default_grid(1, 1, rect(0.0, 0.0, 4_000_000.0, 1_000_000.0));
        let mut red = Run::new("Styled");
        red.bold = true;
        red.italic = true;
        red.color = Some(Color::rgb(200, 30, 40));
        table.cell_mut(0, 0).unwrap().set_rich_text(vec![
            Paragraph {
                runs: vec![red],
                ..Default::default()
            },
            Paragraph {
                runs: vec![Run::new("Second")],
                ..Default::default()
            },
        ]);
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::Table(table));
        let svg = render(&slide).svg;
        assert!(svg.contains("table-cell-0-0-0"));
        assert!(svg.contains("font-weight=\"bold\""));
        assert!(svg.contains("font-style=\"italic\""));
        assert!(svg.contains("#c81e28"));
        assert!(svg.contains("Styled") && svg.contains("Second"));
        assert!(svg.contains("height=\"1000000\""));
    }

    #[test]
    fn rich_cell_tab_stops_align_fields_across_runs() {
        use slides_core::{TabAlignment, TabStop};
        let measure = |svg: &str| -> f64 {
            svg.split('>')
                .skip(1)
                .filter_map(|s| s.split_once('<').map(|(text, _)| text.len()))
                .sum::<usize>() as f64
                * 100_000.0
        };
        let paragraph = Paragraph {
            runs: vec![Run::new("A\t12"), Run::new(".34")],
            ..Default::default()
        };
        let theme = Theme::default();
        let text = ParagraphText::new(&paragraph, &theme, true);
        for (alignment, expected) in [
            (TabAlignment::Left, 1_000_000.0),
            (TabAlignment::Center, 750_000.0),
            (TabAlignment::Right, 500_000.0),
            (TabAlignment::Decimal, 800_000.0),
        ] {
            let style = ParagraphStyle {
                tab_stops: Some(vec![TabStop {
                    position: 1_000_000,
                    alignment,
                }]),
                ..Default::default()
            };
            let fields = text.tab_fields(0..text.content.len(), &style, &measure);
            assert_eq!(fields[1].1, expected, "{alignment:?}");
        }
        let style = ParagraphStyle {
            default_tab_size: Some(300_000),
            ..Default::default()
        };
        assert_eq!(
            text.tab_fields(0..text.content.len(), &style, &measure)[1].1,
            300_000.0
        );
        let style = ParagraphStyle {
            default_tab_size: Some(0),
            tab_stops: Some(vec![TabStop {
                position: -1,
                alignment: TabAlignment::Left,
            }]),
            ..Default::default()
        };
        assert_eq!(
            text.tab_fields(0..text.content.len(), &style, &measure)[1].1,
            457_200.0
        );
    }

    #[test]
    fn tabbed_and_plain_list_lines_share_paragraph_alignment() {
        use slides_core::{TabAlignment, TabStop};
        let measure = |_: &str| 100_000.0;
        for (alignment, factor, anchor) in [
            (ParagraphAlignment::Center, 0.5, "middle"),
            (ParagraphAlignment::Right, 1.0, "end"),
        ] {
            let mut table =
                TableShape::default_grid(1, 1, rect(0.0, 0.0, 4_000_000.0, 2_000_000.0));
            table.cell_mut(0, 0).unwrap().set_rich_text(vec![Paragraph {
                runs: vec![Run::new("A\tB\nC")],
                list_style: ListStyle::Unordered,
                style: ParagraphStyle {
                    alignment,
                    tab_stops: Some(vec![TabStop {
                        position: 1_000_000,
                        alignment: TabAlignment::Left,
                    }]),
                    ..Default::default()
                },
            }]);
            let slide = slides_core::Slide {
                shapes: vec![Shape::Table(table)],
                ..Default::default()
            };
            let svg = render_slide_with_text_wrapping(
                &slide,
                &Theme::default(),
                &MediaStore::new(),
                &RenderOptions::default(),
                &measure,
            )
            .svg;
            let lines: Vec<_> = svg
                .split("<text ")
                .skip(1)
                .map(|s| s.split("</text>").next().unwrap())
                .collect();
            assert_eq!(lines.len(), 4);
            let left = TABLE_TEXT_PADDING_EMU + 100_000.0 + LIST_MARKER_GAP_EMU;
            let right = 4_000_000.0 - TABLE_TEXT_PADDING_EMU;
            let x = left + (right - left) * factor;
            let start = x - 1_100_000.0 * factor;
            assert!(
                lines[0].starts_with(&format!("x=\"{}\"", fnum(start - LIST_MARKER_GAP_EMU))),
                "{alignment:?}: {}",
                lines[0]
            );
            assert!(lines[1].starts_with(&format!("x=\"{}\"", fnum(start))));
            assert!(lines[2].starts_with(&format!("x=\"{}\"", fnum(start + 1_000_000.0))));
            assert!(lines[3].starts_with(&format!("x=\"{}\"", fnum(x))));
            assert!(lines[3].contains(&format!("text-anchor=\"{anchor}\"")));
        }
    }

    #[test]
    fn first_line_of_next_paragraph_uses_both_line_boxes() {
        use slides_core::ParagraphSpacing;
        let mut table = TableShape::default_grid(1, 1, rect(0.0, 0.0, 3_000_000.0, 1_000_000.0));
        let first = Paragraph {
            runs: vec![Run::new("A")],
            ..Default::default()
        };
        let second = Paragraph {
            runs: vec![Run::new("B")],
            style: ParagraphStyle {
                line_spacing: Some(ParagraphSpacing::Percent(300_000)),
                space_before: Some(ParagraphSpacing::Percent(100_000)),
                ..Default::default()
            },
            ..Default::default()
        };
        table
            .cell_mut(0, 0)
            .unwrap()
            .set_rich_text(vec![first, second]);
        let slide = slides_core::Slide {
            shapes: vec![Shape::Table(table)],
            ..Default::default()
        };
        let svg = render(&slide).svg;
        assert!(svg.contains("y=\"125730\""));
        assert!(svg.contains("y=\"614680\""));
    }

    #[test]
    fn rich_cell_spacing_and_tab_positions_appear_in_svg() {
        use slides_core::{ParagraphSpacing, TabAlignment, TabStop};
        let mut table = TableShape::default_grid(1, 1, rect(0.0, 0.0, 4_000_000.0, 2_000_000.0));
        let first = Paragraph {
            runs: vec![Run::new("A\t"), Run::new("B")],
            style: ParagraphStyle {
                space_before: Some(ParagraphSpacing::Points(100)),
                space_after: Some(ParagraphSpacing::Points(200)),
                tab_stops: Some(vec![TabStop {
                    position: 1_000_000,
                    alignment: TabAlignment::Left,
                }]),
                ..Default::default()
            },
            ..Default::default()
        };
        let second = Paragraph {
            runs: vec![Run::new("C")],
            style: ParagraphStyle {
                line_spacing: Some(ParagraphSpacing::Percent(200_000)),
                ..Default::default()
            },
            ..Default::default()
        };
        table
            .cell_mut(0, 0)
            .unwrap()
            .set_rich_text(vec![first, second]);
        let slide = slides_core::Slide {
            shapes: vec![Shape::Table(table)],
            ..Default::default()
        };
        let svg = render(&slide).svg;
        assert!(svg.contains("x=\"1038100\""));
        assert!(svg.contains("y=\"138430\""));
        assert!(svg.contains("y=\"425767.5\""));
    }

    #[test]
    fn table_header_row_is_bold_and_filled() {
        let mut table = sample_table();
        table.header_row = true;
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::Table(table));

        let out = render(&slide);
        // Header fill appears on the first row's cells.
        assert!(out.svg.contains(TABLE_HEADER_FILL));
        // Header text is bold; body text is normal. At least one bold weight.
        assert!(out.svg.contains("font-weight=\"bold\""));
        // Both header cells (A, B) share the same bold opening text element.
        assert!(out.svg.contains("font-weight=\"bold\">A<"));
        assert!(out.svg.contains("font-weight=\"bold\">B<"));
        // Non-header cells render normal weight.
        assert!(out.svg.contains("font-weight=\"normal\">C<"));
    }

    #[test]
    fn table_cell_fill_overrides_header_default() {
        let mut table = sample_table();
        table.header_row = true;
        table.cell_mut(0, 0).unwrap().fill = Some(Fill::Solid(Color::rgb(255, 0, 0)));
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::Table(table));

        let out = render(&slide);
        // The red cell fill appears before the default header fill in document order.
        let red = out.svg.find("#ff0000").expect("red fill");
        let header = out
            .svg
            .find(TABLE_HEADER_FILL)
            .expect("header default fill");
        assert!(red < header);
    }

    #[test]
    fn table_alignment_left_center_right() {
        let mut table = sample_table();
        table.cell_mut(0, 0).unwrap().align = CellAlign::Left;
        table.cell_mut(0, 1).unwrap().align = CellAlign::Center;
        table.cell_mut(1, 0).unwrap().align = CellAlign::Right;
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::Table(table));

        let out = render(&slide);
        assert!(out.svg.contains("text-anchor=\"start\""));
        assert!(out.svg.contains("text-anchor=\"middle\""));
        assert!(out.svg.contains("text-anchor=\"end\""));
    }

    #[test]
    fn table_text_is_vertically_centered() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::Table(sample_table()));

        let out = render(&slide);
        assert!(out.svg.contains("dominant-baseline=\"central\""));
    }

    #[test]
    fn table_default_borders_render_as_lines() {
        let mut table = sample_table();
        let edge = BorderEdge {
            color: Color::rgb(17, 17, 17),
            width_emu: 9_525.0,
            dash: DashStyle::Solid,
        };
        table.default_borders = TableBorders {
            top: Some(edge.clone()),
            bottom: Some(edge.clone()),
            left: Some(edge.clone()),
            right: Some(edge),
        };
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::Table(table));

        let out = render(&slide);
        // 4 cells x 4 edges = 16 border lines.
        assert_eq!(out.svg.matches("<line ").count(), 16);
        assert!(out.svg.contains("stroke=\"#111111\""));
        assert!(out.svg.contains("stroke-width=\"9525\""));
    }

    #[test]
    fn table_cell_border_override_replaces_default() {
        let mut table = sample_table();
        // Table default: no borders anywhere.
        // One cell overrides with a single top edge.
        table.cell_mut(1, 1).unwrap().borders = Some(TableBorders {
            top: Some(BorderEdge {
                color: Color::rgb(0, 128, 0),
                width_emu: 9_525.0,
                dash: DashStyle::Dash,
            }),
            ..Default::default()
        });
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::Table(table));

        let out = render(&slide);
        // Only the overridden cell's single top edge is drawn.
        assert_eq!(out.svg.matches("<line ").count(), 1);
        assert!(out.svg.contains("stroke=\"#008000\""));
        assert!(out.svg.contains("stroke-dasharray=\"300000,150000\""));
    }

    #[test]
    fn table_empty_cell_emits_no_text() {
        let mut table = TableShape::default_grid(1, 2, rect(0.0, 0.0, 2_000_000.0, 500_000.0));
        table.cell_mut(0, 0).unwrap().text = "only".to_string();
        // (0,1) left empty.
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::Table(table));

        let out = render(&slide);
        // Two cell rects, exactly one text element.
        assert_eq!(out.svg.matches("<rect ").count(), 3); // bg + 2 cells
        assert_eq!(out.svg.matches("<text").count(), 1);
        assert!(out.svg.contains(">only<"));
    }

    #[test]
    fn table_text_is_xml_escaped() {
        let mut table = TableShape::default_grid(1, 1, rect(0.0, 0.0, 1_000_000.0, 500_000.0));
        table.cell_mut(0, 0).unwrap().text = "<b> & \"x\"".to_string();
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::Table(table));

        let out = render(&slide);
        assert!(out.svg.contains("&lt;b&gt; &amp; &quot;x&quot;"));
        assert!(!out.svg.contains("<b>"));
    }

    #[test]
    fn table_rotation_emits_transform_on_group() {
        let mut table = sample_table();
        table.transform.rotation = 30.0;
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::Table(table));

        let out = render(&slide);
        // The group opens with the rotate transform first.
        assert!(out.svg.contains("<g transform=\"rotate(30,"));
    }

    #[test]
    fn table_renders_before_following_shapes() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::Table(sample_table()));
        slide.shapes.push(Shape::Geometric(GeometricShape {
            id: String::new(),
            transform: Transform {
                frame: rect(0.0, 0.0, 500_000.0, 500_000.0),
                rotation: 0.0,
            },
            geometry: Geometry::Rectangle,
            style: Style {
                fill: Some(Fill::Solid(Color::rgb(0, 0, 0))),
                outline: None,
                shadow: None,
            },
        }));

        let out = render(&slide);
        let table_group = out.svg.find("<g>").expect("table group");
        let geo = out.svg.find("<rect x=").expect("geometric rect");
        // The table's first cell rect (`<rect x=`) comes before the geometric shape.
        let first_cell = out.svg.find("<rect x=").expect("cell rect");
        assert!(table_group < first_cell);
        assert!(first_cell < geo || table_group < geo);
    }

    #[test]
    fn table_rendering_is_deterministic() {
        let mut slide = slides_core::Slide::default();
        let mut table = sample_table();
        table.header_row = true;
        let edge = BorderEdge {
            color: Color::rgb(0, 0, 0),
            width_emu: 9_525.0,
            dash: DashStyle::Solid,
        };
        table.default_borders = TableBorders {
            top: Some(edge.clone()),
            bottom: Some(edge.clone()),
            left: Some(edge.clone()),
            right: Some(edge),
        };
        slide.shapes.push(Shape::Table(table));

        let first = render(&slide);
        let second = render(&slide);
        assert_eq!(first.svg, second.svg);
        assert_eq!(first.hash, second.hash);
    }

    #[test]
    fn empty_table_renders_frame_rect_without_panicking() {
        let table = TableShape {
            id: String::new(),
            transform: Transform {
                frame: rect(0.0, 0.0, 2_000_000.0, 1_000_000.0),
                rotation: 0.0,
            },
            rows: Vec::new(),
            column_widths: Vec::new(),
            default_borders: TableBorders::default(),
            header_row: false,
        };
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::Table(table));

        let out = render(&slide);
        // Exactly one cell rect (the frame) plus the background rect.
        assert_eq!(out.svg.matches("<rect ").count(), 2);
        assert!(out.svg.contains("width=\"2000000\""));
        assert!(out.svg.contains("height=\"1000000\""));
    }

    /// Renders a slide with custom [`RenderOptions`].
    fn render_opts(slide: &slides_core::Slide, opts: &RenderOptions) -> RenderedSlide {
        render_slide(slide, &Theme::default(), &MediaStore::new(), opts)
    }

    /// Builds a single-line code-block paragraph with optional step ranges.
    fn code_line(text: &str, ranges: Option<String>) -> Paragraph {
        Paragraph {
            runs: vec![Run::new(text)],
            list_style: ListStyle::None,
            style: ParagraphStyle {
                code_block: true,
                code_step_ranges: ranges,
                ..Default::default()
            },
        }
    }

    /// Builds a text box at a fixed frame holding the given paragraphs.
    fn text_box_with(paragraphs: Vec<Paragraph>) -> TextBox {
        TextBox {
            id: String::new(),
            frame: rect(0.0, 0.0, 4_000_000.0, 2_000_000.0),
            paragraphs,
        }
    }

    #[test]
    fn embed_fonts_true_includes_font_face() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::TextBox(TextBox {
            id: String::new(),
            frame: rect(0.0, 0.0, 1_000_000.0, 500_000.0),
            paragraphs: vec![Paragraph {
                runs: vec![Run::new("hi")],
                list_style: ListStyle::None,
                ..Default::default()
            }],
        }));
        let opts = RenderOptions {
            embed_fonts: true,
            ..RenderOptions::default()
        };
        let out = render_opts(&slide, &opts);
        assert!(out.svg.contains("@font-face"), "must emit @font-face rules");
        assert!(out.svg.contains("base64"), "must embed base64 font data");
        assert!(
            out.svg.contains("<defs>"),
            "font styles must live in <defs>"
        );
        // Bundled families and the theme's default alias both resolve.
        assert!(out.svg.contains("font-family: 'Inter'"));
        assert!(out.svg.contains("font-family: 'Calibri'"));
    }

    #[test]
    fn embed_fonts_false_no_font_data() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::TextBox(TextBox {
            id: String::new(),
            frame: rect(0.0, 0.0, 1_000_000.0, 500_000.0),
            paragraphs: vec![Paragraph {
                runs: vec![Run::new("hi")],
                list_style: ListStyle::None,
                ..Default::default()
            }],
        }));
        // Default opts: embed_fonts = false.
        let out = render(&slide);
        assert!(
            !out.svg.contains("@font-face"),
            "no @font-face when embed_fonts is false"
        );
        assert!(!out.svg.contains("base64"));
    }

    #[test]
    fn parse_code_steps_simple() {
        let steps = parse_code_steps("1-3|4|5,7");
        assert_eq!(steps.len(), 3);
        assert_eq!(steps[0], vec![1..=3]);
        assert_eq!(steps[1], vec![4..=4]);
        assert_eq!(steps[2], vec![5..=5, 7..=7]);
    }

    #[test]
    fn parse_code_steps_empty() {
        assert!(parse_code_steps("").is_empty());
        assert!(parse_code_steps("   ").is_empty());
    }

    #[test]
    fn code_step_highlight_active() {
        let ranges = Some("1-3".to_string());
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::TextBox(text_box_with(vec![
            code_line("line one", ranges.clone()),
            code_line("line two", ranges.clone()),
            code_line("line three", ranges.clone()),
        ])));
        let opts = RenderOptions {
            code_active_step: 0,
            ..RenderOptions::default()
        };
        let out = render_opts(&slide, &opts);
        // All three lines are in the active step (1-3): highlighted.
        assert!(
            out.svg.contains(CODE_STEP_HIGHLIGHT),
            "active step lines must carry the highlight background"
        );
        assert!(
            !out.svg
                .contains(&format!("opacity=\"{CODE_STEP_DIM_OPACITY}\"")),
            "no dimming when every line is active"
        );
    }

    #[test]
    fn code_step_dim_non_active() {
        // Step 0 = lines 1-2, step 1 = line 3. Active step 0 dims line 3.
        let ranges = Some("1-2|3".to_string());
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::TextBox(text_box_with(vec![
            code_line("line one", ranges.clone()),
            code_line("line two", ranges.clone()),
            code_line("line three", ranges.clone()),
        ])));
        let opts = RenderOptions {
            code_active_step: 0,
            ..RenderOptions::default()
        };
        let out = render_opts(&slide, &opts);
        // Line three is not in the active step -> dimmed via an opacity group.
        assert!(
            out.svg
                .contains(&format!("opacity=\"{CODE_STEP_DIM_OPACITY}\"")),
            "non-active step lines must be dimmed"
        );
        // Lines one and two are active -> highlighted.
        assert!(
            out.svg.contains(CODE_STEP_HIGHLIGHT),
            "active step lines must be highlighted"
        );
    }

    #[test]
    fn embed_fonts_deterministic() {
        let mut slide = slides_core::Slide::default();
        slide.shapes.push(Shape::TextBox(TextBox {
            id: String::new(),
            frame: rect(0.0, 0.0, 1_000_000.0, 500_000.0),
            paragraphs: vec![Paragraph {
                runs: vec![Run::new("hi")],
                list_style: ListStyle::None,
                ..Default::default()
            }],
        }));
        let opts = RenderOptions {
            embed_fonts: true,
            ..RenderOptions::default()
        };
        let first = render_opts(&slide, &opts);
        let second = render_opts(&slide, &opts);
        assert_eq!(first.svg, second.svg);
        assert_eq!(first.hash, second.hash);
    }
}
