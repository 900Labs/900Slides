//! Native package parts retained while an imported slide copy awaits its first save.

use std::collections::HashMap;
use std::io::Cursor;

use crate::error::{Error, Result};
use crate::load::{read_entry_to_bytes, read_entry_to_string, rels_path_for};
use crate::media::relative_target;
use crate::package::{parse_rels, write_rels, ContentTypes};

#[derive(Debug)]
pub(crate) struct NativeDuplicate {
    pub parts: HashMap<String, Vec<u8>>,
    pub content_types: ContentTypes,
    pub paths: HashMap<String, String>,
    pub clean_slide: Option<slides_core::Slide>,
}

impl NativeDuplicate {
    pub fn from_source(
        archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
        content_types: &ContentTypes,
        source: &str,
        copy_id: &str,
    ) -> Result<Self> {
        let mut copy = Self {
            parts: HashMap::new(),
            content_types: ContentTypes::default(),
            paths: HashMap::from([(source.to_string(), copied_path(source, copy_id, 0)?)]),
            clean_slide: None,
        };
        let mut pending = vec![source.to_string()];
        let mut copied_rels = Vec::new();
        while let Some(original) = pending.pop() {
            let path = copy.paths[&original].clone();
            if archive.index_for_name(&path).is_some()
                || archive.index_for_name(&rels_path_for(&path)).is_some()
            {
                return Err(Error::Save(format!(
                    "duplicate package path '{path}' already exists"
                )));
            }
            copy.parts
                .insert(path.clone(), read_entry_to_bytes(archive, &original)?);
            if let Some(content_type) = content_types.content_type_for(&original) {
                copy.content_types.ensure_override(&path, content_type);
            }

            let rels_path = rels_path_for(&original);
            if archive.index_for_name(&rels_path).is_none() {
                continue;
            }
            let rels = parse_rels(&read_entry_to_string(archive, &rels_path)?)?;
            let base_dir = original.rsplit_once('/').map_or("", |(dir, _)| dir);
            for target in rels
                .iter()
                .filter(|rel| owns_target(&rel.rel_type))
                .filter_map(|rel| rel.resolve(base_dir))
            {
                if !copy.paths.contains_key(&target) {
                    let new_path = copied_path(&target, copy_id, copy.paths.len())?;
                    copy.paths.insert(target.clone(), new_path);
                    pending.push(target);
                }
            }
            copied_rels.push((original, path, rels));
        }
        for (original, path, mut rels) in copied_rels {
            let base_dir = original.rsplit_once('/').map_or("", |(dir, _)| dir);
            for rel in &mut rels {
                if let Some(copied_target) = rel
                    .resolve(base_dir)
                    .and_then(|target| copy.paths.get(&target))
                {
                    rel.target = relative_target(&path, copied_target);
                }
            }
            copy.parts.insert(rels_path_for(&path), write_rels(&rels)?);
        }
        Ok(copy)
    }
}

fn copied_path(original: &str, copy_id: &str, part_index: usize) -> Result<String> {
    let (directory, name) = original.rsplit_once('/').unwrap_or(("", original));
    let (_, extension) = name.rsplit_once('.').ok_or_else(|| {
        Error::Save(format!(
            "cannot duplicate package part '{original}' without an extension"
        ))
    })?;
    let separator = if directory.is_empty() { "" } else { "/" };
    Ok(format!(
        "{directory}{separator}900slides-copy-{copy_id}-{part_index}.{extension}"
    ))
}

/// Copy the slide's private parts and embedded data. Keep shared resources
/// such as images, layouts and themes attached to their existing parts.
fn owns_target(kind: &str) -> bool {
    matches!(
        kind.rsplit('/').next().unwrap_or(kind),
        "notesSlide"
            | "chart"
            | "chartEx"
            | "chartStyle"
            | "chartColorStyle"
            | "package"
            | "oleObject"
            | "comments"
            | "comment"
            | "diagramData"
            | "diagramDrawing"
    )
}
