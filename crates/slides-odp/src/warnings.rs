use slides_core::{DashStyle, Deck, Geometry, Paragraph, ParagraphSpacing, Shape};

use crate::styles::MAX_TABLE_TAB_STOPS;

/// A fidelity limitation identified during ODP import or export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversionWarning {
    /// The affected slide, when the limitation applies to one slide.
    pub slide_id: Option<String>,
    /// A description suitable for showing to the user.
    pub message: String,
}

impl ConversionWarning {
    pub(crate) fn on_slide(id: &str, message: impl Into<String>) -> Self {
        Self {
            slide_id: Some(id.to_owned()),
            message: message.into(),
        }
    }
}

/// Lists model features that the ODP writer will simplify or omit.
pub fn export_warnings(deck: &Deck) -> Vec<ConversionWarning> {
    let mut warnings = Vec::new();
    if deck.master != slides_core::Master::default() || !deck.layouts.is_empty() {
        warnings.push(document_warning(
            "Master artwork and reusable layouts are replaced by the default ODP master.",
        ));
    }
    if !deck.sections.is_empty() {
        warnings.push(document_warning(
            "Slide sections are omitted from ODP export.",
        ));
    }
    if !deck.comments.is_empty() {
        warnings.push(document_warning("Comments are omitted from ODP export."));
    }
    for slide in &deck.slides {
        let start = warnings.len();
        let mut warn = |message| {
            let warning = ConversionWarning::on_slide(&slide.id, message);
            if !warnings[start..].contains(&warning) {
                warnings.push(warning);
            }
        };
        if slide.transition.is_some()
            || slide.animation.is_some()
            || slide.rehearsed_duration_ms.is_some()
        {
            warn("Animations, transitions and rehearsed timings are omitted from ODP export.");
        }
        let mut paragraphs = slide.rich_notes.iter().flatten().collect::<Vec<_>>();
        for shape in &slide.shapes {
            match shape {
                Shape::Chart(chart) if !crate::chart::can_write_chart(chart) => {
                    warn("An unsupported chart is exported as a labeled placeholder.");
                }
                Shape::Passthrough(_) => warn("An unsupported object is omitted from ODP export."),
                Shape::Image(image) => {
                    if image.crop.is_some() || image.transform.rotation != 0.0 {
                        warn("Image crop and rotation are omitted from ODP export.");
                    }
                    match deck.media.get(&image.media_ref) {
                        None => warn("An image is missing its embedded media."),
                        Some(entry) if !supported_image_mime(&entry.mime) => {
                            warn("An image in an unsupported format is omitted from ODP export.");
                        }
                        Some(_) => (),
                    }
                }
                Shape::Geometric(shape)
                    if shape.style.shadow.is_some()
                        || shape.transform.rotation != 0.0
                        || !matches!(
                            shape.geometry,
                            Geometry::Rectangle | Geometry::Ellipse | Geometry::Line
                        ) =>
                {
                    warn("A shape's geometry, shadow or rotation is simplified in ODP export.");
                }
                Shape::Geometric(shape)
                    if shape
                        .style
                        .outline
                        .as_ref()
                        .is_some_and(|outline| outline.dash != DashStyle::Solid) =>
                {
                    warn("A shape's dashed outline is exported as a solid line.");
                }
                Shape::Table(table) => {
                    let cell_paragraphs = table
                        .rows
                        .iter()
                        .flat_map(|row| &row.cells)
                        .filter_map(|cell| cell.rich_paragraphs())
                        .flatten();
                    for paragraph in cell_paragraphs {
                        let style = &paragraph.style;
                        if [style.space_before, style.space_after]
                            .into_iter()
                            .any(|space| matches!(space, Some(ParagraphSpacing::Percent(_))))
                        {
                            warn("Line-relative spacing before or after a table paragraph is stored as a fixed ODP margin for other readers.");
                        }
                        if style.line_spacing == Some(ParagraphSpacing::Percent(0))
                            || style.default_tab_size == Some(0)
                            || style.tab_stops.as_ref().is_some_and(|stops| {
                                stops.len() > MAX_TABLE_TAB_STOPS
                                    || stops.iter().any(|stop| stop.position < 0)
                            })
                        {
                            warn("Out-of-range line spacing or tab settings in a table paragraph are omitted from ODP export.");
                        }
                        paragraphs.push(paragraph);
                    }
                    if table.header_row || table.transform.rotation != 0.0 {
                        warn("Table headers and rotation are simplified in ODP export.");
                    }
                    let border_sets =
                        std::iter::once(&table.default_borders).chain(table.rows.iter().flat_map(
                            |row| row.cells.iter().filter_map(|cell| cell.borders.as_ref()),
                        ));
                    if border_sets
                        .flat_map(|borders| {
                            [&borders.top, &borders.bottom, &borders.left, &borders.right]
                        })
                        .flatten()
                        .any(|edge| edge.dash == DashStyle::DashDot)
                    {
                        warn("A table's dash-dot border is exported as a dashed line.");
                    }
                }
                Shape::TextBox(shape) => paragraphs.extend(&shape.paragraphs),
                _ => {}
            }
        }
        if paragraphs
            .iter()
            .any(|paragraph| has_unrepresented_paragraph_format(paragraph))
        {
            warn("Nested indentation, quotes and code styling are simplified in ODP export.");
        }
        if paragraphs
            .iter()
            .flat_map(|paragraph| &paragraph.runs)
            .filter_map(|run| run.link.as_ref())
            .any(|link| document_link(link.url.clone()).is_none())
        {
            warn("A hyperlink with an unsupported destination is omitted from ODP export.");
        }
    }
    warnings
}

fn has_unrepresented_paragraph_format(paragraph: &Paragraph) -> bool {
    paragraph.style.indent_level != 0
        || paragraph.style.blockquote
        || paragraph.style.code_block
        || paragraph.style.code_step_ranges.is_some()
        || paragraph.runs.iter().any(|run| run.code)
}

fn document_warning(message: &str) -> ConversionWarning {
    ConversionWarning {
        slide_id: None,
        message: message.into(),
    }
}

pub(crate) fn supported_image_mime(mime: &str) -> bool {
    matches!(
        mime,
        "image/png" | "image/jpeg" | "image/gif" | "image/webp"
    )
}

/// Only inert document links are carried into the editor. Navigation is an
/// explicit user action handled by the application.
pub(crate) fn document_link(url: String) -> Option<slides_core::Link> {
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    if trimmed.starts_with('#')
        || ["https:", "http:", "mailto:", "tel:"]
            .iter()
            .any(|prefix| lower.starts_with(prefix))
    {
        slides_core::Link::new(url).ok()
    } else {
        None
    }
}
