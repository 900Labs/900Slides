//! Convert an OpenDocument Presentation package into the editable deck model.

use std::collections::HashSet;
use std::io::{BufRead, Read, Write};

use quick_xml::events::{BytesStart, Event};
use quick_xml::name::QName;
use quick_xml::{Reader, Writer};
use slides_core::{
    Color, Deck, Fill, GeometricShape, Geometry, ImageShape, MediaEntry, Outline, Paragraph,
    PassthroughObject, Rect, Run, Shape, Slide, Style, TextBox, Transform,
};

use crate::error::{Error, Result};
use crate::styles::Styles;
use crate::text::{parse_paragraphs, plain_text, TextContainer};
use crate::ConversionWarning;

const EMU_PER_CM: f64 = 360_000.0;
const EMU_PER_MM: f64 = 36_000.0;
const EMU_PER_IN: f64 = 914_400.0;
pub(crate) const EMU_PER_POINT: f64 = 12_700.0;
const MAX_ENTRY: u64 = 50 * 1024 * 1024;

type Archive<'a> = zip::ZipArchive<std::io::Cursor<&'a [u8]>>;

/// Opens an ODP file and converts supported content into a slides-core deck.
pub fn load(odp_bytes: &[u8]) -> Result<Deck> {
    load_with_warnings(odp_bytes).map(|(deck, _)| deck)
}

/// Imports a presentation and reports content that could not be translated.
pub fn load_with_warnings(odp_bytes: &[u8]) -> Result<(Deck, Vec<ConversionWarning>)> {
    let mut archive = open_archive(odp_bytes)?;
    let content_xml = read_entry_to_string(&mut archive, "content.xml")?;
    let mut styles = Styles::default();
    match read_entry_to_string(&mut archive, "styles.xml") {
        Ok(xml) => styles.read(&xml, false)?,
        Err(Error::Zip(zip::result::ZipError::FileNotFound)) => (),
        Err(error) => return Err(error),
    }
    styles.read(&content_xml, true)?;
    let mut loader = Loader {
        archive,
        styles,
        deck: Deck::new(),
        warnings: Vec::new(),
        slide_names: HashSet::new(),
    };
    loader.read_content(&content_xml)?;
    Ok((loader.deck, loader.warnings))
}

// ZIP helpers
// ---------------------------------------------------------------------------

fn open_archive(bytes: &[u8]) -> Result<zip::ZipArchive<std::io::Cursor<&[u8]>>> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))?;

    const MAX_TOTAL: u64 = 500 * 1024 * 1024;
    const MAX_ENTRIES: usize = 65_536;

    if archive.len() > MAX_ENTRIES {
        return Err(Error::ArchiveTooLarge);
    }

    let mut total: u64 = 0;
    for i in 0..archive.len() {
        let file = archive.by_index(i)?;
        let name = file.name();
        if !is_safe_zip_path(name) {
            return Err(Error::UnsafePath(name.to_string()));
        }
        if file.size() > MAX_ENTRY {
            return Err(Error::EntryTooLarge);
        }
        total += file.size();
        if total > MAX_TOTAL {
            return Err(Error::ArchiveTooLarge);
        }
    }
    Ok(archive)
}

fn is_safe_zip_path(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    use std::path::Component;
    let path = std::path::Path::new(name);
    for component in path.components() {
        match component {
            Component::Normal(_) => {}
            _ => return false,
        }
    }
    true
}

fn read_entry_to_string(archive: &mut Archive<'_>, path: &str) -> Result<String> {
    let bytes = read_entry_to_bytes(archive, path)?;
    String::from_utf8(bytes).map_err(|_| Error::UnsupportedFormat(format!("non-utf8 part: {path}")))
}

