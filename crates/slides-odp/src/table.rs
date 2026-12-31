use quick_xml::{events::BytesStart, events::Event, Reader};
use slides_core::{
    BorderEdge, CellAlign, DashStyle, Fill, ListStyle, Paragraph, ParagraphAlignment, Rect, Run,
    TableBorders, TableCell, TableRow, TableShape, Transform, MAX_TABLE_COLS, MAX_TABLE_ROWS,
};

use crate::error::{Error, Result};
use crate::load::{
    attr_by_local_name as attr, parse_color, parse_color_attr, parse_length, parse_length_attr,
    qname_str,
};
use crate::styles::Styles;
use crate::text::{parse_paragraphs, plain_text, run_style_bytes, tab_stop_bytes, TextContainer};

#[derive(Default)]
pub(crate) struct TableSimplifications {
    pub(crate) content: bool,
    pub(crate) paragraph_layout: bool,
}

pub(crate) fn parse_table(
    raw: &[u8],
    frame: Rect,
    styles: &Styles,
) -> Result<Option<(TableShape, TableSimplifications)>> {
    let mut reader = Reader::from_reader(raw);
    let mut stack = Vec::<String>::new();
    let mut table_depth = None;
    let mut columns = Vec::<Option<f64>>::new();
    let mut rows = Vec::<PendingRow>::new();
    let mut current_row = None::<PendingRow>;
    let mut cell_start = None::<(usize, usize)>;
    let mut simplified = TableSimplifications::default();
    let mut text_bytes = 0usize;

    loop {
        let start = reader.buffer_position() as usize;
        let event = reader.read_event()?;
        let (element, empty) = match event {
            Event::Start(ref e) => (e, false),
            Event::Empty(ref e) => (e, true),
            Event::End(_) => {
                match stack.pop().as_deref() {
                    Some("table-cell" | "covered-table-cell")
                        if cell_start.is_some_and(|(_, depth)| depth == stack.len()) =>
                    {
                        let (start, _) = cell_start.take().expect("active cell");
                        if let Some(row) = &mut current_row {
                            if !append_cell(
                                &raw[start..reader.buffer_position() as usize],
                                styles,
                                row,
                                &mut simplified,
                            )? {
                                return Ok(None);
                            }
                        }
                    }
                    Some("table-row")
                        if current_row
                            .as_ref()
                            .is_some_and(|row| row.depth == stack.len()) =>
                    {
                        let row = current_row.take().expect("active row");
                        if row.repeat > MAX_TABLE_ROWS.saturating_sub(rows.len()) {
                            return Ok(None);
                        }
                        text_bytes += row.text_bytes * row.repeat;
                        if text_bytes > MAX_TABLE_TEXT_BYTES {
                            return Ok(None);
                        }
                        rows.extend((0..row.repeat).map(|_| row.clone()));
                    }
                    Some("table") if table_depth == Some(stack.len()) => break,
                    _ => {}
                }
                continue;
            }
            Event::Eof => break,
            _ => continue,
        };
        let name = qname_str(element.name());
        let parent = stack.last().map(String::as_str);
        if name == "table" && stack.len() == 1 && !empty {
            table_depth = Some(stack.len());
            simplified.content |= [
                "use-banding-columns-styles",
                "use-banding-rows-styles",
                "use-first-column-styles",
                "use-first-row-styles",
                "use-last-column-styles",
                "use-last-row-styles",
            ]
            .into_iter()
            .any(|name| attr(element, name).as_deref() == Some("true"));
        } else if table_depth.is_some() && cell_start.is_none() {
            match name.as_str() {
                "table-column"
                    if matches!(
                        parent,
                        Some(
                            "table"
                                | "table-columns"
                                | "table-header-columns"
                                | "table-column-group"
                        )
                    ) =>
                {
                    let repeat = repeat(element, "number-columns-repeated");
                    if repeat > MAX_TABLE_COLS.saturating_sub(columns.len()) {
                        return Ok(None);
                    }
                    let width =
                        style_length(styles, "table-column", element, "column-width", |s| {
                            s.column.as_ref()
                        });
                    columns.resize(columns.len() + repeat, width);
                }
                "table-row" if !empty && current_row.is_none() => {
                    let repeat = repeat(element, "number-rows-repeated");
                    if repeat > MAX_TABLE_ROWS.saturating_sub(rows.len()) {
                        return Ok(None);
                    }
                    let height = style_length(styles, "table-row", element, "row-height", |s| {
                        s.row.as_ref()
                    });
                    current_row = Some(PendingRow {
                        cells: Vec::new(),
                        depth: stack.len(),
                        text_bytes: 0,
                        text_budget: (MAX_TABLE_TEXT_BYTES - text_bytes) / repeat,
                        height,
                        repeat,
                        cell_style: attr(element, "default-cell-style-name"),
                    });
                }
                "table-cell" | "covered-table-cell" if parent == Some("table-row") => {
                    if empty {
                        if let Some(row) = &mut current_row {
                            if !append_cell(
                                &raw[start..reader.buffer_position() as usize],
                                styles,
                                row,
                                &mut simplified,
                            )? {
                                return Ok(None);
                            }
                        }
                    } else {
                        cell_start = Some((start, stack.len()));
                    }
                }
                "table-header-rows" | "table-column-group" | "table-row-group" => {
                    simplified.content = true
                }
                _ => {}
            }
        }
        if !empty {
            stack.push(name);
        }
    }

    let count = rows
        .iter()
        .map(|row| row.cells.len())
        .max()
        .unwrap_or(0)
        .max(columns.len());
    if count == 0 || count > MAX_TABLE_COLS || rows.is_empty() {
        return Ok(None);
    }
    let row_default = frame.height / rows.len() as f64;
    let rows = rows
        .into_iter()
        .map(|mut row| {
            row.cells.resize_with(count, TableCell::default);
            TableRow {
                height: row.height.unwrap_or(row_default),
                cells: row.cells,
            }
        })
        .collect();
    columns.resize(count, None);
    let columns = columns
        .into_iter()
        .map(|width| width.unwrap_or(frame.width / count as f64))
        .collect();
    let result = TableShape::new(
        Transform {
            frame,
            rotation: 0.0,
        },
        rows,
        columns,
    )
    .ok()
    .map(|table| (table, simplified));
    Ok(result)
}

