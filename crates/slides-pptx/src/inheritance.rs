//! Resolve the native layout, master, and theme that a slide actually uses.

use std::collections::HashMap;
use std::io::Cursor;
use std::ops::Range;

use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, Writer};
use slides_core::{Color, Rect, Theme};
use zip::ZipArchive;

use crate::error::{Error, Result};
use crate::load::{
    attr_by_local_name, base_dir, parse_attr_f64, parse_hex_color, read_entry_to_string,
    rels_path_for,
};
use crate::package::{
    find_rel_by_type, parse_rels, REL_TYPE_SLIDE_LAYOUT, REL_TYPE_SLIDE_MASTER, REL_TYPE_THEME,
};

struct Element<'a> {
    tag: BytesStart<'a>,
    body: &'a str,
    range: Range<usize>,
    body_start: Option<usize>,
}

impl<'a> Element<'a> {
    fn is(&self, name: &str) -> bool {
        self.tag.local_name().as_ref() == name.as_bytes()
    }

    fn attr(&self, name: &str) -> Option<String> {
        attr_by_local_name(&self.tag, name)
    }

    fn child(&self, name: &str) -> Option<Self> {
        elements(self.body).find(|child| child.is(name))
    }
}

/// Iterates over immediate children. A skipped subtree is never searched for
/// names belonging to its parent, such as a placeholder nested in a group.
fn elements(xml: &str) -> impl Iterator<Item = Element<'_>> {
    let mut reader = Reader::from_str(xml);
    std::iter::from_fn(move || loop {
        let start = reader.buffer_position() as usize;
        match reader.read_event().ok()? {
            Event::Start(tag) => {
                let span = reader.read_to_end(tag.name()).ok()?;
                let body = xml.get(span.start as usize..span.end as usize)?;
                return Some(Element {
                    tag,
                    body,
                    range: start..reader.buffer_position() as usize,
                    body_start: Some(span.start as usize),
                });
            }
            Event::Empty(tag) => {
                return Some(Element {
                    tag,
                    body: "",
                    range: start..reader.buffer_position() as usize,
                    body_start: None,
                });
            }
            Event::Eof => return None,
            _ => {}
        }
    })
}

#[derive(Default)]
struct Placeholder {
    index: u32,
    kind: String,
    frame: Frame,
}

impl Placeholder {
    fn from_shape(shape: &Element<'_>) -> Option<Self> {
        let ph = shape.child("nvSpPr")?.child("nvPr")?.child("ph")?;
        let xfrm = shape.child("spPr").and_then(|props| props.child("xfrm"));
        Some(Self {
            index: ph
                .attr("idx")
                .and_then(|value| value.parse().ok())
                .unwrap_or_default(),
            kind: ph.attr("type").unwrap_or_else(|| "obj".into()),
            frame: xfrm.as_ref().map(Frame::from_transform).unwrap_or_default(),
        })
    }

