//! ODP writer: export a slides-core [`Deck`] to an ODP (`.odp`) archive.
//!
//! The archive follows the OpenDocument 1.2 Presentation packaging rules:
//!
//! - `mimetype` is stored uncompressed as the very first entry (a hard ODF
//!   requirement so consumers can sniff the format by reading the leading bytes
//!   of the zip stream).
//! - `content.xml` holds the document body — one `draw:page` per slide — plus
//!   the automatic styles the body references.
//! - `styles.xml` declares the page layout (slide dimensions + background) and
//!   the `Default` master page every `draw:page` binds to.
//! - `meta.xml` carries fixed, deterministic metadata.
//! - `Pictures/<key>` holds each image referenced by an `ImageShape`.
//! - `META-INF/manifest.xml` enumerates every file in the package.
//!
//! Output is byte-for-byte deterministic: metadata dates, entry order, and
//! image ordering (by media key) are all fixed.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Write};

use slides_core::{
    BorderEdge, CellAlign, Color, DashStyle, Deck, Fill, GeometricShape, Geometry, HeadingLevel,
    ImageShape, ListStyle, Outline, Paragraph, ParagraphAlignment, ParagraphSpacing, Run, Shape,
    Slide, SlideSize, TabAlignment, TableShape, TextBox, VerticalAlign,
};
use thiserror::Error;
use zip::write::FileOptions;
use zip::{CompressionMethod, DateTime};

use crate::load::EMU_PER_POINT;
use crate::styles::{LOEXT_NAMESPACE, MAX_TABLE_TAB_STOPS, PARAGRAPH_PERCENT_NAMESPACE};
use crate::warnings::{document_link, supported_image_mime};

/// ODP presentation MIME type, written uncompressed as the first entry.
const ODP_MIMETYPE: &str = "application/vnd.oasis.opendocument.presentation";

const CHART_MIMETYPE: &str = "application/vnd.oasis.opendocument.chart";
const CHART_STYLES: &str = concat!(
    r#"<office:document-styles xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" office:version="1.2">"#,
    r#"<office:styles/></office:document-styles>"#,
);

/// EMU per centimeter: `1cm = 360000 EMU`.
const EMU_PER_CM: f64 = 360_000.0;

/// Fixed metadata date (ODF ISO-8601 form) so output is deterministic.
const META_DATE: &str = "2026-01-01T00:00:00";

/// Fixed generator string so output is deterministic.
const GENERATOR: &str = "900Slides";

/// ODF namespaces shared by `content.xml` and `styles.xml`.
const DOC_NAMESPACES: &str = concat!(
    "xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" ",
    "xmlns:style=\"urn:oasis:names:tc:opendocument:xmlns:style:1.0\" ",
    "xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\" ",
    "xmlns:draw=\"urn:oasis:names:tc:opendocument:xmlns:drawing:1.0\" ",
    "xmlns:fo=\"urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0\" ",
    "xmlns:svg=\"urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0\" ",
    "xmlns:presentation=\"urn:oasis:names:tc:opendocument:xmlns:presentation:1.0\" ",
    "xmlns:table=\"urn:oasis:names:tc:opendocument:xmlns:table:1.0\" ",
    "xmlns:xlink=\"http://www.w3.org/1999/xlink\"",
);

/// Namespaces used by `meta.xml`.
const META_NAMESPACES: &str = concat!(
    "xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" ",
    "xmlns:meta=\"urn:oasis:names:tc:opendocument:xmlns:meta:1.0\" ",
    "xmlns:dc=\"http://purl.org/dc/elements/1.1/\"",
);

/// Namespaces used by `META-INF/manifest.xml`.
const MANIFEST_NAMESPACES: &str =
    "xmlns:manifest=\"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0\"";

