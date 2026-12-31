use std::collections::HashMap;

use quick_xml::{events::BytesStart, events::Event, name::ResolveResult, NsReader};
use slides_core::{Color, SlideSize, TabAlignment, TabStop};

use crate::error::{Error, Result};
use crate::load::{attr_by_local_name as attr, parse_color_attr, parse_length_attr, qname_str};

pub(crate) const MAX_TABLE_TAB_STOPS: usize = 64;
pub(crate) const PARAGRAPH_PERCENT_NAMESPACE: &str =
    "urn:900slides:names:odf:paragraph-spacing:1.0";
pub(crate) const LOEXT_NAMESPACE: &str =
    "urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0";
const STYLE_NAMESPACE: &[u8] = b"urn:oasis:names:tc:opendocument:xmlns:style:1.0";
const FO_NAMESPACE: &[u8] = b"urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0";

#[derive(Default)]
pub(crate) struct Styles {
    common: HashMap<(String, String), Style>,
    automatic: HashMap<(String, String), Style>,
    defaults: HashMap<String, Style>,
    pub(crate) font_faces: HashMap<String, String>,
    pub(crate) list_levels: HashMap<String, HashMap<usize, slides_core::ListStyle>>,
    pub(crate) layouts: HashMap<String, PageLayout>,
    pub(crate) fallback_layout: Option<String>,
    pub(crate) masters: HashMap<String, MasterPage>,
    pub(crate) fallback_master: Option<String>,
}

#[derive(Default)]
pub(crate) struct Style {
    parent: Option<String>,
    pub(crate) text: Option<BytesStart<'static>>,
    pub(crate) paragraph: Option<BytesStart<'static>>,
    pub(crate) layout: ParagraphLayout,
    pub(crate) tab_stops: Option<Vec<TabStop>>,
    pub(crate) simplified_tabs: bool,
    pub(crate) graphic: Option<BytesStart<'static>>,
    pub(crate) page: Option<BytesStart<'static>>,
    pub(crate) cell: Option<BytesStart<'static>>,
    pub(crate) row: Option<BytesStart<'static>>,
    pub(crate) column: Option<BytesStart<'static>>,
}

#[derive(Default)]
pub(crate) struct PageLayout {
    pub(crate) size: Option<SlideSize>,
    pub(crate) background: Option<Color>,
}

#[derive(Default)]
pub(crate) struct MasterPage {
    pub(crate) layout: Option<String>,
    pub(crate) style: Option<String>,
    pub(crate) has_artwork: bool,
}

type StyleDefinition = (usize, String, Option<String>, bool, Style);

