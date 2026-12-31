//! Native notes-slide parts and preservation of non-body placeholders.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::ops::Range;

use quick_xml::{events::Event, Reader, Writer};
use slides_core::{ListStyle, Paragraph, Run, Slide};
use zip::ZipArchive;

use crate::error::{Error, Result};
use crate::ledger::LossLedger;
use crate::load::{
    attr_by_local_name, parse_text_box, read_entry_to_bytes, read_entry_to_string, rels_path_for,
    SlideRels,
};
use crate::media::relative_target;
use crate::package::{
    parse_rels, write_rels, ContentTypes, Rel, REL_TYPE_HYPERLINK, REL_TYPE_NOTES_SLIDE,
    REL_TYPE_SLIDE, REL_TYPE_SLIDE_MASTER, REL_TYPE_THEME,
};
use crate::{A_NS, P_NS, R_NS};

pub(crate) const REL_TYPE_NOTES_MASTER: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesMaster";
const CT_NOTES_SLIDE: &str =
    "application/vnd.openxmlformats-officedocument.presentationml.notesSlide+xml";
const CT_NOTES_MASTER: &str =
    "application/vnd.openxmlformats-officedocument.presentationml.notesMaster+xml";
const CT_THEME: &str = "application/vnd.openxmlformats-officedocument.theme+xml";

const GROUP: &str =
    "<p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>";

#[derive(Debug, Clone)]
pub(crate) struct NoteState {
    plain: String,
    rich: Option<Vec<Paragraph>>,
}

impl From<&Slide> for NoteState {
    fn from(slide: &Slide) -> Self {
        Self {
            plain: slide.notes.clone(),
            rich: slide.rich_notes.clone(),
        }
    }
}

impl NoteState {
    pub(crate) fn matches(&self, slide: &Slide) -> bool {
        self.rich == slide.rich_notes && (self.rich.is_some() || self.plain == slide.notes)
    }
}