/// Errors returned by [`save`].
#[derive(Debug, Error)]
pub enum Error {
    /// A ZIP read/write error.
    #[error("odp zip error: {0}")]
    Zip(#[from] zip::result::ZipError),
    /// A generic I/O error.
    #[error("odp io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Result type alias for ODP writing.
pub type Result<T> = std::result::Result<T, Error>;

/// Exports a [`Deck`] to the bytes of an ODP (`.odp`) archive.
///
/// Shapes map to the nearest ODP equivalent: text boxes, images, geometric
/// shapes, tables and supported charts are emitted directly. Other charts
/// become labeled text frames. Opaque fragments and their references are omitted.
pub fn save(deck: &Deck) -> Result<Vec<u8>> {
    let pictures = picture_paths(deck);
    let charts = chart_parts(deck);
    let mut out = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut out);

        // 1. `mimetype` — uncompressed, stored, first entry (ODF requirement).
        //    All entries use a fixed timestamp (1980-01-01) so the archive is
        //    deterministic across runs and platforms.
        let zero_time = DateTime::default();
        let stored = FileOptions::<()>::default()
            .compression_method(CompressionMethod::Stored)
            .last_modified_time(zero_time);
        writer.start_file("mimetype", stored)?;
        writer.write_all(ODP_MIMETYPE.as_bytes())?;

        let deflated = FileOptions::<()>::default()
            .compression_method(CompressionMethod::Deflated)
            .last_modified_time(zero_time);

        // 2. `content.xml` — the deck body.
        let content = build_content_xml(deck, &pictures, &charts);
        writer.start_file("content.xml", deflated)?;
        writer.write_all(content.as_bytes())?;

        // 3. `styles.xml` — page layout + master page.
        let styles = build_styles_xml(deck);
        writer.start_file("styles.xml", deflated)?;
        writer.write_all(styles.as_bytes())?;

        // 4. `meta.xml` — fixed, deterministic metadata.
        let meta = build_meta_xml(deck);
        writer.start_file("meta.xml", deflated)?;
        writer.write_all(meta.as_bytes())?;

        // 5. `Pictures/<key>` — image bytes referenced by ImageShapes, ordered
        //    by media key so the archive is stable across runs.
        for (key, path) in &pictures {
            if let Some(entry) = deck.media.get(key) {
                writer.start_file(path, deflated)?;
                writer.write_all(&entry.bytes)?;
            }
        }

        // Embedded charts have their own ODF content and styles.
        for chart in charts.values() {
            writer.start_file(format!("{}/content.xml", chart.directory), deflated)?;
            writer.write_all(chart.content.as_bytes())?;
            writer.start_file(format!("{}/styles.xml", chart.directory), deflated)?;
            writer.write_all(CHART_STYLES.as_bytes())?;
        }

        // The manifest is written after all parts have been enumerated.
        let manifest = build_manifest_xml(deck, &pictures, &charts);
        writer.start_file("META-INF/manifest.xml", deflated)?;
        writer.write_all(manifest.as_bytes())?;

        writer.finish()?;
    }
    Ok(out.into_inner())
}

// ---------------------------------------------------------------------------
// content.xml
// ---------------------------------------------------------------------------

/// Builds the automatic styles alongside the content that uses them.
fn build_content_xml(
    deck: &Deck,
    pictures: &BTreeMap<String, String>,
    charts: &ChartParts,
) -> String {
    let mut styles = AutoStyles::default();
    let mut body = String::from("<office:body><office:presentation>");
    for (index, slide) in deck.slides.iter().enumerate() {
        let name = if slide.id.is_empty() {
            format!("Slide {}", index + 1)
        } else {
            esc(&slide.id)
        };
        let page_id = format!("page{}", index + 1);
        let style = if let Some(color) = slide.background {
            styles.register("Page", "drawing-page", page_background_properties(color))
        } else {
            "PageBackground".into()
        };
        body.push_str(&format!(
            r#"<draw:page draw:name="{name}" draw:id="{page_id}" draw:style-name="{style}" draw:master-page-name="Default">"#
        ));
        for (shape_index, shape) in slide.shapes.iter().enumerate() {
            match shape {
                Shape::TextBox(text_box) => {
                    body.push_str(&draw_text_box_xml(text_box, &mut styles))
                }
                Shape::Image(image) => {
                    if let Some(href) = pictures.get(&image.media_ref) {
                        body.push_str(&draw_image_xml(image, href));
                    }
                }
                Shape::Geometric(geometric) => {
                    body.push_str(&draw_geometric_xml(geometric, &mut styles))
                }
                Shape::Table(table) => body.push_str(&draw_table_xml(table, &mut styles)),
                Shape::Chart(chart) => {
                    let xml = match charts.get(&(index, shape_index)) {
                        Some(part) => draw_chart_xml(chart, part),
                        None => draw_chart_placeholder(chart, &mut styles),
                    };
                    body.push_str(&xml);
                }
                Shape::Passthrough(_) => {}
            }
        }
        body.push_str(&notes_xml(slide, index, &mut styles));
        body.push_str("</draw:page>");
    }
    body.push_str("</office:presentation></office:body>");

    let background = page_background_style(deck);
    let list_styles = if styles.uses_lists { LIST_STYLES } else { "" };
    let definitions = styles.definitions.join("");
    let text_box_style = concat!(
        r#"<style:style style:name="TextBox" style:family="graphic">"#,
        r#"<style:graphic-properties draw:fill="none" draw:stroke="none" fo:wrap-option="wrap" draw:auto-grow-height="false"/>"#,
        r#"</style:style>"#,
    );
    let fonts = styles
        .fonts
        .iter()
        .map(|(family, name)| {
            let family = esc(family);
            format!(r#"<style:font-face style:name="{name}" svg:font-family="'{family}'"/>"#)
        })
        .collect::<String>();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <office:document-content {ns} office:version=\"1.2\">\
         <office:font-face-decls>{fonts}</office:font-face-decls>\
         <office:automatic-styles>{background}{text_box_style}{list_styles}{definitions}</office:automatic-styles>\
         {body}</office:document-content>",
        ns = DOC_NAMESPACES,
    )
}