fn read_entry_to_bytes(archive: &mut Archive<'_>, path: &str) -> Result<Vec<u8>> {
    let file = archive.by_name(path)?;
    let mut bytes = Vec::with_capacity(file.size().min(MAX_ENTRY) as usize);
    file.take(MAX_ENTRY + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_ENTRY {
        return Err(Error::EntryTooLarge);
    }
    Ok(bytes)
}

fn copy_element<R, W>(
    reader: &mut Reader<R>,
    start: &BytesStart<'_>,
    writer: &mut Writer<W>,
    buf: &mut Vec<u8>,
) -> Result<()>
where
    R: BufRead,
    W: Write,
{
    let target = start.name();
    let mut depth = 0usize;
    writer.write_event(Event::Start(start.clone()))?;

    loop {
        match reader.read_event_into(buf)? {
            Event::Start(e) => {
                if e.name() == target {
                    depth += 1;
                }
                writer.write_event(Event::Start(e))?;
            }
            Event::End(e) => {
                let matches = e.name() == target;
                writer.write_event(Event::End(e))?;
                if matches && depth == 0 {
                    break;
                }
                if matches {
                    depth -= 1;
                }
            }
            Event::Empty(e) => writer.write_event(Event::Empty(e))?,
            Event::Text(t) => writer.write_event(Event::Text(t))?,
            Event::CData(c) => writer.write_event(Event::CData(c))?,
            Event::Comment(c) => writer.write_event(Event::Comment(c))?,
            Event::PI(p) => writer.write_event(Event::PI(p))?,
            Event::Decl(d) => writer.write_event(Event::Decl(d))?,
            Event::DocType(d) => writer.write_event(Event::DocType(d))?,
            Event::Eof => return Err(Error::MissingPart("truncated XML".into())),
        }
        buf.clear();
    }
    Ok(())
}

pub(crate) fn qname_str(q: QName) -> String {
    String::from_utf8_lossy(q.local_name().as_ref()).into_owned()
}

pub(crate) fn attr_by_local_name(e: &BytesStart<'_>, name: &str) -> Option<String> {
    for attr in e.attributes() {
        let attr = attr.ok()?;
        if attr.key.local_name().as_ref() == name.as_bytes() {
            return Some(attr.unescape_value().ok()?.into_owned());
        }
    }
    None
}

pub(crate) fn parse_length_attr(e: &BytesStart<'_>, name: &str) -> Option<f64> {
    let value = attr_by_local_name(e, name)?;
    parse_length(&value)
}

pub(crate) fn parse_length(value: &str) -> Option<f64> {
    let value = value.trim();
    let value = [
        ("cm", EMU_PER_CM),
        ("mm", EMU_PER_MM),
        ("in", EMU_PER_IN),
        ("pt", EMU_PER_POINT),
        ("pc", 12.0 * EMU_PER_POINT),
        ("px", EMU_PER_IN / 96.0),
    ]
    .into_iter()
    .find_map(|(unit, scale)| value.strip_suffix(unit).map(|n| (n, scale)))
    .unwrap_or((value, 1.0));
    Some(value.0.trim().parse::<f64>().ok()? * value.1).filter(|n| n.is_finite())
}

pub(crate) fn parse_color_attr(e: &BytesStart<'_>, name: &str) -> Option<Color> {
    let value = attr_by_local_name(e, name)?;
    parse_color(&value)
}

pub(crate) fn parse_color(value: &str) -> Option<Color> {
    let hex = value.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let rgb = u32::from_str_radix(hex, 16).ok()?;
    Some(Color::rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8))
}

struct Loader<'a> {
    archive: Archive<'a>,
    styles: Styles,
    deck: Deck,
    warnings: Vec<ConversionWarning>,
    slide_names: HashSet<String>,
}