const MAX_TABLE_TEXT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone)]
struct PendingRow {
    cells: Vec<TableCell>,
    depth: usize,
    text_bytes: usize,
    text_budget: usize,
    height: Option<f64>,
    repeat: usize,
    cell_style: Option<String>,
}

fn repeat(element: &BytesStart<'_>, name: &str) -> usize {
    attr(element, name)
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1)
        .max(1)
}

fn style_length(
    styles: &Styles,
    family: &str,
    e: &BytesStart<'_>,
    attribute: &str,
    properties: impl Fn(&crate::styles::Style) -> Option<&BytesStart<'static>>,
) -> Option<f64> {
    styles
        .cascade(family, attr(e, "style-name").as_deref())
        .iter()
        .rev()
        .find_map(|s| properties(s).and_then(|props| parse_length_attr(props, attribute)))
        .filter(|value| *value > 0.0)
}

fn append_cell(
    raw: &[u8],
    styles: &Styles,
    row: &mut PendingRow,
    simplifications: &mut TableSimplifications,
) -> Result<bool> {
    if raw.len() > MAX_TABLE_TEXT_BYTES {
        return Ok(false);
    }
    let mut reader = Reader::from_reader(raw);
    let root = match reader.read_event()? {
        Event::Start(e) | Event::Empty(e) => e,
        _ => return Ok(false),
    };
    let copies = repeat(&root, "number-columns-repeated");
    if copies > MAX_TABLE_COLS.saturating_sub(row.cells.len()) {
        return Ok(false);
    }
    let simplified = &mut simplifications.content;
    *simplified |= attr(&root, "formula").is_some()
        || attr(&root, "number-columns-spanned").is_some()
        || attr(&root, "number-rows-spanned").is_some();
    let mut cell = TableCell::default();
    if qname_str(root.name()) == "covered-table-cell" {
        *simplified = true;
    } else {
        let mut borders = TableBorders::default();
        let name = attr(&root, "style-name");
        let style_name = name.as_deref().or(row.cell_style.as_deref());
        for style in styles.cascade("table-cell", style_name) {
            if let Some(properties) = &style.cell {
                if let Some(color) = parse_color_attr(properties, "background-color") {
                    cell.fill = Some(Fill::Solid(color));
                } else if attr(properties, "background-color").as_deref() == Some("transparent") {
                    cell.fill = None;
                }
            }
            if let Some(properties) = &style.graphic {
                match attr(properties, "fill").as_deref() {
                    Some("none") => cell.fill = None,
                    Some("solid") => {
                        cell.fill = parse_color_attr(properties, "fill-color").map(Fill::Solid);
                    }
                    Some(_) => *simplified = true,
                    None => {}
                }
            }
            for props in [&style.cell, &style.paragraph].into_iter().flatten() {
                if let Some(value) = attr(props, "border") {
                    let border = parse_border(&value, simplified);
                    borders = TableBorders {
                        top: border.clone(),
                        bottom: border.clone(),
                        left: border.clone(),
                        right: border,
                    };
                }
                for (name, edge) in [
                    ("border-left", &mut borders.left),
                    ("border-right", &mut borders.right),
                    ("border-top", &mut borders.top),
                    ("border-bottom", &mut borders.bottom),
                ] {
                    if let Some(value) = attr(props, name) {
                        *edge = parse_border(&value, simplified);
                    }
                }
            }
            if let Some(align) = style
                .paragraph
                .as_ref()
                .and_then(|props| attr(props, "text-align"))
            {
                match align.as_str() {
                    "left" | "start" => cell.align = CellAlign::Left,
                    "center" => cell.align = CellAlign::Center,
                    "right" | "end" => cell.align = CellAlign::Right,
                    _ => *simplified = true,
                }
            }
        }
        if borders != TableBorders::default() {
            cell.borders = Some(borders);
        }
        let alignment = match cell.align {
            CellAlign::Left => ParagraphAlignment::Left,
            CellAlign::Center => ParagraphAlignment::Center,
            CellAlign::Right => ParagraphAlignment::Right,
        };
        let paragraphs = match parse_paragraphs(
            raw,
            styles,
            TextContainer::Cell {
                style_name,
                alignment,
                simplified,
                simplified_layout: &mut simplifications.paragraph_layout,
                byte_budget: row.text_budget.saturating_sub(row.text_bytes) / copies,
            },
        ) {
            Ok(paragraphs) => paragraphs,
            Err(Error::UnsupportedFormat(_)) => return Ok(false),
            Err(error) => return Err(error),
        };
        if let Some(first) = paragraphs.first() {
            cell.align = match first.style.alignment {
                ParagraphAlignment::Left => CellAlign::Left,
                ParagraphAlignment::Center => CellAlign::Center,
                ParagraphAlignment::Right => CellAlign::Right,
            };
            if paragraphs.len() > 1
                || first.list_style != ListStyle::None
                || first.style.heading.is_some()
                || first.style.line_spacing.is_some()
                || first.style.space_before.is_some()
                || first.style.space_after.is_some()
                || first.style.default_tab_size.is_some()
                || first.style.tab_stops.is_some()
                || first.runs.iter().any(is_styled)
            {
                cell.set_rich_text(paragraphs);
            } else {
                cell.text = plain_text(&paragraphs);
            }
        } else {
            cell.text = attr(&root, "string-value").unwrap_or_default();
        }
    }
    row.text_bytes = row
        .text_bytes
        .saturating_add(cell_text_bytes(&cell).saturating_mul(copies));
    if row.text_bytes > row.text_budget {
        return Ok(false);
    }
    row.cells.extend((0..copies).map(|_| cell.clone()));
    Ok(true)
}