impl Styles {
    pub(crate) fn read(&mut self, xml: &str, content: bool) -> Result<()> {
        let mut reader = NsReader::from_str(xml);
        let mut stack = Vec::<String>::new();
        let mut style: Option<StyleDefinition> = None;
        let mut layout: Option<(usize, String)> = None;
        let mut master: Option<(usize, String)> = None;
        let mut list: Option<(usize, String)> = None;
        let mut tab_stops_depth = None;
        loop {
            let event = reader.read_event()?;
            let (element, empty) = match event {
                Event::Start(ref e) => (e, false),
                Event::Empty(ref e) => (e, true),
                Event::End(_) => {
                    stack.pop();
                    if tab_stops_depth == Some(stack.len()) {
                        tab_stops_depth = None;
                    }
                    if style
                        .as_ref()
                        .is_some_and(|(depth, ..)| *depth == stack.len())
                    {
                        self.add_style(style.take().expect("active style"), content);
                    }
                    if layout
                        .as_ref()
                        .is_some_and(|(depth, _)| *depth == stack.len())
                    {
                        layout = None;
                    }
                    if master
                        .as_ref()
                        .is_some_and(|(depth, _)| *depth == stack.len())
                    {
                        master = None;
                    }
                    if list
                        .as_ref()
                        .is_some_and(|(depth, _)| *depth == stack.len())
                    {
                        list = None;
                    }
                    continue;
                }
                Event::DocType(_) => {
                    return Err(Error::Xml("ODP XML cannot contain a document type".into()))
                }
                Event::Eof => break,
                _ => continue,
            };
            let name = qname_str(element.name());
            let parent = stack.last().map(String::as_str);
            let definitions = matches!(parent, Some("styles" | "automatic-styles"));
            if content && name == "body" && stack.len() == 1 {
                break;
            }
            if definitions && matches!(name.as_str(), "style" | "default-style") {
                if let Some(family) = attr(element, "family") {
                    let style_name = attr(element, "name");
                    let automatic = parent == Some("automatic-styles");
                    let value = (
                        stack.len(),
                        family,
                        style_name,
                        automatic,
                        Style {
                            parent: attr(element, "parent-style-name"),
                            ..Style::default()
                        },
                    );
                    if empty {
                        self.add_style(value, content);
                    } else {
                        style = Some(value);
                    }
                }
            }
            if let Some((depth, _, _, _, value)) = &mut style {
                if stack.len() == *depth + 1 {
                    if name == "paragraph-properties" {
                        value.layout = paragraph_layout(&reader, element);
                    }
                    let properties = match name.as_str() {
                        "text-properties" => &mut value.text,
                        "paragraph-properties" => &mut value.paragraph,
                        "graphic-properties" => &mut value.graphic,
                        "drawing-page-properties" => &mut value.page,
                        "table-cell-properties" => &mut value.cell,
                        "table-row-properties" => &mut value.row,
                        "table-column-properties" => &mut value.column,
                        _ => {
                            if !empty {
                                stack.push(name);
                            }
                            continue;
                        }
                    };
                    *properties = Some(element.to_owned());
                } else if stack.len() == *depth + 2
                    && parent == Some("paragraph-properties")
                    && name == "tab-stops"
                {
                    value.tab_stops = Some(Vec::new());
                    if !empty {
                        tab_stops_depth = Some(stack.len());
                    }
                } else if name == "tab-stop"
                    && tab_stops_depth.is_some_and(|depth| depth + 1 == stack.len())
                {
                    read_tab_stop(element, value);
                }
            }
            match name.as_str() {
                "font-face" if parent == Some("font-face-decls") => {
                    if let (Some(key), Some(family)) =
                        (attr(element, "name"), attr(element, "font-family"))
                    {
                        let first_family = family.split(',').next().unwrap_or(&family);
                        self.font_faces.insert(
                            key,
                            first_family.trim().trim_matches(['\'', '"']).to_owned(),
                        );
                    }
                }
                "list-style" if definitions && !empty => {
                    if let Some(name) = attr(element, "name") {
                        list = Some((stack.len(), name));
                    }
                }
                "list-level-style-bullet" | "list-level-style-number" => {
                    if let Some((depth, style_name)) = &list {
                        if *depth + 1 == stack.len() {
                            if let Some(level) = attr(element, "level").and_then(|v| v.parse().ok())
                            {
                                let kind = if name == "list-level-style-number" {
                                    slides_core::ListStyle::Ordered
                                } else {
                                    slides_core::ListStyle::Unordered
                                };
                                self.list_levels
                                    .entry(style_name.clone())
                                    .or_default()
                                    .insert(level, kind);
                            }
                        }
                    }
                }
                "page-layout" if definitions && !empty => {
                    if let Some(key) = attr(element, "name") {
                        self.fallback_layout.get_or_insert_with(|| key.clone());
                        layout = Some((stack.len(), key));
                    }
                }
                "page-layout-properties" => {
                    if let Some((depth, key)) = &layout {
                        if *depth + 1 == stack.len() {
                            let size = parse_length_attr(element, "page-width")
                                .zip(parse_length_attr(element, "page-height"))
                                .filter(|(width, height)| *width > 0.0 && *height > 0.0)
                                .map(|(width_emu, height_emu)| SlideSize {
                                    width_emu,
                                    height_emu,
                                });
                            self.layouts.insert(
                                key.clone(),
                                PageLayout {
                                    size,
                                    background: parse_color_attr(element, "background-color"),
                                },
                            );
                        }
                    }
                }
                "master-page" if parent == Some("master-styles") => {
                    if let Some(key) = attr(element, "name") {
                        self.fallback_master.get_or_insert_with(|| key.clone());
                        self.masters.insert(
                            key.clone(),
                            MasterPage {
                                layout: attr(element, "page-layout-name"),
                                style: attr(element, "style-name"),
                                has_artwork: false,
                            },
                        );
                        if !empty {
                            master = Some((stack.len(), key));
                        }
                    }
                }
                _ => {
                    if let Some((depth, key)) = &master {
                        if *depth + 1 == stack.len()
                            && matches!(
                                name.as_str(),
                                "frame"
                                    | "rect"
                                    | "ellipse"
                                    | "line"
                                    | "custom-shape"
                                    | "g"
                                    | "path"
                                    | "polygon"
                                    | "circle"
                                    | "image"
                            )
                            && attr(element, "class").is_none()
                        {
                            self.masters
                                .get_mut(key)
                                .expect("active master")
                                .has_artwork = true;
                        }
                    }
                }
            }
            if !empty {
                stack.push(name);
            }
        }
        Ok(())
    }

    fn add_style(&mut self, (_, family, name, automatic, style): StyleDefinition, content: bool) {
        if let Some(name) = name {
            if automatic {
                let key = (family, name);
                if content {
                    self.automatic.insert(key, style);
                } else {
                    self.automatic.entry(key).or_insert(style);
                }
            } else {
                self.common.insert((family, name), style);
            }
        } else {
            self.defaults.insert(family, style);
        }
    }