impl Loader<'_> {
    fn read_content(&mut self, xml: &str) -> Result<()> {
        let mut reader = Reader::from_str(xml);
        let mut stack = Vec::<String>::new();
        let mut page_depth = None;
        loop {
            let event = reader.read_event()?;
            let (element, empty) = match event {
                Event::Start(ref e) => (e, false),
                Event::Empty(ref e) => (e, true),
                Event::End(_) => {
                    stack.pop();
                    if page_depth == Some(stack.len() + 1) {
                        page_depth = None;
                    }
                    continue;
                }
                Event::Eof => break,
                Event::DocType(_) => {
                    return Err(Error::Xml("ODP XML cannot contain a document type".into()))
                }
                _ => continue,
            };
            let name = qname_str(element.name());
            if matches!(name.as_str(), "page" | "drawing-page")
                && stack.last().map(String::as_str) == Some("presentation")
            {
                self.begin_page(element);
                if !empty {
                    page_depth = Some(stack.len() + 1);
                }
            } else if page_depth == Some(stack.len()) {
                let mut raw = Vec::new();
                let mut writer = Writer::new(&mut raw);
                if empty {
                    writer.write_event(Event::Empty(element.clone()))?;
                } else {
                    copy_element(&mut reader, element, &mut writer, &mut Vec::new())?;
                }
                self.page_child(&raw, &name, element)?;
                continue;
            }
            if !empty {
                stack.push(name);
            }
        }
        Ok(())
    }

    fn begin_page(&mut self, element: &BytesStart<'_>) {
        let mut id = attr_by_local_name(element, "name").unwrap_or_default();
        if id.is_empty() || self.slide_names.contains(&id) {
            let mut index = self.deck.slides.len() + 1;
            loop {
                id = format!("Slide {index}");
                if !self.slide_names.contains(&id) {
                    break;
                }
                index += 1;
            }
        }
        self.slide_names.insert(id.clone());
        let index = self.deck.slides.len();
        self.deck.slides.push(Slide {
            id,
            ..Slide::default()
        });
        let master_name = attr_by_local_name(element, "master-page-name");
        let master = master_name
            .as_ref()
            .or(self.styles.fallback_master.as_ref())
            .and_then(|name| self.styles.masters.get(name));
        let layout = master
            .and_then(|m| m.layout.as_ref())
            .or(self.styles.fallback_layout.as_ref())
            .and_then(|name| self.styles.layouts.get(name));
        let size = layout.and_then(|layout| layout.size.clone());
        let mut background = layout
            .and_then(|layout| layout.background)
            .unwrap_or_else(Color::white);
        let mut unsupported_background = false;
        let mut timed = false;
        let mut artwork_visible = true;
        let mut hidden = attr_by_local_name(element, "visibility").as_deref() == Some("hidden");
        let page_style = attr_by_local_name(element, "style-name");
        for name in [
            master.and_then(|master| master.style.as_deref()),
            page_style.as_deref(),
        ] {
            for style in self.styles.cascade("drawing-page", name) {
                let Some(props) = &style.page else { continue };
                match attr_by_local_name(props, "fill").as_deref() {
                    Some("none") | None => (),
                    Some("solid") => {
                        if let Some(color) = parse_color_attr(props, "fill-color") {
                            background = color;
                            unsupported_background = false;
                        }
                    }
                    Some(_) => unsupported_background = true,
                }
                if let Some(visible) = attr_by_local_name(props, "background-visible") {
                    if visible == "false" {
                        background = Color::white();
                        unsupported_background = false;
                    }
                }
                if let Some(visible) = attr_by_local_name(props, "background-objects-visible") {
                    artwork_visible = visible != "false";
                }
                timed |= attr_by_local_name(props, "transition-type")
                    .is_some_and(|v| v != "manual")
                    || attr_by_local_name(props, "transition-style").is_some_and(|v| v != "none")
                    || attr_by_local_name(props, "duration").is_some();
                hidden |= attr_by_local_name(props, "visibility").as_deref() == Some("hidden");
            }
        }
        let has_artwork = master.is_some_and(|m| m.has_artwork) && artwork_visible;
        if index == 0 {
            self.deck.slide_size = size.clone();
            self.deck.theme.background = background;
        }
        if size.is_some() && self.deck.slide_size != size {
            self.warn(
                "Slide uses a different page size and was placed on the deck's first page size.",
            );
        }
        if background != Color::white() || background != self.deck.theme.background {
            self.deck
                .slides
                .last_mut()
                .expect("active slide")
                .background = Some(background);
        }
        if unsupported_background {
            self.warn("A patterned, gradient or picture background was simplified.");
        }
        if timed {
            self.warn("Slide transitions and timed advancement are omitted from ODP import.");
        }
        if has_artwork || attr_by_local_name(element, "presentation-page-layout-name").is_some() {
            self.warn(
                "Master artwork and reusable presentation layouts are omitted from ODP import.",
            );
        }
        if hidden {
            self.warn("A hidden slide is imported as a visible slide.");
        }
    }

    fn page_child(&mut self, raw: &[u8], name: &str, element: &BytesStart<'_>) -> Result<()> {
        match name {
            "notes" => {
                let paragraphs = parse_paragraphs(raw, &self.styles, TextContainer::Notes)?;
                if !paragraphs.is_empty() {
                    let slide = self.deck.slides.last_mut().expect("active slide");
                    slide.notes = plain_text(&paragraphs);
                    slide.rich_notes = Some(paragraphs);
                }
            }
            "animations" | "par" | "seq" | "iterate" | "animate" | "animateColor"
            | "animateMotion" | "animateTransform" | "transitionFilter" | "set" | "audio"
            | "command" => {
                self.warn("Slide animations and transitions are omitted from ODP import.");
            }
            "title" | "desc" | "forms" | "layer-set" => {}
            "frame" => self.frame(raw, element)?,
            "rect" | "ellipse" | "circle" | "line" | "custom-shape" => {
                self.geometry(raw, name, element)?
            }
            _ => self.passthrough(raw, name, Some(frame_rect(element))),
        }
        Ok(())
    }

    fn frame(&mut self, raw: &[u8], element: &BytesStart<'_>) -> Result<()> {
        if attr_by_local_name(element, "placeholder").as_deref() == Some("true") {
            return Ok(());
        }
        let frame = frame_rect(element);
        self.check_graphics(element);
        let child = frame_child(raw)?;
        match child.as_ref().map(|(kind, _)| kind.as_str()) {
            Some("text-box") => {
                let paragraphs = parse_paragraphs(raw, &self.styles, TextContainer::Frame)?;
                // Impress text frames ignore generic graphic ancestor fill and line.
                let shape_style = graphic_style(&self.styles, element, false);
                if shape_style != Style::default() {
                    self.warn("A text box's fill and outline became a separate rectangle.");
                    self.push(geometric(frame, Geometry::Rectangle, shape_style));
                }
                self.push(text_box(frame, paragraphs));
            }
            Some("image") => {
                if let Some(image) = self.image(raw, frame)? {
                    self.push(Shape::Image(image));
                } else {
                    self.passthrough(raw, "linked, missing or unsupported image", Some(frame));
                }
            }
            Some("table") => {
                let table = crate::table::parse_table(raw, frame, &self.styles)?;
                if let Some((table, simplified)) = table {
                    if simplified.content {
                        self.warn("Table headers, merges, formulas, text styling or unsupported borders were simplified.");
                    }
                    if simplified.paragraph_layout {
                        self.warn("Some table paragraph spacing or tab settings were simplified, including unsupported line-height modes, margin units, tab leaders or custom decimal characters.");
                    }
                    self.push(Shape::Table(table));
                } else {
                    self.passthrough(raw, "table outside the supported grid size", Some(frame));
                }
            }
            Some("object" | "object-ole") => {
                let href = child
                    .as_ref()
                    .and_then(|(_, e)| attr_by_local_name(e, "href"));
                let part = href
                    .as_deref()
                    .and_then(|href| object_content(&mut self.archive, href));
                if let Some(chart) = part.as_deref().and_then(|xml| {
                    crate::chart::read_chart(
                        xml,
                        Transform {
                            frame,
                            rotation: 0.0,
                        },
                    )
                }) {
                    self.warn("The imported chart is editable and uses 900Slides chart styling.");
                    self.push(Shape::Chart(chart));
                } else if let Some(title) = part.as_deref().and_then(chart_title) {
                    self.warn(
                        "An unsupported embedded chart is imported as a labeled placeholder.",
                    );
                    self.push(text_box(
                        frame,
                        vec![Paragraph {
                            runs: vec![Run::new(title.map_or_else(
                                || "Chart".into(),
                                |title| format!("Chart: {title}"),
                            ))],
                            ..Paragraph::default()
                        }],
                    ));
                } else {
                    self.passthrough(raw, "embedded object", Some(frame));
                }
            }
            Some("rect" | "ellipse") => {
                let (kind, shape) = child.expect("recognized frame child");
                self.push(geometric(
                    frame,
                    if kind == "rect" {
                        Geometry::Rectangle
                    } else {
                        Geometry::Ellipse
                    },
                    graphic_style(&self.styles, &shape, true),
                ));
            }
            _ => self.passthrough(raw, "frame", Some(frame)),
        }
        Ok(())
    }

    fn geometry(&mut self, raw: &[u8], name: &str, element: &BytesStart<'_>) -> Result<()> {
        let mut frame = frame_rect(element);
        let geometry = match name {
            "rect" => Geometry::Rectangle,
            "ellipse" | "circle" => Geometry::Ellipse,
            "line" => {
                let x = parse_length_attr(element, "x1").unwrap_or(0.0);
                let y = parse_length_attr(element, "y1").unwrap_or(0.0);
                let width = parse_length_attr(element, "x2").unwrap_or(0.0) - x;
                let height = parse_length_attr(element, "y2").unwrap_or(0.0) - y;
                frame = Rect::new(x, y, width, height);
                Geometry::Line
            }
            "custom-shape" => match custom_shape_kind(raw)?.as_deref() {
                Some("rectangle" | "ooxml-rect") => Geometry::Rectangle,
                Some("ellipse" | "ooxml-ellipse") => Geometry::Ellipse,
                _ => {
                    let text = parse_paragraphs(raw, &self.styles, TextContainer::Direct)?;
                    if text
                        .iter()
                        .flat_map(|paragraph| &paragraph.runs)
                        .any(|run| !run.text.is_empty())
                    {
                        self.warn(
                            "A custom shape's text was retained and its geometry was omitted.",
                        );
                        self.push(text_box(frame, text));
                    } else {
                        self.passthrough(raw, "custom shape", Some(frame));
                    }
                    return Ok(());
                }
            },
            _ => unreachable!("caller supplies known geometry"),
        };
        self.check_graphics(element);
        let style = graphic_style(&self.styles, element, true);
        let has_graphic = style != Style::default() || matches!(geometry, Geometry::Line);
        let text = parse_paragraphs(raw, &self.styles, TextContainer::Direct)?;
        let has_text = text
            .iter()
            .flat_map(|paragraph| &paragraph.runs)
            .any(|run| !run.text.is_empty());
        if !has_text || has_graphic {
            self.push(geometric(frame, geometry, style));
        }
        if has_text {
            if has_graphic {
                self.warn("Text within a geometric shape became a separate text box.");
            }
            self.push(text_box(frame, text));
        }
        Ok(())
    }

    fn image(&mut self, raw: &[u8], frame: Rect) -> Result<Option<ImageShape>> {
        let mut reader = Reader::from_reader(raw);
        let mut path = None;
        let mut title = None;
        let mut description = None;
        let mut depth = 0usize;
        loop {
            let event = reader.read_event()?;
            match event {
                Event::Start(ref e) | Event::Empty(ref e) => {
                    let name = qname_str(e.name());
                    if depth == 1 && name == "image" && path.is_none() {
                        path = attr_by_local_name(e, "href")
                            .and_then(|href| local_package_path(&href));
                    }
                    let started = matches!(event, Event::Start(_));
                    if started && depth == 1 && name == "title" {
                        title = Some(xml_text(&mut reader, e.name())?);
                    } else if started && depth == 1 && name == "desc" {
                        description = Some(xml_text(&mut reader, e.name())?);
                    } else if started {
                        depth += 1;
                    }
                }
                Event::End(_) => depth = depth.saturating_sub(1),
                Event::Eof => break,
                _ => {}
            }
        }
        let Some(path) = path else { return Ok(None) };
        let media_ref = path.strip_prefix("Pictures/").unwrap_or(&path).to_owned();
        if !self.deck.media.contains_key(&media_ref) {
            let Ok(bytes) = read_entry_to_bytes(&mut self.archive, &path) else {
                return Ok(None);
            };
            let Some(mime) = image_mime(&bytes) else {
                return Ok(None);
            };
            let (width, height) = image_dimensions(&bytes);
            self.deck.media.insert(
                media_ref.clone(),
                MediaEntry {
                    mime: mime.into(),
                    bytes,
                    width,
                    height,
                },
            );
        }
        Ok(Some(ImageShape {
            id: Shape::generate_id(),
            transform: Transform {
                frame,
                rotation: 0.0,
            },
            media_ref,
            crop: None,
            alt_text: description
                .filter(|text| !text.trim().is_empty())
                .or_else(|| title.filter(|text| !text.trim().is_empty())),
        }))
    }

    fn check_graphics(&mut self, element: &BytesStart<'_>) {
        if attr_by_local_name(element, "transform").is_some() {
            self.warn("A shape's rotation or other transform was simplified.");
        }
        let props = graphic_properties(&self.styles, element, true);
        let simplified = props
            .iter()
            .rev()
            .find_map(|e| attr_by_local_name(e, "fill"))
            .is_some_and(|v| !matches!(v.as_str(), "solid" | "none"))
            || props
                .iter()
                .rev()
                .find_map(|e| attr_by_local_name(e, "shadow"))
                .as_deref()
                == Some("visible")
            || props
                .iter()
                .rev()
                .find_map(|e| attr_by_local_name(e, "clip"))
                .is_some_and(|v| !matches!(v.as_str(), "auto" | "rect(0cm, 0cm, 0cm, 0cm)"));
        if simplified {
            self.warn("A shape's crop, fill or shadow was simplified.");
        }
    }

    fn push(&mut self, mut shape: Shape) {
        if shape.id().is_empty() {
            shape.set_id(Shape::generate_id());
        }
        self.deck
            .slides
            .last_mut()
            .expect("active slide")
            .shapes
            .push(shape);
    }

    fn passthrough(&mut self, raw: &[u8], label: &str, frame: Option<Rect>) {
        self.warn(format!(
            "ODP {label} is unavailable for editing and will be omitted from conversion."
        ));
        self.push(Shape::Passthrough(PassthroughObject {
            id: Shape::generate_id(),
            label: label.to_owned(),
            source_part: "content.xml".to_owned(),
            raw_bytes: raw.to_vec(),
            frame,
        }));
    }

    fn warn(&mut self, message: impl Into<String>) {
        let slide = self.deck.slides.last().expect("active slide");
        let warning = ConversionWarning::on_slide(&slide.id, message);
        if !self.warnings.contains(&warning) {
            self.warnings.push(warning);
        }
    }
}

