use quick_xml::{events::BytesStart, events::Event, Reader};
use slides_core::{
    HeadingLevel, ListStyle, Paragraph, ParagraphAlignment, ParagraphSpacing, ParagraphStyle, Run,
    TabStop, VerticalAlign,
};

use crate::error::{Error, Result};
use crate::load::{
    attr_by_local_name as attr, parse_color_attr, parse_length, parse_length_attr, qname_str,
    EMU_PER_POINT,
};
use crate::styles::{Style, Styles};

pub(crate) enum TextContainer<'a> {
    Frame,
    Direct,
    Cell {
        style_name: Option<&'a str>,
        alignment: ParagraphAlignment,
        simplified: &'a mut bool,
        simplified_layout: &'a mut bool,
        byte_budget: usize,
    },
    Notes,
}

pub(crate) fn parse_paragraphs(
    raw: &[u8],
    styles: &Styles,
    mut container: TextContainer<'_>,
) -> Result<Vec<Paragraph>> {
    let mut reader = Reader::from_reader(raw);
    let mut stack = Vec::<String>::new();
    let mut box_depth = matches!(
        container,
        TextContainer::Direct | TextContainer::Cell { .. }
    )
    .then_some(1);
    let mut notes_frame = None;
    let mut frame_text_style = Run::default();
    let mut paragraph: Option<ParagraphState> = None;
    let mut runs = Vec::<(usize, Run)>::new();
    let mut list_styles = Vec::<(usize, Option<String>)>::new();
    let mut paragraphs = Vec::new();
    let mut expansion_budget: usize = 4 * 1024 * 1024;
    let mut cell_budget = match &container {
        TextContainer::Cell { byte_budget, .. } => Some(*byte_budget),
        _ => None,
    };

    loop {
        let event = reader.read_event()?;
        let (element, empty) = match event {
            Event::Start(ref e) => (e, false),
            Event::Empty(ref e) => (e, true),
            Event::Text(text) => {
                if let Some(state) = &mut paragraph {
                    if let Some((_, run)) = runs.last() {
                        state.text(run, &text.unescape()?)?;
                    }
                }
                continue;
            }
            Event::CData(text) => {
                if let Some(state) = &mut paragraph {
                    if let Some((_, run)) = runs.last() {
                        let decoded =
                            std::str::from_utf8(&text).map_err(|e| Error::Xml(e.to_string()))?;
                        state.text(run, decoded)?;
                    }
                }
                continue;
            }
            Event::End(_) => {
                stack.pop();
                let depth = stack.len();
                if paragraph.as_ref().is_some_and(|p| p.depth == depth) {
                    let state = paragraph.take().expect("active paragraph");
                    cell_budget = state.cell_budget;
                    paragraphs.push(state.paragraph);
                }
                if runs.last().is_some_and(|(level, _)| *level == depth) {
                    runs.pop();
                }
                if list_styles.last().is_some_and(|(level, _)| *level == depth) {
                    list_styles.pop();
                }
                if box_depth == Some(depth + 1) {
                    box_depth = None;
                }
                if notes_frame == Some(depth) {
                    notes_frame = None;
                }
                continue;
            }
            Event::Eof => break,
            _ => continue,
        };
        let name = qname_str(element.name());
        let depth = stack.len();
        if cell_budget.is_some() && depth > 64 {
            return Err(cell_text_limit());
        }
        if depth == 0 && !matches!(container, TextContainer::Notes) {
            if let TextContainer::Cell { style_name, .. } = &container {
                apply_style(&mut frame_text_style, styles, "table-cell", *style_name);
            } else {
                frame_text_style = shape_text_style(element, styles);
            }
        }
        if matches!(container, TextContainer::Notes)
            && name == "frame"
            && depth == 1
            && attr(element, "class").as_deref() == Some("notes")
            && attr(element, "placeholder").as_deref() != Some("true")
            && !empty
        {
            notes_frame = Some(depth);
            frame_text_style = shape_text_style(element, styles);
        }
        if name == "text-box"
            && !empty
            && (matches!(container, TextContainer::Frame) && depth == 1
                || notes_frame.is_some_and(|frame_depth| frame_depth + 1 == depth))
        {
            box_depth = Some(depth + 1);
        }
        if let Some(state) = &mut paragraph {
            let base = &runs.last().expect("active run").1;
            match name.as_str() {
                "span" | "a" if !empty => {
                    let mut run = base.clone();
                    if let Some(style_name) = attr(element, "style-name") {
                        apply_style(&mut run, styles, "text", Some(&style_name));
                    }
                    if name == "a" {
                        run.link = attr(element, "href").and_then(crate::warnings::document_link);
                        if let TextContainer::Cell { simplified, .. } = &mut container {
                            **simplified |= run.link.is_none();
                        }
                    }
                    consume_cell_budget(&mut state.cell_budget, run_style_bytes(&run))?;
                    runs.push((depth, run));
                }
                "s" => {
                    let count = attr(element, "c")
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(1);
                    expansion_budget = expansion_budget.checked_sub(count).ok_or_else(|| {
                        Error::UnsupportedFormat("ODP text has too much expanded whitespace".into())
                    })?;
                    state.literal(base, &" ".repeat(count))?;
                }
                "tab" => state.literal(base, "\t")?,
                "line-break" => state.literal(base, "\n")?,
                "span" | "a" => {}
                _ => {
                    if let TextContainer::Cell { simplified, .. } = &mut container {
                        **simplified = true;
                    }
                }
            }
        } else if let Some(body_depth) = box_depth {
            let body_child = depth == body_depth
                || matches!(
                    stack.last().map(String::as_str),
                    Some("list-item" | "list-header")
                );
            if depth >= body_depth && body_child && name == "list" && !empty {
                let style = attr(element, "style-name")
                    .or_else(|| list_styles.last().and_then(|(_, style)| style.clone()));
                list_styles.push((depth, style));
            }
            if depth >= body_depth && body_child && matches!(name.as_str(), "p" | "h") {
                let mut value = Paragraph::default();
                if let TextContainer::Cell { alignment, .. } = &container {
                    value.style.alignment = *alignment;
                }
                if let Some((_, style)) = list_styles.last() {
                    let level = list_styles.len();
                    value.list_style = style
                        .as_ref()
                        .and_then(|name| styles.list_levels.get(name))
                        .and_then(|levels| levels.get(&level).or_else(|| levels.get(&1)))
                        .copied()
                        .unwrap_or(ListStyle::Unordered);
                    value.style.indent_level = level.saturating_sub(1) as u32;
                }
                let paragraph_styles =
                    styles.cascade("paragraph", attr(element, "style-name").as_deref());
                if let TextContainer::Cell {
                    style_name,
                    simplified_layout,
                    ..
                } = &mut container
                {
                    let default_paragraph = styles.default_style("paragraph");
                    let cell_styles = styles.cascade("table-cell", *style_name);
                    let ordered = default_paragraph.into_iter().chain(cell_styles).chain(
                        paragraph_styles.iter().copied().filter(|style| {
                            !default_paragraph.is_some_and(|base| std::ptr::eq(*style, base))
                        }),
                    );
                    for style in ordered {
                        apply_paragraph_layout(&mut value.style, style, simplified_layout);
                    }
                }
                let mut alignments = paragraph_styles
                    .iter()
                    .filter_map(|style| {
                        style
                            .paragraph
                            .as_ref()
                            .and_then(|props| attr(props, "text-align"))
                    })
                    .peekable();
                let direct_alignment = if matches!(container, TextContainer::Cell { .. })
                    && alignments.peek().is_none()
                {
                    attr(element, "text-align")
                } else {
                    None
                };
                for alignment in alignments.chain(direct_alignment) {
                    value.style.alignment = match alignment.as_str() {
                        "center" => ParagraphAlignment::Center,
                        "right" | "end" => ParagraphAlignment::Right,
                        "left" | "start" => ParagraphAlignment::Left,
                        _ => {
                            if let TextContainer::Cell { simplified, .. } = &mut container {
                                **simplified = true;
                            }
                            value.style.alignment
                        }
                    };
                }
                if name == "h" {
                    value.style.heading = Some(heading(attr(element, "outline-level")));
                }
                consume_cell_budget(
                    &mut cell_budget,
                    std::mem::size_of::<Paragraph>() + 1 + tab_stop_bytes(&value.style),
                )?;
                if empty {
                    paragraphs.push(value);
                } else {
                    let mut base = frame_text_style.clone();
                    let name = attr(element, "style-name");
                    if name.is_some() || matches!(container, TextContainer::Cell { .. }) {
                        apply_style(&mut base, styles, "paragraph", name.as_deref());
                    }
                    runs.push((depth, base));
                    paragraph = Some(ParagraphState {
                        depth,
                        paragraph: value,
                        pending_space: None,
                        cell_budget,
                    });
                }
            }
        }
        if !empty {
            stack.push(name);
        }
    }
    Ok(paragraphs)
}