    fn master_kind(&self) -> &str {
        match self.kind.as_str() {
            "ctrTitle" => "title",
            "subTitle" | "obj" | "pic" | "tbl" | "chart" | "clipArt" | "dgm" | "media" => "body",
            kind => kind,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Frame {
    x: Option<f64>,
    y: Option<f64>,
    width: Option<f64>,
    height: Option<f64>,
}

impl Frame {
    fn from_transform(xfrm: &Element<'_>) -> Self {
        let offset = xfrm.child("off");
        let extent = xfrm.child("ext");
        Self {
            x: offset
                .as_ref()
                .and_then(|off| parse_attr_f64(&off.tag, "x")),
            y: offset
                .as_ref()
                .and_then(|off| parse_attr_f64(&off.tag, "y")),
            width: extent
                .as_ref()
                .and_then(|ext| parse_attr_f64(&ext.tag, "cx")),
            height: extent
                .as_ref()
                .and_then(|ext| parse_attr_f64(&ext.tag, "cy")),
        }
    }

    fn inherit(self, parent: Self) -> Self {
        Self {
            x: self.x.or(parent.x),
            y: self.y.or(parent.y),
            width: self.width.or(parent.width),
            height: self.height.or(parent.height),
        }
    }

    fn rect(self) -> Option<Rect> {
        Some(Rect::new(self.x?, self.y?, self.width?, self.height?))
    }
}

#[derive(Default)]
enum ColorMap {
    #[default]
    Inherit,
    Master,
    Override(HashMap<String, String>),
}

impl ColorMap {
    fn from_root(root: &Element<'_>) -> Self {
        if let Some(map) = root.child("clrMap") {
            return Self::Override(read_color_map(&map.tag));
        }
        let Some(wrapper) = root.child("clrMapOvr") else {
            return Self::Inherit;
        };
        if let Some(map) = wrapper.child("overrideClrMapping") {
            Self::Override(read_color_map(&map.tag))
        } else if wrapper.child("masterClrMapping").is_some() {
            Self::Master
        } else {
            Self::Inherit
        }
    }

    fn resolve<'a>(
        &'a self,
        parent: Option<&'a HashMap<String, String>>,
        master: Option<&'a HashMap<String, String>>,
    ) -> Option<&'a HashMap<String, String>> {
        match self {
            Self::Inherit => parent,
            Self::Master => master,
            Self::Override(map) => Some(map),
        }
    }
}

fn read_color_map(tag: &BytesStart<'_>) -> HashMap<String, String> {
    tag.attributes()
        .flatten()
        .filter_map(|attr| {
            Some((
                std::str::from_utf8(attr.key.local_name().as_ref())
                    .ok()?
                    .to_string(),
                attr.unescape_value().ok()?.into_owned(),
            ))
        })
        .collect()
}

enum ColorChoice {
    Fixed(Color),
    Scheme(String),
}

impl ColorChoice {
    fn read(element: &Element<'_>) -> Option<Self> {
        if elements(element.body).next().is_some() {
            // A solid background with DrawingML color transforms needs a
            // fuller color model before it can be represented faithfully.
            return None;
        }
        if element.is("srgbClr") {
            return Some(Self::Fixed(parse_hex_color(&element.attr("val")?)?));
        }
        if element.is("sysClr") {
            return Some(Self::Fixed(parse_hex_color(&element.attr("lastClr")?)?));
        }
        if element.is("schemeClr") {
            return element.attr("val").map(Self::Scheme);
        }
        None
    }

    fn solid(element: &Element<'_>) -> Option<Self> {
        Self::read(&elements(element.body).next()?)
    }

    fn resolve(
        &self,
        theme: &ThemePart,
        color_map: Option<&HashMap<String, String>>,
        placeholder: Option<Color>,
    ) -> Option<Color> {
        let key = match self {
            Self::Fixed(color) => return Some(*color),
            Self::Scheme(key) if key == "phClr" => return placeholder,
            Self::Scheme(key) => key,
        };
        let mapped = color_map
            .and_then(|map| map.get(key).map(String::as_str))
            .unwrap_or(match key.as_str() {
                "bg1" => "lt1",
                "tx1" => "dk1",
                "bg2" => "lt2",
                "tx2" => "dk2",
                _ => key,
            });
        theme.colors.get(mapped).copied()
    }
}

enum Background {
    Solid(ColorChoice),
    Reference(u32, Option<ColorChoice>),
    NoFill,
    Unsupported,
}

impl Background {
    fn from_common_slide_data(common: &Element<'_>) -> Option<Self> {
        let bg = common.child("bg")?;
        if let Some(props) = bg.child("bgPr") {
            if props.child("noFill").is_some() {
                return Some(Self::NoFill);
            }
            if let Some(color) = props
                .child("solidFill")
                .and_then(|solid| ColorChoice::solid(&solid))
            {
                return Some(Self::Solid(color));
            }
        } else if let Some(reference) = bg.child("bgRef") {
            if let Some(index) = reference
                .attr("idx")
                .and_then(|index| index.parse::<u32>().ok())
            {
                return Some(match index {
                    0 | 1000 => Self::NoFill,
                    _ => Self::Reference(index, ColorChoice::solid(&reference)),
                });
            }
        }
        Some(Self::Unsupported)
    }