fn frame_rect(e: &BytesStart<'_>) -> Rect {
    Rect::new(
        parse_length_attr(e, "x").unwrap_or(0.0),
        parse_length_attr(e, "y").unwrap_or(0.0),
        parse_length_attr(e, "width").unwrap_or(0.0),
        parse_length_attr(e, "height").unwrap_or(0.0),
    )
}

fn frame_child(raw: &[u8]) -> Result<Option<(String, BytesStart<'_>)>> {
    let mut reader = Reader::from_reader(raw);
    let mut depth = 0usize;
    loop {
        let event = reader.read_event()?;
        match event {
            Event::Start(ref e) | Event::Empty(ref e) => {
                if depth == 1 {
                    let kind = qname_str(e.name());
                    if matches!(
                        kind.as_str(),
                        "text-box"
                            | "table"
                            | "object"
                            | "object-ole"
                            | "image"
                            | "rect"
                            | "ellipse"
                    ) {
                        return Ok(Some((kind, e.clone())));
                    }
                }
                if matches!(event, Event::Start(_)) {
                    depth += 1;
                }
            }
            Event::End(_) => depth = depth.saturating_sub(1),
            Event::Eof => return Ok(None),
            _ => {}
        }
    }
}

fn custom_shape_kind(raw: &[u8]) -> Result<Option<String>> {
    let mut reader = Reader::from_reader(raw);
    loop {
        match reader.read_event()? {
            Event::Start(e) | Event::Empty(e) if qname_str(e.name()) == "enhanced-geometry" => {
                let kind = attr_by_local_name(&e, "type");
                if kind.as_deref() == Some("non-primitive")
                    && attr_by_local_name(&e, "viewBox").as_deref() == Some("0 0 21600 21600")
                    && attr_by_local_name(&e, "enhanced-path").as_deref()
                        == Some("M 0 0 L 21600 0 21600 21600 0 21600 Z N")
                {
                    return Ok(Some("rectangle".into()));
                }
                return Ok(kind);
            }
            Event::Eof => return Ok(None),
            _ => {}
        }
    }
}