fn apply_paragraph_layout(value: &mut ParagraphStyle, style: &Style, simplified: &mut bool) {
    if let Some(props) = &style.paragraph {
        if let Some(height) = attr(props, "line-height") {
            if height == "normal" {
                value.line_spacing = None;
            } else {
                value.line_spacing = parse_spacing(&height, true);
                *simplified |= value.line_spacing.is_none();
            }
        }
        *simplified |= attr(props, "line-height-at-least").is_some()
            || attr(props, "line-spacing").is_some_and(|value| parse_length(&value) != Some(0.0));
        if let Some(margin) = attr(props, "margin") {
            let spacing = parse_spacing(&margin, false);
            value.space_before = spacing;
            value.space_after = spacing;
            *simplified |= spacing.is_none();
        }
        if let Some(margin) = &style.layout.margin_top {
            value.space_before = import_margin_spacing(margin, style.layout.before_percent);
            *simplified |= value.space_before.is_none();
        }
        if let Some(margin) = &style.layout.margin_bottom {
            value.space_after = import_margin_spacing(margin, style.layout.after_percent);
            *simplified |= value.space_after.is_none();
        }
        if let Some(distance) = &style.layout.tab_distance {
            value.default_tab_size = parse_length(distance)
                .and_then(rounded_u32)
                .filter(|distance| *distance > 0);
            *simplified |= value.default_tab_size.is_none();
        }
    }
    if let Some(stops) = &style.tab_stops {
        value.tab_stops = Some(stops.clone());
        *simplified |= style.simplified_tabs;
    }
}