fn is_styled(run: &Run) -> bool {
    run.bold
        || run.italic
        || run.underline
        || run.strikethrough
        || run.vertical_align != slides_core::VerticalAlign::Baseline
        || run.font_family.is_some()
        || run.color.is_some()
        || run.font_size.is_some()
        || run.link.is_some()
}

// Count the rich representation and its plain fallback before cloning repeated cells.
fn cell_text_bytes(cell: &TableCell) -> usize {
    let paragraphs = cell.rich_paragraphs().unwrap_or_default();
    cell.text.len()
        + std::mem::size_of_val(paragraphs)
        + paragraphs
            .iter()
            .map(|p| tab_stop_bytes(&p.style))
            .sum::<usize>()
        + paragraphs
            .iter()
            .flat_map(|paragraph: &Paragraph| &paragraph.runs)
            .map(|run| run.text.len() + run_style_bytes(run))
            .sum::<usize>()
}

fn parse_border(value: &str, simplified: &mut bool) -> Option<BorderEdge> {
    if value == "none" {
        return None;
    }
    let mut width = None;
    let mut color = None;
    let mut dash = None;
    for part in value.split_ascii_whitespace() {
        match part {
            "solid" => dash = Some(DashStyle::Solid),
            "dashed" => dash = Some(DashStyle::Dash),
            "dotted" => dash = Some(DashStyle::Dot),
            "double" | "groove" | "ridge" | "inset" | "outset" => {
                *simplified = true;
                dash = Some(DashStyle::Solid);
            }
            _ if parse_color(part).is_some() => color = parse_color(part),
            _ => width = parse_length(part),
        }
    }
    let border = width
        .zip(color)
        .zip(dash)
        .map(|((width_emu, color), dash)| BorderEdge {
            width_emu,
            color,
            dash,
        });
    *simplified |= border.is_none();
    border
}