fn graphic_properties<'a>(
    styles: &'a Styles,
    e: &BytesStart<'_>,
    inherited: bool,
) -> Vec<&'a BytesStart<'static>> {
    let name = attr_by_local_name(e, "style-name");
    ["graphic", "presentation"]
        .into_iter()
        .flat_map(|family| {
            if inherited {
                styles.cascade(family, name.as_deref())
            } else {
                name.as_deref()
                    .and_then(|name| styles.named(family, name))
                    .into_iter()
                    .collect()
            }
        })
        .filter_map(|style| style.graphic.as_ref())
        .collect()
}

fn graphic_style(styles: &Styles, e: &BytesStart<'_>, inherited: bool) -> Style {
    let props = graphic_properties(styles, e, inherited);
    let props: Vec<_> = props.into_iter().chain([e]).collect();
    let get = |name| props.iter().rev().find_map(|e| attr_by_local_name(e, name));
    let fill = match get("fill").as_deref() {
        Some(fill) if fill != "solid" => None,
        _ => get("fill-color")
            .as_deref()
            .and_then(parse_color)
            .map(Fill::Solid),
    };
    let dash = match get("stroke").as_deref() {
        Some("dash") => slides_core::DashStyle::Dash,
        _ => slides_core::DashStyle::Solid,
    };
    let outline = if get("stroke").as_deref() != Some("none") {
        get("stroke-color")
            .as_deref()
            .and_then(parse_color)
            .map(|color| Outline {
                color,
                width_emu: get("stroke-width")
                    .as_deref()
                    .and_then(parse_length)
                    .unwrap_or(0.0),
                dash,
            })
    } else {
        None
    };
    Style {
        fill,
        outline,
        shadow: None,
    }
}