    fn resolve(
        &self,
        theme: &ThemePart,
        color_map: Option<&HashMap<String, String>>,
    ) -> Option<Color> {
        match self {
            Self::Solid(choice) => choice.resolve(theme, color_map, None),
            Self::Reference(index, placeholder) => {
                let (index, fills) = if *index >= 1001 {
                    (*index - 1001, &theme.background_fills)
                } else {
                    (*index - 1, &theme.regular_fills)
                };
                let fill = fills.get(index as usize)?.as_ref()?;
                let color = placeholder
                    .as_ref()
                    .and_then(|value| value.resolve(theme, color_map, None));
                fill.resolve(theme, color_map, color)
            }
            Self::NoFill | Self::Unsupported => None,
        }
    }
}

#[derive(Default)]
pub(crate) struct ThemePart {
    pub theme: Theme,
    colors: HashMap<String, Color>,
    regular_fills: Vec<Option<ColorChoice>>,
    background_fills: Vec<Option<ColorChoice>>,
}

impl ThemePart {
    pub(crate) fn read_presentation(
        archive: &mut ZipArchive<Cursor<&[u8]>>,
        presentation_path: &str,
    ) -> Option<Self> {
        let path = read_parent(archive, presentation_path, REL_TYPE_THEME)?;
        Self::parse(&read_entry_to_string(archive, &path).ok()?)
    }

    pub(crate) fn parse(xml: &str) -> Option<Self> {
        let root = elements(xml).next()?;
        let theme_elements = root.child("themeElements")?;
        let colors = theme_elements
            .child("clrScheme")
            .into_iter()
            .flat_map(|scheme| elements(scheme.body))
            .filter_map(|slot| {
                let ColorChoice::Fixed(color) = ColorChoice::solid(&slot)? else {
                    return None;
                };
                Some((
                    String::from_utf8(slot.tag.local_name().as_ref().to_vec()).ok()?,
                    color,
                ))
            })
            .collect::<HashMap<_, _>>();
        let mut theme = Theme::default();
        if let Some(color) = colors.get("lt1").or_else(|| colors.get("bg1")) {
            theme.background = *color;
        }
        if let Some(color) = colors.get("accent1") {
            theme.accent_color = *color;
        }
        if let Some(fonts) = theme_elements.child("fontScheme") {
            if let Some(font) = fonts
                .child("majorFont")
                .and_then(|font| font.child("latin"))
                .and_then(|latin| latin.attr("typeface"))
            {
                theme.heading_font = font;
            }
            if let Some(font) = fonts
                .child("minorFont")
                .and_then(|font| font.child("latin"))
                .and_then(|latin| latin.attr("typeface"))
            {
                theme.body_font = font;
            }
        }
        let fmt = theme_elements.child("fmtScheme");
        let read_fills = |name| {
            fmt.as_ref()
                .and_then(|fmt| fmt.child(name))
                .into_iter()
                .flat_map(|list| elements(list.body))
                .map(|fill| {
                    if fill.is("solidFill") {
                        ColorChoice::solid(&fill)
                    } else {
                        None
                    }
                })
                .collect()
        };
        Some(Self {
            theme,
            colors,
            regular_fills: read_fills("fillStyleLst"),
            background_fills: read_fills("bgFillStyleLst"),
        })
    }
}

struct TemplatePart {
    placeholders: Vec<Placeholder>,
    background: Option<Background>,
    color_map: ColorMap,
    parent_path: Option<String>,
}

impl TemplatePart {
    fn read(
        archive: &mut ZipArchive<Cursor<&[u8]>>,
        path: &str,
        parent_type: &str,
    ) -> Option<Self> {
        let xml = read_entry_to_string(archive, path).ok()?;
        let root = elements(&xml).next()?;
        let common = root.child("cSld")?;
        let placeholders = common
            .child("spTree")
            .into_iter()
            .flat_map(|tree| elements(tree.body))
            .filter(|shape| shape.is("sp"))
            .filter_map(|shape| Placeholder::from_shape(&shape))
            .collect();
        Some(Self {
            placeholders,
            background: Background::from_common_slide_data(&common),
            color_map: ColorMap::from_root(&root),
            parent_path: read_parent(archive, path, parent_type),
        })
    }
}

fn read_parent(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    path: &str,
    parent_type: &str,
) -> Option<String> {
    let xml = read_entry_to_string(archive, &rels_path_for(path)).ok()?;
    let rels = parse_rels(&xml).ok()?;
    find_rel_by_type(&rels, parent_type)?.resolve(&base_dir(path))
}

#[derive(Default)]
pub(crate) struct InheritanceParts {
    layouts: HashMap<String, Option<TemplatePart>>,
    masters: HashMap<String, Option<TemplatePart>>,
    themes: HashMap<String, Option<ThemePart>>,
}

impl InheritanceParts {
    pub(crate) fn for_saved_slide<'a>(
        &'a mut self,
        archive: &mut ZipArchive<Cursor<&[u8]>>,
        slide_path: &str,
    ) -> SlideInheritance<'a> {
        let path = read_parent(archive, slide_path, REL_TYPE_SLIDE_LAYOUT);
        self.for_slide(archive, path.as_deref())
    }

    pub(crate) fn for_slide<'a>(
        &'a mut self,
        archive: &mut ZipArchive<Cursor<&[u8]>>,
        layout_path: Option<&str>,
    ) -> SlideInheritance<'a> {
        let layout = layout_path.and_then(|path| {
            self.layouts
                .entry(path.to_owned())
                .or_insert_with(|| TemplatePart::read(archive, path, REL_TYPE_SLIDE_MASTER))
                .as_ref()
        });
        let master = layout
            .and_then(|layout| layout.parent_path.as_deref())
            .and_then(|path| {
                self.masters
                    .entry(path.to_owned())
                    .or_insert_with(|| TemplatePart::read(archive, path, REL_TYPE_THEME))
                    .as_ref()
            });
        let theme = master
            .and_then(|master| master.parent_path.as_deref())
            .and_then(|path| {
                self.themes
                    .entry(path.to_owned())
                    .or_insert_with(|| ThemePart::parse(&read_entry_to_string(archive, path).ok()?))
                    .as_ref()
            });
        SlideInheritance {
            layout,
            master,
            theme,
        }
    }
}

