//! Editable ODF bar and column charts with one embedded category series.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use quick_xml::{events::BytesStart, events::Event, Reader};
use slides_core::{CategorySeries, ChartData, ChartShape, ChartType, Transform, MAX_CHART_POINTS};

use crate::load::attr_by_local_name as attr;
use crate::save::text_content;
use crate::styles::Styles;
use crate::text::{parse_paragraphs, plain_text, TextContainer};

const MAX_TABLE_CELLS: usize = (MAX_CHART_POINTS + 1) * 4;
const MAX_CHART_TEXT: usize = 2 * 1024 * 1024;
const BAR_CLASS: &str = "chart:bar";
const CHART_NAMESPACES: &str = concat!(
    "xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" ",
    "xmlns:style=\"urn:oasis:names:tc:opendocument:xmlns:style:1.0\" ",
    "xmlns:chart=\"urn:oasis:names:tc:opendocument:xmlns:chart:1.0\" ",
    "xmlns:table=\"urn:oasis:names:tc:opendocument:xmlns:table:1.0\" ",
    "xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\" ",
    "xmlns:svg=\"urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0\" ",
    "xmlns:xlink=\"http://www.w3.org/1999/xlink\"",
);

pub(crate) fn can_write_chart(chart: &ChartShape) -> bool {
    let ChartData::Category { categories, series } = &chart.data else {
        return false;
    };
    let [series] = series.as_slice() else {
        return false;
    };
    let frame = chart.transform.frame;
    matches!(chart.chart_type, ChartType::Bar | ChartType::Column)
        && chart.transform.rotation == 0.0
        && [frame.x, frame.y, frame.width, frame.height]
            .into_iter()
            .all(f64::is_finite)
        && frame.width > 0.0
        && frame.height > 0.0
        && (1..=MAX_CHART_POINTS).contains(&categories.len())
        && series.values.len() == categories.len()
        && series.values.iter().all(|value| value.is_finite())
        && categories
            .iter()
            .chain(std::iter::once(&series.name))
            .chain(chart.title.iter())
            .try_fold(MAX_CHART_TEXT, |budget, label| {
                budget.checked_sub(label.len())
            })
            .is_some()
}

pub(crate) fn write_chart(chart: &ChartShape) -> Option<String> {
    if !can_write_chart(chart) {
        return None;
    }
    let ChartData::Category { categories, series } = &chart.data else {
        return None;
    };
    let series = &series[0];
    let width = chart.transform.frame.width / 360_000.0;
    let height = chart.transform.frame.height / 360_000.0;
    let horizontal = chart.chart_type == ChartType::Bar;
    let title = chart.title.as_ref().map_or_else(String::new, |title| {
        format!(
            "<chart:title><text:p>{}</text:p></chart:title>",
            text_content(title)
        )
    });
    let count = categories.len();
    let last = count + 1;
    let name = text_content(&series.name);
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-content {CHART_NAMESPACES} office:version="1.2">
<office:automatic-styles>
<style:style style:name="ChartType" style:family="chart"><style:chart-properties chart:vertical="{horizontal}"/></style:style>
<style:style style:name="ChartPlot" style:family="chart"><style:chart-properties chart:auto-position="true" chart:auto-size="true"/></style:style>
<style:style style:name="ChartAxis" style:family="chart"><style:chart-properties chart:display-label="true"/></style:style>
</office:automatic-styles>
<office:body><office:chart>
<chart:chart chart:class="{BAR_CLASS}" chart:style-name="ChartType" svg:width="{width:.4}cm" svg:height="{height:.4}cm" xlink:href="." xlink:type="simple">
{title}
<chart:plot-area chart:style-name="ChartPlot" chart:data-source-has-labels="both">
<chart:axis chart:dimension="x" chart:name="primary-x" chart:style-name="ChartAxis"><chart:categories table:cell-range-address="local-table.$A$2:.$A${last}"/></chart:axis>
<chart:axis chart:dimension="y" chart:name="primary-y" chart:style-name="ChartAxis"/>
<chart:series chart:class="{BAR_CLASS}" chart:attached-axis="primary-y" chart:values-cell-range-address="local-table.$B$2:.$B${last}" chart:label-cell-address="local-table.$B$1"><chart:data-point chart:repeated="{count}"/></chart:series>
</chart:plot-area>
<table:table table:name="local-table">
<table:table-header-columns><table:table-column/></table:table-header-columns>
<table:table-columns><table:table-column/></table:table-columns>
<table:table-header-rows><table:table-row><table:table-cell/><table:table-cell office:value-type="string"><text:p>{name}</text:p></table:table-cell></table:table-row></table:table-header-rows>
<table:table-rows>"#,
    );
    for (category, value) in categories.iter().zip(&series.values) {
        let category = text_content(category);
        write!(
            xml,
            r#"<table:table-row><table:table-cell office:value-type="string"><text:p>{category}</text:p></table:table-cell><table:table-cell office:value-type="float" office:value="{value}"/></table:table-row>"#,
        )
        .expect("writing to String cannot fail");
    }
    xml.push_str("</table:table-rows></table:table></chart:chart></office:chart></office:body></office:document-content>");
    Some(xml)
}

