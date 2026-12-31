//! PPTX loading: convert an OOXML package into a `slides-core` deck.

use std::collections::HashMap;
use std::io::{BufRead, Write};

use quick_xml::events::{BytesStart, Event};
use quick_xml::name::QName;
use quick_xml::{Reader, Writer};
use slides_core::{
    BorderEdge, Color, Crop, DashStyle, Deck, Fill, GeometricShape, HeadingLevel, ImageShape, Link,
    ListStyle, MediaEntry, MediaStore, Outline, Paragraph, ParagraphAlignment, ParagraphSpacing,
    ParagraphStyle, PassthroughObject, Rect, Run, Shadow, Shape, Slide, SlideSize, Style,
    TabAlignment, TabStop, TableBorders, TableCell, TableError, TableRow, TableShape, TextBox,
    Transform, VerticalAlign, MAX_TABLE_COLS, MAX_TABLE_ROWS,
};

use crate::chart::{is_chart_frame, parse_chart_frame};
use crate::error::{Error, Result};
use crate::geometry;
use crate::inheritance::{InheritanceParts, SlideInheritance, ThemePart};
use crate::ledger::{LossLedger, LossWarning};
use crate::media as pkgmedia;
use crate::package::{
    find_rel_by_type, parse_rels, Rel, REL_TYPE_CHART, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE,
    REL_TYPE_MANIFEST, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SLIDE, REL_TYPE_SLIDE_LAYOUT,
    REL_TYPE_THEME,
};

pub(crate) const SHAPE_ELEMENT_NAMES: &[&str] =
    &["sp", "pic", "graphicFrame", "cxnSp", "grpSp", "contentPart"];

/// Opens and validates a PPTX ZIP archive.
pub fn open_and_validate(bytes: &[u8]) -> Result<zip::ZipArchive<std::io::Cursor<&[u8]>>> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))?;

    const MAX_ENTRY: u64 = 50 * 1024 * 1024;
    const MAX_TOTAL: u64 = 500 * 1024 * 1024;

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

/// Reads a ZIP entry by path into a UTF-8 string.
pub fn read_entry_to_string(
    archive: &mut zip::ZipArchive<std::io::Cursor<&[u8]>>,
    path: &str,
) -> Result<String> {
    let mut file = archive.by_name(path)?;
    let mut buf = Vec::with_capacity(file.size() as usize);
    std::io::copy(&mut file, &mut buf)?;
    String::from_utf8(buf).map_err(|_| Error::UnsupportedFormat(format!("non-utf8 part: {path}")))
}

/// Reads a ZIP entry by path into raw bytes.
pub fn read_entry_to_bytes(
    archive: &mut zip::ZipArchive<std::io::Cursor<&[u8]>>,
    path: &str,
) -> Result<Vec<u8>> {
    let mut file = archive.by_name(path)?;
    let mut buf = Vec::with_capacity(file.size() as usize);
    std::io::copy(&mut file, &mut buf)?;
    Ok(buf)
}

/// Resolved relationships for a single slide: media embeddings, hyperlinks, and
/// chart part references.
#[derive(Debug, Default, Clone)]
pub(crate) struct SlideRels {
    /// Path of the layout applied to the slide.
    pub layout_path: Option<String>,
    /// `r:embed` relationship id -> media content key (into `deck.media`).
    pub media_by_rid: HashMap<String, String>,
    /// media content key -> relationship id (the inverse of [`Self::media_by_rid`]).
    pub rid_by_media: HashMap<String, String>,
    /// `r:id` -> hyperlink target URL for external hyperlinks on the slide.
    pub hyperlink_by_rid: HashMap<String, String>,
    /// `r:id` -> chart part path for chart relationships on the slide.
    pub chart_by_rid: HashMap<String, String>,
    /// `r:id` -> original chart part bytes for chart relationships on the slide.
    pub chart_bytes_by_rid: HashMap<String, Vec<u8>>,
}

/// Loads every image referenced by a slide's relationships into the deck media
/// store, resolves hyperlink targets and chart part references, returning the
/// resolved relationship mapping.
///
/// Each image part is ingested through `slides_media` (MIME sniff, EXIF strip,
/// size/dimension caps) and stored under a content-addressed key. A failure to
/// ingest a single part is recorded as a loss warning rather than aborting the
/// whole load.
fn load_slide_rels(
    archive: &mut zip::ZipArchive<std::io::Cursor<&[u8]>>,
    slide_path: &str,
    media: &mut MediaStore,
    ledger: &mut LossLedger,
) -> Result<SlideRels> {
    let rels_path = rels_path_for(slide_path);
    let rels_xml = match read_entry_to_string(archive, &rels_path) {
        Ok(xml) => xml,
        Err(_) => return Ok(SlideRels::default()),
    };
    let rels = parse_rels(&rels_xml)?;
    let base = base_dir(slide_path);
    let mut out = SlideRels {
        layout_path: find_rel_by_type(&rels, REL_TYPE_SLIDE_LAYOUT)
            .and_then(|rel| rel.resolve(&base)),
        ..SlideRels::default()
    };

    for rel in &rels {
        if rel.rel_type == REL_TYPE_HYPERLINK && rel.is_external() {
            out.hyperlink_by_rid
                .insert(rel.id.clone(), rel.target.clone());
        }
    }

    for rel in rels.iter().filter(|r| r.rel_type == REL_TYPE_IMAGE) {
        let Some(part_path) = rel.resolve(&base) else {
            continue;
        };
        let bytes = match read_entry_to_bytes(archive, &part_path) {
            Ok(bytes) => bytes,
            Err(err) => {
                ledger.add(LossWarning::new(
                    slide_path,
                    format!("could not read media part {part_path}: {err}"),
                ));
                continue;
            }
        };
        let ingested = match slides_media::ingest(&bytes, &slides_media::IngestOptions::default()) {
            Ok(img) => img,
            Err(err) => {
                ledger.add(LossWarning::new(
                    slide_path,
                    format!("image ingest failed for {part_path}: {err}"),
                ));
                continue;
            }
        };
        let key = pkgmedia::media_key(&ingested.bytes);
        if !media.contains_key(&key) {
            media.insert(
                key.clone(),
                MediaEntry {
                    mime: ingested.mime.to_string(),
                    bytes: ingested.bytes,
                    width: ingested.width,
                    height: ingested.height,
                },
            );
        }
        out.media_by_rid.insert(rel.id.clone(), key.clone());
        out.rid_by_media.insert(key, rel.id.clone());
    }

    for rel in rels.iter().filter(|r| r.rel_type == REL_TYPE_CHART) {
        let Some(part_path) = rel.resolve(&base) else {
            continue;
        };
        match read_entry_to_bytes(archive, &part_path) {
            Ok(bytes) => {
                out.chart_by_rid.insert(rel.id.clone(), part_path);
                out.chart_bytes_by_rid.insert(rel.id.clone(), bytes);
            }
            Err(err) => {
                ledger.add(LossWarning::new(
                    slide_path,
                    format!("could not read chart part {part_path}: {err}"),
                ));
            }
        }
    }

    Ok(out)
}

/// Result of loading a PPTX package.
#[derive(Debug)]
pub(crate) struct LoadResult {
    pub deck: Deck,
    pub package_rels: Vec<Rel>,
    pub slide_paths: HashMap<String, String>,
    pub shape_package_ids: HashMap<String, HashMap<String, String>>,
    pub manifest_path: Option<String>,
    pub loss_ledger: LossLedger,
    /// For each slide (keyed by its part path), a map from a media content key
    /// (into `deck.media`) to the OOXML relationship id that resolves it. Used
    /// by the saver to emit `<a:blip r:embed="...">` for modeled images.
    pub slide_media_rids: HashMap<String, HashMap<String, String>>,
    /// For each slide (keyed by its part path), a map from shape index to the
    /// chart part path that backs a chart shape. Used by the saver to know
    /// which chart XML to patch.
    pub chart_source_parts: HashMap<String, HashMap<usize, String>>,
    /// Original bytes of every chart part encountered during load, keyed by
    /// part path. Used by the saver to preserve unedited charts byte-for-byte.
    pub original_chart_bytes: HashMap<String, Vec<u8>>,
    /// For each slide (keyed by its part path), a map from chart part path to
    /// the relationship id that resolves it. Used by the saver to emit
    /// `<c:chart r:id="...">` for modeled charts.
    pub slide_chart_rids: HashMap<String, HashMap<String, String>>,
}