fn geometric(frame: Rect, geometry: Geometry, style: Style) -> Shape {
    Shape::Geometric(GeometricShape {
        id: Shape::generate_id(),
        transform: Transform {
            frame,
            rotation: 0.0,
        },
        geometry,
        style,
    })
}

fn text_box(frame: Rect, paragraphs: Vec<Paragraph>) -> Shape {
    Shape::TextBox(TextBox {
        id: Shape::generate_id(),
        frame,
        paragraphs,
    })
}

fn local_package_path(href: &str) -> Option<String> {
    let path = href.trim_start_matches("./");
    if path.contains([':', '?', '#', '\\']) || !is_safe_zip_path(path) {
        return None;
    }
    Some(path.to_owned())
}

fn xml_text(reader: &mut Reader<&[u8]>, target: QName<'_>) -> Result<String> {
    let mut result = String::new();
    let mut depth = 0usize;
    loop {
        match reader.read_event()? {
            Event::Text(text) => result.push_str(&text.unescape()?),
            Event::CData(text) => {
                result.push_str(std::str::from_utf8(&text).map_err(|e| Error::Xml(e.to_string()))?)
            }
            Event::Start(_) => depth += 1,
            Event::End(e) if depth == 0 && e.name() == target => return Ok(result),
            Event::End(_) => depth = depth.saturating_sub(1),
            Event::Eof => return Err(Error::Xml("truncated text content".into())),
            _ => {}
        }
    }
}