#[derive(Default)]
struct ChartStyle {
    horizontal: Option<bool>,
    unsupported: bool,
}

impl ChartStyle {
    fn add_properties(&mut self, element: &BytesStart<'_>) {
        let enabled = |name| matches!(attr(element, name).as_deref(), Some("true" | "1"));
        self.unsupported |= ["stacked", "percentage", "three-dimensional", "connect-bars"]
            .into_iter()
            .any(enabled);
        self.horizontal =
            attr(element, "vertical").map(|value| matches!(value.as_str(), "true" | "1"));
    }
}

#[derive(Default)]
struct EmbeddedChart {
    title: Option<String>,
    categories: Option<String>,
    series: Option<Series>,
    table: Option<LocalTable>,
}

struct Series {
    values: String,
    label: Option<String>,
}

pub(crate) fn read_chart(xml: &str, transform: Transform) -> Option<ChartShape> {
    let mut reader = Reader::from_str(xml);
    let mut styles = BTreeMap::<Option<String>, ChartStyle>::new();
    let mut style_key = None;
    let mut style_names = Vec::new();
    let mut embedded = EmbeddedChart::default();
    let mut depth = 0usize;
    let mut chart_depth = None;
    let mut in_chart_body = false;
    let mut text_budget = MAX_CHART_TEXT;

    loop {
        let start = reader.buffer_position() as usize;
        let (element, empty) = match reader.read_event().ok()? {
            Event::Start(element) => (element, false),
            Event::Empty(element) => (element, true),
            Event::End(element) => {
                depth = depth.saturating_sub(1);
                match element.name().as_ref() {
                    b"style:style" | b"style:default-style" => style_key = None,
                    b"chart:chart" => chart_depth = None,
                    b"office:chart" => in_chart_body = false,
                    _ => {}
                }
                continue;
            }
            Event::DocType(_) => return None,
            Event::Eof => break,
            _ => continue,
        };
        let name = element.name();
        let direct_chart_child = chart_depth.is_some_and(|level| level + 1 == depth);
        match name.as_ref() {
            b"style:style" | b"style:default-style"
                if attr(&element, "family").as_deref() == Some("chart") && !empty =>
            {
                let name = attr(&element, "name");
                let style = styles.entry(name.clone()).or_default();
                if attr(&element, "parent-style-name").is_some() {
                    // Inherited chart styles are outside the supported chart subset.
                    style.unsupported = true;
                }
                style_key = Some(name);
            }
            b"style:chart-properties" if style_key.is_some() => {
                styles
                    .entry(style_key.clone()?)
                    .or_default()
                    .add_properties(&element);
            }
            b"office:chart" => in_chart_body = !empty,
            b"chart:chart" if in_chart_body => {
                if attr(&element, "class").as_deref() != Some(BAR_CLASS)
                    || !matches!(attr(&element, "href").as_deref(), None | Some("." | ""))
                    || chart_depth.is_some()
                    || embedded.table.is_some()
                {
                    return None;
                }
                chart_depth = Some(depth);
                style_names.push(attr(&element, "style-name"));
            }
            b"chart:plot-area" if direct_chart_child => {
                style_names.push(attr(&element, "style-name"));
            }
            b"chart:series" if chart_depth.is_some() => {
                if embedded.series.is_some()
                    || attr(&element, "class").is_some_and(|class| class != BAR_CLASS)
                    || attr(&element, "attached-axis").is_some_and(|axis| axis != "primary-y")
                {
                    return None;
                }
                style_names.push(attr(&element, "style-name"));
                embedded.series = Some(Series {
                    values: attr(&element, "values-cell-range-address")?,
                    label: attr(&element, "label-cell-address"),
                });
            }
            b"chart:categories" if chart_depth.is_some() => {
                if embedded.categories.is_some() {
                    return None;
                }
                embedded.categories = Some(attr(&element, "cell-range-address")?);
            }
            b"chart:domain" if chart_depth.is_some() => return None,
            b"chart:title" if direct_chart_child && !empty => {
                reader.read_to_end(name).ok()?;
                embedded.title = Some(read_text(
                    &xml.as_bytes()[start..reader.buffer_position() as usize],
                    &mut text_budget,
                )?);
                continue;
            }
            b"table:table" if direct_chart_child && !empty => {
                if embedded.table.is_some() {
                    return None;
                }
                embedded.table = Some(read_table(
                    &mut reader,
                    xml,
                    attr(&element, "name")?,
                    &mut text_budget,
                )?);
                continue;
            }
            _ => {}
        }
        if !empty {
            depth += 1;
        }
    }

    if depth != 0
        || style_names
            .iter()
            .any(|name| name.is_some() && !styles.contains_key(name))
    {
        return None;
    }
    let used_styles = style_names.iter().filter_map(|name| styles.get(name));
    if used_styles.clone().any(|style| style.unsupported)
        || styles.get(&None).is_some_and(|style| style.unsupported)
    {
        return None;
    }
    let horizontal = used_styles
        .filter_map(|style| style.horizontal)
        .next()
        .or_else(|| styles.get(&None).and_then(|style| style.horizontal));
    let chart_type = if horizontal == Some(true) {
        ChartType::Bar
    } else {
        ChartType::Column
    };
    ChartShape::new(
        transform,
        chart_type,
        embedded.data()?,
        embedded.title.filter(|title| !title.is_empty()),
    )
    .ok()
}