pub(crate) fn paragraph_text(paragraphs: &[Paragraph]) -> String {
    paragraphs
        .iter()
        .map(|paragraph| {
            paragraph
                .runs
                .iter()
                .map(|run| run.text.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn plain_paragraphs(text: &str) -> Vec<Paragraph> {
    text.split('\n')
        .map(|line| Paragraph {
            runs: vec![Run::new(line)],
            ..Default::default()
        })
        .collect()
}

pub(crate) fn has_formatting(paragraphs: &[Paragraph]) -> bool {
    paragraphs.iter().any(|paragraph| {
        paragraph.list_style != ListStyle::None
            || paragraph.style != Default::default()
            || paragraph.runs.iter().any(|run| {
                let plain = Run::new(&run.text);
                run != &plain
            })
    })
}

pub(crate) fn load_notes(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    slide_path: &str,
    ledger: &mut LossLedger,
) -> Result<Option<Vec<Paragraph>>> {
    let rels = read_rels(archive, slide_path)?;
    let Some(path) = target_by_type(slide_path, &rels, REL_TYPE_NOTES_SLIDE) else {
        return Ok(None);
    };
    let xml = read_entry_to_string(archive, &path)?;
    let location = body_location(&xml)?;
    let Some(body) = location.text_body else {
        return Ok(None);
    };
    let links = read_rels(archive, &path)
        .unwrap_or_default()
        .into_iter()
        .filter(|rel| rel.rel_type == REL_TYPE_HYPERLINK && rel.is_external())
        .map(|rel| (rel.id, rel.target))
        .collect();
    let rels = SlideRels {
        hyperlink_by_rid: links,
        ..Default::default()
    };
    Ok(Some(
        parse_text_box(&xml[body], slide_path, &rels, ledger)?.paragraphs,
    ))
}

fn read_rels(archive: &mut ZipArchive<Cursor<&[u8]>>, part: &str) -> Result<Vec<Rel>> {
    let path = rels_path_for(part);
    if archive.index_for_name(&path).is_none() {
        return Ok(Vec::new());
    }
    parse_rels(&read_entry_to_string(archive, &path)?)
}

fn target_by_type(part: &str, rels: &[Rel], kind: &str) -> Option<String> {
    let base = part.rsplit_once('/').map_or("", |(base, _)| base);
    rels.iter()
        .filter(|rel| rel.rel_type == kind)
        .find_map(|rel| rel.resolve(base))
}

#[derive(Default)]
struct BodyLocation {
    text_body: Option<Range<usize>>,
    body_shape_end: Option<usize>,
    tree_end: Option<usize>,
    max_shape_id: u32,
}

#[derive(Default)]
struct ShapeLocation {
    placeholder: Option<String>,
    text_body: Option<Range<usize>>,
}

/// Select the notes body, excluding the slide number, headers and footers.
/// Accept a lone untyped text shape for older notes producers.
fn body_location(xml: &str) -> Result<BodyLocation> {
    let mut reader = Reader::from_str(xml);
    let mut depth = 0;
    let mut tree_depth = None;
    let mut shape = None::<ShapeLocation>;
    let mut text_start = None;
    let mut fallback = None;
    let mut untyped_bodies = 0;
    let mut location = BodyLocation::default();
    loop {
        let start = reader.buffer_position() as usize;
        let event = reader.read_event()?;
        let top_shape = tree_depth == Some(depth);
        let shape_child = tree_depth.is_some_and(|tree| depth == tree + 1);
        match event {
            Event::Start(ref element) | Event::Empty(ref element) => {
                match element.local_name().as_ref() {
                    b"spTree" if tree_depth.is_none() => tree_depth = Some(depth + 1),
                    b"sp" if top_shape && matches!(event, Event::Start(_)) => {
                        shape = Some(ShapeLocation::default());
                    }
                    b"cNvPr" => {
                        if let Some(id) =
                            attr_by_local_name(element, "id").and_then(|id| id.parse().ok())
                        {
                            location.max_shape_id = location.max_shape_id.max(id);
                        }
                    }
                    b"ph" => {
                        if let Some(shape) = &mut shape {
                            shape.placeholder = Some(
                                attr_by_local_name(element, "type").unwrap_or_else(|| "obj".into()),
                            );
                        }
                    }
                    b"txBody" if shape_child && shape.is_some() => {
                        if matches!(event, Event::Empty(_)) {
                            if let Some(shape) = &mut shape {
                                shape.text_body = Some(start..reader.buffer_position() as usize);
                            }
                        } else {
                            text_start = Some(start);
                        }
                    }
                    _ => {}
                }
                depth += usize::from(matches!(event, Event::Start(_)));
            }
            Event::End(element) => {
                depth -= 1;
                match element.local_name().as_ref() {
                    b"txBody" if tree_depth.is_some_and(|tree| depth == tree + 1) => {
                        if let (Some(shape), Some(body_start)) = (&mut shape, text_start.take()) {
                            shape.text_body = Some(body_start..reader.buffer_position() as usize);
                        }
                    }
                    b"sp" if tree_depth == Some(depth) => {
                        if let Some(shape) = shape.take() {
                            if shape.placeholder.as_deref() == Some("body")
                                && location.body_shape_end.is_none()
                            {
                                location.text_body = shape.text_body;
                                location.body_shape_end = Some(start);
                            } else if shape.placeholder.is_none() && shape.text_body.is_some() {
                                fallback = shape.text_body;
                                untyped_bodies += 1;
                            }
                        }
                    }
                    b"spTree" if tree_depth == Some(depth + 1) => {
                        location.tree_end = Some(start);
                        break;
                    }
                    _ => {}
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if location.body_shape_end.is_none() && untyped_bodies == 1 {
        location.text_body = fallback;
    }
    Ok(location)
}

fn text_body_xml(paragraphs: &[Paragraph], links: &HashMap<String, String>) -> Result<String> {
    let mut writer = Writer::new(Vec::new());
    for paragraph in paragraphs {
        crate::save::write_paragraph(&mut writer, paragraph, links)?;
    }
    let body = String::from_utf8_lossy(writer.get_ref());
    let body = if body.is_empty() { "<a:p/>" } else { &body };
    Ok(format!("<p:txBody xmlns:p=\"{P_NS}\" xmlns:a=\"{A_NS}\" xmlns:r=\"{R_NS}\"><a:bodyPr/><a:lstStyle/>{body}</p:txBody>"))
}

fn body_shape(id: u32, text_body: &str) -> String {
    format!("<p:sp xmlns:p=\"{P_NS}\" xmlns:a=\"{A_NS}\"><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"Notes\"/><p:cNvSpPr/><p:nvPr><p:ph type=\"body\" idx=\"1\"/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"685800\" y=\"914400\"/><a:ext cx=\"5486400\" cy=\"6400800\"/></a:xfrm></p:spPr>{text_body}</p:sp>")
}

fn patch_notes(
    xml: &str,
    paragraphs: &[Paragraph],
    links: &HashMap<String, String>,
) -> Result<Vec<u8>> {
    let location = body_location(xml)?;
    let mut output = xml.to_string();
    if let Some(body) = location.text_body {
        if xml[body.clone()].ends_with("/>") {
            output.replace_range(body, &text_body_xml(paragraphs, links)?);
        } else {
            // Keep body properties, list defaults and every sibling shape.
            let mut writer = Writer::new(Vec::new());
            crate::save::write_patched_text_body(
                &mut writer,
                &xml[body.clone()],
                paragraphs,
                links,
                true,
            )?;
            output.replace_range(body, &String::from_utf8_lossy(writer.get_ref()));
        }
    } else if let Some(end) = location.body_shape_end {
        output.insert_str(end, &text_body_xml(paragraphs, links)?);
    } else if let Some(end) = location.tree_end {
        output.insert_str(
            end,
            &body_shape(
                location.max_shape_id.saturating_add(1),
                &text_body_xml(paragraphs, links)?,
            ),
        );
    } else {
        return Err(Error::MissingPart("notes shape tree".into()));
    }
    Ok(output.into_bytes())
}

fn free_part(
    archive: &ZipArchive<Cursor<&[u8]>>,
    parts: &HashMap<String, Vec<u8>>,
    stem: &str,
) -> String {
    (1..)
        .map(|index| format!("{stem}{index}.xml"))
        .find(|path| {
            archive.index_for_name(path).is_none()
                && archive.index_for_name(&rels_path_for(path)).is_none()
                && !parts.contains_key(path)
        })
        .expect("an integer larger than the package size is available")
}

fn rel(id: &str, owner: &str, kind: &str, target: &str) -> Rel {
    Rel {
        id: id.into(),
        rel_type: kind.into(),
        target: relative_target(owner, target),
        target_mode: None,
    }
}

pub(crate) fn master_path(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    presentation_path: &str,
    rels: &[Rel],
    parts: &mut HashMap<String, Vec<u8>>,
    content_types: &mut ContentTypes,
) -> Result<(String, Option<Rel>)> {
    if let Some(path) = target_by_type(presentation_path, rels, REL_TYPE_NOTES_MASTER) {
        return Ok((path, None));
    }
    let path = free_part(archive, parts, "ppt/notesMasters/notesMaster");
    let theme_source = target_by_type(presentation_path, rels, REL_TYPE_THEME).or_else(|| {
        content_types
            .overrides
            .iter()
            .filter(|(_, ty)| ty.ends_with(".theme+xml"))
            .map(|(part, _)| part.trim_start_matches('/'))
            .min()
            .map(str::to_string)
    });
    // PowerPoint expects the notes master and slide master to own separate
    // theme parts, even when the notes use the same palette and fonts.
    let theme = free_part(archive, parts, "ppt/theme/theme");
    let theme_bytes = theme_source
        .and_then(|source| read_entry_to_bytes(archive, &source).ok())
        .unwrap_or_else(|| crate::blank_theme_xml().into_bytes());
    parts.insert(theme.clone(), theme_bytes);
    content_types.ensure_override(&theme, CT_THEME);
    let master = format!("<p:notesMaster xmlns:p=\"{P_NS}\" xmlns:a=\"{A_NS}\"><p:cSld><p:spTree>{GROUP}</p:spTree></p:cSld><p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" accent1=\"accent1\" accent2=\"accent2\" accent3=\"accent3\" accent4=\"accent4\" accent5=\"accent5\" accent6=\"accent6\" hlink=\"hlink\" folHlink=\"folHlink\"/><p:notesStyle/></p:notesMaster>");
    parts.insert(path.clone(), master.into_bytes());
    parts.insert(
        rels_path_for(&path),
        write_rels(&[rel("rId1", &path, REL_TYPE_THEME, &theme)])?,
    );
    content_types.ensure_override(&path, CT_NOTES_MASTER);
    let master_rel = rel(
        &crate::save::next_rel_id(rels),
        presentation_path,
        REL_TYPE_NOTES_MASTER,
        &path,
    );
    Ok((path, Some(master_rel)))
}

/// PowerPoint repairs packages whose notes master shares the slide master's
/// theme. Give existing notes masters their own theme on save, including when
/// the slides and notes themselves had no edits.
pub(crate) fn split_shared_master_themes(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    presentation_path: &str,
    parts: &mut HashMap<String, Vec<u8>>,
    content_types: &mut ContentTypes,
) -> Result<()> {
    let Ok(presentation_rels) = read_rels(archive, presentation_path) else {
        return Ok(());
    };
    let master_paths = |kind| {
        presentation_rels
            .iter()
            .filter(move |rel| rel.rel_type == kind)
            .filter_map(|rel| resolve_internal_target(rel, presentation_path))
    };
    let mut slide_themes = HashSet::new();
    for master in master_paths(REL_TYPE_SLIDE_MASTER) {
        if archive.index_for_name(&master).is_none() {
            continue;
        }
        if let Ok(rels) = read_rels(archive, &master) {
            if let Some((_, theme)) = master_theme(&rels, &master) {
                slide_themes.insert(theme);
            }
        }
    }
    if slide_themes.is_empty() {
        return Ok(());
    }

    for master in master_paths(REL_TYPE_NOTES_MASTER) {
        let rels_path = rels_path_for(&master);
        if archive.index_for_name(&master).is_none() || parts.contains_key(&rels_path) {
            continue;
        }
        let Ok(xml) = read_entry_to_string(archive, &rels_path) else {
            continue;
        };
        let Ok(rels) = parse_rels(&xml) else {
            continue;
        };
        let Some((theme_rel, source)) = master_theme(&rels, &master) else {
            continue;
        };
        if !slide_themes.contains(&source)
            || archive.index_for_name(&source).is_none()
            || content_types.content_type_for(&source) != Some(CT_THEME)
        {
            continue;
        }

        // Keep the new part beside the old one so the copied sidecar's
        // relative targets continue to resolve to the original dependencies.
        let stem = source
            .rsplit_once('/')
            .map_or_else(|| "theme".into(), |(dir, _)| format!("{dir}/theme"));
        let theme = free_theme_part(archive, parts, content_types, &stem);
        let target = relative_target(&master, &theme);
        let Some(patched) = replace_theme_target(&xml, &theme_rel.id, &target) else {
            continue;
        };
        let source_rels = rels_path_for(&source);
        if archive.index_for_name(&source_rels).is_some() {
            let theme_rels = rels_path_for(&theme);
            let bytes = read_entry_to_bytes(archive, &source_rels)?;
            if let Some(ty) = content_types
                .overrides
                .get(&format!("/{source_rels}"))
                .cloned()
            {
                content_types.ensure_override(&theme_rels, &ty);
            }
            parts.insert(theme_rels, bytes);
        }
        parts.insert(theme.clone(), read_entry_to_bytes(archive, &source)?);
        parts.insert(rels_path, patched);
        content_types.ensure_override(&theme, CT_THEME);
    }
    Ok(())
}

fn resolve_internal_target(rel: &Rel, owner: &str) -> Option<String> {
    if rel.target.is_empty()
        || rel.target.contains([':', '#', '?'])
        || rel
            .target_mode
            .as_deref()
            .is_some_and(|mode| mode != "Internal")
    {
        return None;
    }
    let base = owner.rsplit_once('/').map_or("", |(base, _)| base);
    rel.resolve(base)
}

fn master_theme<'a>(rels: &'a [Rel], master: &str) -> Option<(&'a Rel, String)> {
    let mut themes = rels.iter().filter(|rel| rel.rel_type == REL_TYPE_THEME);
    let theme = themes.next()?;
    if themes.next().is_some()
        || theme.id.is_empty()
        || rels.iter().filter(|rel| rel.id == theme.id).count() != 1
    {
        return None;
    }
    Some((theme, resolve_internal_target(theme, master)?))
}

fn free_theme_part(
    archive: &ZipArchive<Cursor<&[u8]>>,
    parts: &HashMap<String, Vec<u8>>,
    content_types: &ContentTypes,
    stem: &str,
) -> String {
    let reserved: HashSet<_> = archive
        .file_names()
        .chain(parts.keys().map(String::as_str))
        .chain(
            content_types
                .overrides
                .keys()
                .map(|name| name.trim_start_matches('/')),
        )
        .map(str::to_ascii_lowercase)
        .collect();
    (1..)
        .map(|index| format!("{stem}{index}.xml"))
        .find(|path| {
            !reserved.contains(&path.to_ascii_lowercase())
                && !reserved.contains(&rels_path_for(path).to_ascii_lowercase())
        })
        .expect("an integer larger than the package size is available")
}

fn replace_theme_target(xml: &str, id: &str, target: &str) -> Option<Vec<u8>> {
    let mut reader = Reader::from_str(xml);
    loop {
        match reader.read_event().ok()? {
            Event::Start(start) | Event::Empty(start)
                if start.local_name().as_ref() == b"Relationship"
                    && attr_by_local_name(&start, "Id").as_deref() == Some(id) =>
            {
                let mut target_value = None;
                for attr in start.attributes() {
                    let attr = attr.ok()?;
                    if attr.key.as_ref() == b"Target" {
                        target_value = Some(attr.value);
                    }
                }
                let Cow::Borrowed(value) = target_value? else {
                    return None;
                };
                // Slice-backed quick-xml events borrow the raw attribute value
                // directly from the input. Preserve the rest of the XML verbatim.
                let offset = (value.as_ptr() as usize).checked_sub(xml.as_ptr() as usize)?;
                let range = offset..offset + value.len();
                xml.get(range.clone())?;
                let mut output = xml.to_owned();
                output.replace_range(range, &quick_xml::escape::escape(target));
                return Some(output.into_bytes());
            }
            Event::Eof => return None,
            _ => {}
        }
    }
}

pub(crate) fn save_slide_notes(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    slide_path: &str,
    slide: &Slide,
    master: Option<&str>,
    parts: &mut HashMap<String, Vec<u8>>,
    rels_additions: &mut HashMap<String, Vec<Rel>>,
    content_types: &mut ContentTypes,
) -> Result<()> {
    let slide_rels = read_rels(archive, slide_path)?;
    let source_path = target_by_type(slide_path, &slide_rels, REL_TYPE_NOTES_SLIDE);
    let source = source_path
        .as_deref()
        .map(|path| read_entry_to_string(archive, path))
        .transpose()?;
    let path =
        source_path.unwrap_or_else(|| free_part(archive, parts, "ppt/notesSlides/notesSlide"));
    let mut notes_rels = read_rels(archive, &path)?;
    let mut link_rids: HashMap<_, _> = notes_rels
        .iter()
        .filter(|rel| rel.rel_type == REL_TYPE_HYPERLINK && rel.is_external())
        .map(|rel| (rel.target.clone(), rel.id.clone()))
        .collect();
    let plain;
    let paragraphs = if let Some(rich) = &slide.rich_notes {
        rich
    } else {
        plain = plain_paragraphs(&slide.notes);
        &plain
    };

    let original_rel_count = notes_rels.len();
    for link in paragraphs
        .iter()
        .flat_map(|paragraph| &paragraph.runs)
        .filter_map(|run| run.link.as_ref())
    {
        link_rids.entry(link.url.clone()).or_insert_with(|| {
            let id = crate::save::next_rel_id(&notes_rels);
            notes_rels.push(Rel {
                id: id.clone(),
                rel_type: REL_TYPE_HYPERLINK.into(),
                target: link.url.clone(),
                target_mode: Some("External".into()),
            });
            id
        });
    }

    let xml = if let Some(source) = source {
        patch_notes(&source, paragraphs, &link_rids)?
    } else {
        let master =
            master.ok_or_else(|| Error::MissingRelationship(REL_TYPE_NOTES_MASTER.into()))?;
        for (kind, target) in [
            (REL_TYPE_SLIDE, slide_path),
            (REL_TYPE_NOTES_MASTER, master),
        ] {
            notes_rels.push(rel(
                &crate::save::next_rel_id(&notes_rels),
                &path,
                kind,
                target,
            ));
        }
        let additions = rels_additions.entry(rels_path_for(slide_path)).or_default();
        let mut assigned = slide_rels;
        assigned.extend_from_slice(additions);
        additions.push(rel(
            &crate::save::next_rel_id(&assigned),
            slide_path,
            REL_TYPE_NOTES_SLIDE,
            &path,
        ));
        let body = body_shape(2, &text_body_xml(paragraphs, &link_rids)?);
        format!("<p:notes xmlns:p=\"{P_NS}\" xmlns:a=\"{A_NS}\"><p:cSld><p:spTree>{GROUP}{body}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:notes>").into_bytes()
    };
    if notes_rels.len() != original_rel_count {
        parts.insert(rels_path_for(&path), write_rels(&notes_rels)?);
    }
    content_types.ensure_override(&path, CT_NOTES_SLIDE);
    parts.insert(path, xml);
    Ok(())
}

pub(crate) fn has_notes_part(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    slide_path: &str,
) -> Result<bool> {
    let rels = read_rels(archive, slide_path)?;
    Ok(target_by_type(slide_path, &rels, REL_TYPE_NOTES_SLIDE).is_some())
}