    pub(crate) fn default_style(&self, family: &str) -> Option<&Style> {
        self.defaults.get(family)
    }

    pub(crate) fn named(&self, family: &str, name: &str) -> Option<&Style> {
        let key = (family.to_owned(), name.to_owned());
        self.automatic.get(&key).or_else(|| self.common.get(&key))
    }

    /// The base style comes first. The depth cap also bounds malformed cycles.
    pub(crate) fn cascade(&self, family: &str, name: Option<&str>) -> Vec<&Style> {
        let mut chain: Vec<&Style> = Vec::new();
        let mut key = name.map(|n| (family.to_owned(), n.to_owned()));
        while let Some(current) = key.take() {
            if chain.len() == 32 {
                break;
            }
            let style = if chain.is_empty() {
                self.automatic
                    .get(&current)
                    .or_else(|| self.common.get(&current))
            } else {
                self.common
                    .get(&current)
                    .or_else(|| self.automatic.get(&current))
            };
            let Some(style) = style else { break };
            if chain.iter().any(|entry| std::ptr::eq(*entry, style)) {
                break;
            }
            chain.push(style);
            key = style
                .parent
                .as_ref()
                .map(|name| (family.to_owned(), name.clone()));
        }
        if let Some(default) = self.defaults.get(family) {
            chain.push(default);
        }
        chain.reverse();
        chain
    }
}

fn read_tab_stop(element: &BytesStart<'_>, style: &mut Style) {
    let alignment = match attr(element, "type").as_deref() {
        None | Some("left") => Some(TabAlignment::Left),
        Some("center") => Some(TabAlignment::Center),
        Some("right") => Some(TabAlignment::Right),
        Some("char") => Some(TabAlignment::Decimal),
        _ => None,
    };
    let position = parse_length_attr(element, "position")
        .map(f64::round)
        .filter(|value| *value >= 0.0 && *value < i64::MAX as f64)
        .map(|value| value as i64);
    style.simplified_tabs |= attr(element, "leader-style").is_some_and(|value| value != "none")
        || attr(element, "leader-text").is_some()
        || attr(element, "char").is_some_and(|value| value != ".");
    let stops = style.tab_stops.as_mut().expect("active tab stops");
    if let Some((position, alignment)) = position
        .zip(alignment)
        .filter(|_| stops.len() < MAX_TABLE_TAB_STOPS)
    {
        stops.push(TabStop {
            position,
            alignment,
        });
    } else {
        style.simplified_tabs = true;
    }
}

#[derive(Default)]
pub(crate) struct ParagraphLayout {
    pub(crate) margin_top: Option<String>,
    pub(crate) margin_bottom: Option<String>,
    pub(crate) before_percent: Option<(u32, u32)>,
    pub(crate) after_percent: Option<(u32, u32)>,
    pub(crate) tab_distance: Option<String>,
}

fn paragraph_layout(reader: &NsReader<&[u8]>, element: &BytesStart<'_>) -> ParagraphLayout {
    let mut layout = ParagraphLayout::default();
    let mut impress_distance = None;
    for attribute in element.attributes().flatten() {
        let (namespace, local) = reader.resolve_attribute(attribute.key);
        let ResolveResult::Bound(namespace) = namespace else {
            continue;
        };
        let value = || {
            attribute
                .unescape_value()
                .ok()
                .map(|value| value.into_owned())
        };
        let marker = || {
            let value = attribute.unescape_value().ok()?;
            let (percent, points) = value.split_once(':')?;
            Some((percent.parse().ok()?, points.parse().ok()?))
        };
        match (namespace.as_ref(), local.as_ref()) {
            (FO_NAMESPACE, b"margin-top") => layout.margin_top = value(),
            (FO_NAMESPACE, b"margin-bottom") => layout.margin_bottom = value(),
            (STYLE_NAMESPACE, b"tab-stop-distance") => layout.tab_distance = value(),
            (ns, b"tab-stop-distance") if ns == LOEXT_NAMESPACE.as_bytes() => {
                // Impress writes zero for explicit stops without a default interval.
                impress_distance = value().filter(|v| crate::load::parse_length(v) != Some(0.0));
            }
            (ns, b"space-before") if ns == PARAGRAPH_PERCENT_NAMESPACE.as_bytes() => {
                layout.before_percent = marker();
            }
            (ns, b"space-after") if ns == PARAGRAPH_PERCENT_NAMESPACE.as_bytes() => {
                layout.after_percent = marker();
            }
            _ => {}
        }
    }
    layout.tab_distance = layout.tab_distance.or(impress_distance);
    layout
}