impl EmbeddedChart {
    fn data(&self) -> Option<ChartData> {
        let table = self.table.as_ref()?;
        let series = self.series.as_ref()?;
        let categories = table.read_range(self.categories.as_deref()?)?;
        let values = table.read_range(&series.values)?;
        let name = if let Some(address) = &series.label {
            let label = table.read_range(address)?;
            let [cell] = label.as_slice() else {
                return None;
            };
            cell.label.clone()
        } else {
            String::new()
        };
        Some(ChartData::Category {
            categories: categories.iter().map(|cell| cell.label.clone()).collect(),
            series: vec![CategorySeries {
                name,
                values: values
                    .iter()
                    .map(|cell| cell.value)
                    .collect::<Option<_>>()?,
            }],
        })
    }
}

struct Cell {
    label: String,
    value: Option<f64>,
}

struct LocalTable {
    name: String,
    rows: Vec<Vec<Cell>>,
}

fn read_table(
    reader: &mut Reader<&[u8]>,
    xml: &str,
    name: String,
    text_budget: &mut usize,
) -> Option<LocalTable> {
    let mut rows = Vec::new();
    let mut cell_budget = MAX_TABLE_CELLS;
    loop {
        match reader.read_event().ok()? {
            Event::Start(row) if row.name().as_ref() == b"table:table-row" => {
                if rows.len() > MAX_CHART_POINTS || !single(&row, "number-rows-repeated") {
                    return None;
                }
                rows.push(read_row(reader, xml, &mut cell_budget, text_budget)?);
            }
            Event::Empty(row) if row.name().as_ref() == b"table:table-row" => {
                if rows.len() > MAX_CHART_POINTS || !single(&row, "number-rows-repeated") {
                    return None;
                }
                rows.push(Vec::new());
            }
            Event::End(end) if end.name().as_ref() == b"table:table" => break,
            Event::Start(table) if table.name().as_ref() == b"table:table" => return None,
            Event::DocType(_) | Event::Eof => return None,
            _ => {}
        }
    }
    Some(LocalTable { name, rows })
}