fn import_margin_spacing(margin: &str, relative: Option<(u32, u32)>) -> Option<ParagraphSpacing> {
    if let Some((percent, points)) = relative {
        // Only restore our percentage for the original margin or its exact
        // Impress representation, rounded to hundredths of a millimeter.
        let emitted = f64::from(points) * EMU_PER_POINT / 100.0;
        let impress = (emitted / 360.0).round() * 360.0;
        let actual = parse_length(margin)?.round();
        if actual == emitted || actual == impress {
            return Some(ParagraphSpacing::Percent(percent));
        }
    }
    parse_spacing(margin, false)
}

fn parse_spacing(value: &str, allow_percent: bool) -> Option<ParagraphSpacing> {
    if let Some(percent) = value.trim().strip_suffix('%') {
        return allow_percent
            .then(|| rounded_u32(percent.trim().parse::<f64>().ok()? * 1000.0))
            .flatten()
            .filter(|percent| *percent > 0)
            .map(ParagraphSpacing::Percent);
    }
    parse_length(value)
        .and_then(|emu| rounded_u32(emu * 100.0 / EMU_PER_POINT))
        .map(ParagraphSpacing::Points)
}

fn rounded_u32(number: f64) -> Option<u32> {
    let rounded = number.round();
    (0.0..=u32::MAX as f64)
        .contains(&rounded)
        .then_some(rounded as u32)
}

pub(crate) fn tab_stop_bytes(style: &ParagraphStyle) -> usize {
    style
        .tab_stops
        .as_deref()
        .map_or(0, std::mem::size_of_val::<[TabStop]>)
}

fn heading(raw: Option<String>) -> HeadingLevel {
    match raw.as_deref() {
        Some("2") => HeadingLevel::H2,
        Some("3") => HeadingLevel::H3,
        Some("4") => HeadingLevel::H4,
        Some("5") => HeadingLevel::H5,
        Some("6") => HeadingLevel::H6,
        _ => HeadingLevel::H1,
    }
}

fn shape_text_style(element: &BytesStart<'_>, styles: &Styles) -> Run {
    let mut base = Run::default();
    if let Some(name) = attr(element, "style-name") {
        apply_style(&mut base, styles, "graphic", Some(&name));
        apply_style(&mut base, styles, "presentation", Some(&name));
    }
    apply_style(
        &mut base,
        styles,
        "paragraph",
        attr(element, "text-style-name").as_deref(),
    );
    base
}