#[derive(Default)]
pub(crate) struct SlideInheritance<'a> {
    layout: Option<&'a TemplatePart>,
    master: Option<&'a TemplatePart>,
    pub theme: Option<&'a ThemePart>,
}

impl SlideInheritance<'_> {
    pub(crate) fn text_frame(&self, xml: &str) -> Option<Rect> {
        let slide = Placeholder::from_shape(&elements(xml).next()?)?;
        if let Some(frame) = slide.frame.rect() {
            return Some(frame);
        }
        let layout = self
            .layout?
            .placeholders
            .iter()
            .find(|ph| ph.index == slide.index)?;
        let master = self.master.and_then(|master| {
            master
                .placeholders
                .iter()
                .find(|ph| ph.kind == layout.master_kind())
        });
        slide
            .frame
            .inherit(layout.frame)
            .inherit(master.map_or(Frame::default(), |ph| ph.frame))
            .rect()
    }

    /// Returns an opaque background and whether a specified fill could not be
    /// rendered. An unsupported local fill still overrides inherited fills.
    pub(crate) fn background(
        &self,
        xml: &str,
        presentation_theme: &ThemePart,
    ) -> (Option<Color>, bool) {
        let Some(root) = elements(xml).next() else {
            return (None, false);
        };
        let slide_background = root
            .child("cSld")
            .and_then(|common| Background::from_common_slide_data(&common));
        let master_map = self
            .master
            .and_then(|master| master.color_map.resolve(None, None));
        let layout_map = self.layout.map_or(master_map, |layout| {
            layout.color_map.resolve(master_map, master_map)
        });
        let slide_map = ColorMap::from_root(&root);
        let effective_map = slide_map.resolve(layout_map, master_map);
        let theme = self.theme.unwrap_or(presentation_theme);
        let background = slide_background
            .as_ref()
            .or_else(|| self.layout.and_then(|layout| layout.background.as_ref()))
            .or_else(|| self.master.and_then(|master| master.background.as_ref()));
        match background {
            Some(Background::NoFill) => (Some(Color::white()), false),
            None => (self.theme.map(|part| part.theme.background), false),
            Some(bg) => {
                let resolved = bg.resolve(theme, effective_map);
                (
                    resolved.or_else(|| self.theme.map(|part| part.theme.background)),
                    resolved.is_none(),
                )
            }
        }
    }
}