fn object_content(archive: &mut Archive<'_>, href: &str) -> Option<String> {
    let path = local_package_path(href)?;
    let path = format!("{}/content.xml", path.trim_end_matches('/'));
    read_entry_to_string(archive, &path).ok()
}

fn chart_title(xml: &str) -> Option<Option<String>> {
    let mut reader = Reader::from_str(xml);
    let mut chart = false;
    loop {
        match reader.read_event().ok()? {
            Event::Start(e) if e.name().as_ref() == b"office:chart" => chart = true,
            Event::Start(e) if chart && e.name().as_ref() == b"chart:title" => {
                let title = xml_text(&mut reader, e.name()).ok()?;
                return Some(Some(title).filter(|title| !title.trim().is_empty()));
            }
            Event::Eof => return chart.then_some(None),
            _ => {}
        }
    }
}

fn image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}

fn image_dimensions(bytes: &[u8]) -> (u32, u32) {
    match image_mime(bytes) {
        Some("image/png") if bytes.len() >= 24 => (
            u32::from_be_bytes(bytes[16..20].try_into().expect("PNG width")),
            u32::from_be_bytes(bytes[20..24].try_into().expect("PNG height")),
        ),
        Some("image/gif") if bytes.len() >= 10 => (
            u16::from_le_bytes([bytes[6], bytes[7]]).into(),
            u16::from_le_bytes([bytes[8], bytes[9]]).into(),
        ),
        _ => (0, 0),
    }
}