#[derive(Default)]
struct AutoStyles {
    definitions: Vec<String>,
    fonts: BTreeMap<String, String>,
    uses_lists: bool,
}

impl AutoStyles {
    fn register(&mut self, prefix: &str, family: &str, properties: String) -> String {
        let name = format!("{prefix}{}", self.definitions.len());
        self.definitions.push(format!(
            r#"<style:style style:name="{name}" style:family="{family}">{properties}</style:style>"#
        ));
        name
    }

    fn font_name(&mut self, family: &str) -> &str {
        let index = self.fonts.len();
        self.fonts
            .entry(family.to_owned())
            .or_insert_with(|| format!("Font{index}"))
    }
}

fn draw_text_box_xml(text_box: &TextBox, styles: &mut AutoStyles) -> String {
    let geom = frame_geom(&text_box.frame);
    let content = paragraphs_xml(&text_box.paragraphs, styles, false);
    format!(
        r#"<draw:frame draw:style-name="TextBox" {geom}><draw:text-box>{content}</draw:text-box></draw:frame>"#
    )
}

fn notes_xml(slide: &Slide, index: usize, styles: &mut AutoStyles) -> String {
    let content = if let Some(paragraphs) = &slide.rich_notes {
        if paragraphs.is_empty() {
            return String::new();
        }
        paragraphs_xml(paragraphs, styles, false)
    } else {
        if slide.notes.is_empty() {
            return String::new();
        }
        slide
            .notes
            .split('\n')
            .map(|line| {
                let text = text_content(line.strip_suffix('\r').unwrap_or(line));
                format!("<text:p>{text}</text:p>")
            })
            .collect()
    };
    let page = index + 1;
    format!(
        r#"<presentation:notes><draw:page-thumbnail draw:layer="layout" svg:x="2.1cm" svg:y="2cm" svg:width="16.8cm" svg:height="9.45cm" draw:page-number="{page}" presentation:class="page"/><draw:frame draw:layer="layout" presentation:style-name="Default-notes" presentation:class="notes" presentation:placeholder="false" presentation:user-transformed="true" svg:x="2.1cm" svg:y="12.2cm" svg:width="16.8cm" svg:height="14cm"><draw:text-box>{content}</draw:text-box></draw:frame></presentation:notes>"#
    )
}

const LIST_STYLES: &str = concat!(
    r#"<text:list-style style:name="Bullets"><text:list-level-style-bullet text:level="1" text:bullet-char="•"><style:list-level-properties text:min-label-width="0.5cm"/></text:list-level-style-bullet></text:list-style>"#,
    r#"<text:list-style style:name="Numbers"><text:list-level-style-number text:level="1" style:num-format="1" style:num-suffix="."><style:list-level-properties text:min-label-width="0.5cm"/></text:list-level-style-number></text:list-style>"#,
);