/// Loads a PPTX package into a [`Deck`] plus package metadata.
pub fn load(bytes: &[u8]) -> Result<LoadResult> {
    let mut archive = open_and_validate(bytes)?;

    let package_rels_xml = read_entry_to_string(&mut archive, "_rels/.rels")?;
    let package_rels = parse_rels(&package_rels_xml)?;

    let presentation_rel = find_rel_by_type(&package_rels, REL_TYPE_OFFICE_DOCUMENT)
        .ok_or_else(|| Error::MissingRelationship(REL_TYPE_OFFICE_DOCUMENT.to_string()))?;
    let presentation_path = presentation_rel
        .resolve("")
        .ok_or_else(|| Error::MissingPart("ppt/presentation.xml".to_string()))?;

    let presentation_rels_path = rels_path_for(&presentation_path);
    let presentation_rels_xml = read_entry_to_string(&mut archive, &presentation_rels_path)?;
    let presentation_rels = parse_rels(&presentation_rels_xml)?;

    let (slide_rids, slide_size) =
        parse_presentation(&read_entry_to_string(&mut archive, &presentation_path)?)?;
    let slide_path_by_rid: HashMap<String, String> = presentation_rels
        .iter()
        .filter(|r| r.rel_type == REL_TYPE_SLIDE)
        .filter_map(|r| {
            r.resolve(&base_dir(&presentation_path))
                .map(|path| (r.id.clone(), path))
        })
        .collect();

    let theme_path = presentation_rels
        .iter()
        .find(|r| r.rel_type == REL_TYPE_THEME)
        .and_then(|r| r.resolve(&base_dir(&presentation_path)));

    let manifest_path = package_rels
        .iter()
        .find(|r| r.rel_type == REL_TYPE_MANIFEST)
        .and_then(|r| r.resolve(""));
    let manifest_xml = manifest_path
        .as_deref()
        .and_then(|path| read_entry_to_string(&mut archive, path).ok());
    let rich_note_slides: std::collections::HashSet<String> = manifest_xml
        .as_deref()
        .map(|xml| parse_manifest_collection(xml, "richNoteSlides"))
        .unwrap_or_default()
        .into_iter()
        .collect();

    let mut deck = Deck::new();
    deck.slide_size = slide_size;
    let mut ledger = LossLedger::new();
    let mut slide_paths = HashMap::new();
    let mut slide_media_rids: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut chart_source_parts: HashMap<String, HashMap<usize, String>> = HashMap::new();
    let mut original_chart_bytes: HashMap<String, Vec<u8>> = HashMap::new();
    let mut slide_chart_rids: HashMap<String, HashMap<String, String>> = HashMap::new();

    let presentation_theme = theme_path
        .and_then(|path| read_entry_to_string(&mut archive, &path).ok())
        .and_then(|xml| ThemePart::parse(&xml))
        .unwrap_or_default();
    deck.theme = presentation_theme.theme.clone();
    let mut inheritance_parts = InheritanceParts::default();

    for rid in slide_rids {
        let Some(slide_path) = slide_path_by_rid.get(&rid) else {
            ledger.add(LossWarning::new(
                &rid,
                format!("could not resolve slide relationship {rid}"),
            ));
            continue;
        };
        let slide_rels = load_slide_rels(&mut archive, slide_path, &mut deck.media, &mut ledger)?;
        let slide_xml = read_entry_to_string(&mut archive, slide_path)?;
        let inheritance =
            inheritance_parts.for_slide(&mut archive, slide_rels.layout_path.as_deref());
        if deck.slides.is_empty() {
            if let Some(theme) = inheritance.theme {
                deck.theme = theme.theme.clone();
            }
        }
        let mut slide = parse_slide(
            &slide_xml,
            slide_path,
            &slide_rels,
            &inheritance,
            &mut ledger,
            &mut chart_source_parts,
            &mut original_chart_bytes,
        )?;
        let (background, unsupported) = inheritance.background(&slide_xml, &presentation_theme);
        slide.background = background;
        if unsupported {
            ledger.add(LossWarning::new(
                slide_path,
                "unsupported slide background; original XML preserved",
            ));
        }
        slide.id = slide_path.to_string();
        if let Ok(Some(paragraphs)) =
            crate::notes::load_notes(&mut archive, slide_path, &mut ledger)
        {
            slide.notes = crate::notes::paragraph_text(&paragraphs);
            if rich_note_slides.contains(slide_path) || crate::notes::has_formatting(&paragraphs) {
                slide.rich_notes = Some(paragraphs);
            }
        }
        slide_paths.insert(slide_path.to_string(), slide_path.to_string());
        slide_media_rids.insert(slide_path.to_string(), slide_rels.rid_by_media);
        slide_chart_rids.insert(
            slide_path.to_string(),
            slide_rels
                .chart_by_rid
                .into_iter()
                .map(|(rid, part)| (part, rid))
                .collect(),
        );
        deck.slides.push(slide);
    }

    // Load comments, sections and stable model shape IDs from the optional manifest.
    let mut shape_package_ids: HashMap<String, HashMap<String, String>> = HashMap::new();
    if let Some(xml) = manifest_xml.as_deref() {
        deck.comments = parse_manifest_collection(xml, "comments");
        deck.sections = parse_manifest_collection(xml, "sections");
        let mappings: Vec<crate::session::ShapeIdMapping> =
            parse_manifest_collection(xml, "shapeIds");
        let mut by_path: HashMap<String, HashMap<String, String>> = HashMap::new();
        for mapping in mappings {
            if !mapping.model_id.is_empty()
                && (mapping.package_id.parse::<u32>().is_ok_and(|id| id > 0)
                    || is_positional_shape_id(&mapping.package_id))
            {
                by_path
                    .entry(mapping.slide_path)
                    .or_default()
                    .insert(mapping.package_id, mapping.model_id);
            }
        }
        for slide in &mut deck.slides {
            if let Some(ids) = by_path.get(&slide.id) {
                for shape in &mut slide.shapes {
                    if let Some(model_id) = ids.get(shape.id()) {
                        shape_package_ids
                            .entry(slide.id.clone())
                            .or_default()
                            .insert(model_id.clone(), shape.id().to_string());
                        shape.set_id(model_id.clone());
                    }
                }
            }
        }
    }

    Ok(LoadResult {
        deck,
        package_rels,
        slide_paths,
        shape_package_ids,
        manifest_path,
        loss_ledger: ledger,
        slide_media_rids,
        chart_source_parts,
        original_chart_bytes,
        slide_chart_rids,
    })
}

pub(crate) fn base_dir(part: &str) -> String {
    std::path::Path::new(part)
        .parent()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default()
}

pub(crate) fn rels_path_for(part: &str) -> String {
    let base = base_dir(part);
    let file_name = std::path::Path::new(part)
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    if base.is_empty() {
        "_rels/.rels".to_string()
    } else {
        format!("{base}/_rels/{file_name}.rels")
    }
}