fn apply_style(run: &mut Run, styles: &Styles, family: &str, name: Option<&str>) {
    for style in styles.cascade(family, name) {
        let Some(properties) = &style.text else {
            continue;
        };
        if let Some(weight) = attr(properties, "font-weight") {
            run.bold = weight == "bold" || weight.parse::<u16>().is_ok_and(|weight| weight >= 600);
        }
        if let Some(slant) = attr(properties, "font-style") {
            run.italic = matches!(slant.as_str(), "italic" | "oblique");
        }
        if let Some(underline) = attr(properties, "text-underline-style") {
            run.underline = underline != "none";
        }
        if let Some(strike) = attr(properties, "text-line-through-style") {
            run.strikethrough = strike != "none";
        }
        if let Some(position) = attr(properties, "text-position") {
            let first = position.split_ascii_whitespace().next().unwrap_or("");
            run.vertical_align = match first {
                "super" => VerticalAlign::Superscript,
                "sub" => VerticalAlign::Subscript,
                percent => match percent.trim_end_matches('%').parse::<f64>() {
                    Ok(value) if value > 0.0 => VerticalAlign::Superscript,
                    Ok(value) if value < 0.0 => VerticalAlign::Subscript,
                    _ => VerticalAlign::Baseline,
                },
            };
        }
        if let Some(name) = attr(properties, "font-name") {
            run.font_family = Some(styles.font_faces.get(&name).cloned().unwrap_or(name));
        } else if let Some(family) = attr(properties, "font-family") {
            run.font_family = Some(family.trim_matches(['\'', '"']).to_owned());
        }
        if attr(properties, "use-window-font-color").as_deref() == Some("true") {
            run.color = None;
        }
        if let Some(color) = parse_color_attr(properties, "color") {
            run.color = Some(color);
        }
        if let Some(size) = parse_length_attr(properties, "font-size").filter(|size| *size > 0.0) {
            run.font_size = Some(size);
        } else if let Some(percent) = attr(properties, "font-size")
            .and_then(|v| v.strip_suffix('%').and_then(|v| v.parse::<f64>().ok()))
            .filter(|value| value.is_finite() && *value > 0.0)
        {
            run.font_size = run
                .font_size
                .map(|size| size * (percent / 100.0))
                .filter(|n| n.is_finite());
        }
    }
}

struct ParagraphState {
    depth: usize,
    paragraph: Paragraph,
    pending_space: Option<Run>,
    cell_budget: Option<usize>,
}

impl ParagraphState {
    fn text(&mut self, run: &Run, text: &str) -> Result<()> {
        // Normal XML whitespace collapses across span boundaries. Explicit
        // text:s, text:tab and text:line-break elements remain literal.
        for value in text.split_inclusive([' ', '\n', '\r', '\t']) {
            let visible = value.trim_end_matches([' ', '\n', '\r', '\t']);
            if !visible.is_empty() {
                self.literal(run, visible)?;
            }
            if visible.len() != value.len() && !self.paragraph.runs.is_empty() {
                self.pending_space.get_or_insert_with(|| run.clone());
            }
        }
        Ok(())
    }

    fn literal(&mut self, run: &Run, text: &str) -> Result<()> {
        if let Some(space) = self.pending_space.take() {
            self.append(&space, " ")?;
        }
        self.append(run, text)
    }

    fn append(&mut self, run: &Run, text: &str) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        consume_cell_budget(&mut self.cell_budget, text.len().saturating_mul(2))?;
        if let Some(previous) = self.paragraph.runs.last_mut() {
            let previous_text = std::mem::take(&mut previous.text);
            let matches = previous == run;
            previous.text = previous_text;
            if matches {
                previous.text.push_str(text);
                return Ok(());
            }
        }
        consume_cell_budget(&mut self.cell_budget, run_style_bytes(run))?;
        let mut run = run.clone();
        run.text.push_str(text);
        self.paragraph.runs.push(run);
        Ok(())
    }
}

pub(crate) fn run_style_bytes(run: &Run) -> usize {
    std::mem::size_of::<Run>()
        + run.font_family.as_ref().map_or(0, String::len)
        + run.link.as_ref().map_or(0, |link| link.url.len())
}

fn consume_cell_budget(budget: &mut Option<usize>, amount: usize) -> Result<()> {
    if let Some(remaining) = budget {
        *remaining = remaining.checked_sub(amount).ok_or_else(cell_text_limit)?;
    }
    Ok(())
}

fn cell_text_limit() -> Error {
    Error::UnsupportedFormat("ODP table cell exceeds the supported text limits".into())
}

pub(crate) fn plain_text(paragraphs: &[Paragraph]) -> String {
    paragraphs
        .iter()
        .map(|p| {
            p.runs
                .iter()
                .map(|run| run.text.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}