fn paragraphs_xml(paragraphs: &[Paragraph], styles: &mut AutoStyles, table_cell: bool) -> String {
    let mut out = String::new();
    let mut active_list = ListStyle::None;
    for paragraph in paragraphs {
        if paragraph.list_style != active_list {
            if active_list != ListStyle::None {
                out.push_str("</text:list>");
            }
            active_list = paragraph.list_style;
            match active_list {
                ListStyle::Ordered => out.push_str(r#"<text:list text:style-name="Numbers">"#),
                ListStyle::Unordered => out.push_str(r#"<text:list text:style-name="Bullets">"#),
                ListStyle::None => (),
            }
        }
        if active_list != ListStyle::None {
            styles.uses_lists = true;
            out.push_str("<text:list-item>");
        }
        let alignment = match paragraph.style.alignment {
            ParagraphAlignment::Left => "left",
            ParagraphAlignment::Center => "center",
            ParagraphAlignment::Right => "right",
        };
        let paragraph_style = paragraph_style(styles, alignment, table_cell, Some(paragraph));
        if let Some(heading) = paragraph.style.heading {
            let level = match heading {
                HeadingLevel::H1 => 1,
                HeadingLevel::H2 => 2,
                HeadingLevel::H3 => 3,
                HeadingLevel::H4 => 4,
                HeadingLevel::H5 => 5,
                HeadingLevel::H6 => 6,
            };
            out.push_str(&format!(
                r#"<text:h text:outline-level="{level}" text:style-name="{paragraph_style}">"#
            ));
        } else {
            out.push_str(&format!(r#"<text:p text:style-name="{paragraph_style}">"#));
        }
        for run in &paragraph.runs {
            out.push_str(&text_span_xml(run, styles));
        }
        if paragraph.style.heading.is_some() {
            out.push_str("</text:h>");
        } else {
            out.push_str("</text:p>");
        }
        if active_list != ListStyle::None {
            out.push_str("</text:list-item>");
        }
    }
    if active_list != ListStyle::None {
        out.push_str("</text:list>");
    }
    out
}

fn paragraph_style(
    styles: &mut AutoStyles,
    alignment: &str,
    table_cell: bool,
    paragraph: Option<&Paragraph>,
) -> String {
    let text_properties = if table_cell {
        r#"<style:text-properties fo:font-size="11pt"/>"#
    } else {
        ""
    };
    let mut attributes = format!(r#" fo:text-align="{alignment}""#);
    let mut children = String::new();
    if let Some(paragraph) = paragraph.filter(|_| table_cell) {
        let style = &paragraph.style;
        let tab_distance = style.default_tab_size.filter(|distance| *distance > 0);
        match style.line_spacing {
            Some(ParagraphSpacing::Points(points)) => {
                attributes.push_str(&format!(
                    r#" fo:line-height="{:.2}pt""#,
                    f64::from(points) / 100.0
                ));
            }
            Some(ParagraphSpacing::Percent(percent)) if percent > 0 => {
                attributes.push_str(&format!(
                    r#" fo:line-height="{:.3}%""#,
                    f64::from(percent) / 1000.0
                ));
            }
            // Impress can omit the entire PPTX pPr for Auto spacing unless
            // line-height is explicit, losing even a valid default interval.
            _ if tab_distance.is_some() => attributes.push_str(r#" fo:line-height="normal""#),
            _ => {}
        }
        let mut relative_margins = String::new();
        for (margin, extension, spacing) in [
            ("margin-top", "space-before", style.space_before),
            ("margin-bottom", "space-after", style.space_after),
        ] {
            let Some(spacing) = spacing else { continue };
            let points = match spacing {
                ParagraphSpacing::Points(points) => points,
                ParagraphSpacing::Percent(percent) => {
                    let points = relative_margin_points(paragraph, percent);
                    relative_margins
                        .push_str(&format!(r#" slides900:{extension}="{percent}:{points}""#));
                    points
                }
            };
            attributes.push_str(&format!(
                r#" fo:{margin}="{:.2}pt""#,
                f64::from(points) / 100.0
            ));
        }
        if !relative_margins.is_empty() {
            attributes.push_str(&format!(
                r#" xmlns:slides900="{PARAGRAPH_PERCENT_NAMESPACE}"{relative_margins}"#
            ));
        }
        if let Some(distance) = tab_distance {
            // Impress reads the per-paragraph interval from loext.
            let interval = f64::from(distance) / EMU_PER_POINT;
            attributes.push_str(&format!(
                r#" xmlns:loext="{LOEXT_NAMESPACE}" style:tab-stop-distance="{interval:.8}pt" loext:tab-stop-distance="{interval:.8}pt""#
            ));
        }
        if let Some(stops) = &style.tab_stops {
            children.push_str("<style:tab-stops>");
            for stop in stops
                .iter()
                .filter(|stop| stop.position >= 0)
                .take(MAX_TABLE_TAB_STOPS)
            {
                let (kind, character) = match stop.alignment {
                    TabAlignment::Left => ("left", ""),
                    TabAlignment::Center => ("center", ""),
                    TabAlignment::Right => ("right", ""),
                    TabAlignment::Decimal => ("char", r#" style:char=".""#),
                };
                let position = stop.position as f64 / EMU_PER_POINT;
                children.push_str(&format!(
                    r#"<style:tab-stop style:type="{kind}" style:position="{position:.8}pt"{character}/>"#
                ));
            }
            children.push_str("</style:tab-stops>");
        }
    }
    let properties = if children.is_empty() {
        format!("<style:paragraph-properties{attributes}/>")
    } else {
        format!("<style:paragraph-properties{attributes}>{children}</style:paragraph-properties>")
    };
    styles.register("P", "paragraph", format!("{properties}{text_properties}"))
}

// Match the table renderer's effective run size and round to hundredths of a point.
fn relative_margin_points(paragraph: &Paragraph, percent: u32) -> u32 {
    let default_size = match paragraph.style.heading {
        None => 11.0,
        Some(_) if paragraph.style.code_block => 18.0,
        Some(HeadingLevel::H1) => 36.0,
        Some(HeadingLevel::H2) => 27.0,
        Some(HeadingLevel::H3) => 22.5,
        Some(HeadingLevel::H4) => 19.8,
        Some(HeadingLevel::H5) => 18.0,
        Some(HeadingLevel::H6) => 16.2,
    };
    let largest_size = paragraph
        .runs
        .iter()
        .map(|run| {
            run.font_size
                .filter(|size| size.is_finite() && *size > 0.0)
                .map_or(default_size, |size| size / EMU_PER_POINT)
        })
        .reduce(f64::max)
        .unwrap_or(default_size);
    (largest_size * f64::from(percent) / 1000.0).round() as u32
}

fn text_span_xml(run: &Run, styles: &mut AutoStyles) -> String {
    let text = text_content(&run.text);
    let mut props = String::new();
    if run.bold {
        props.push_str(r#" fo:font-weight="bold""#);
    }
    if run.italic {
        props.push_str(r#" fo:font-style="italic""#);
    }
    if run.underline {
        props.push_str(r#" style:text-underline-style="solid" style:text-underline-type="single" style:text-underline-width="auto" style:text-underline-color="font-color""#);
    }
    if run.strikethrough {
        props.push_str(
            r#" style:text-line-through-style="solid" style:text-line-through-type="single""#,
        );
    }
    match run.vertical_align {
        VerticalAlign::Superscript => props.push_str(r#" style:text-position="super 58%""#),
        VerticalAlign::Subscript => props.push_str(r#" style:text-position="sub 58%""#),
        VerticalAlign::Baseline => {}
    }
    let font = run
        .font_family
        .as_deref()
        .or(run.code.then_some("monospace"));
    if let Some(family) = font {
        let name = styles.font_name(family);
        props.push_str(&format!(r#" style:font-name="{name}""#));
    }
    if let Some(color) = run.color {
        props.push_str(&format!(r#" fo:color="{}""#, color_hex(&color)));
    }
    if let Some(size) = run.font_size.filter(|v| v.is_finite() && *v > 0.0) {
        props.push_str(&format!(r#" fo:font-size="{:.4}pt""#, size / EMU_PER_POINT));
    }

    let span = if props.is_empty() {
        format!("<text:span>{text}</text:span>")
    } else {
        let name = styles.register("T", "text", format!("<style:text-properties{props}/>"));
        format!(r#"<text:span text:style-name="{name}">{text}</text:span>"#)
    };
    if let Some(link) = run
        .link
        .as_ref()
        .and_then(|link| document_link(link.url.clone()))
    {
        let url = esc(&link.url);
        format!(r#"<text:a xlink:type="simple" xlink:href="{url}">{span}</text:a>"#)
    } else {
        span
    }
}

pub(crate) fn text_content(value: &str) -> String {
    let mut out = String::new();
    let mut chars = value.char_indices().peekable();
    let mut begin_line = true;
    while let Some((index, ch)) = chars.next() {
        match ch {
            ' ' => {
                let mut count = 1;
                while chars.next_if(|(_, next)| *next == ' ').is_some() {
                    count += 1;
                }
                if !begin_line
                    && chars
                        .peek()
                        .is_some_and(|(_, next)| !matches!(next, '\t' | '\r' | '\n'))
                {
                    out.push(' ');
                    count -= 1;
                }
                if count == 1 {
                    out.push_str("<text:s/>");
                } else if count > 1 {
                    out.push_str(&format!(r#"<text:s text:c="{count}"/>"#));
                }
            }
            '\t' => out.push_str("<text:tab/>"),
            '\r' | '\n' => {
                if ch == '\r' {
                    chars.next_if(|(_, next)| *next == '\n');
                }
                out.push_str("<text:line-break/>");
                begin_line = true;
            }
            _ => {
                let end = chars.peek().map_or(value.len(), |&(next, _)| next);
                out.push_str(&esc(&value[index..end]));
                begin_line = false;
            }
        }
    }
    out
}

fn draw_image_xml(image: &ImageShape, href: &str) -> String {
    let geom = frame_geom(&image.transform.frame);
    let href = esc(href);
    let description = image.alt_text.as_deref().map_or_else(String::new, |alt| {
        format!("<svg:desc>{}</svg:desc>", esc(alt))
    });
    format!(
        r#"<draw:frame {geom}><draw:image xlink:href="{href}" xlink:type="simple" xlink:show="embed" xlink:actuate="onLoad"/>{description}</draw:frame>"#
    )
}

fn draw_geometric_xml(geometric: &GeometricShape, styles: &mut AutoStyles) -> String {
    let frame = &geometric.transform.frame;
    let fill = fill_attrs(&geometric.style.fill);
    let stroke = stroke_attrs(geometric.style.outline.as_ref());
    let name = styles.register(
        "G",
        "graphic",
        format!("<style:graphic-properties {fill} {stroke}/>"),
    );
    let geom = frame_geom(frame);
    match geometric.geometry {
        Geometry::Ellipse => format!(r#"<draw:ellipse draw:style-name="{name}" {geom}/>"#),
        Geometry::Line => {
            let x1 = cm(frame.x);
            let y1 = cm(frame.y);
            let x2 = cm(frame.x + frame.width);
            let y2 = cm(frame.y + frame.height);
            format!(
                r#"<draw:line draw:style-name="{name}" svg:x1="{x1}cm" svg:y1="{y1}cm" svg:x2="{x2}cm" svg:y2="{y2}cm"/>"#
            )
        }
        _ => format!(r#"<draw:rect draw:style-name="{name}" {geom}/>"#),
    }
}

fn draw_table_xml(table: &TableShape, styles: &mut AutoStyles) -> String {
    let geom = frame_geom(&table.transform.frame);
    let mut out = format!("<draw:frame {geom}><table:table>");
    for &width in &table.column_widths {
        let width = cm(width);
        let name = styles.register(
            "C",
            "table-column",
            format!(r#"<style:table-column-properties style:column-width="{width}cm"/>"#),
        );
        out.push_str(&format!(
            r#"<table:table-column table:style-name="{name}"/>"#
        ));
    }
    let mut plain_style = None;
    for row in &table.rows {
        let height = cm(row.height);
        let name = styles.register(
            "R",
            "table-row",
            format!(r#"<style:table-row-properties style:row-height="{height}cm"/>"#),
        );
        out.push_str(&format!(r#"<table:table-row table:style-name="{name}">"#));
        for cell in &row.cells {
            let align = match cell.align {
                CellAlign::Left => "start",
                CellAlign::Center => "center",
                CellAlign::Right => "end",
            };
            let mut props = String::new();
            let borders = cell.borders.as_ref().unwrap_or(&table.default_borders);
            for (name, border) in [
                ("top", &borders.top),
                ("bottom", &borders.bottom),
                ("left", &borders.left),
                ("right", &borders.right),
            ] {
                if let Some(border) = border {
                    let border = border_value(border);
                    props.push_str(&format!(r#" fo:border-{name}="{border}""#));
                }
            }
            // Impress can supply a green background when the cell has no
            // fill declaration. Reuse one transparent style for plain cells.
            let plain = props.is_empty() && cell.fill.is_none();
            let mut register = || {
                let background = match &cell.fill {
                    Some(Fill::Solid(color)) => color_hex(color),
                    None => "transparent".to_string(),
                };
                styles.register(
                    "Ce",
                    "table-cell",
                    format!(r#"<style:table-cell-properties fo:background-color="{background}"{props}/>"#),
                )
            };
            let name = if plain {
                plain_style.get_or_insert_with(register).clone()
            } else {
                register()
            };
            let content = match cell
                .rich_paragraphs()
                .filter(|paragraphs| !paragraphs.is_empty())
            {
                Some(paragraphs) => paragraphs_xml(paragraphs, styles, true),
                None => {
                    let paragraph = paragraph_style(styles, align, true, None);
                    let text = text_content(&cell.text);
                    format!(r#"<text:p text:style-name="{paragraph}">{text}</text:p>"#)
                }
            };
            out.push_str(&format!(
                r#"<table:table-cell table:style-name="{name}" office:value-type="string">{content}</table:table-cell>"#
            ));
        }
        out.push_str("</table:table-row>");
    }
    out.push_str("</table:table></draw:frame>");
    out
}

fn border_value(edge: &BorderEdge) -> String {
    let line = match edge.dash {
        DashStyle::Solid => "solid",
        DashStyle::Dash | DashStyle::DashDot => "dashed",
        DashStyle::Dot => "dotted",
    };
    format!("{}cm {line} {}", cm(edge.width_emu), color_hex(&edge.color))
}

type ChartParts = BTreeMap<(usize, usize), ChartPart>;

struct ChartPart {
    directory: String,
    content: String,
}

fn chart_parts(deck: &Deck) -> ChartParts {
    let mut parts = BTreeMap::new();
    for (slide_index, slide) in deck.slides.iter().enumerate() {
        for (shape_index, shape) in slide.shapes.iter().enumerate() {
            if let Shape::Chart(chart) = shape {
                if let Some(content) = crate::chart::write_chart(chart) {
                    let directory = format!("Object {}", parts.len() + 1);
                    parts.insert((slide_index, shape_index), ChartPart { directory, content });
                }
            }
        }
    }
    parts
}

fn draw_chart_xml(chart: &slides_core::ChartShape, part: &ChartPart) -> String {
    let geom = frame_geom(&chart.transform.frame);
    let href = esc(&part.directory);
    format!(
        r#"<draw:frame {geom}><draw:object xlink:href="./{href}" xlink:type="simple" xlink:show="embed" xlink:actuate="onLoad"/></draw:frame>"#
    )
}

/// Charts have a visible label when the source data cannot be written as ODF.
fn draw_chart_placeholder(chart: &slides_core::ChartShape, styles: &mut AutoStyles) -> String {
    let label = chart
        .title
        .as_deref()
        .map_or_else(|| "Chart".into(), |title| format!("Chart: {title}"));
    draw_text_box_xml(
        &TextBox {
            id: String::new(),
            frame: chart.transform.frame,
            paragraphs: vec![Paragraph {
                runs: vec![Run::new(label)],
                ..Paragraph::default()
            }],
        },
        styles,
    )
}

fn page_background_style(deck: &Deck) -> String {
    let properties = page_background_properties(deck.theme.background);
    format!(
        r#"<style:style style:name="PageBackground" style:family="drawing-page">{properties}</style:style>"#
    )
}

fn page_background_properties(color: Color) -> String {
    let background = color_hex(&color);
    format!(
        r#"<style:drawing-page-properties draw:fill="solid" draw:fill-color="{background}" presentation:background-visible="true"/>"#
    )
}

fn build_styles_xml(deck: &Deck) -> String {
    let (width, height) = slide_size_cm(deck);
    let orientation = if width >= height {
        "landscape"
    } else {
        "portrait"
    };
    let background_style = page_background_style(deck);
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <office:document-styles {ns} office:version=\"1.2\">\
         <office:styles><style:style style:name=\"Default-notes\" style:family=\"presentation\"><style:graphic-properties draw:stroke=\"none\" draw:fill=\"none\" draw:textarea-vertical-align=\"top\"/><style:text-properties fo:font-size=\"14pt\"/></style:style></office:styles>\
         <office:automatic-styles>{background_style}\
         <style:page-layout style:name=\"SlideLayout\"><style:page-layout-properties fo:page-width=\"{width:.4}cm\" fo:page-height=\"{height:.4}cm\" style:print-orientation=\"{orientation}\"/></style:page-layout>\
         <style:page-layout style:name=\"NotesLayout\"><style:page-layout-properties fo:page-width=\"21cm\" fo:page-height=\"29.7cm\" style:print-orientation=\"portrait\"/></style:page-layout>\
         </office:automatic-styles>\
         <office:master-styles><style:master-page style:name=\"Default\" style:page-layout-name=\"SlideLayout\" draw:style-name=\"PageBackground\">\
         <presentation:notes style:page-layout-name=\"NotesLayout\"><draw:frame presentation:class=\"notes\" presentation:placeholder=\"true\" presentation:style-name=\"Default-notes\" svg:x=\"2.1cm\" svg:y=\"12.2cm\" svg:width=\"16.8cm\" svg:height=\"14cm\"><draw:text-box/></draw:frame></presentation:notes>\
         </style:master-page></office:master-styles></office:document-styles>",
        ns = DOC_NAMESPACES,
    )
}

/// Builds `meta.xml` with fixed, deterministic generator and date fields.
fn build_meta_xml(deck: &Deck) -> String {
    let page_count = deck.slides.len();
    let image_count = deck
        .slides
        .iter()
        .flat_map(|slide| slide.shapes.iter())
        .filter(|shape| matches!(shape, Shape::Image(_)))
        .count();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <office:document-meta {ns} office:version=\"1.2\">\
         <office:meta>\
         <meta:generator>{gen}</meta:generator>\
         <meta:creation-date>{date}</meta:creation-date>\
         <dc:date>{date}</dc:date>\
         <meta:document-statistic meta:table-count=\"0\" meta:image-count=\"{image_count}\" \
         meta:object-count=\"0\" meta:page-count=\"{page_count}\"/>\
         </office:meta>\
         </office:document-meta>",
        ns = META_NAMESPACES,
        gen = GENERATOR,
        date = META_DATE,
    )
}

// ---------------------------------------------------------------------------
// META-INF/manifest.xml
// ---------------------------------------------------------------------------

/// Builds `META-INF/manifest.xml`, listing every file in the package.
fn build_manifest_xml(
    deck: &Deck,
    pictures: &BTreeMap<String, String>,
    charts: &ChartParts,
) -> String {
    let mut entries = String::new();
    entries.push_str(
        r#"<manifest:file-entry manifest:media-type="application/vnd.oasis.opendocument.presentation" manifest:version="1.2" manifest:full-path="/"/>"#,
    );
    entries.push_str(
        r#"<manifest:file-entry manifest:media-type="text/xml" manifest:full-path="content.xml"/>"#,
    );
    entries.push_str(
        r#"<manifest:file-entry manifest:media-type="text/xml" manifest:full-path="styles.xml"/>"#,
    );
    entries.push_str(
        r#"<manifest:file-entry manifest:media-type="text/xml" manifest:full-path="meta.xml"/>"#,
    );
    for (key, path) in pictures {
        let mime = deck
            .media
            .get(key)
            .map(|entry| entry.mime.as_str())
            .unwrap_or("");
        let mime = esc(mime);
        let path = esc(path);
        entries.push_str(&format!(
            r#"<manifest:file-entry manifest:media-type="{mime}" manifest:full-path="{path}"/>"#,
        ));
    }
    for chart in charts.values() {
        let path = esc(&chart.directory);
        entries.push_str(&format!(
            r#"<manifest:file-entry manifest:media-type="{CHART_MIMETYPE}" manifest:full-path="{path}/"/><manifest:file-entry manifest:media-type="text/xml" manifest:full-path="{path}/content.xml"/><manifest:file-entry manifest:media-type="text/xml" manifest:full-path="{path}/styles.xml"/>"#,
        ));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <manifest:manifest {ns} manifest:version=\"1.2\">{entries}</manifest:manifest>",
        ns = MANIFEST_NAMESPACES,
    )
}

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

/// Returns the slide size in centimeters, defaulting to 16:9 widescreen.
fn slide_size_cm(deck: &Deck) -> (f64, f64) {
    let size = deck
        .slide_size
        .clone()
        .unwrap_or_else(SlideSize::widescreen_16_9);
    (emu_to_cm(size.width_emu), emu_to_cm(size.height_emu))
}

/// Keep portable media keys and allocate deterministic local names for other
/// keys. The image href, ZIP part and manifest always use the same path.
fn picture_paths(deck: &Deck) -> BTreeMap<String, String> {
    let keys: BTreeSet<_> = deck
        .slides
        .iter()
        .flat_map(|slide| &slide.shapes)
        .filter_map(|shape| {
            let Shape::Image(image) = shape else {
                return None;
            };
            deck.media
                .get(&image.media_ref)
                .filter(|entry| supported_image_mime(&entry.mime))
                .map(|_| image.media_ref.as_str())
        })
        .collect();
    let mut paths = BTreeMap::new();
    for &key in &keys {
        if !key.is_empty()
            && key != "."
            && key != ".."
            && key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        {
            paths.insert(key.to_owned(), format!("Pictures/{key}"));
        }
    }
    let mut next = 0usize;
    for key in keys {
        if !paths.contains_key(key) {
            loop {
                next += 1;
                let extension = match deck.media.get(key).map(|entry| entry.mime.as_str()) {
                    Some("image/png") => "png",
                    Some("image/jpeg") => "jpg",
                    Some("image/gif") => "gif",
                    Some("image/webp") => "webp",
                    _ => unreachable!("picture keys contain supported media"),
                };
                let candidate = format!("image-{next}.{extension}");
                if !paths.contains_key(&candidate) {
                    paths.insert(key.to_owned(), format!("Pictures/{candidate}"));
                    break;
                }
            }
        }
    }
    paths
}

/// Formats a frame's position and size as `svg:x/y/width/height` attributes.
fn frame_geom(frame: &slides_core::Rect) -> String {
    format!(
        r#"svg:x="{x}cm" svg:y="{y}cm" svg:width="{w}cm" svg:height="{h}cm""#,
        x = cm(frame.x),
        y = cm(frame.y),
        w = cm(frame.width),
        h = cm(frame.height),
    )
}

/// Builds `draw:fill` attributes for an optional fill.
fn fill_attrs(fill: &Option<Fill>) -> String {
    match fill {
        Some(Fill::Solid(color)) => {
            format!(
                r#"draw:fill="solid" draw:fill-color="{}""#,
                color_hex(color)
            )
        }
        None => r#"draw:fill="none""#.to_string(),
    }
}

/// Builds `draw:stroke` attributes for an optional outline.
fn stroke_attrs(outline: Option<&Outline>) -> String {
    match outline {
        Some(outline) => format!(
            r#"draw:stroke="solid" svg:stroke-color="{}" svg:stroke-width="{:.4}cm""#,
            color_hex(&outline.color),
            emu_to_cm(outline.width_emu),
        ),
        None => r#"draw:stroke="none""#.to_string(),
    }
}

/// Converts EMU to centimeters.
fn emu_to_cm(emu: f64) -> f64 {
    emu / EMU_PER_CM
}

/// Formats an EMU length as a fixed-precision centimeter string.
fn cm(emu: f64) -> String {
    format!("{:.4}", emu_to_cm(emu))
}

/// Formats a color as an ODF `#RRGGBB` hex string (alpha is ignored).
fn color_hex(color: &Color) -> String {
    format!("#{:02X}{:02X}{:02X}", color.r, color.g, color.b)
}

/// Escapes XML special characters for use in text content or attribute values.
fn esc(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\u{9}'
            | '\u{a}'
            | '\u{d}'
            | '\u{20}'..='\u{d7ff}'
            | '\u{e000}'..='\u{fffd}'
            | '\u{10000}'..='\u{10ffff}' => out.push(ch),
            _ => out.push('\u{fffd}'),
        }
    }
    out
}