pub(crate) fn is_text_placeholder(xml: &str) -> bool {
    let Some(shape) = elements(xml).next() else {
        return false;
    };
    shape.is("sp") && shape.child("txBody").is_some() && Placeholder::from_shape(&shape).is_some()
}

/// Gives a converted slide an explicit solid native background without
/// changing its layout or master.
pub(crate) fn set_slide_background(xml: &str, color: Color) -> Option<String> {
    let root = elements(xml).next()?;
    let data = root.child("cSld")?;
    let offset = root.body_start? + data.body_start?;
    let range = data.child("bg").map_or(0..0, |node| node.range);
    let mut output = xml.to_string();
    output.replace_range(
        offset + range.start..offset + range.end,
        &format!(
            r#"<p:bg xmlns:p="{}" xmlns:a="{}"><p:bgPr><a:solidFill><a:srgbClr val="{:02X}{:02X}{:02X}"/></a:solidFill></p:bgPr></p:bg>"#,
            crate::P_NS, crate::A_NS, color.r, color.g, color.b
        ),
    );
    Some(output)
}

/// Materialize a user-edited frame in the slide's shape properties. Keep
/// the placeholder association and the surrounding unmodeled properties.
pub(crate) fn set_text_placeholder_frame(xml: &str, frame: Rect) -> Result<Option<String>> {
    let Some(shape) = elements(xml).next() else {
        return Ok(None);
    };
    let Some((shape_start, props)) = shape.body_start.zip(shape.child("spPr")) else {
        return Ok(None);
    };
    let existing = props.child("xfrm");
    let mut writer = Writer::new(Vec::new());
    if props.body_start.is_none() {
        writer.write_event(Event::Start(props.tag.borrow()))?;
    }
    let mut transform = existing
        .as_ref()
        .map_or_else(|| BytesStart::new("a:xfrm"), |element| element.tag.borrow());
    if existing.is_none() {
        transform.push_attribute(("xmlns:a", crate::A_NS));
    }
    let qualified_name = transform.name();
    let name = std::str::from_utf8(qualified_name.as_ref())
        .map_err(|_| Error::Save("invalid placeholder transform element".into()))?;
    let prefix = name
        .rsplit_once(':')
        .map_or(String::new(), |(prefix, _)| format!("{prefix}:"));
    writer.write_event(Event::Start(transform.borrow()))?;
    let mut offset = BytesStart::new(format!("{prefix}off"));
    let x = frame.x.round().to_string();
    let y = frame.y.round().to_string();
    offset.push_attribute(("x", x.as_str()));
    offset.push_attribute(("y", y.as_str()));
    writer.write_event(Event::Empty(offset))?;
    let mut extent = BytesStart::new(format!("{prefix}ext"));
    let width = frame.width.round().to_string();
    let height = frame.height.round().to_string();
    extent.push_attribute(("cx", width.as_str()));
    extent.push_attribute(("cy", height.as_str()));
    writer.write_event(Event::Empty(extent))?;
    writer.write_event(Event::End(transform.to_end()))?;
    let (base, range) = if let Some(props_start) = props.body_start {
        (
            shape_start + props_start,
            existing.map_or(0..0, |element| element.range),
        )
    } else {
        writer.write_event(Event::End(props.tag.to_end()))?;
        (shape_start, props.range)
    };
    let replacement = String::from_utf8(writer.into_inner())
        .map_err(|_| Error::Save("invalid placeholder transform XML".into()))?;
    let mut result = xml.to_string();
    result.replace_range(base + range.start..base + range.end, &replacement);
    Ok(Some(result))
}