pub(crate) fn parse_presentation(xml: &str) -> Result<(Vec<String>, Option<SlideSize>)> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut rids = Vec::new();
    let mut size = None;
    let mut depth = 0usize;

    loop {
        let event = reader.read_event_into(&mut buf)?;
        match &event {
            Event::Start(e) | Event::Empty(e) => {
                let local = e.local_name();
                if local.as_ref() == b"sldId" {
                    if let Some(rid) = rel_attribute(e, "id") {
                        rids.push(rid);
                    }
                }
                if local.as_ref() == b"sldSz" && depth == 1 {
                    if let (Some(width), Some(height)) =
                        (parse_attr_f64(e, "cx"), parse_attr_f64(e, "cy"))
                    {
                        if width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0 {
                            size = Some(SlideSize {
                                width_emu: width,
                                height_emu: height,
                            });
                        }
                    }
                }
                if matches!(event, Event::Start(_)) {
                    depth += 1;
                }
            }
            Event::End(_) => depth = depth.saturating_sub(1),
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok((rids, size))
}

fn parse_slide(
    xml: &str,
    slide_id: &str,
    slide_rels: &SlideRels,
    inheritance: &SlideInheritance<'_>,
    ledger: &mut LossLedger,
    chart_source_parts: &mut HashMap<String, HashMap<usize, String>>,
    original_chart_bytes: &mut HashMap<String, Vec<u8>>,
) -> Result<Slide> {
    let mut reader = Reader::from_str(xml);
    // Shape XML is copied from this reader before its text is parsed. Trimming
    // here would remove meaningful spaces at the boundaries of adjacent runs.
    reader.config_mut().trim_text(false);
    let mut buf = Vec::new();
    let mut shapes: Vec<Shape> = Vec::new();
    let mut shape_ids: Vec<String> = Vec::new();
    let mut in_sp_tree = false;
    // `p:transition` (child of `p:cSld`) and `p:timing` (child of `p:sld`)
    // both live outside `p:spTree`. We capture their raw XML here and parse
    // them after the shape walk so build-in targets can resolve to shape
    // indices.
    let mut transition_xml: Option<String> = None;
    let mut timing_xml: Option<String> = None;

    loop {
        match reader.read_event_into(&mut buf)? {
            Event::Start(e) => {
                let local = qname_str(e.name());
                if local == "spTree" {
                    in_sp_tree = true;
                } else if !in_sp_tree && local == "transition" {
                    let start = e.into_owned();
                    let mut captured = Vec::new();
                    let mut writer = Writer::new(&mut captured);
                    copy_element(&mut reader, &start, &mut writer, &mut buf)?;
                    transition_xml = Some(String::from_utf8_lossy(&captured).into_owned());
                } else if !in_sp_tree && local == "timing" {
                    let start = e.into_owned();
                    let mut captured = Vec::new();
                    let mut writer = Writer::new(&mut captured);
                    copy_element(&mut reader, &start, &mut writer, &mut buf)?;
                    timing_xml = Some(String::from_utf8_lossy(&captured).into_owned());
                } else if in_sp_tree && SHAPE_ELEMENT_NAMES.contains(&local.as_str()) {
                    let start = e.into_owned();
                    let mut captured = Vec::new();
                    let mut writer = Writer::new(&mut captured);
                    copy_element(&mut reader, &start, &mut writer, &mut buf)?;
                    let captured_str = String::from_utf8_lossy(&captured).into_owned();

                    // Shapes are assigned to the model in document order; record
                    // the OOXML `p:cNvPr` id of each so build-in animations can
                    // resolve their `spTgt spid` back to a shape index.
                    shape_ids.push(extract_id(&captured_str, shapes.len()));

                    if local == "pic" {
                        match parse_pic(&captured_str, slide_rels) {
                            Some(image) => shapes.push(Shape::Image(image)),
                            None => {
                                ledger.add(LossWarning::new(
                                    slide_id,
                                    format!("preserved {local} as opaque object; not editable"),
                                ));
                                let frame = parse_frame(&captured_str);
                                shapes.push(Shape::Passthrough(PassthroughObject {
                                    id: extract_id(&captured_str, shapes.len()),
                                    label: local.clone(),
                                    source_part: slide_id.to_string(),
                                    raw_bytes: captured,
                                    frame,
                                }));
                            }
                        }
                    } else if local == "sp" {
                        if let Some(geometric) = parse_geometric(&captured_str) {
                            shapes.push(Shape::Geometric(geometric));
                        } else if captured_str.contains("<p:txBody") {
                            match parse_text_box(&captured_str, slide_id, slide_rels, ledger) {
                                Ok(mut text_box) => {
                                    if let Some(frame) = inheritance.text_frame(&captured_str) {
                                        text_box.frame = frame;
                                    }
                                    shapes.push(Shape::TextBox(text_box));
                                }
                                Err(err) => {
                                    ledger.add(LossWarning::new(
                                        slide_id,
                                        format!("failed to parse text box: {err}"),
                                    ));
                                    let frame = parse_frame(&captured_str);
                                    shapes.push(Shape::Passthrough(PassthroughObject {
                                        id: extract_id(&captured_str, shapes.len()),
                                        label: local,
                                        source_part: slide_id.to_string(),
                                        raw_bytes: captured,
                                        frame,
                                    }));
                                }
                            }
                        } else {
                            ledger.add(LossWarning::new(
                                slide_id,
                                format!("preserved {local} as opaque object; not editable"),
                            ));
                            let frame = parse_frame(&captured_str);
                            shapes.push(Shape::Passthrough(PassthroughObject {
                                id: extract_id(&captured_str, shapes.len()),
                                label: local,
                                source_part: slide_id.to_string(),
                                raw_bytes: captured,
                                frame,
                            }));
                        }
                    } else if local == "graphicFrame" {
                        if let Some(table) =
                            parse_table(&captured_str, slide_id, slide_rels, ledger)
                        {
                            shapes.push(Shape::Table(table));
                        } else if let Some(chart) = parse_chart_frame(
                            &captured_str,
                            slide_id,
                            &slide_rels.chart_by_rid,
                            &slide_rels.chart_bytes_by_rid,
                            shapes.len(),
                            ledger,
                            chart_source_parts,
                            original_chart_bytes,
                        ) {
                            shapes.push(Shape::Chart(chart));
                        } else {
                            let is_chart = is_chart_frame(&captured_str);
                            if is_chart {
                                ledger.add(LossWarning::new(
                                    slide_id,
                                    "chart preserved as opaque object; not editable".to_string(),
                                ));
                            } else {
                                ledger.add(LossWarning::new(
                                    slide_id,
                                    format!("preserved {local} as opaque object; not editable"),
                                ));
                            }
                            let frame = parse_frame(&captured_str);
                            shapes.push(Shape::Passthrough(PassthroughObject {
                                id: extract_id(&captured_str, shapes.len()),
                                label: local,
                                source_part: slide_id.to_string(),
                                raw_bytes: captured,
                                frame,
                            }));
                        }
                    } else {
                        ledger.add(LossWarning::new(
                            slide_id,
                            format!("preserved {local} as opaque object; not editable"),
                        ));
                        let frame = parse_frame(&captured_str);
                        shapes.push(Shape::Passthrough(PassthroughObject {
                            id: extract_id(&captured_str, shapes.len()),
                            label: local,
                            source_part: slide_id.to_string(),
                            raw_bytes: captured,
                            frame,
                        }));
                    }
                }
            }
            Event::End(e) => {
                if qname_str(e.name()) == "spTree" {
                    in_sp_tree = false;
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }

    // Assign the extracted OOXML `p:cNvPr` ids to each shape so Magic Move can
    // match shapes across slides by stable id. `shape_ids` is parallel to
    // `shapes` in document order. Passthrough objects already carry their id;
    // assigning again is harmless (same value) and keeps every variant
    // consistent.
    for (shape, id) in shapes.iter_mut().zip(shape_ids.iter()) {
        shape.set_id(id.clone());
    }

    // Map OOXML shape ids (p:cNvPr id) to model shape indices (document order).
    let id_to_index: HashMap<String, usize> = shape_ids
        .iter()
        .enumerate()
        .map(|(index, id)| (id.clone(), index))
        .collect();

    let transition = match transition_xml.as_deref() {
        Some(xml) => crate::transition::parse_transition(xml, slide_id, ledger),
        None => None,
    };
    let animation = match timing_xml.as_deref() {
        Some(xml) => crate::transition::parse_animation(xml, &id_to_index, slide_id, ledger),
        None => None,
    };

    Ok(Slide {
        id: String::new(),
        notes: String::new(),
        shapes,
        background: None,
        animation,
        transition,
        rich_notes: None,
        layout_ref: None,
        reduce_motion: None,
        rehearsed_duration_ms: None,
    })
}

pub(crate) fn copy_element<R, W>(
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
            Event::Eof => return Err(Error::MissingPart("truncated slide XML".into())),
        }
        buf.clear();
    }
    Ok(())
}

fn read_paragraph_extension(e: &BytesStart<'_>, style: &mut ParagraphStyle) {
    style.heading = match attr_by_local_name(e, "heading").as_deref() {
        Some("h1") => Some(HeadingLevel::H1),
        Some("h2") => Some(HeadingLevel::H2),
        Some("h3") => Some(HeadingLevel::H3),
        Some("h4") => Some(HeadingLevel::H4),
        Some("h5") => Some(HeadingLevel::H5),
        Some("h6") => Some(HeadingLevel::H6),
        _ => None,
    };
    style.blockquote = parse_bool_attr(e, "blockquote").unwrap_or(false);
    style.code_block = parse_bool_attr(e, "codeBlock").unwrap_or(false);
    style.code_step_ranges = attr_by_local_name(e, "codeStepRanges");
}

#[derive(Clone, Copy)]
enum ParagraphLayoutElement {
    LineSpacing,
    SpaceBefore,
    SpaceAfter,
    TabList,
}

impl ParagraphLayoutElement {
    fn from_xml(local: &str) -> Option<Self> {
        match local {
            "lnSpc" => Some(Self::LineSpacing),
            "spcBef" => Some(Self::SpaceBefore),
            "spcAft" => Some(Self::SpaceAfter),
            "tabLst" => Some(Self::TabList),
            _ => None,
        }
    }

    fn spacing(self, style: &mut ParagraphStyle) -> Option<&mut Option<ParagraphSpacing>> {
        match self {
            Self::LineSpacing => Some(&mut style.line_spacing),
            Self::SpaceBefore => Some(&mut style.space_before),
            Self::SpaceAfter => Some(&mut style.space_after),
            Self::TabList => None,
        }
    }
}

#[derive(Default)]
struct ParagraphLayoutReader {
    depth: usize,
    current: Option<ParagraphLayoutElement>,
    saw_spacing_value: bool,
    malformed: bool,
}

impl ParagraphLayoutReader {
    fn start(&mut self, local: &str, e: &BytesStart<'_>, style: &mut ParagraphStyle, empty: bool) {
        match self.depth {
            0 => {
                self.current = ParagraphLayoutElement::from_xml(local);
                self.saw_spacing_value = false;
                if matches!(self.current, Some(ParagraphLayoutElement::TabList)) {
                    if style.tab_stops.is_some() {
                        self.malformed = true;
                    }
                    style.tab_stops.get_or_insert_with(Vec::new);
                }
            }
            1 => {
                if let Some(current) = self.current {
                    if let Some(target) = current.spacing(style) {
                        let spacing = match (local, parse_attr_u32(e, "val")) {
                            ("spcPts", Some(value)) => Some(ParagraphSpacing::Points(value)),
                            ("spcPct", Some(value)) => Some(ParagraphSpacing::Percent(value)),
                            _ => None,
                        };
                        self.malformed |=
                            self.saw_spacing_value || spacing.is_none() || target.is_some();
                        self.saw_spacing_value = true;
                        if target.is_none() {
                            *target = spacing;
                        }
                    } else if let ("tab", Some(tab), Some(stops)) =
                        (local, parse_tab_stop(e), &mut style.tab_stops)
                    {
                        stops.push(tab);
                    } else {
                        self.malformed = true;
                    }
                }
            }
            _ if self.current.is_some() => self.malformed = true,
            _ => {}
        }
        self.depth += 1;
        if empty {
            self.end();
        }
    }

    fn end(&mut self) {
        self.depth = self.depth.saturating_sub(1);
        if self.depth == 0 {
            if let Some(element) = self.current.take() {
                self.malformed |=
                    !matches!(element, ParagraphLayoutElement::TabList) && !self.saw_spacing_value;
            }
        }
    }
}

fn parse_tab_stop(e: &BytesStart<'_>) -> Option<TabStop> {
    let position = attr_by_local_name(e, "pos")?.parse().ok()?;
    let alignment = match attr_by_local_name(e, "algn").as_deref() {
        Some("l") => TabAlignment::Left,
        Some("ctr") => TabAlignment::Center,
        Some("r") => TabAlignment::Right,
        Some("dec") => TabAlignment::Decimal,
        _ => return None,
    };
    Some(TabStop {
        position,
        alignment,
    })
}

fn read_default_tab_size(
    e: &BytesStart<'_>,
    style: &mut ParagraphStyle,
    layout: &mut ParagraphLayoutReader,
) {
    if let Some(value) = attr_by_local_name(e, "defTabSz") {
        style.default_tab_size = value.parse().ok();
        layout.malformed |= style.default_tab_size.is_none();
    }
}

pub(crate) fn parse_text_box(
    xml: &str,
    slide_id: &str,
    slide_rels: &SlideRels,
    ledger: &mut LossLedger,
) -> Result<TextBox> {
    parse_text_body(xml, slide_id, slide_rels, ledger, true)
}

fn parse_text_body(
    xml: &str,
    slide_id: &str,
    slide_rels: &SlideRels,
    ledger: &mut LossLedger,
    infer_code_from_font: bool,
) -> Result<TextBox> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut buf = Vec::new();

    let mut paragraphs = Vec::new();
    let mut frame: Option<Rect> = None;

    let mut current_paragraph: Option<(Vec<Run>, ListStyle, u32, ParagraphAlignment)> = None;
    let mut current_run_text = String::new();
    let mut current_run_bold = false;
    let mut current_run_italic = false;
    let mut current_run_underline = false;
    let mut current_run_strikethrough = false;
    let mut current_run_vertical_align = VerticalAlign::Baseline;
    let mut current_run_hlink_rid: Option<String> = None;
    let mut current_run_font: Option<String> = None;
    let mut current_run_code = false;
    let mut explicit_run_code = None;
    let mut paragraph_extra = ParagraphStyle::default();
    let mut paragraph_layout = ParagraphLayoutReader::default();
    let mut in_style_extension = false;
    let mut current_run_size = None;
    let mut current_run_color: Option<Color> = None;
    let mut in_run_properties = false;

    let mut in_xfrm = false;
    let mut in_ppr = false;
    let mut in_text = false;

    let mut off: Option<(f64, f64)> = None;
    let mut ext: Option<(f64, f64)> = None;

    loop {
        match reader.read_event_into(&mut buf)? {
            Event::Start(e) => {
                let local = qname_str(e.name());
                if in_ppr {
                    paragraph_layout.start(&local, &e, &mut paragraph_extra, false);
                }
                match local.as_str() {
                    "xfrm" => in_xfrm = true,
                    "off" if in_xfrm => {
                        off = Some((
                            parse_attr_f64(&e, "x").unwrap_or(0.0),
                            parse_attr_f64(&e, "y").unwrap_or(0.0),
                        ));
                    }
                    "ext" if in_xfrm => {
                        ext = Some((
                            parse_attr_f64(&e, "cx").unwrap_or(0.0),
                            parse_attr_f64(&e, "cy").unwrap_or(0.0),
                        ));
                    }
                    "p" => {
                        paragraph_extra = ParagraphStyle::default();
                        current_paragraph =
                            Some((Vec::new(), ListStyle::None, 0, ParagraphAlignment::Left))
                    }
                    "pPr" => {
                        in_ppr = true;
                        read_default_tab_size(&e, &mut paragraph_extra, &mut paragraph_layout);
                        if let Some(ref mut para) = current_paragraph {
                            para.2 = parse_attr_u32(&e, "lvl").unwrap_or(0);
                            para.3 = match attr_by_local_name(&e, "algn").as_deref() {
                                Some("ctr") => ParagraphAlignment::Center,
                                Some("r") => ParagraphAlignment::Right,
                                _ => ParagraphAlignment::Left,
                            };
                        }
                    }
                    "ext"
                        if (in_ppr || in_run_properties)
                            && attr_by_local_name(&e, "uri").as_deref()
                                == Some(crate::TEXT_STYLE_EXTENSION_URI) =>
                    {
                        in_style_extension = true
                    }
                    "paragraph" if in_ppr && in_style_extension => {
                        read_paragraph_extension(&e, &mut paragraph_extra)
                    }
                    "run" if in_run_properties && in_style_extension => {
                        explicit_run_code = parse_bool_attr(&e, "code")
                    }
                    "buAutoNum" if in_ppr => {
                        if let Some(ref mut para) = current_paragraph {
                            para.1 = ListStyle::Ordered;
                        }
                    }
                    "buChar" if in_ppr => {
                        if let Some(ref mut para) = current_paragraph {
                            para.1 = ListStyle::Unordered;
                        }
                    }
                    "buNone" if in_ppr => {
                        if let Some(ref mut para) = current_paragraph {
                            para.1 = ListStyle::None;
                        }
                    }
                    "r" | "fld" | "br" => {
                        current_run_text.clear();
                        current_run_bold = false;
                        current_run_italic = false;
                        current_run_underline = false;
                        current_run_strikethrough = false;
                        current_run_vertical_align = VerticalAlign::Baseline;
                        current_run_hlink_rid = None;
                        current_run_font = None;
                        current_run_code = false;
                        explicit_run_code = None;
                        current_run_size = None;
                        current_run_color = None;
                    }
                    "rPr" => {
                        in_run_properties = true;
                        current_run_size = parse_attr_f64(&e, "sz")
                            .filter(|size| size.is_finite() && *size > 0.0)
                            .map(|size| size * 127.0);
                        current_run_bold = parse_bool_attr(&e, "b").unwrap_or(false);
                        current_run_italic = parse_bool_attr(&e, "i").unwrap_or(false);
                        current_run_underline = parse_underline_attr(&e);
                        current_run_strikethrough = parse_strikethrough_attr(&e);
                        current_run_vertical_align = parse_vertical_align_attr(&e);
                    }
                    "srgbClr" if in_run_properties => {
                        current_run_color =
                            attr_by_local_name(&e, "val").and_then(|hex| parse_hex_color(&hex));
                    }
                    "hlinkClick" => {
                        if let Some(rid) = rel_attribute(&e, "id") {
                            current_run_hlink_rid = Some(rid);
                        }
                    }
                    "latin" | "cs" | "ea" => {
                        if let Some(typeface) = attr_by_local_name(&e, "typeface") {
                            if !typeface.is_empty() && current_run_font.is_none() {
                                current_run_font = Some(typeface.clone());
                                if is_code_font(&typeface) {
                                    current_run_code = true;
                                }
                            }
                        }
                    }
                    "t" => in_text = true,
                    _ => {}
                }
            }
            Event::Empty(e) => {
                let local = qname_str(e.name());
                if in_ppr {
                    paragraph_layout.start(&local, &e, &mut paragraph_extra, true);
                }
                match local.as_str() {
                    "off" if in_xfrm => {
                        off = Some((
                            parse_attr_f64(&e, "x").unwrap_or(0.0),
                            parse_attr_f64(&e, "y").unwrap_or(0.0),
                        ));
                    }
                    "ext" if in_xfrm => {
                        ext = Some((
                            parse_attr_f64(&e, "cx").unwrap_or(0.0),
                            parse_attr_f64(&e, "cy").unwrap_or(0.0),
                        ));
                    }
                    "br" => {
                        if let Some(ref mut para) = current_paragraph {
                            para.0.push(Run::new("\n"));
                        }
                    }
                    "p" => {
                        paragraphs.push(Paragraph {
                            runs: Vec::new(),
                            list_style: ListStyle::None,
                            ..Default::default()
                        });
                    }
                    "pPr" => {
                        read_default_tab_size(&e, &mut paragraph_extra, &mut paragraph_layout);
                        if let Some(ref mut para) = current_paragraph {
                            para.2 = parse_attr_u32(&e, "lvl").unwrap_or(0);
                            para.3 = match attr_by_local_name(&e, "algn").as_deref() {
                                Some("ctr") => ParagraphAlignment::Center,
                                Some("r") => ParagraphAlignment::Right,
                                _ => ParagraphAlignment::Left,
                            };
                        }
                    }
                    "paragraph" if in_ppr && in_style_extension => {
                        read_paragraph_extension(&e, &mut paragraph_extra)
                    }
                    "run" if in_run_properties && in_style_extension => {
                        explicit_run_code = parse_bool_attr(&e, "code")
                    }
                    "buAutoNum" if in_ppr => {
                        if let Some(ref mut para) = current_paragraph {
                            para.1 = ListStyle::Ordered;
                        }
                    }
                    "buChar" if in_ppr => {
                        if let Some(ref mut para) = current_paragraph {
                            para.1 = ListStyle::Unordered;
                        }
                    }
                    "buNone" if in_ppr => {
                        if let Some(ref mut para) = current_paragraph {
                            para.1 = ListStyle::None;
                        }
                    }
                    "r" => {
                        if let Some(ref mut para) = current_paragraph {
                            para.0.push(Run::default());
                        }
                    }
                    "rPr" => {
                        current_run_size = parse_attr_f64(&e, "sz")
                            .filter(|size| size.is_finite() && *size > 0.0)
                            .map(|size| size * 127.0);
                        current_run_bold = parse_bool_attr(&e, "b").unwrap_or(false);
                        current_run_italic = parse_bool_attr(&e, "i").unwrap_or(false);
                        current_run_underline = parse_underline_attr(&e);
                        current_run_strikethrough = parse_strikethrough_attr(&e);
                        current_run_vertical_align = parse_vertical_align_attr(&e);
                    }
                    "srgbClr" if in_run_properties => {
                        current_run_color =
                            attr_by_local_name(&e, "val").and_then(|hex| parse_hex_color(&hex));
                    }
                    "alpha" if in_run_properties => {
                        if let (Some(color), Some(alpha)) =
                            (&mut current_run_color, parse_attr_f64(&e, "val"))
                        {
                            color.a =
                                (alpha.clamp(0.0, 100_000.0) * 255.0 / 100_000.0).round() as u8;
                        }
                    }
                    "hlinkClick" => {
                        if let Some(rid) = rel_attribute(&e, "id") {
                            current_run_hlink_rid = Some(rid);
                        }
                    }
                    "latin" | "cs" | "ea" => {
                        if let Some(typeface) = attr_by_local_name(&e, "typeface") {
                            if !typeface.is_empty() && current_run_font.is_none() {
                                current_run_font = Some(typeface.clone());
                                if is_code_font(&typeface) {
                                    current_run_code = true;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            Event::Text(t) => {
                if in_text {
                    current_run_text.push_str(&t.unescape().unwrap_or_default());
                }
            }
            Event::End(e) => {
                let local = qname_str(e.name());
                if in_ppr && local != "pPr" {
                    paragraph_layout.end();
                }
                match local.as_str() {
                    "xfrm" => {
                        in_xfrm = false;
                        if let (Some((x, y)), Some((cx, cy))) = (off, ext) {
                            frame = Some(Rect::new(x, y, cx, cy));
                        }
                        off = None;
                        ext = None;
                    }
                    "p" => {
                        if let Some((runs, list_style, indent_level, alignment)) =
                            current_paragraph.take()
                        {
                            paragraphs.push(Paragraph {
                                runs,
                                list_style,
                                style: ParagraphStyle {
                                    indent_level,
                                    alignment,
                                    ..std::mem::take(&mut paragraph_extra)
                                },
                            });
                        }
                    }
                    "ext" if in_style_extension => in_style_extension = false,
                    "pPr" => in_ppr = false,
                    "rPr" => in_run_properties = false,
                    "r" | "fld" | "br" => {
                        if let Some(ref mut para) = current_paragraph {
                            let text = if local == "br" {
                                "\n".to_string()
                            } else {
                                std::mem::take(&mut current_run_text)
                            };
                            let link = resolve_hlink(
                                current_run_hlink_rid.take().as_deref(),
                                slide_id,
                                slide_rels,
                                ledger,
                            );
                            para.0.push(Run {
                                text,
                                bold: current_run_bold,
                                italic: current_run_italic,
                                underline: current_run_underline,
                                strikethrough: current_run_strikethrough,
                                vertical_align: current_run_vertical_align,
                                link,
                                code: explicit_run_code
                                    .unwrap_or(infer_code_from_font && current_run_code),
                                font_family: current_run_font.take(),
                                color: current_run_color.take(),
                                font_size: current_run_size.take(),
                            });
                            current_run_bold = false;
                            current_run_italic = false;
                            current_run_underline = false;
                            current_run_strikethrough = false;
                            current_run_vertical_align = VerticalAlign::Baseline;
                            current_run_font = None;
                            current_run_code = false;
                        }
                    }
                    "t" => in_text = false,
                    _ => {}
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }

    const UNSUPPORTED_LAYOUT: &str =
        "A text paragraph contains malformed or unsupported spacing or tab settings.";
    if paragraph_layout.malformed
        && !ledger
            .warnings()
            .iter()
            .any(|warning| warning.slide_id == slide_id && warning.message == UNSUPPORTED_LAYOUT)
    {
        ledger.add(LossWarning::new(slide_id, UNSUPPORTED_LAYOUT));
    }

    Ok(TextBox {
        id: String::new(),
        frame: frame.unwrap_or_else(|| Rect::new(0.0, 0.0, 0.0, 0.0)),
        paragraphs,
    })
}

/// Resolves a hyperlink relationship id to a [`Link`], recording a loss warning
/// when the URL fails the model's safety allowlist.
fn resolve_hlink(
    hlink_rid: Option<&str>,
    slide_id: &str,
    slide_rels: &SlideRels,
    ledger: &mut LossLedger,
) -> Option<Link> {
    let rid = hlink_rid?;
    let url = slide_rels.hyperlink_by_rid.get(rid)?;
    match Link::new(url) {
        Ok(link) => Some(link),
        Err(_) => {
            ledger.add(LossWarning::new(
                slide_id,
                format!(
                    "hyperlink URL '{url}' does not pass the link allowlist; preserved unchecked"
                ),
            ));
            Some(Link::new_unchecked(url))
        }
    }
}

fn parse_frame(xml: &str) -> Option<Rect> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut buf = Vec::new();

    let mut in_xfrm = false;
    let mut off: Option<(f64, f64)> = None;
    let mut ext: Option<(f64, f64)> = None;

    loop {
        match reader.read_event_into(&mut buf).ok()? {
            Event::Start(e) => {
                let local = qname_str(e.name());
                match local.as_str() {
                    "xfrm" => in_xfrm = true,
                    "off" if in_xfrm => {
                        off = Some((
                            parse_attr_f64(&e, "x").unwrap_or(0.0),
                            parse_attr_f64(&e, "y").unwrap_or(0.0),
                        ));
                    }
                    "ext" if in_xfrm => {
                        ext = Some((
                            parse_attr_f64(&e, "cx").unwrap_or(0.0),
                            parse_attr_f64(&e, "cy").unwrap_or(0.0),
                        ));
                    }
                    _ => {}
                }
            }
            Event::Empty(e) => {
                let local = qname_str(e.name());
                match local.as_str() {
                    "off" if in_xfrm => {
                        off = Some((
                            parse_attr_f64(&e, "x").unwrap_or(0.0),
                            parse_attr_f64(&e, "y").unwrap_or(0.0),
                        ));
                    }
                    "ext" if in_xfrm => {
                        ext = Some((
                            parse_attr_f64(&e, "cx").unwrap_or(0.0),
                            parse_attr_f64(&e, "cy").unwrap_or(0.0),
                        ));
                    }
                    _ => {}
                }
            }
            Event::End(e) => {
                if qname_str(e.name()) == "xfrm" {
                    in_xfrm = false;
                    if let (Some((x, y)), Some((cx, cy))) = (off, ext) {
                        return Some(Rect::new(x, y, cx, cy));
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }

    None
}

/// Parsed visual properties of a captured `p:sp` or `p:pic` element.
#[derive(Default)]
struct ShapeProps {
    transform: Option<Transform>,
    prst: Option<String>,
    adj_fraction: Option<f64>,
    fill: Option<Fill>,
    outline: Option<Outline>,
    shadow: Option<Shadow>,
    src_rect: Option<Crop>,
    blip_embed: Option<String>,
    /// Accessibility description (`descr` attribute of `<p:cNvPr>`), carried
    /// onto [`ImageShape::alt_text`] for pictures.
    descr: Option<String>,
}

/// Where a `<a:solidFill>` is currently being read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FillTarget {
    ShapeFill,
    Outline,
}

/// Scans a captured shape element and collects its modeled visual properties
/// (transform, preset geometry, fill, outline, shadow, image crop, and blip
/// relationship id).
fn parse_shape_props(captured: &str) -> ShapeProps {
    let mut reader = Reader::from_str(captured);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();

    let mut props = ShapeProps::default();

    let mut in_sp_pr = false;
    let mut in_blip_fill = false;
    let mut in_ln = false;
    let mut in_effect_lst = false;
    let mut in_outer_shdw = false;
    let mut solid_fill_target: Option<FillTarget> = None;

    let mut xfrm_rot: Option<f64> = None;
    let mut off: Option<(f64, f64)> = None;
    let mut ext: Option<(f64, f64)> = None;

    let mut shadow_blur: Option<f64> = None;
    let mut shadow_dist: Option<f64> = None;
    let mut shadow_dir: Option<f64> = None;
    let mut shadow_color: Option<Color> = None;
    let mut shadow_alpha: Option<f64> = None;

    let mut outline_w: Option<f64> = None;
    let mut outline_color: Option<Color> = None;
    let mut outline_dash: Option<DashStyle> = None;

    loop {
        let Ok(event) = reader.read_event_into(&mut buf) else {
            break;
        };
        match event {
            Event::Start(ref e) | Event::Empty(ref e) => {
                let local = qname_str(e.name());
                match local.as_str() {
                    "spPr" => in_sp_pr = true,
                    "blipFill" => in_blip_fill = true,
                    "cNvPr" => {
                        props.descr = attr_by_local_name(e, "descr").filter(|d| !d.is_empty());
                    }
                    "ln" if in_sp_pr => {
                        in_ln = true;
                        outline_w = parse_attr_f64(e, "w");
                    }
                    "effectLst" if in_sp_pr => in_effect_lst = true,
                    "outerShdw" if in_effect_lst => {
                        in_outer_shdw = true;
                        shadow_blur = parse_attr_f64(e, "blurRad");
                        shadow_dist = parse_attr_f64(e, "dist");
                        shadow_dir = parse_attr_f64(e, "dir");
                    }
                    "xfrm" => {
                        xfrm_rot = parse_attr_f64(e, "rot");
                    }
                    "off" => {
                        off = Some((
                            parse_attr_f64(e, "x").unwrap_or(0.0),
                            parse_attr_f64(e, "y").unwrap_or(0.0),
                        ));
                    }
                    "ext" => {
                        ext = Some((
                            parse_attr_f64(e, "cx").unwrap_or(0.0),
                            parse_attr_f64(e, "cy").unwrap_or(0.0),
                        ));
                    }
                    "prstGeom" => {
                        props.prst = attr_by_local_name(e, "prst");
                    }
                    "gd" if attr_by_local_name(e, "name").as_deref() == Some("adj") => {
                        if let Some(fmla) = attr_by_local_name(e, "fmla") {
                            props.adj_fraction = parse_adj_fmla(&fmla);
                        }
                    }
                    "solidFill" => {
                        if in_ln {
                            solid_fill_target = Some(FillTarget::Outline);
                        } else if in_sp_pr {
                            solid_fill_target = Some(FillTarget::ShapeFill);
                        }
                    }
                    "noFill" => {
                        if in_ln {
                            outline_dash = outline_dash.or(Some(DashStyle::Solid));
                            // noFill inside ln means no outline; mark color absent.
                            outline_color = None;
                        } else if in_sp_pr && !in_ln {
                            props.fill = None;
                        }
                    }
                    "srgbClr" => {
                        if let Some(hex) = attr_by_local_name(e, "val") {
                            let color = parse_hex_color(&hex);
                            if in_outer_shdw {
                                shadow_color = color;
                            } else if let Some(target) = solid_fill_target {
                                match target {
                                    FillTarget::ShapeFill => props.fill = color.map(Fill::Solid),
                                    FillTarget::Outline => outline_color = color,
                                }
                            }
                        }
                    }
                    "alpha" if in_outer_shdw => {
                        if let Some(val) = parse_attr_f64(e, "val") {
                            shadow_alpha = Some(val / 100_000.0);
                        }
                    }
                    "prstDash" if in_ln => {
                        outline_dash = attr_by_local_name(e, "val").as_deref().map(parse_dash);
                    }
                    "srcRect" if in_blip_fill => {
                        props.src_rect = Some(Crop {
                            left: parse_attr_f64(e, "l").map(|v| v / 100_000.0).unwrap_or(0.0),
                            top: parse_attr_f64(e, "t").map(|v| v / 100_000.0).unwrap_or(0.0),
                            right: parse_attr_f64(e, "r").map(|v| v / 100_000.0).unwrap_or(0.0),
                            bottom: parse_attr_f64(e, "b").map(|v| v / 100_000.0).unwrap_or(0.0),
                        });
                    }
                    "blip" => {
                        props.blip_embed = rel_attribute(e, "embed");
                    }
                    _ => {}
                }
            }
            Event::End(ref e) => {
                let local = qname_str(e.name());
                match local.as_str() {
                    "spPr" => {
                        in_sp_pr = false;
                        if let (Some((x, y)), Some((cx, cy))) = (off, ext) {
                            props.transform = Some(Transform {
                                frame: Rect::new(x, y, cx, cy),
                                rotation: xfrm_rot.map(|r| r / 60_000.0).unwrap_or(0.0),
                            });
                        }
                        off = None;
                        ext = None;
                        xfrm_rot = None;
                    }
                    "blipFill" => in_blip_fill = false,
                    "ln" => {
                        if in_ln {
                            in_ln = false;
                            if let Some(color) = outline_color.take() {
                                props.outline = Some(Outline {
                                    color,
                                    width_emu: outline_w.unwrap_or(0.0),
                                    dash: outline_dash.unwrap_or_default(),
                                });
                            }
                            outline_w = None;
                            outline_dash = None;
                        }
                    }
                    "effectLst" => in_effect_lst = false,
                    "outerShdw" => {
                        in_outer_shdw = false;
                        if let Some(color) = shadow_color.take() {
                            let dist = shadow_dist.unwrap_or(0.0);
                            let dir = shadow_dir.unwrap_or(0.0);
                            let theta = dir.to_radians() / 60_000.0;
                            props.shadow = Some(Shadow {
                                offset_x: dist * theta.cos(),
                                offset_y: dist * theta.sin(),
                                blur: shadow_blur.unwrap_or(0.0),
                                color,
                                opacity: shadow_alpha.unwrap_or(1.0),
                            });
                        }
                        shadow_blur = None;
                        shadow_dist = None;
                        shadow_dir = None;
                        shadow_alpha = None;
                    }
                    "solidFill" => {
                        solid_fill_target = None;
                    }
                    _ => {}
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }

    props
}

/// Parses an OOXML adjustment formula (`val <n>`) into a fraction.
fn parse_adj_fmla(fmla: &str) -> Option<f64> {
    let n = fmla.strip_prefix("val")?.trim();
    let n: f64 = n.parse().ok()?;
    Some(n / 100_000.0)
}

/// Maps an OOXML preset dash name to the model [`DashStyle`].
fn parse_dash(val: &str) -> DashStyle {
    match val {
        "dash" | "sysDash" | "lgDash" => DashStyle::Dash,
        "dot" | "sysDot" => DashStyle::Dot,
        "dashDot" | "sysDashDot" => DashStyle::DashDot,
        _ => DashStyle::Solid,
    }
}

/// Returns `true` when a captured shape element contains a non-empty `<a:t>`
/// text run (i.e. it carries editable text).
fn has_editable_text(captured: &str) -> bool {
    let bytes = captured.as_bytes();
    let mut i = 0usize;
    while let Some(rel) = find_subslice(bytes, b"<a:t", i) {
        i = rel + 4;
        // Require a tag-terminating delimiter so we don't match `<a:tbl`.
        let next = bytes.get(rel + 4).copied();
        if !matches!(
            next,
            Some(b'>') | Some(b' ') | Some(b'/') | Some(b'\t') | Some(b'\n')
        ) {
            continue;
        }
        let Some(gt) = find_subslice(bytes, b">", rel) else {
            break;
        };
        let close = match find_subslice(bytes, b"</a:t>", gt + 1) {
            Some(c) => c,
            None => break,
        };
        let text = &captured[gt + 1..close];
        if !text.trim().is_empty() {
            return true;
        }
        i = close + 5;
    }
    false
}

/// Finds the next occurrence of `needle` in `haystack` at or after `from`.
fn find_subslice(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if from >= haystack.len() {
        return None;
    }
    haystack[from..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| p + from)
}

/// Extracts the modeled picture properties needed to preserve unchanged XML.
pub(crate) fn original_picture_properties(
    captured: &str,
) -> (Transform, Option<Crop>, Option<String>) {
    let props = parse_shape_props(captured);
    (
        props.transform.unwrap_or_default(),
        props.src_rect,
        props.blip_embed,
    )
}

/// Parses a captured `p:pic` element into an [`ImageShape`].
///
/// Returns `None` when the picture has no resolvable `r:embed` relationship
/// (for example, an empty placeholder), so the caller can preserve it opaquely.
fn parse_pic(captured: &str, slide_rels: &SlideRels) -> Option<ImageShape> {
    let props = parse_shape_props(captured);
    let embed = props.blip_embed.as_deref()?;
    let media_ref = slide_rels.media_by_rid.get(embed)?;
    Some(ImageShape {
        id: String::new(),
        transform: props.transform.unwrap_or_default(),
        media_ref: media_ref.clone(),
        crop: props.src_rect,
        alt_text: props.descr,
    })
}

/// Parses a captured `p:sp` element into a [`GeometricShape`] when it carries a
/// recognized preset geometry and no editable text.
///
/// Returns `None` for shapes that should be modeled as text boxes (rectangles
/// with text) or preserved opaquely (unsupported or custom geometry).
fn parse_geometric(captured: &str) -> Option<GeometricShape> {
    let props = parse_shape_props(captured);
    let prst = props.prst.as_deref()?;
    if !geometry::is_supported_prst(prst) {
        return None;
    }
    let transform = props.transform.unwrap_or_default();
    let geometry = geometry::geometry_from_prst(prst, props.adj_fraction, transform.frame)?;
    // A shape carrying editable text is modeled as a text box so its text stays
    // editable. The geometry is still preserved: the saver patches the original
    // `<p:spPr>` (including the preset geometry) verbatim and only rewrites the
    // text body. Applied to every geometry, not just rectangles, so that e.g.
    // a text-bearing ellipse does not silently lose its text.
    if has_editable_text(captured) {
        return None;
    }
    Some(GeometricShape {
        id: String::new(),
        transform,
        geometry,
        style: Style {
            fill: props.fill,
            outline: props.outline,
            shadow: props.shadow,
        },
    })
}

/// Which of a cell's four edges a parsed `<a:lnL/R/T/B>` element targets.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BorderSide {
    Left,
    Right,
    Top,
    Bottom,
}

/// Accumulator for a single streaming pass over a captured `<p:graphicFrame>`.
#[derive(Default)]
struct TableParseState {
    in_xfrm: bool,
    off: Option<(f64, f64)>,
    ext: Option<(f64, f64)>,
    rot: Option<f64>,
    found_tbl: bool,
    in_grid: bool,
    in_tr: bool,
    in_tc: bool,
    text_start: Option<usize>,
    text_body: Option<std::ops::Range<usize>>,
    in_tcpr: bool,
    column_widths: Vec<f64>,
    header_row: bool,
    rows: Vec<TableRow>,
    row_height: f64,
    row_cells: Vec<TableCell>,
    cell_fill: Option<Color>,
    unsupported_text: bool,
    in_default_text_properties: bool,
    paragraph_margins: Option<(u32, Option<f64>, Option<f64>)>,
    paragraph_has_bullet: bool,
    edge_left: Option<BorderEdge>,
    edge_right: Option<BorderEdge>,
    edge_top: Option<BorderEdge>,
    edge_bottom: Option<BorderEdge>,
    cur_side: Option<BorderSide>,
    border_w: f64,
    border_color: Option<Color>,
    border_dash: Option<DashStyle>,
}

/// Handles a start (or empty) element during table parsing.
fn table_start(
    e: &BytesStart<'_>,
    position: usize,
    st: &mut TableParseState,
    slide_rels: &SlideRels,
) {
    let local = qname_str(e.name());
    match local.as_str() {
        "xfrm" => {
            st.in_xfrm = true;
            st.rot = parse_attr_f64(e, "rot");
        }
        "off" if st.in_xfrm => {
            st.off = Some((
                parse_attr_f64(e, "x").unwrap_or(0.0),
                parse_attr_f64(e, "y").unwrap_or(0.0),
            ));
        }
        "ext" if st.in_xfrm => {
            st.ext = Some((
                parse_attr_f64(e, "cx").unwrap_or(0.0),
                parse_attr_f64(e, "cy").unwrap_or(0.0),
            ));
        }
        "tbl" => st.found_tbl = true,
        "tblPr" => st.header_row = parse_bool_attr(e, "firstRow").unwrap_or(false),
        "tblGrid" => st.in_grid = true,
        "gridCol" if st.in_grid => {
            st.column_widths.push(parse_attr_f64(e, "w").unwrap_or(0.0));
        }
        "tr" if st.found_tbl => {
            st.in_tr = true;
            st.row_height = parse_attr_f64(e, "h").unwrap_or(0.0);
            st.row_cells.clear();
        }
        "tc" if st.in_tr => {
            st.in_tc = true;
            st.text_start = None;
            st.text_body = None;
            st.cell_fill = None;
            st.unsupported_text = false;
            st.in_default_text_properties = false;
            st.paragraph_margins = None;
            st.edge_left = None;
            st.edge_right = None;
            st.edge_top = None;
            st.edge_bottom = None;
        }
        "txBody" if st.in_tc => st.text_start = Some(position),
        "pPr" if st.text_start.is_some() => {
            st.unsupported_text |= attr_by_local_name(e, "algn")
                .is_some_and(|alignment| !matches!(alignment.as_str(), "l" | "ctr" | "r"));
            let level = parse_attr_u32(e, "lvl").unwrap_or(0);
            st.unsupported_text |=
                level > 8 || parse_attr_f64(e, "marR").is_some_and(|margin| margin != 0.0);
            st.paragraph_margins = Some((
                level,
                parse_attr_f64(e, "marL"),
                parse_attr_f64(e, "indent"),
            ));
            st.paragraph_has_bullet = false;
        }
        "buChar" if st.paragraph_margins.is_some() => {
            st.paragraph_has_bullet = true;
            st.unsupported_text |= attr_by_local_name(e, "char").as_deref() != Some("•");
        }
        "buAutoNum" if st.paragraph_margins.is_some() => {
            st.paragraph_has_bullet = true;
            st.unsupported_text |= attr_by_local_name(e, "type").as_deref() != Some("arabicPeriod")
                || parse_attr_u32(e, "startAt").is_some_and(|start| start != 1);
        }
        "buClr" | "buSzPct" | "buSzPts" | "buFont" if st.paragraph_margins.is_some() => {
            st.unsupported_text = true;
        }
        "lnSpc" | "spcBef" | "spcAft" | "tabLst"
            if st.text_start.is_some() && st.paragraph_margins.is_none() =>
        {
            // Text-body list defaults are separate from explicit paragraph layout.
            st.unsupported_text = true;
        }
        "defPPr" | "lvl1pPr" | "lvl2pPr" | "lvl3pPr" | "lvl4pPr" | "lvl5pPr" | "lvl6pPr"
        | "lvl7pPr" | "lvl8pPr" | "lvl9pPr"
            if st.text_start.is_some() && attr_by_local_name(e, "defTabSz").is_some() =>
        {
            st.unsupported_text = true;
        }
        "defRPr" if st.text_start.is_some() => {
            st.in_default_text_properties = true;
            st.unsupported_text |= e.attributes().flatten().any(|attr| {
                matches!(
                    attr.key.local_name().as_ref(),
                    b"sz"
                        | b"b"
                        | b"i"
                        | b"u"
                        | b"strike"
                        | b"baseline"
                        | b"spc"
                        | b"kern"
                        | b"cap"
                )
            });
        }
        "latin" | "ea" | "cs" | "solidFill" if st.in_default_text_properties => {
            st.unsupported_text = true;
        }
        "hlinkClick" if st.text_start.is_some() => {
            st.unsupported_text |= !rel_attribute(e, "id")
                .is_some_and(|rid| slide_rels.hyperlink_by_rid.contains_key(&rid));
        }
        // These native text features are outside the rich-text model. The
        // text of a field still imports as a run, and the ledger flags the
        // formatting or field behavior that a rewritten table cannot keep.
        "fld" | "schemeClr" | "sysClr" | "prstClr" | "hlinkMouseOver" | "buBlip"
            if st.text_start.is_some() =>
        {
            st.unsupported_text = true
        }
        "tcPr" if st.in_tc => st.in_tcpr = true,
        "lnL" if st.in_tcpr => {
            st.cur_side = Some(BorderSide::Left);
            st.border_w = parse_attr_f64(e, "w").unwrap_or(9525.0);
            st.border_color = None;
            st.border_dash = None;
        }
        "lnR" if st.in_tcpr => {
            st.cur_side = Some(BorderSide::Right);
            st.border_w = parse_attr_f64(e, "w").unwrap_or(9525.0);
            st.border_color = None;
            st.border_dash = None;
        }
        "lnT" if st.in_tcpr => {
            st.cur_side = Some(BorderSide::Top);
            st.border_w = parse_attr_f64(e, "w").unwrap_or(9525.0);
            st.border_color = None;
            st.border_dash = None;
        }
        "lnB" if st.in_tcpr => {
            st.cur_side = Some(BorderSide::Bottom);
            st.border_w = parse_attr_f64(e, "w").unwrap_or(9525.0);
            st.border_color = None;
            st.border_dash = None;
        }
        "prstDash" if st.cur_side.is_some() => {
            if let Some(v) = attr_by_local_name(e, "val") {
                st.border_dash = Some(parse_dash(&v));
            }
        }
        "srgbClr" if st.in_tcpr => {
            if let Some(hex) = attr_by_local_name(e, "val") {
                if let Some(color) = parse_hex_color(&hex) {
                    if st.cur_side.is_some() {
                        st.border_color = Some(color);
                    } else {
                        st.cell_fill = Some(color);
                    }
                }
            }
        }
        _ => {}
    }
}

/// Handles an end element during table parsing, finalizing rows and border edges.
fn table_end(local: &str, position: usize, st: &mut TableParseState) {
    match local {
        "xfrm" => st.in_xfrm = false,
        "tblGrid" => st.in_grid = false,
        "tr" if st.in_tr => {
            st.in_tr = false;
            st.rows.push(TableRow {
                height: st.row_height,
                cells: std::mem::take(&mut st.row_cells),
            });
        }
        "tc" if st.in_tc => {
            st.in_tc = false;
            let borders = if st.edge_left.is_none()
                && st.edge_right.is_none()
                && st.edge_top.is_none()
                && st.edge_bottom.is_none()
            {
                None
            } else {
                Some(TableBorders {
                    top: st.edge_top.take(),
                    bottom: st.edge_bottom.take(),
                    left: st.edge_left.take(),
                    right: st.edge_right.take(),
                })
            };
            st.row_cells.push(TableCell {
                fill: st.cell_fill.take().map(Fill::Solid),
                borders,
                ..TableCell::default()
            });
        }
        "txBody" if st.in_tc => {
            st.text_body = st.text_start.take().map(|start| start..position);
        }
        "defRPr" => st.in_default_text_properties = false,
        "pPr" => {
            if let Some((level, left, indent)) = st.paragraph_margins.take() {
                let expected_left =
                    f64::from(level.min(8) + u32::from(st.paragraph_has_bullet)) * 360_000.0;
                let expected_indent = if st.paragraph_has_bullet {
                    -360_000.0
                } else {
                    0.0
                };
                st.unsupported_text |= left.is_some_and(|value| value != expected_left)
                    || indent.is_some_and(|value| value != expected_indent);
            }
        }
        "tcPr" => st.in_tcpr = false,
        "lnL" | "lnR" | "lnT" | "lnB" if st.cur_side.is_some() => {
            if let Some(side) = st.cur_side.take() {
                if let Some(color) = st.border_color.take() {
                    let edge = BorderEdge {
                        color,
                        width_emu: st.border_w,
                        dash: st.border_dash.take().unwrap_or_default(),
                    };
                    match side {
                        BorderSide::Left => st.edge_left = Some(edge),
                        BorderSide::Right => st.edge_right = Some(edge),
                        BorderSide::Top => st.edge_top = Some(edge),
                        BorderSide::Bottom => st.edge_bottom = Some(edge),
                    }
                }
            }
        }
        _ => {}
    }
}

/// Parses a captured `<p:graphicFrame>` element into a [`TableShape`].
///
/// Returns `Some(table)` when the frame carries a `<a:tbl>` and it can be
/// modeled (clamping + warning when it exceeds the 50x50 cap). Returns `None`
/// when the frame has no `<a:tbl>` (e.g. a chart or SmartArt) or is malformed,
/// so the caller preserves it as an opaque passthrough object.
fn parse_table(
    captured: &str,
    slide_id: &str,
    slide_rels: &SlideRels,
    ledger: &mut LossLedger,
) -> Option<TableShape> {
    let mut reader = Reader::from_str(captured);
    reader.config_mut().trim_text(false);
    let mut buf = Vec::new();
    let mut st = TableParseState::default();

    loop {
        let start = reader.buffer_position() as usize;
        let ev = reader.read_event_into(&mut buf).ok()?;
        let end = reader.buffer_position() as usize;
        let local = match ev {
            Event::Start(ref e) => {
                table_start(e, start, &mut st, slide_rels);
                None
            }
            Event::Empty(ref e) => {
                table_start(e, start, &mut st, slide_rels);
                Some(qname_str(e.name()))
            }
            Event::End(ref e) => Some(qname_str(e.name())),
            Event::Eof => break,
            _ => None,
        };
        if let Some(local) = local {
            table_end(&local, end, &mut st);
            if local == "tc" {
                if let (Some(cell), Some(body)) = (st.row_cells.last_mut(), st.text_body.take()) {
                    // Legacy text boxes inferred inline code from a monospace
                    // font. Table cells have never used that convention.
                    let parsed =
                        parse_text_body(&captured[body], slide_id, slide_rels, ledger, false)
                            .ok()?;
                    cell.set_rich_text(parsed.paragraphs);
                    const UNSUPPORTED: &str =
                        "A table cell contains unsupported text formatting or field behavior.";
                    if st.unsupported_text
                        && !ledger.warnings().iter().any(|warning| {
                            warning.slide_id == slide_id && warning.message == UNSUPPORTED
                        })
                    {
                        ledger.add(LossWarning::new(slide_id, UNSUPPORTED));
                    }
                }
            }
        }
        buf.clear();
    }

    if !st.found_tbl {
        return None;
    }

    let transform = match (st.off, st.ext) {
        (Some((x, y)), Some((cx, cy))) => Transform {
            frame: Rect::new(x, y, cx, cy),
            rotation: st.rot.map(|r| r / 60_000.0).unwrap_or(0.0),
        },
        _ => Transform::default(),
    };

    let TableParseState {
        mut rows,
        mut column_widths,
        header_row,
        ..
    } = st;

    // Enforce the 50x50 cap (PRODUCT_SPEC.md §5.2): truncate rows/columns and
    // warn rather than rejecting the whole table.
    let too_large =
        rows.len() > MAX_TABLE_ROWS || rows.first().is_some_and(|r| r.cells.len() > MAX_TABLE_COLS);
    if too_large {
        ledger.add(LossWarning::new(
            slide_id,
            format!(
                "table exceeds the 50x50 cell limit ({}x{}); truncated",
                rows.len(),
                rows.first().map_or(0, |r| r.cells.len())
            ),
        ));
        rows.truncate(MAX_TABLE_ROWS);
        for r in &mut rows {
            r.cells.truncate(MAX_TABLE_COLS);
        }
        if column_widths.len() > MAX_TABLE_COLS {
            column_widths.truncate(MAX_TABLE_COLS);
        }
    }

    match TableShape::new(transform, rows, column_widths) {
        Ok(mut table) => {
            table.header_row = header_row;
            Some(table)
        }
        Err(TableError::TooLarge { rows, cols }) => {
            // Pre-clamping should have prevented this; guard anyway.
            ledger.add(LossWarning::new(
                slide_id,
                format!("table exceeds the 50x50 cell limit ({rows}x{cols}); preserved as opaque"),
            ));
            None
        }
        Err(err) => {
            ledger.add(LossWarning::new(
                slide_id,
                format!("malformed table preserved as opaque object: {err}"),
            ));
            None
        }
    }
}

/// Extracts the `r:embed` relationship id from a captured picture element.
pub(crate) fn extract_blip_embed(captured: &str) -> Option<String> {
    parse_shape_props(captured).blip_embed
}

fn extract_id(xml: &str, fallback_index: usize) -> String {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e) | Event::Empty(e)) => {
                let local = qname_str(e.name());
                if matches!(
                    local.as_str(),
                    "cNvPr" | "cNvPicPr" | "cNvGraphicFramePr" | "cNvCxnSpPr" | "cNvGrpSpPr"
                ) {
                    if let Some(id) = attr_by_local_name(&e, "id") {
                        return id;
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    format!("shape-{fallback_index}")
}

pub(crate) fn is_positional_shape_id(id: &str) -> bool {
    id.strip_prefix("shape-")
        .is_some_and(|index| index.parse::<usize>().is_ok())
}

pub(crate) fn qname_str(q: QName) -> String {
    String::from_utf8_lossy(q.local_name().as_ref()).into_owned()
}

/// Extracts a JSON collection from a 900Slides manifest. Returns an empty vec
/// when the section is absent or cannot be parsed, preserving legacy defaults.
///
/// The payload is a JSON array serialized by the saver and embedded either as a
/// CDATA section or as escaped element text; both forms are handled here.
fn parse_manifest_collection<T: serde::de::DeserializeOwned>(xml: &str, element: &str) -> Vec<T> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut buf = Vec::new();
    let mut in_comments = false;
    let mut comments_depth: i32 = 0;
    let mut content = String::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let local = qname_str(e.name());
                if !in_comments && local == element {
                    in_comments = true;
                    content.clear();
                    comments_depth = 1;
                } else if in_comments {
                    comments_depth += 1;
                }
            }
            Ok(Event::End(_)) => {
                if in_comments {
                    comments_depth -= 1;
                    if comments_depth == 0 {
                        return serde_json::from_str(content.trim()).unwrap_or_default();
                    }
                }
            }
            Ok(Event::Empty(e)) => {
                if !in_comments && qname_str(e.name()) == element {
                    return Vec::new();
                }
            }
            Ok(Event::Text(t)) if in_comments => {
                content.push_str(&t.unescape().unwrap_or_default());
            }
            Ok(Event::CData(c)) if in_comments => {
                content.push_str(&String::from_utf8_lossy(&c));
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    Vec::new()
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

pub(crate) fn rel_attribute(e: &BytesStart<'_>, name: &str) -> Option<String> {
    for attr in e.attributes() {
        let attr = attr.ok()?;
        let key_bytes = attr.key.as_ref();
        let expected = format!("r:{name}").into_bytes();
        if key_bytes == expected.as_slice() {
            return Some(attr.unescape_value().ok()?.into_owned());
        }
        if attr.key.local_name().as_ref() == name.as_bytes() && attr.key.prefix().is_some() {
            return Some(attr.unescape_value().ok()?.into_owned());
        }
    }
    None
}

pub(crate) fn parse_attr_f64(e: &BytesStart<'_>, name: &str) -> Option<f64> {
    let v: f64 = attr_by_local_name(e, name)?.parse().ok()?;
    if v.is_finite() {
        Some(v)
    } else {
        None
    }
}

fn parse_bool_attr(e: &BytesStart<'_>, name: &str) -> Option<bool> {
    let value = attr_by_local_name(e, name)?;
    Some(value != "0" && !value.eq_ignore_ascii_case("false"))
}

fn parse_underline_attr(e: &BytesStart<'_>) -> bool {
    attr_by_local_name(e, "u")
        .map(|v| !v.eq_ignore_ascii_case("none"))
        .unwrap_or(false)
}

fn parse_strikethrough_attr(e: &BytesStart<'_>) -> bool {
    attr_by_local_name(e, "strike")
        .map(|v| !v.eq_ignore_ascii_case("noStrike") && !v.eq_ignore_ascii_case("none"))
        .unwrap_or(false)
}

fn parse_vertical_align_attr(e: &BytesStart<'_>) -> VerticalAlign {
    attr_by_local_name(e, "baseline")
        .and_then(|v| v.parse::<i64>().ok())
        .map(|v| {
            if v > 0 {
                VerticalAlign::Superscript
            } else if v < 0 {
                VerticalAlign::Subscript
            } else {
                VerticalAlign::Baseline
            }
        })
        .unwrap_or_default()
}

fn parse_attr_u32(e: &BytesStart<'_>, name: &str) -> Option<u32> {
    attr_by_local_name(e, name)?.parse().ok()
}

pub(crate) fn is_code_font(typeface: &str) -> bool {
    let lower = typeface.to_ascii_lowercase();
    [
        "consolas",
        "courier new",
        "courier",
        "lucida console",
        "monaco",
        "menlo",
        "monospace",
        "source code pro",
        "jetbrains mono",
        "fira code",
    ]
    .iter()
    .any(|name| lower.contains(name))
}

pub(crate) fn parse_hex_color(hex: &str) -> Option<Color> {
    let hex = hex.trim_start_matches('#');
    let b = hex.as_bytes();
    if b.len() == 6 && b.iter().all(|c| c.is_ascii_hexdigit()) {
        let r = u8::from_str_radix(std::str::from_utf8(&b[0..2]).ok()?, 16).ok()?;
        let g = u8::from_str_radix(std::str::from_utf8(&b[2..4]).ok()?, 16).ok()?;
        let blue = u8::from_str_radix(std::str::from_utf8(&b[4..6]).ok()?, 16).ok()?;
        Some(Color::rgb(r, g, blue))
    } else {
        None
    }
}