fn read_row(
    reader: &mut Reader<&[u8]>,
    xml: &str,
    cell_budget: &mut usize,
    text_budget: &mut usize,
) -> Option<Vec<Cell>> {
    let mut row = Vec::new();
    loop {
        let start = reader.buffer_position() as usize;
        let (cell, empty) = match reader.read_event().ok()? {
            Event::Start(cell) => (cell, false),
            Event::Empty(cell) => (cell, true),
            Event::End(end) if end.name().as_ref() == b"table:table-row" => return Some(row),
            Event::Text(text) if text.iter().all(u8::is_ascii_whitespace) => continue,
            Event::Comment(_) => continue,
            _ => return None,
        };
        if cell.name().as_ref() != b"table:table-cell" || !single(&cell, "number-columns-repeated")
        {
            return None;
        }
        *cell_budget = cell_budget.checked_sub(1)?;
        let value = match attr(&cell, "value-type").as_deref() {
            Some("float" | "currency" | "percentage") => attr(&cell, "value")
                .and_then(|v| v.parse::<f64>().ok())
                .filter(|v| v.is_finite()),
            _ => None,
        };
        let mut label = None;
        if let Some(value) = attr(&cell, "string-value") {
            label = Some(consume_text(value, text_budget)?);
        }
        if !empty {
            reader.read_to_end(cell.name()).ok()?;
            if label.is_none() {
                label = Some(read_text(
                    &xml.as_bytes()[start..reader.buffer_position() as usize],
                    text_budget,
                )?);
            }
        }
        let label = label
            .filter(|label| !label.is_empty())
            .or_else(|| value.map(|v| v.to_string()))
            .unwrap_or_default();
        row.push(Cell { label, value });
    }
}

fn single(element: &BytesStart<'_>, name: &str) -> bool {
    matches!(attr(element, name).as_deref(), None | Some("1"))
}

fn read_text(raw: &[u8], budget: &mut usize) -> Option<String> {
    consume_text(
        plain_text(&parse_paragraphs(raw, &Styles::default(), TextContainer::Direct).ok()?),
        budget,
    )
}

fn consume_text(text: String, budget: &mut usize) -> Option<String> {
    *budget = budget.checked_sub(text.len())?;
    Some(text)
}

impl LocalTable {
    fn read_range(&self, range: &str) -> Option<Vec<&Cell>> {
        let (start, end) = range.split_once(':').unwrap_or((range, range));
        let (first_row, first_col) = self.position(start, false)?;
        let (last_row, last_col) = self.position(end, true)?;
        if first_row != last_row && first_col != last_col {
            return None;
        }
        if last_row < first_row
            || last_col < first_col
            || last_row >= self.rows.len()
            || last_col >= MAX_TABLE_CELLS
        {
            return None;
        }
        let mut cells = Vec::new();
        for row in &self.rows[first_row..=last_row] {
            cells.extend(row.get(first_col..=last_col)?);
        }
        (cells.len() <= MAX_CHART_POINTS).then_some(cells)
    }

    fn position(&self, address: &str, can_omit_table: bool) -> Option<(usize, usize)> {
        let (table, cell) = address.rsplit_once('.')?;
        let table = table.trim_start_matches('$');
        let table = table
            .strip_prefix('\'')
            .and_then(|name| name.strip_suffix('\''))
            .unwrap_or(table);
        if table != self.name && !(can_omit_table && table.is_empty()) {
            return None;
        }
        let cell = cell.trim_start_matches('$');
        let split = cell.find(|ch: char| !ch.is_ascii_uppercase())?;
        if split == 0 {
            return None;
        }
        let (column, row) = cell.split_at(split);
        let col = column.bytes().try_fold(0usize, |acc, ch| {
            acc.checked_mul(26)?.checked_add((ch - b'A' + 1) as usize)
        })?;
        let row = row.trim_start_matches('$').parse::<usize>().ok()?;
        Some((row.checked_sub(1)?, col.checked_sub(1)?))
    }
}
