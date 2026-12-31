//! Tauri commands for the 900Slides desktop application.
//!
//! This module exposes the v0.1.0 command surface: deck creation, opening,
//! saving, text editing, undo, presenter mode, and recovery snapshots. Every
//! mutation is applied transactionally in Rust, and the frontend always
//! re-renders from the returned deck snapshot.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::document::{has_extension, same_file, DiskBaseline, DocumentStatus};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager, State};

/// Default PPTX 16:9 slide dimensions, in EMU.
const SLIDE_WIDTH_EMU: f64 = 12_192_000.0;
/// Default PPTX 16:9 slide dimensions, in EMU.
const SLIDE_HEIGHT_EMU: f64 = 6_858_000.0;

/// Global application state held by Tauri.
///
/// Holds the active PPTX editing session, presenter navigation index, and
/// recovery tracking. The session is the canonical source of truth for the
/// deck; the Svelte frontend is a read-and-command projection.
pub struct AppState {
    /// The active PPTX editing session, if any.
    pub session: Mutex<Option<slides_pptx::Session>>,
    /// Current file identity and whether committed editor commands need saving.
    pub document: Mutex<DocumentStatus>,
    /// Only the completed Save/Discard close workflow may authorize app exit.
    pub close_confirmed: AtomicBool,
    /// Recovery tracking and directory.
    pub recovery: Mutex<RecoveryTracker>,
    /// Index of the slide currently shown in presenter mode.
    pub presenter_index: Mutex<usize>,
    /// Monotonic token for debounced recovery writes.
    pub recovery_token: AtomicU64,
    /// Cache of the base64-encoded media DTO, reused across snapshots whose
    /// media store has not changed so that non-media commands (text edits,
    /// moves, style changes) do not re-encode every image on every keystroke.
    pub media_cache: Mutex<MediaCache>,
    /// Lazily initialized offline en-US spell checker. Most presentations do
    /// not invoke spell checking during startup, so its dictionary is loaded
    /// only on the first spell command.
    pub spell: Mutex<Option<slides_spell::SpellChecker>>,
    /// Path to the newline-delimited user dictionary file. `spell_add_word`
    /// appends learned words here; first spell use reloads them.
    pub user_dictionary_path: PathBuf,
    /// 900Slides app-data root (`<data_dir>/900Slides`). Version-history
    /// snapshots are stored under `<version_dir>/versions/<deck_id>/`.
    pub version_dir: PathBuf,
}

/// Cached media snapshot, keyed by the core store's mutation generation.
#[derive(Debug, Default)]
pub struct MediaCache {
    /// Exact media identity the cached DTO corresponds to.
    pub identity: Option<MediaIdentity>,
    /// Monotonic media revision sent with every deck snapshot.
    pub revision: u64,
    /// Last-encoded media DTO map.
    pub dto: BTreeMap<String, MediaEntryDto>,
}

/// Exact in-process identity of a deck media store. The core generation
/// changes on every effective insert, replacement, removal, and deserialize.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaIdentity {
    deck_id: String,
    generation: u64,
}

/// Tracks pending recovery writes and the directory they are stored in.
pub struct RecoveryTracker {
    /// Directory where recovery snapshots are written.
    pub dir: PathBuf,
    /// Filename of the source snapshot for the active restored session.
    restored_snapshot: Option<RestoredSnapshot>,
    /// Token of the most recently scheduled recovery write.
    pub pending_token: u64,
    /// Deck id for the pending recovery write.
    pub pending_deck_id: Option<String>,
    /// Deadline after which an idle edit burst may be serialized.
    pub deadline: Option<Instant>,
    /// Whether a worker is already servicing this edit burst.
    pub worker_running: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RecoveryWork {
    token: u64,
    deck_id: String,
}

struct RestoredSnapshot {
    id: String,
    digest: [u8; 32],
}

#[derive(Serialize, Deserialize)]
struct RecoveryImportSource {
    snapshot_digest: [u8; 32],
    path: String,
}

impl RecoveryTracker {
    fn schedule(&mut self, token: u64, deck_id: String, now: Instant) -> bool {
        self.pending_token = token;
        self.pending_deck_id = Some(deck_id);
        self.deadline = Some(now + Duration::from_millis(750));
        if self.worker_running {
            false
        } else {
            self.worker_running = true;
            true
        }
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.deadline
    }

    fn due_work(&self, now: Instant) -> Option<RecoveryWork> {
        if self.deadline.is_some_and(|deadline| now >= deadline) {
            self.pending_deck_id.as_ref().map(|deck_id| RecoveryWork {
                token: self.pending_token,
                deck_id: deck_id.clone(),
            })
        } else {
            None
        }
    }

    fn is_current(&self, work: &RecoveryWork) -> bool {
        self.pending_token == work.token
            && self.pending_deck_id.as_deref() == Some(work.deck_id.as_str())
    }

    fn cancel(&mut self, token: u64) {
        self.pending_token = token;
        self.pending_deck_id = None;
        self.deadline = None;
    }

    fn finish_if_current(&mut self, work: &RecoveryWork) -> bool {
        if !self.is_current(work) {
            return false;
        }
        self.pending_deck_id = None;
        self.deadline = None;
        self.worker_running = false;
        true
    }

    fn stop_if_idle(&mut self) -> bool {
        if self.pending_deck_id.is_none() {
            self.worker_running = false;
            true
        } else {
            false
        }
    }
}

impl AppState {
    /// Creates a new application state with the default recovery directory.
    pub fn new() -> Self {
        let app_dir = dirs::data_dir().unwrap_or_default().join("900Slides");
        Self::with_app_dir(app_dir)
    }

    fn with_app_dir(app_dir: PathBuf) -> Self {
        fs::create_dir_all(&app_dir).ok();
        let recovery_dir = app_dir.join("recovery");
        fs::create_dir_all(&recovery_dir).ok();
        let user_dictionary_path = app_dir.join("user-dictionary.txt");
        Self {
            session: Mutex::new(None),
            document: Mutex::new(DocumentStatus::default()),
            close_confirmed: AtomicBool::new(false),
            recovery: Mutex::new(RecoveryTracker {
                dir: recovery_dir,
                restored_snapshot: None,
                pending_token: 0,
                pending_deck_id: None,
                deadline: None,
                worker_running: false,
            }),
            presenter_index: Mutex::new(0),
            recovery_token: AtomicU64::new(0),
            media_cache: Mutex::new(MediaCache::default()),
            spell: Mutex::new(None),
            user_dictionary_path,
            version_dir: app_dir,
        }
    }
}

impl AppState {
    /// Builds a [`DeckSnapshot`]. Media payloads are sent only when their exact
    /// identity changes; the frontend merges omitted payloads by revision.
    pub fn snapshot(&self, deck: &slides_core::Deck) -> DeckSnapshot {
        self.snapshot_inner(deck, false)
    }

    /// Called while the mutation holds the session lock, so Save cannot clear
    /// dirty state between an edit and its recovery scheduling.
    fn changed_snapshot(&self, deck: &slides_core::Deck) -> DeckSnapshot {
        if let Ok(mut document) = self.document.lock() {
            document.is_dirty = true;
        }
        self.snapshot(deck)
    }

    /// Builds a snapshot that always includes media. Used as a recovery path
    /// when a frontend has no cached payload for the reported revision.
    pub fn snapshot_with_media(&self, deck: &slides_core::Deck) -> DeckSnapshot {
        self.snapshot_inner(deck, true)
    }

    fn snapshot_inner(&self, deck: &slides_core::Deck, force_media: bool) -> DeckSnapshot {
        let identity = media_identity(deck);
        let (media_revision, media) = {
            let mut cache = self.media_cache.lock().expect("media cache mutex poisoned");
            let changed = cache.identity.as_ref() != Some(&identity);
            if changed {
                cache.dto = media_to_dto(&deck.media);
                cache.identity = Some(identity);
                cache.revision = cache.revision.saturating_add(1);
            }
            let media = (changed || force_media).then(|| cache.dto.clone());
            (cache.revision, media)
        };
        DeckSnapshot {
            id: deck.id.clone(),
            schema_version: deck.schema_version,
            theme: theme_to_dto(&deck.theme),
            template: deck.template.clone(),
            layouts: deck.layouts.iter().map(layout_to_dto).collect(),
            master: master_to_dto(&deck.master),
            slide_size: deck.slide_size.as_ref().map(slide_size_to_dto),
            sections: deck.sections.iter().map(section_to_dto).collect(),
            slides: deck.slides.iter().map(slide_to_dto).collect(),
            media_revision,
            media,
            presenter_settings: presenter_settings_to_dto(&deck.presenter_settings),
            comments: deck.comments.iter().map(comment_thread_to_dto).collect(),
            warnings: Vec::new(),
        }
    }

    fn with_spell_checker<T>(
        &self,
        operation: impl FnOnce(&mut slides_spell::SpellChecker) -> T,
    ) -> Result<T, String> {
        let mut slot = self.spell.lock().map_err(|error| error.to_string())?;
        if slot.is_none() {
            let mut checker = slides_spell::SpellChecker::new();
            if let Ok(content) = fs::read_to_string(&self.user_dictionary_path) {
                for line in content.lines() {
                    let word = line.trim();
                    if !word.is_empty() {
                        checker.add_user_word(word);
                    }
                }
            }
            *slot = Some(checker);
        }
        Ok(operation(slot.as_mut().expect("spell checker initialized")))
    }
}

fn media_identity(deck: &slides_core::Deck) -> MediaIdentity {
    MediaIdentity {
        deck_id: deck.id.clone(),
        generation: deck.media.generation(),
    }
}

/// Snapshot of a deck sent to the frontend after every command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeckSnapshot {
    /// Stable deck identifier.
    pub id: String,
    /// Deck model schema version.
    pub schema_version: u32,
    /// Theme applied to the whole deck.
    pub theme: ThemeSnapshot,
    /// Built-in template this deck is based on (e.g. "default", "pitch"), if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    /// The deck's available layouts, derived from its template.
    #[serde(default)]
    pub layouts: Vec<LayoutDto>,
    /// The deck's slide master: background layers and placeholder definitions.
    #[serde(default)]
    pub master: MasterDto,
    /// Fixed slide dimensions (aspect ratio), when set. When `None`, the deck
    /// renders at the default 16:9.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slide_size: Option<SlideSizeDto>,
    /// Named slide sections, in slide order.
    #[serde(default)]
    pub sections: Vec<SlideSectionDto>,
    /// Ordered slides in the deck.
    pub slides: Vec<SlideSnapshot>,
    /// Media store: image bytes keyed by their media reference, base64-encoded
    /// so the frontend can render images directly from the snapshot. Omitted
    /// when unchanged from the reported revision.
    #[serde(default)]
    pub media_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<BTreeMap<String, MediaEntryDto>>,
    /// Presenter settings (laser pointer, highlighter).
    #[serde(default)]
    pub presenter_settings: PresenterSettingsDto,
    /// Comment threads on this deck, anchored to slides, shapes, or text ranges.
    #[serde(default)]
    pub comments: Vec<CommentThreadDto>,
    /// Warnings from the last load (empty for most commands).
    pub warnings: Vec<WarningDto>,
}

/// Fixed slide dimensions, in EMU, used to pin the deck's aspect ratio.
/// Mirrors [`slides_core::SlideSize`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlideSizeDto {
    /// Slide width, in EMU.
    pub width_emu: f64,
    /// Slide height, in EMU.
    pub height_emu: f64,
}

/// A named slide section that starts at a given slide. Mirrors
/// [`slides_core::SlideSection`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlideSectionDto {
    /// Human-readable section name.
    pub name: String,
    /// Id of the first slide in this section.
    pub start_slide_id: String,
}

/// Snapshot of a theme for the frontend.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemeSnapshot {
    /// Background color.
    pub background: ColorDto,
    /// Heading font family.
    pub heading_font: String,
    /// Body font family.
    pub body_font: String,
    /// Accent color.
    pub accent_color: ColorDto,
    /// High-contrast accessibility mode.
    #[serde(default)]
    pub high_contrast: bool,
}

/// RGBA color sent to the frontend.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColorDto {
    /// Red channel.
    pub r: u8,
    /// Green channel.
    pub g: u8,
    /// Blue channel.
    pub b: u8,
    /// Alpha channel.
    pub a: u8,
}

/// Presenter settings (laser pointer + highlighter), mirroring
/// [`slides_core::PresenterSettings`]. Laser and highlighter colors are stored
/// as CSS hex strings (e.g. `#ff0000`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresenterSettingsDto {
    /// Whether the laser pointer is enabled by default.
    #[serde(default)]
    pub laser_pointer: bool,
    /// Laser pointer color as a CSS hex string. Defaults to red.
    #[serde(default = "default_laser_color_dto")]
    pub laser_color: String,
    /// Whether the highlighter tool is enabled by default.
    #[serde(default)]
    pub highlighter: bool,
    /// Highlighter color as a CSS hex string. Defaults to yellow.
    #[serde(default = "default_highlighter_color_dto")]
    pub highlighter_color: String,
    /// Projector compensation CSS filters applied to the audience window.
    #[serde(default)]
    pub projector_filters: ProjectorFiltersDto,
}

impl Default for PresenterSettingsDto {
    fn default() -> Self {
        Self {
            laser_pointer: false,
            laser_color: default_laser_color_dto(),
            highlighter: false,
            highlighter_color: default_highlighter_color_dto(),
            projector_filters: ProjectorFiltersDto::default(),
        }
    }
}

/// Default laser pointer color, matching the model default.
fn default_laser_color_dto() -> String {
    String::from("#ff0000")
}

/// Default highlighter color, matching the model default.
fn default_highlighter_color_dto() -> String {
    String::from("#ffff00")
}

/// Projector compensation CSS filters, mirroring
/// [`slides_core::ProjectorFilters`]. Serialized to the audience window as a
/// CSS `filter` string. Old snapshots without `projectorFilters` deserialize
/// to the neutral default via the field-level `#[serde(default)]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectorFiltersDto {
    /// Invert all colors.
    #[serde(default)]
    pub invert: bool,
    /// Brightness multiplier (1.0 = normal, 0.0 = black, 2.0 = double).
    #[serde(default = "default_filter_unit")]
    pub brightness: f64,
    /// Contrast multiplier (1.0 = normal).
    #[serde(default = "default_filter_unit")]
    pub contrast: f64,
    /// Saturation multiplier (1.0 = normal, 0.0 = grayscale).
    #[serde(default = "default_filter_unit")]
    pub saturation: f64,
    /// Sepia intensity (0.0 = none, 1.0 = full sepia).
    #[serde(default)]
    pub sepia: f64,
    /// Hue rotation in degrees (0.0 = none, 360.0 = full rotation).
    #[serde(default)]
    pub hue_rotate: f64,
}

impl Default for ProjectorFiltersDto {
    fn default() -> Self {
        Self {
            invert: false,
            brightness: default_filter_unit(),
            contrast: default_filter_unit(),
            saturation: default_filter_unit(),
            sepia: 0.0,
            hue_rotate: 0.0,
        }
    }
}

/// Neutral multiplier default (1.0) for brightness / contrast / saturation.
fn default_filter_unit() -> f64 {
    1.0
}

/// Converts a model [`slides_core::ProjectorFilters`] into its DTO.
fn projector_filters_to_dto(filters: &slides_core::ProjectorFilters) -> ProjectorFiltersDto {
    ProjectorFiltersDto {
        invert: filters.invert,
        brightness: filters.brightness,
        contrast: filters.contrast,
        saturation: filters.saturation,
        sepia: filters.sepia,
        hue_rotate: filters.hue_rotate,
    }
}

/// Converts a [`ProjectorFiltersDto`] into the model type.
fn projector_filters_from_dto(dto: &ProjectorFiltersDto) -> slides_core::ProjectorFilters {
    slides_core::ProjectorFilters {
        invert: dto.invert,
        brightness: dto.brightness,
        contrast: dto.contrast,
        saturation: dto.saturation,
        sepia: dto.sepia,
        hue_rotate: dto.hue_rotate,
    }
}

/// Converts a model [`slides_core::PresenterSettings`] into its DTO.
fn presenter_settings_to_dto(settings: &slides_core::PresenterSettings) -> PresenterSettingsDto {
    PresenterSettingsDto {
        laser_pointer: settings.laser_pointer,
        laser_color: settings.laser_color.clone(),
        highlighter: settings.highlighter,
        highlighter_color: settings.highlighter_color.clone(),
        projector_filters: projector_filters_to_dto(&settings.projector_filters),
    }
}

/// Converts a [`PresenterSettingsDto`] into the model type.
fn presenter_settings_from_dto(dto: &PresenterSettingsDto) -> slides_core::PresenterSettings {
    slides_core::PresenterSettings {
        laser_pointer: dto.laser_pointer,
        laser_color: dto.laser_color.clone(),
        highlighter: dto.highlighter,
        highlighter_color: dto.highlighter_color.clone(),
        projector_filters: projector_filters_from_dto(&dto.projector_filters),
    }
}

/// Snapshot of a single slide.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlideSnapshot {
    /// Stable slide identifier.
    pub id: String,
    /// Plain-text speaker notes.
    pub notes: String,
    /// Shapes on this slide.
    pub shapes: Vec<ShapeSnapshot>,
    /// Resolved native slide background, when supplied by the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<ColorDto>,
    /// Slide-to-slide transition played when advancing to this slide.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition: Option<TransitionDto>,
    /// Ordered build-in animation sequence for this slide.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animation: Option<AnimationDto>,
    /// Rich-text speaker notes, when present. When `None`, the plain
    /// [`SlideSnapshot::notes`] field is used instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rich_notes: Option<Vec<ParagraphDto>>,
    /// Name of the layout (from [`DeckSnapshot::layouts`]) this slide uses,
    /// when any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout_ref: Option<String>,
    /// Per-slide reduce-motion override. `Some(true)` renders this slide's
    /// build-ins instantly. `None` defers to the system preference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reduce_motion: Option<bool>,
    /// Per-slide rehearsed duration in milliseconds, for auto-advance. `None`
    /// means no timing has been recorded yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rehearsed_duration_ms: Option<u32>,
}

/// A named placeholder frame, mirroring [`slides_core::PlaceholderDef`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaceholderDefDto {
    /// Placeholder name, referenced by layouts.
    pub name: String,
    /// Bounding rectangle of the placeholder, in EMU.
    pub frame: RectDto,
}

/// A named layout variant, mirroring [`slides_core::Layout`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutDto {
    /// Layout name (e.g. "Title Slide", "Title and Content").
    pub name: String,
    /// Placeholder overrides carried by this layout.
    #[serde(default)]
    pub placeholders: Vec<PlaceholderDefDto>,
}

/// A background shape painted by a slide master, mirroring
/// [`slides_core::BackgroundShape`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundShapeDto {
    /// The geometric shape data.
    pub geometry: GeometryDto,
    /// Visual style of the background shape.
    pub style: StyleDto,
    /// Position, size, and rotation of the background shape.
    pub transform: TransformDto,
}

/// A slide master, mirroring [`slides_core::Master`].
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MasterDto {
    /// Background shapes painted behind every slide.
    #[serde(default)]
    pub background_shapes: Vec<BackgroundShapeDto>,
    /// Named placeholders that layouts reference.
    #[serde(default)]
    pub placeholders: Vec<PlaceholderDefDto>,
}

/// Summary of a built-in template for the picker, with a theme preview.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateInfoDto {
    /// Stable template identifier (e.g. "default", "pitch").
    pub name: String,
    /// Human-readable template name shown in the picker.
    pub display_name: String,
    /// Theme background color as a CSS hex string (e.g. "#ffffff").
    pub background_hex: String,
    /// Theme accent color as a CSS hex string.
    pub accent_hex: String,
    /// Heading font family.
    pub heading_font: String,
    /// Body font family.
    pub body_font: String,
}

/// Snapshot of a slide-to-slide transition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransitionDto {
    /// Kind of transition.
    pub kind: TransitionKindDto,
    /// Duration in milliseconds.
    pub duration_ms: u32,
}

/// The kind of slide-to-slide transition, mirroring [`slides_core::TransitionKind`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransitionKindDto {
    /// No transition.
    None,
    /// Cross-fade between slides.
    Fade,
    /// Slide the new slide in.
    Slide,
    /// Push the old slide out as the new one enters.
    Push,
    /// Wipe reveal.
    Wipe,
    /// Magic Move: interpolate matching shapes between adjacent slides.
    Morph,
}

/// Snapshot of an ordered build-in animation sequence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnimationDto {
    /// Ordered build steps.
    pub steps: Vec<BuildStepDto>,
}

/// Snapshot of a single build-in step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildStepDto {
    /// Index into `slide.shapes` of the shape this step reveals (or hides).
    pub shape_index: usize,
    /// The reveal or hide effect.
    pub effect: BuildEffectDto,
    /// Duration of the effect in milliseconds.
    pub duration_ms: u32,
    /// When this step fires. Defaults to `on_click` so old snapshots
    /// deserialize unchanged.
    #[serde(default)]
    pub trigger: TriggerDto,
    /// Delay before the effect starts, in milliseconds, after the trigger
    /// fires. Defaults to `0` so old snapshots deserialize unchanged.
    #[serde(default)]
    pub delay_ms: u32,
    /// Optional motion path (waypoints in EMU). Only meaningful when
    /// [`effect`](Self::effect) is [`BuildEffectDto::MotionPath`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion_path: Option<Vec<RectDto>>,
}

/// The reveal or hide effect for a build step, mirroring [`slides_core::BuildEffect`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuildEffectDto {
    /// Fade the shape in (opacity 0 -> 1).
    Fade,
    /// Slide the shape in from the left.
    SlideInLeft,
    /// Slide the shape in from the right.
    SlideInRight,
    /// Slide the shape in from the top.
    SlideInTop,
    /// Slide the shape in from the bottom.
    SlideInBottom,
    /// Toggle visibility hidden -> visible instantly.
    Appear,
    /// Hide a shape that was already visible (opacity 1 -> 0).
    Disappear,
    /// Move the shape along the step's `motion_path` waypoints, in EMU.
    MotionPath,
}

/// When a build step fires, mirroring [`slides_core::Trigger`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TriggerDto {
    /// The step fires on a presenter click (the default).
    #[default]
    OnClick,
    /// The step fires simultaneously with the previous step.
    WithPrevious,
    /// The step fires immediately after the previous step completes.
    AfterPrevious,
}

/// Snapshot of a shape for the frontend.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum ShapeSnapshot {
    /// An editable text box.
    TextBox(TextBoxSnapshot),
    /// An opaque, byte-for-byte preserved object.
    Passthrough(PassthroughSnapshot),
    /// An image referencing bytes in the deck media store.
    Image(ImageShapeSnapshot),
    /// A geometric shape.
    Geometric(GeometricShapeSnapshot),
    /// A table: a grid of editable cells.
    Table(TableShapeSnapshot),
    /// A chart: a data visualization rendered as SVG.
    Chart(ChartShapeSnapshot),
}

/// Snapshot of a chart shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartShapeSnapshot {
    /// Stable shape id used for cross-slide morph matching (empty when unset).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// Position, size, and rotation of the chart.
    pub transform: TransformDto,
    /// Kind of chart.
    pub chart_type: ChartTypeDto,
    /// Data plotted by the chart.
    pub data: ChartDataDto,
    /// Optional chart title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// The kind of chart, mirroring [`slides_core::ChartType`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChartTypeDto {
    /// Horizontal bars.
    Bar,
    /// Vertical columns.
    Column,
    /// Connected line segments.
    Line,
    /// Filled area below a line.
    Area,
    /// Pie slices.
    Pie,
    /// Scatter (XY) points.
    Scatter,
}

/// Data backing a chart, mirroring [`slides_core::ChartData`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum ChartDataDto {
    /// Category-aligned data for bar, column, line, area, and pie charts.
    Category {
        /// Category labels, shared across every series.
        categories: Vec<String>,
        /// One or more value series, each aligned with `categories`.
        series: Vec<CategorySeriesDto>,
    },
    /// XY (scatter) data.
    #[serde(rename = "xy")]
    XY {
        /// One or more point series.
        series: Vec<XYSeriesDto>,
    },
}

/// A value series aligned with a set of categories.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CategorySeriesDto {
    /// Series name, shown in the legend.
    #[serde(default)]
    pub name: String,
    /// One numeric value per category.
    pub values: Vec<f64>,
}

/// A series of (x, y) points for scatter charts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct XYSeriesDto {
    /// Series name, shown in the legend.
    #[serde(default)]
    pub name: String,
    /// Ordered (x, y) pairs.
    pub points: Vec<XYPointDto>,
}

/// A single (x, y) point in an [`XYSeriesDto`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct XYPointDto {
    /// Horizontal coordinate.
    pub x: f64,
    /// Vertical coordinate.
    pub y: f64,
}

/// Snapshot of an image shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageShapeSnapshot {
    /// Stable shape id used for cross-slide morph matching (empty when unset).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// Position, size, and rotation of the image.
    pub transform: TransformDto,
    /// Key of this image's bytes in the deck media store.
    pub media_ref: String,
    /// Accessible image description.
    pub alt_text: Option<String>,
    /// Optional crop applied to the image.
    pub crop: Option<CropDto>,
}

/// Snapshot of a geometric shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeometricShapeSnapshot {
    /// Stable shape id used for cross-slide morph matching (empty when unset).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// Position, size, and rotation of the shape.
    pub transform: TransformDto,
    /// Primitive geometry of the shape.
    pub geometry: GeometryDto,
    /// Visual style of the shape.
    pub style: StyleDto,
}

/// Horizontal alignment of cell text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CellAlignDto {
    /// Left-aligned text.
    #[default]
    Left,
    /// Centered text.
    Center,
    /// Right-aligned text.
    Right,
}

/// A single border edge: color, width, and dash style.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BorderEdgeDto {
    /// Edge color.
    pub color: ColorDto,
    /// Width in EMU.
    pub width_emu: f64,
    /// Dash pattern of the edge.
    #[serde(default)]
    pub dash: DashStyleDto,
}

/// The four borders of a cell (or the table default).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableBordersDto {
    /// Top edge, if any.
    #[serde(default)]
    pub top: Option<BorderEdgeDto>,
    /// Bottom edge, if any.
    #[serde(default)]
    pub bottom: Option<BorderEdgeDto>,
    /// Left edge, if any.
    #[serde(default)]
    pub left: Option<BorderEdgeDto>,
    /// Right edge, if any.
    #[serde(default)]
    pub right: Option<BorderEdgeDto>,
}

/// A single cell in a table.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableCellDto {
    /// Plain-text content of the cell.
    #[serde(default)]
    pub text: String,
    /// Styled paragraphs for the editor and presentation windows, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rich_text: Option<Vec<ParagraphDto>>,
    /// Cell fill, or `None` to inherit the table default.
    #[serde(default)]
    pub fill: Option<FillDto>,
    /// Cell-level border overrides. When `None`, inherit the table default.
    #[serde(default)]
    pub borders: Option<TableBordersDto>,
    /// Horizontal alignment of the cell text.
    #[serde(default)]
    pub align: CellAlignDto,
}

/// A single row of cells in a table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableRowDto {
    /// Row height in EMU.
    pub height: f64,
    /// Cells, left to right.
    pub cells: Vec<TableCellDto>,
}

/// Snapshot of a table shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableShapeSnapshot {
    /// Stable shape id used for cross-slide morph matching (empty when unset).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// Position, size, and rotation of the table.
    pub transform: TransformDto,
    /// Rows, top to bottom.
    pub rows: Vec<TableRowDto>,
    /// Per-column width in EMU.
    pub column_widths: Vec<f64>,
    /// Default cell borders applied when a cell has no explicit border.
    #[serde(default)]
    pub default_borders: TableBordersDto,
    /// Whether the first row is rendered as a header (bold, distinct fill).
    #[serde(default)]
    pub header_row: bool,
}

/// Placement of a shape: a bounding frame plus a rotation around its center.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransformDto {
    /// Bounding rectangle, in EMU.
    pub frame: RectDto,
    /// Rotation around the frame center, in degrees.
    pub rotation: f64,
}

/// The geometric primitive a shape is built from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GeometryDto {
    /// A plain rectangle.
    Rectangle,
    /// A rectangle with rounded corners.
    RoundedRectangle {
        /// Corner radius, in EMU.
        radius: f64,
    },
    /// An ellipse (a circle when square).
    Ellipse,
    /// A triangle.
    Triangle,
    /// A straight line.
    Line,
    /// A single-headed arrow.
    Arrow,
    /// A right-arrow callout shape.
    RightArrowCallout,
    /// A five-pointed star.
    Star5,
}

/// Visual style applied to a geometric shape.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StyleDto {
    /// Interior fill, if any.
    pub fill: Option<FillDto>,
    /// Outline (stroke), if any.
    pub outline: Option<OutlineDto>,
    /// Drop shadow, if any.
    pub shadow: Option<ShadowDto>,
}

/// Fill applied to a shape's interior.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FillDto {
    /// A single solid color.
    Solid(ColorDto),
}

/// Outline (stroke) of a shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutlineDto {
    /// Stroke color.
    pub color: ColorDto,
    /// Stroke width, in EMU.
    pub width_emu: f64,
    /// Dash pattern of the stroke.
    pub dash: DashStyleDto,
}

/// Dash pattern for an outline.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DashStyleDto {
    /// A continuous, unbroken line.
    #[default]
    Solid,
    /// A dashed line.
    Dash,
    /// A dotted line.
    Dot,
    /// An alternating dash-dot line.
    DashDot,
}

/// Drop shadow drawn behind a shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShadowDto {
    /// Horizontal offset, in EMU.
    pub offset_x: f64,
    /// Vertical offset, in EMU.
    pub offset_y: f64,
    /// Blur radius, in EMU.
    pub blur: f64,
    /// Shadow color.
    pub color: ColorDto,
    /// Shadow opacity, in the range `0.0..=1.0`.
    pub opacity: f64,
}

/// Crop applied to an image, as fractions of its native size in `0.0..=1.0`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CropDto {
    /// Fraction cropped from the left edge.
    pub left: f64,
    /// Fraction cropped from the top edge.
    pub top: f64,
    /// Fraction cropped from the right edge.
    pub right: f64,
    /// Fraction cropped from the bottom edge.
    pub bottom: f64,
}

/// Media entry sent to the frontend, with bytes base64-encoded.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaEntryDto {
    /// MIME type of the stored bytes (e.g. `image/png`).
    pub mime: String,
    /// Raw media bytes, base64-encoded.
    pub bytes: String,
    /// Native pixel width of the media.
    pub width: u32,
    /// Native pixel height of the media.
    pub height: u32,
}

/// Where a comment thread is anchored. Mirrors [`slides_core::CommentAnchor`].
///
/// Internally tagged by `kind` (snake_case) so the frontend can discriminate the
/// variant, while the nested fields use camelCase to match the rest of the
/// snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CommentAnchorDto {
    /// Anchored to a whole slide.
    Slide {
        /// Id of the slide this comment is anchored to.
        #[serde(rename = "slideId")]
        slide_id: String,
    },
    /// Anchored to a specific shape (by id).
    Shape {
        /// Id of the slide containing the shape.
        #[serde(rename = "slideId")]
        slide_id: String,
        /// Id of the shape this comment is anchored to.
        #[serde(rename = "shapeId")]
        shape_id: String,
    },
    /// Anchored to a text range within a text box.
    TextRange {
        /// Id of the slide containing the text box.
        #[serde(rename = "slideId")]
        slide_id: String,
        /// Id of the text box shape.
        #[serde(rename = "shapeId")]
        shape_id: String,
        /// Inclusive byte offset where the range starts.
        start: usize,
        /// Exclusive byte offset where the range ends.
        end: usize,
    },
}

/// A single comment in a thread. Mirrors [`slides_core::Comment`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommentDto {
    /// Unique id.
    pub id: String,
    /// Author name (free text).
    pub author: String,
    /// Comment body (plain text).
    pub body: String,
    /// ISO 8601 timestamp (UTC).
    pub timestamp: String,
    /// Whether this comment is resolved (applies to the thread root).
    #[serde(default)]
    pub resolved: bool,
}

/// A comment thread anchored to a target within the deck. Mirrors
/// [`slides_core::CommentThread`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommentThreadDto {
    /// Unique thread id.
    pub id: String,
    /// Where this thread is anchored.
    pub anchor: CommentAnchorDto,
    /// The root comment followed by its replies, in chronological order.
    pub comments: Vec<CommentDto>,
    /// Optional assignee (free-text name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assigned_to: Option<String>,
    /// Whether the entire thread is resolved.
    #[serde(default)]
    pub resolved: bool,
}

/// Converts a model [`slides_core::CommentAnchor`] into its DTO.
fn comment_anchor_to_dto(anchor: &slides_core::CommentAnchor) -> CommentAnchorDto {
    match anchor {
        slides_core::CommentAnchor::Slide { slide_id } => CommentAnchorDto::Slide {
            slide_id: slide_id.clone(),
        },
        slides_core::CommentAnchor::Shape { slide_id, shape_id } => CommentAnchorDto::Shape {
            slide_id: slide_id.clone(),
            shape_id: shape_id.clone(),
        },
        slides_core::CommentAnchor::TextRange {
            slide_id,
            shape_id,
            start,
            end,
        } => CommentAnchorDto::TextRange {
            slide_id: slide_id.clone(),
            shape_id: shape_id.clone(),
            start: *start,
            end: *end,
        },
    }
}

/// Converts a [`CommentAnchorDto`] into the model type.
fn comment_anchor_from_dto(dto: &CommentAnchorDto) -> slides_core::CommentAnchor {
    match dto {
        CommentAnchorDto::Slide { slide_id } => slides_core::CommentAnchor::Slide {
            slide_id: slide_id.clone(),
        },
        CommentAnchorDto::Shape { slide_id, shape_id } => slides_core::CommentAnchor::Shape {
            slide_id: slide_id.clone(),
            shape_id: shape_id.clone(),
        },
        CommentAnchorDto::TextRange {
            slide_id,
            shape_id,
            start,
            end,
        } => slides_core::CommentAnchor::TextRange {
            slide_id: slide_id.clone(),
            shape_id: shape_id.clone(),
            start: *start,
            end: *end,
        },
    }
}

/// Converts a model [`slides_core::Comment`] into its DTO.
fn comment_to_dto(comment: &slides_core::Comment) -> CommentDto {
    CommentDto {
        id: comment.id.clone(),
        author: comment.author.clone(),
        body: comment.body.clone(),
        timestamp: comment.timestamp.clone(),
        resolved: comment.resolved,
    }
}

/// Converts a model [`slides_core::CommentThread`] into its DTO.
fn comment_thread_to_dto(thread: &slides_core::CommentThread) -> CommentThreadDto {
    CommentThreadDto {
        id: thread.id.clone(),
        anchor: comment_anchor_to_dto(&thread.anchor),
        comments: thread.comments.iter().map(comment_to_dto).collect(),
        assigned_to: thread.assigned_to.clone(),
        resolved: thread.resolved,
    }
}

/// Snapshot of a text box shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextBoxSnapshot {
    /// Stable shape id used for cross-slide morph matching (empty when unset).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// Bounding rectangle in EMU.
    pub frame: RectDto,
    /// Paragraphs inside the text box.
    pub paragraphs: Vec<ParagraphDto>,
}

/// Bounding rectangle in EMU.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RectDto {
    /// Horizontal position, in EMU.
    pub x: f64,
    /// Vertical position, in EMU.
    pub y: f64,
    /// Width, in EMU.
    pub width: f64,
    /// Height, in EMU.
    pub height: f64,
}

/// Snapshot of an opaque passthrough shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PassthroughSnapshot {
    /// Identifier from the source object.
    pub id: String,
    /// Human-readable label.
    pub label: String,
    /// Source part path.
    pub source_part: String,
    /// Bounding rectangle in EMU, if it could be parsed.
    pub frame: Option<RectDto>,
}

/// Vertical alignment of a run.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VerticalAlignDto {
    /// Normal baseline alignment.
    #[default]
    Baseline,
    /// Superscript text.
    Superscript,
    /// Subscript text.
    Subscript,
}

/// Hyperlink attached to a run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkDto {
    /// URL target of the link.
    pub url: String,
    /// Optional display text override.
    pub display: Option<String>,
}

/// Heading level for a paragraph style.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeadingLevelDto {
    /// Heading level 1.
    H1,
    /// Heading level 2.
    H2,
    /// Heading level 3.
    H3,
    /// Heading level 4.
    H4,
    /// Heading level 5.
    H5,
    /// Heading level 6.
    H6,
}

/// Paragraph-level style data transfer object.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParagraphStyleDto {
    /// Horizontal paragraph alignment, defaulting to left for old snapshots.
    #[serde(default)]
    pub alignment: slides_core::ParagraphAlignment,
    /// Line distance with its original unit, if set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_spacing: Option<slides_core::ParagraphSpacing>,
    /// Additional space before this paragraph.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_before: Option<slides_core::ParagraphSpacing>,
    /// Additional space after this paragraph.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_after: Option<slides_core::ParagraphSpacing>,
    /// Default tab interval in EMU.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_tab_size: Option<u32>,
    /// Explicit tab stops, including an empty list that clears inherited stops.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_stops: Option<Vec<slides_core::TabStop>>,
    /// Heading level, if this paragraph is a heading.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heading: Option<HeadingLevelDto>,
    /// Whether this paragraph is a block quote.
    #[serde(default)]
    pub blockquote: bool,
    /// Whether this paragraph is a fenced code block.
    #[serde(default)]
    pub code_block: bool,
    /// Stepped code highlighting ranges (e.g. "1-3|4|5,7") for a code block.
    /// `None` means no stepping applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_step_ranges: Option<String>,
    /// Indentation level of the paragraph.
    #[serde(default)]
    pub indent_level: u32,
}

/// Paragraph data transfer object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParagraphDto {
    /// Inline text runs.
    pub runs: Vec<RunDto>,
    /// List style of the paragraph.
    pub list_style: String,
    /// Paragraph-level style.
    #[serde(default)]
    pub style: ParagraphStyleDto,
}

/// Inline text run data transfer object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunDto {
    /// Text content.
    pub text: String,
    /// Bold formatting.
    pub bold: bool,
    /// Italic formatting.
    pub italic: bool,
    /// Underline formatting.
    pub underline: bool,
    /// Strikethrough formatting.
    #[serde(default)]
    pub strikethrough: bool,
    /// Vertical alignment of the run.
    #[serde(default)]
    pub vertical_align: VerticalAlignDto,
    /// Hyperlink attached to this run.
    #[serde(default)]
    pub link: Option<LinkDto>,
    /// Inline code flag.
    #[serde(default)]
    pub code: bool,
    /// Run-level font family override.
    #[serde(default)]
    pub font_family: Option<String>,
    /// Explicit font size in EMU (12,700 per point).
    #[serde(default)]
    pub font_size: Option<f64>,
    /// Explicit text color, when present in the source.
    #[serde(default)]
    pub color: Option<ColorDto>,
}

/// Loss ledger warning data transfer object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WarningDto {
    /// Identifier of the affected slide.
    pub slide_id: String,
    /// Human-readable warning message.
    pub message: String,
}

/// A misspelled word and its byte span within the checked text. Mirrors
/// [`slides_spell::Misspelling`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MisspellingDto {
    /// The misspelled token exactly as it appeared in the source text.
    pub word: String,
    /// Inclusive byte offset of the token within the checked text.
    pub byte_start: usize,
    /// Exclusive byte offset of the token within the checked text.
    pub byte_end: usize,
}

/// Interpolatable transform state for a morph, mirroring
/// [`slides_animation::MorphTransform`]. Coordinates are in EMU; rotation is in
/// degrees around the frame center.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MorphTransformDto {
    /// Horizontal position, in EMU.
    pub x: f64,
    /// Vertical position, in EMU.
    pub y: f64,
    /// Width, in EMU.
    pub width: f64,
    /// Height, in EMU.
    pub height: f64,
    /// Rotation around the frame center, in degrees.
    pub rotation: f64,
}

/// One shape's morph interpolation between two adjacent slides, mirroring
/// [`slides_animation::MorphFrame`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MorphFrameDto {
    /// The shape id being morphed (present on at least one of the two slides).
    pub shape_id: String,
    /// Source transform on the previous slide. `None` when the shape is new on
    /// the next slide (fade-in).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<MorphTransformDto>,
    /// Target transform on the next slide. `None` when the shape is being
    /// removed (fade-out).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<MorphTransformDto>,
}

/// State returned to the presenter window.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PresenterState {
    /// Deck body font used by the editor and renderer.
    pub body_font: String,
    /// Deck heading font used by the editor and renderer.
    pub heading_font: String,
    /// Theme background shared with the editor.
    pub background: ColorDto,
    /// Current slide snapshot.
    pub current_slide: SlideSnapshot,
    /// Next slide snapshot, if any.
    pub next_slide: Option<SlideSnapshot>,
    /// One-based index of the current slide.
    pub slide_number: usize,
    /// Total number of slides.
    pub total: usize,
    /// Plain-text notes for the current slide.
    pub notes: String,
    /// Media store, base64-encoded, so presenter slides can render images.
    #[serde(default)]
    pub media: BTreeMap<String, MediaEntryDto>,
    /// Deck slide size (aspect ratio), when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slide_size: Option<SlideSizeDto>,
    /// Whether the deck is rendered in high-contrast mode.
    #[serde(default)]
    pub high_contrast: bool,
    /// Presenter settings (laser pointer, highlighter colors and defaults).
    #[serde(default)]
    pub presenter_settings: PresenterSettingsDto,
}

/// Recovery snapshot metadata returned to the frontend.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoverySnapshot {
    /// Recovery file identifier (filename including `.pptx`).
    pub id: String,
    /// Timestamp string from the filename.
    pub timestamp: String,
    /// Deck identifier from the filename.
    pub deck_id: String,
}

/// Creates a new blank deck and returns its snapshot.
///
/// When `template_name` is `Some`, the named built-in template is applied to
/// the fresh deck (its theme, master, and layouts) before the snapshot is
/// returned. `None` leaves the default blank deck unchanged.
#[tauri::command]
pub fn new_deck(
    template_name: Option<String>,
    discard_changes: Option<bool>,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let bytes = slides_pptx::create_blank_pptx();
    let mut session = slides_pptx::load(&bytes).map_err(|e| e.to_string())?;
    let fresh = slides_core::Deck::new();
    session.deck_mut().id = fresh.id;
    let is_dirty = template_name.is_some();
    if let Some(name) = template_name {
        let command = Box::new(slides_core::SetTemplate::new(name));
        session.execute(command).map_err(|e| e.to_string())?;
    }
    replace_session(
        &state,
        session,
        DocumentStatus {
            is_dirty,
            ..DocumentStatus::default()
        },
        discard_changes.unwrap_or(false),
        None,
    )
}

/// Lists the six built-in templates with display names and theme previews for
/// the template picker.
#[tauri::command]
pub fn list_templates() -> Vec<TemplateInfoDto> {
    slides_core::TemplateRegistry::names()
        .into_iter()
        .filter_map(slides_core::TemplateRegistry::get)
        .map(template_definition_to_dto)
        .collect()
}

/// Applies a built-in template to the current deck and returns the updated
/// deck snapshot. The change is applied via the verified
/// [`slides_core::SetTemplate`] command so it is undoable.
#[tauri::command]
pub fn set_template(
    template_name: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = Box::new(slides_core::SetTemplate::new(template_name));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Sets or clears a slide's layout reference and returns the updated deck
/// snapshot. Pass `None` (or omit `layout_name`) to clear the layout. The
/// change is applied via the verified [`slides_core::SetSlideLayout`] command
/// so it is undoable.
#[tauri::command]
pub fn set_slide_layout(
    slide_id: String,
    layout_name: Option<String>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = Box::new(slides_core::SetSlideLayout::new(slide_id, layout_name));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Sets or clears a slide's rehearsed duration (for auto-advance) and returns
/// the updated deck snapshot. Pass `None` (or omit `duration_ms`) to clear the
/// timing. The change is applied via the verified
/// [`slides_core::SetSlideRehearsedDuration`] command so it is undoable.
#[tauri::command]
pub fn set_slide_rehearsed_duration(
    slide_id: String,
    duration_ms: Option<u32>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = Box::new(slides_core::SetSlideRehearsedDuration::new(
        slide_id,
        duration_ms,
    ));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Opens a PPTX or imports an ODP into a new native editing session.
#[tauri::command]
pub fn open_deck(
    path: String,
    discard_changes: Option<bool>,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    open_presentation(path, discard_changes.unwrap_or(false), &state)
}

fn open_presentation(
    path: String,
    discard_changes: bool,
    state: &AppState,
) -> Result<DeckSnapshot, String> {
    let file = Path::new(&path);
    let (session, status) = if has_extension(file, "pptx") {
        let (bytes, baseline) = DiskBaseline::read(file).map_err(|e| e.to_string())?;
        (
            slides_pptx::load(&bytes).map_err(|e| e.to_string())?,
            DocumentStatus {
                path: Some(path),
                disk_baseline: Some(Arc::new(baseline)),
                ..DocumentStatus::default()
            },
        )
    } else if has_extension(file, "odp") {
        // Protect the file actually imported even if the link is later retargeted.
        let path = if file.ancestors().any(Path::is_symlink) {
            file.canonicalize()
                .map_err(|e| e.to_string())?
                .into_os_string()
                .into_string()
                .map_err(|_| "The ODP link target has an unsupported file name")?
        } else {
            path
        };
        let bytes = fs::read(&path).map_err(|e| e.to_string())?;
        let (mut deck, warnings) =
            slides_odp::load_with_warnings(&bytes).map_err(|e| e.to_string())?;
        if deck.slides.is_empty() {
            return Err("The ODP presentation contains no slides".into());
        }
        let mut ledger = slides_pptx::LossLedger::new();
        for warning in warnings {
            ledger.add(slides_pptx::LossWarning::new(
                warning.slide_id.unwrap_or_default(),
                warning.message,
            ));
        }
        for slide in &mut deck.slides {
            // The converter reports these opaque objects in its loss ledger.
            // Their foreign XML cannot be written into native slide parts.
            slide
                .shapes
                .retain(|shape| !matches!(shape, slides_core::Shape::Passthrough(_)));
        }
        (
            slides_pptx::Session::from_converted_deck(deck, ledger).map_err(|e| e.to_string())?,
            DocumentStatus {
                import_source: Some(path),
                is_dirty: true,
                ..DocumentStatus::default()
            },
        )
    } else {
        return Err("Choose a PowerPoint (.pptx) or OpenDocument (.odp) presentation".into());
    };
    replace_session(state, session, status, discard_changes, None)
}

/// Saves the current deck to the given path.
#[tauri::command]
pub fn save_deck(
    path: Option<String>,
    state: State<'_, AppState>,
) -> Result<DocumentStatus, String> {
    save_current_deck(path, &state)
}

fn save_current_deck(path: Option<String>, state: &AppState) -> Result<DocumentStatus, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let mut document = state.document.lock().map_err(|e| e.to_string())?;
    let path = path
        .or_else(|| document.path.clone())
        .ok_or("Choose a file for the first save")?;
    let destination = Path::new(&path);
    if !has_extension(destination, "pptx") {
        return Err("Choose a PowerPoint (.pptx) file for saving".into());
    }
    let mut tracker = state.recovery.lock().map_err(|e| e.to_string())?;
    let check_destination = |path: &Path| {
        protect_import_source(&document, path)?;
        if is_recovery_destination(&tracker.dir, path) {
            return Err(
                "Choose a different file for saving. This path is managed by recovery.".into(),
            );
        }
        Ok(())
    };
    check_destination(destination)?;
    let bytes = slides_pptx::save(session).map_err(|e| e.to_string())?;
    let saved = crate::document::save_pptx(
        destination,
        &bytes,
        document.disk_baseline.as_deref(),
        check_destination,
    )?;
    // The rename is visible even if directory sync or session commit fails.
    // Keep that disk revision for retry, and retire edits only after both succeed.
    document.path = Some(path);
    document.disk_baseline = Some(saved.baseline);
    saved.durability.map_err(|e| e.to_string())?;
    session.commit_save(bytes).map_err(|e| e.to_string())?;
    document.is_dirty = false;
    let status = document.clone();
    drop(document);
    let deck_id = session.deck().id.clone();
    cancel_pending_recovery(state, &mut tracker);
    retire_deck_snapshots(&tracker.dir, &deck_id);
    if let Some(source) = &tracker.restored_snapshot {
        // The presentation is durable. Retry transient cleanup errors on a
        // later save without reporting the completed save as a failure.
        match retire_restored_snapshot(&tracker.dir, source) {
            Ok(()) => tracker.restored_snapshot = None,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                tracker.restored_snapshot = None;
            }
            Err(_) => {}
        }
    }
    drop(tracker);
    // Record a content-addressed version snapshot (deduplicated by hash).
    // Errors here never block the PPTX save itself.
    let _ = crate::versions::save_snapshot(&state.version_dir, &deck_id, session.deck());
    drop(guard);
    Ok(status)
}

/// Current file identity, without transferring deck or image payloads.
#[tauri::command]
pub fn get_document_status(state: State<'_, AppState>) -> Result<DocumentStatus, String> {
    state
        .document
        .lock()
        .map(|status| status.clone())
        .map_err(|e| e.to_string())
}

fn replace_session(
    state: &AppState,
    session: slides_pptx::Session,
    status: DocumentStatus,
    discard_changes: bool,
    restored_snapshot: Option<RestoredSnapshot>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let mut document = state.document.lock().map_err(|e| e.to_string())?;
    document.check_replace(discard_changes)?;
    let mut tracker = state.recovery.lock().map_err(|e| e.to_string())?;
    let mut presenter_index = state.presenter_index.lock().map_err(|e| e.to_string())?;
    // Parsing succeeded and every required lock is held before replacing work.
    cancel_pending_recovery(state, &mut tracker);
    if discard_changes {
        if let Some(previous) = guard.as_ref() {
            retire_deck_snapshots(&tracker.dir, &previous.deck().id);
        }
    }
    let snapshot = session_snapshot(state, &session);
    *guard = Some(session);
    *document = status;
    tracker.restored_snapshot = restored_snapshot;
    *presenter_index = 0;
    Ok(snapshot)
}

fn session_snapshot(state: &AppState, session: &slides_pptx::Session) -> DeckSnapshot {
    let mut snapshot = state.snapshot_with_media(session.deck());
    snapshot.warnings = session
        .loss_ledger()
        .warnings()
        .iter()
        .map(warning_to_dto)
        .collect();
    snapshot
}

fn protect_import_source(status: &DocumentStatus, destination: &Path) -> Result<(), String> {
    if status
        .import_source
        .as_deref()
        .is_some_and(|source| same_file(Path::new(source), destination))
    {
        Err("Choose a different destination to preserve the original ODP presentation".into())
    } else {
        Ok(())
    }
}

/// Persist a final recovery copy before close or another document transition.
#[tauri::command]
pub fn flush_recovery(state: State<'_, AppState>) -> Result<(), String> {
    flush_current_recovery(&state)
}

fn flush_current_recovery(state: &AppState) -> Result<(), String> {
    let guard = state.session.lock().map_err(|e| e.to_string())?;
    let Some(session) = guard.as_ref() else {
        return Ok(());
    };
    let document = state.document.lock().map_err(|e| e.to_string())?;
    if !document.is_dirty {
        return Ok(());
    }
    let bytes = slides_pptx::save(session).map_err(|e| e.to_string())?;
    let mut tracker = state.recovery.lock().map_err(|e| e.to_string())?;
    write_recovery_snapshot(
        &tracker.dir,
        &session.deck().id,
        &bytes,
        document.import_source.as_deref(),
    )?;
    tracker.cancel(state.recovery_token.fetch_add(1, Ordering::SeqCst) + 1);
    Ok(())
}

/// Called only after the editor flushed drafts and resolved its close dialog.
#[tauri::command]
pub fn complete_close(
    discard_changes: bool,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let guard = state.session.lock().map_err(|e| e.to_string())?;
    state
        .document
        .lock()
        .map_err(|e| e.to_string())?
        .check_replace(discard_changes)?;
    if discard_changes {
        if let Some(session) = guard.as_ref() {
            if let Ok(mut tracker) = state.recovery.lock() {
                cancel_pending_recovery(&state, &mut tracker);
                retire_deck_snapshots(&tracker.dir, &session.deck().id);
            }
        }
    }
    drop(guard);
    state.close_confirmed.store(true, Ordering::SeqCst);
    app.exit(0);
    Ok(())
}

/// Frontend DTOs for version history. The canonical definitions live in
/// [`crate::versions`]; these aliases expose the command return types under
/// the conventional `...Dto` names used by the rest of this module. The nested
/// per-slide diff shape (`SlideDiff`) is carried inside [`VersionDiffDto`].
pub use crate::versions::{SnapshotInfo as VersionInfoDto, VersionDiff as VersionDiffDto};

/// Replaces the entire deck model with a captured one. Used by
/// [`restore_version`] so a restore is reversible via the undo bus: the
/// command's `inverse` captures the deck's prior state.
#[derive(Debug)]
struct RestoreDeck {
    replacement: Box<slides_core::Deck>,
}

impl RestoreDeck {
    /// Wraps the deck model that will replace the current one on `apply`.
    fn new(replacement: slides_core::Deck) -> Self {
        Self {
            replacement: Box::new(replacement),
        }
    }
}

impl slides_core::Command for RestoreDeck {
    fn apply(&self, deck: &mut slides_core::Deck) {
        *deck = (*self.replacement).clone();
    }

    fn inverse(&self, deck: &slides_core::Deck) -> Box<dyn slides_core::Command> {
        Box::new(Self::new(deck.clone()))
    }

    fn serialized_size(&self) -> usize {
        serde_json::to_string(self.replacement.as_ref()).map_or(0, |s| s.len())
    }

    fn affected_slide_ids(&self) -> Vec<String> {
        // Return ALL slide ids from the replacement deck so that undo (which
        // wraps the prior deck in another RestoreDeck) correctly re-marks
        // slides as dirty. Without this, undo-after-save would leave the
        // model and file desynced (the file would contain the restored deck
        // while the editor shows the prior one).
        self.replacement
            .slides
            .iter()
            .map(|s| s.id.clone())
            .collect()
    }
}

/// Lists every saved version for the current deck, newest first. Reads only
/// the deck's index file — no snapshot payloads.
#[tauri::command]
pub fn list_versions(state: State<'_, AppState>) -> Result<Vec<VersionInfoDto>, String> {
    let deck_id = {
        let guard = state.session.lock().map_err(|e| e.to_string())?;
        guard.as_ref().ok_or("no deck is open")?.deck().id.clone()
    };
    crate::versions::list_snapshots(&state.version_dir, &deck_id)
}

/// Loads a saved version's deck model and returns it as a read-only snapshot.
#[tauri::command]
pub fn get_version(hash: String, state: State<'_, AppState>) -> Result<DeckSnapshot, String> {
    let deck_id = {
        let guard = state.session.lock().map_err(|e| e.to_string())?;
        guard.as_ref().ok_or("no deck is open")?.deck().id.clone()
    };
    let deck = crate::versions::load_snapshot(&state.version_dir, &deck_id, &hash)?;
    Ok(state.snapshot(&deck))
}

/// Restores a saved version into the current session. The swap goes through
/// the command bus so it is undoable. Returns the resulting deck snapshot.
#[tauri::command]
pub fn restore_version(
    hash: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let deck_id = session.deck().id.clone();
    // Capture the current slide ids so slides removed by the restore are still
    // regenerated on the next PPTX save.
    let prior_slide_ids: Vec<String> = session.deck().slides.iter().map(|s| s.id.clone()).collect();
    let restored = crate::versions::load_snapshot(&state.version_dir, &deck_id, &hash)?;
    let restored_ids: Vec<String> = restored.slides.iter().map(|s| s.id.clone()).collect();
    let command = Box::new(RestoreDeck::new(restored));
    session.execute(command).map_err(|e| e.to_string())?;
    for id in prior_slide_ids.iter().chain(restored_ids.iter()) {
        session.mark_slide_dirty(id);
    }
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Assigns (or replaces) a user-assigned label on a saved version.
#[tauri::command]
pub fn name_version(hash: String, name: String, state: State<'_, AppState>) -> Result<(), String> {
    let deck_id = {
        let guard = state.session.lock().map_err(|e| e.to_string())?;
        guard.as_ref().ok_or("no deck is open")?.deck().id.clone()
    };
    crate::versions::name_snapshot(&state.version_dir, &deck_id, &hash, &name)
}

/// Returns a structural diff between two saved versions of the current deck.
#[tauri::command]
pub fn diff_versions(
    hash_a: String,
    hash_b: String,
    state: State<'_, AppState>,
) -> Result<VersionDiffDto, String> {
    let deck_id = {
        let guard = state.session.lock().map_err(|e| e.to_string())?;
        guard.as_ref().ok_or("no deck is open")?.deck().id.clone()
    };
    let deck_a = crate::versions::load_snapshot(&state.version_dir, &deck_id, &hash_a)?;
    let deck_b = crate::versions::load_snapshot(&state.version_dir, &deck_id, &hash_b)?;
    Ok(crate::versions::diff_snapshots(&deck_a, &deck_b))
}

/// Internal command that atomically replaces a chart's data and type. Used
/// when the data-table editor sends data whose kind does not match the chart's
/// current type (e.g. switching to/from scatter).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct SetChartDataAndType {
    slide_id: String,
    shape_index: usize,
    data: slides_core::ChartData,
    chart_type: slides_core::ChartType,
}

impl slides_core::Command for SetChartDataAndType {
    fn apply(&self, deck: &mut slides_core::Deck) {
        let Some(slide) = deck.slide_mut(&self.slide_id) else {
            return;
        };
        let Some(shape) = slide.shapes.get_mut(self.shape_index) else {
            return;
        };
        if let slides_core::Shape::Chart(chart) = shape {
            chart.data = self.data.clone();
            chart.chart_type = self.chart_type;
        }
    }

    fn inverse(&self, deck: &slides_core::Deck) -> Box<dyn slides_core::Command> {
        let (prior_data, prior_type) = deck
            .slide(&self.slide_id)
            .and_then(|slide| slide.shapes.get(self.shape_index))
            .and_then(|shape| match shape {
                slides_core::Shape::Chart(chart) => Some((chart.data.clone(), chart.chart_type)),
                _ => None,
            })
            .unwrap_or_else(|| (self.data.clone(), self.chart_type));
        Box::new(Self {
            slide_id: self.slide_id.clone(),
            shape_index: self.shape_index,
            data: prior_data,
            chart_type: prior_type,
        })
    }

    fn serialized_size(&self) -> usize {
        serde_json::to_string(self).map_or(0, |s| s.len())
    }

    fn affected_slide_ids(&self) -> Vec<String> {
        vec![self.slide_id.clone()]
    }

    fn validate(&self, deck: &slides_core::Deck) -> bool {
        let Some(slide) = deck.slide(&self.slide_id) else {
            return false;
        };
        let Some(shape) = slide.shapes.get(self.shape_index) else {
            return false;
        };
        let slides_core::Shape::Chart(chart) = shape else {
            return false;
        };
        slides_core::ChartShape::new(
            chart.transform,
            self.chart_type,
            self.data.clone(),
            chart.title.clone(),
        )
        .is_ok()
    }
}

/// Returns the current deck snapshot for re-rendering, or `None` if no deck is open.
#[tauri::command]
pub fn get_snapshot(state: State<'_, AppState>) -> Option<DeckSnapshot> {
    let guard = state.session.lock().ok()?;
    guard
        .as_ref()
        .map(|session| session_snapshot(&state, session))
}

/// Edits a paragraph inside a text box and returns the updated deck snapshot.
#[tauri::command]
pub fn edit_text(
    slide_id: String,
    shape_index: usize,
    paragraph_index: usize,
    runs: Vec<RunDto>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let core_runs: Vec<slides_core::Run> = runs.iter().map(run_from_dto).collect();
    let command = Box::new(slides_core::EditText::new(
        slide_id,
        shape_index,
        paragraph_index,
        core_runs,
    ));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Replaces all paragraphs in a text box and returns the updated deck snapshot.
#[tauri::command]
pub fn edit_text_box(
    slide_id: String,
    shape_index: usize,
    paragraphs: Vec<ParagraphDto>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let core_paragraphs: Vec<slides_core::Paragraph> =
        paragraphs.iter().map(paragraph_from_dto).collect();
    let command = Box::new(slides_core::EditTextBox::new(
        slide_id,
        shape_index,
        core_paragraphs,
    ));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Merge-patches a run's style flags and returns the updated deck snapshot.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn set_run_style(
    slide_id: String,
    shape_index: usize,
    paragraph_index: usize,
    run_index: usize,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    strikethrough: Option<bool>,
    vertical_align: Option<VerticalAlignDto>,
    code: Option<bool>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let mut command =
        slides_core::SetRunStyle::new(slide_id, shape_index, paragraph_index, run_index);
    if let Some(bold) = bold {
        command = command.bold(bold);
    }
    if let Some(italic) = italic {
        command = command.italic(italic);
    }
    if let Some(underline) = underline {
        command = command.underline(underline);
    }
    if let Some(strikethrough) = strikethrough {
        command = command.strikethrough(strikethrough);
    }
    if let Some(vertical_align) = vertical_align {
        command = match vertical_align {
            VerticalAlignDto::Baseline => command.baseline(),
            VerticalAlignDto::Superscript => command.superscript(),
            VerticalAlignDto::Subscript => command.subscript(),
        };
    }
    if let Some(code) = code {
        command = command.code(code);
    }
    session
        .execute(Box::new(command))
        .map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Replaces a paragraph's style and returns the updated deck snapshot.
#[tauri::command]
pub fn set_paragraph_style(
    slide_id: String,
    shape_index: usize,
    paragraph_index: usize,
    style: ParagraphStyleDto,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let core_style = paragraph_style_to_core(&style);
    let command = Box::new(slides_core::SetParagraphStyle::new(
        slide_id,
        shape_index,
        paragraph_index,
        core_style,
    ));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Ingests image bytes, stores them in the deck media store, appends an image
/// shape to the slide, and returns the updated deck snapshot.
#[tauri::command]
pub fn insert_image(
    slide_id: String,
    bytes: Vec<u8>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let ingested = slides_media::ingest(&bytes, &slides_media::IngestOptions::default())
        .map_err(|e| e.to_string())?;
    let entry = slides_core::MediaEntry {
        mime: ingested.mime.to_string(),
        bytes: ingested.bytes.clone(),
        width: ingested.width,
        height: ingested.height,
    };
    // Use the same content-addressed key the PPTX loader uses, so inserting an
    // image that already exists (or re-inserting a loaded image) dedups to a
    // single media entry instead of creating duplicate package parts.
    let media_key = slides_pptx::media_key(&ingested.bytes);
    let transform = centered_transform(ingested.width, ingested.height);

    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = Box::new(slides_core::InsertImage::new(
        slide_id, media_key, entry, transform, None,
    ));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Appends a geometric shape to a slide and returns the updated deck snapshot.
#[tauri::command]
pub fn add_shape(
    slide_id: String,
    geometry_kind: String,
    frame: Option<RectDto>,
    rotation: Option<f64>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let geometry = geometry_from_kind(&geometry_kind);

    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let core_style = default_shape_style(&session.deck().theme);
    let shape = slides_core::Shape::Geometric(slides_core::GeometricShape {
        id: slides_core::Shape::generate_id(),
        transform: shape_transform_from_frame(frame, geometry, rotation)?,
        geometry,
        style: core_style,
    });
    let command = Box::new(slides_core::AddShape::new(slide_id, shape));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Uses an explicit canvas placement when supplied, with a safe default for
/// menu-initiated shape creation. The frontend sends EMU bounds from a click or
/// drag; validating here keeps command clients from creating invalid geometry.
fn shape_transform_from_frame(
    frame: Option<RectDto>,
    geometry: slides_core::Geometry,
    rotation: Option<f64>,
) -> Result<slides_core::Transform, String> {
    let rotation = rotation.unwrap_or(0.0);
    if !rotation.is_finite() {
        return Err("shape rotation must be finite".into());
    }
    let Some(frame) = frame else {
        if matches!(geometry, slides_core::Geometry::Line) {
            return Ok(centered_line_transform());
        }
        return Ok(centered_transform(0, 0));
    };
    const MIN_SIDE_EMU: f64 = 76_200.0;
    let is_line = matches!(geometry, slides_core::Geometry::Line);
    if !frame.x.is_finite()
        || !frame.y.is_finite()
        || !frame.width.is_finite()
        || !frame.height.is_finite()
        || if is_line {
            frame.width <= 0.0 || frame.height <= 0.0
        } else {
            frame.width < MIN_SIDE_EMU || frame.height < MIN_SIDE_EMU
        }
    {
        return Err(if is_line {
            "line frame must have finite coordinates and nonzero dimensions".into()
        } else {
            "shape frame must have finite coordinates and at least 8px dimensions".into()
        });
    }
    Ok(slides_core::Transform {
        frame: rect_to_core(frame),
        rotation,
    })
}

/// Appends a new, empty editable text box at the given EMU frame to a slide and
/// returns the updated deck snapshot. Created through the verified
/// [`slides_core::AddShape`] command (with a [`slides_core::Shape::TextBox`]),
/// so the insertion is undoable and saves with the rest of the slide.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn add_text_box(
    slide_id: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    as_title: Option<bool>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let shape = slides_core::Shape::TextBox(slides_core::TextBox {
        id: slides_core::Shape::generate_id(),
        frame: slides_core::Rect::new(x, y, width, height),
        paragraphs: if as_title.unwrap_or(false) {
            vec![slides_core::Paragraph {
                runs: vec![slides_core::Run {
                    text: String::new(),
                    bold: true,
                    font_size: Some(457_200.0),
                    font_family: Some(session.deck().theme.heading_font.clone()),
                    ..Default::default()
                }],
                style: slides_core::ParagraphStyle {
                    heading: Some(slides_core::HeadingLevel::H1),
                    ..Default::default()
                },
                ..Default::default()
            }]
        } else {
            Vec::new()
        },
    });
    let command = Box::new(slides_core::AddShape::new(slide_id, shape));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Appends a new blank slide to the deck and returns the updated snapshot. The
/// slide is added to the in-memory model so it is immediately editable; it is
/// inserted after the current slide's position when an index is supplied,
/// otherwise at the end.
#[tauri::command]
pub fn new_slide(
    after_index: Option<usize>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let slide = slides_core::Slide {
        id: slides_core::Shape::generate_id(),
        ..Default::default()
    };
    let insert_at = after_index
        .map(|i| (i + 1).min(session.deck().slides.len()))
        .unwrap_or_else(|| session.deck().slides.len());
    session
        .execute(Box::new(slides_core::InsertSlide::new(insert_at, slide)))
        .map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Duplicates a slide after its source as a single undoable edit.
#[tauri::command]
pub fn duplicate_slide(
    slide_id: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    session
        .duplicate_slide(&slide_id)
        .map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Moves a slide to its final zero-based position; the operation is undoable.
#[tauri::command]
pub fn move_slide(
    slide_id: String,
    to_index: usize,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    session
        .execute(Box::new(slides_core::MoveSlide::new(slide_id, to_index)))
        .map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Deletes a slide and its attached content; Undo restores it. A presentation
/// must retain at least one slide, enforced by the core command.
#[tauri::command]
pub fn delete_slide(
    slide_id: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    session
        .execute(Box::new(slides_core::DeleteSlide::new(slide_id)))
        .map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Updates a shape's transform (position/size/rotation) and returns the updated
/// deck snapshot.
#[tauri::command]
pub fn update_shape_transform(
    slide_id: String,
    shape_index: usize,
    transform: TransformDto,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = Box::new(slides_core::MoveShape::new(
        slide_id,
        shape_index,
        transform_to_core(transform),
    ));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Updates a geometric shape's style and returns the updated deck snapshot.
#[tauri::command]
pub fn update_shape_style(
    slide_id: String,
    shape_index: usize,
    style: StyleDto,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = Box::new(slides_core::SetShapeStyle::new(
        slide_id,
        shape_index,
        style_to_core(style),
    ));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Updates an image description through the undo history.
#[tauri::command]
pub fn update_image_alt_text(
    slide_id: String,
    shape_index: usize,
    alt_text: Option<String>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    session
        .execute(Box::new(slides_core::SetImageAltText::new(
            slide_id,
            shape_index,
            alt_text,
        )))
        .map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Removes a shape from a slide and returns the updated deck snapshot.
#[tauri::command]
pub fn delete_shape(
    slide_id: String,
    shape_index: usize,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = Box::new(slides_core::DeleteShape::new(slide_id, shape_index));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Appends a new `rows` x `cols` table to a slide and returns the updated deck
/// snapshot.
#[tauri::command]
pub fn add_table(
    slide_id: String,
    rows: usize,
    cols: usize,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let table = slides_core::TableShape::default_grid(rows, cols, centered_table_frame());
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = Box::new(slides_core::AddTable::new(slide_id, table));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Sets a table cell in one undo step. Styled paragraphs supply the text
/// when present. Older callers can still send just the plain string.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn set_cell_text(
    slide_id: String,
    shape_index: usize,
    row: usize,
    col: usize,
    text: String,
    rich_text: Option<Vec<ParagraphDto>>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = cell_text_command(slide_id, shape_index, row, col, text, rich_text);
    session
        .execute(Box::new(command))
        .map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

fn cell_text_command(
    slide_id: String,
    shape_index: usize,
    row: usize,
    col: usize,
    text: String,
    rich_text: Option<Vec<ParagraphDto>>,
) -> slides_core::SetCellText {
    match rich_text {
        Some(paragraphs) => slides_core::SetCellText::rich(
            slide_id,
            shape_index,
            row,
            col,
            paragraphs.iter().map(paragraph_from_dto).collect(),
        ),
        None => slides_core::SetCellText::new(slide_id, shape_index, row, col, text),
    }
}

/// Merge-patches a cell's style (fill, borders, and/or alignment) and returns
/// the updated deck snapshot. Pass `clear_fill: true` / `clear_borders: true`
/// to remove an existing fill / borders.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn set_cell_style(
    slide_id: String,
    shape_index: usize,
    row: usize,
    col: usize,
    fill: Option<FillDto>,
    clear_fill: Option<bool>,
    borders: Option<TableBordersDto>,
    clear_borders: Option<bool>,
    align: Option<CellAlignDto>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let mut command = slides_core::SetCellStyle::new(slide_id, shape_index, row, col);
    if clear_fill.unwrap_or(false) {
        command = command.fill(None);
    } else if let Some(fill) = fill {
        command = command.fill(Some(fill_to_core(fill)));
    }
    if clear_borders.unwrap_or(false) {
        command = command.borders(None);
    } else if let Some(borders) = borders {
        command = command.borders(Some(table_borders_to_core(borders)));
    }
    if let Some(align) = align {
        command = command.align(cell_align_to_core(align));
    }
    session
        .execute(Box::new(command))
        .map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Inserts an empty row into a table at `index` and returns the updated deck
/// snapshot. The new row matches the table's column count and the height of
/// the last row.
#[tauri::command]
pub fn insert_row(
    slide_id: String,
    shape_index: usize,
    index: usize,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let (col_count, row_height) = table_grid_metrics(session.deck(), &slide_id, shape_index)?;
    let row = slides_core::TableRow {
        height: row_height,
        cells: (0..col_count)
            .map(|_| slides_core::TableCell::default())
            .collect(),
    };
    let command = Box::new(slides_core::InsertRow::new(
        slide_id,
        shape_index,
        index,
        row,
    ));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Inserts an empty column into a table at `index` and returns the updated
/// deck snapshot. The new column's width is the table's average column width.
#[tauri::command]
pub fn insert_column(
    slide_id: String,
    shape_index: usize,
    index: usize,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let table = lookup_table(session.deck(), &slide_id, shape_index)?;
    let width = average_column_width(table);
    let command = Box::new(slides_core::InsertColumn::new(
        slide_id,
        shape_index,
        index,
        width,
    ));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Removes a row from a table at `index` and returns the updated deck snapshot.
#[tauri::command]
pub fn delete_row(
    slide_id: String,
    shape_index: usize,
    index: usize,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = Box::new(slides_core::DeleteRow::new(slide_id, shape_index, index));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Removes a column from a table at `index` and returns the updated deck
/// snapshot.
#[tauri::command]
pub fn delete_column(
    slide_id: String,
    shape_index: usize,
    index: usize,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = Box::new(slides_core::DeleteColumn::new(slide_id, shape_index, index));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Appends a chart shape with default sample data to a slide and returns the
/// updated deck snapshot.
#[tauri::command]
pub fn add_chart(
    slide_id: String,
    chart_type: ChartTypeDto,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let chart_type = chart_type_from_dto(chart_type);
    let data = sample_chart_data(chart_type);
    let chart = slides_core::ChartShape::new(
        slides_core::Transform {
            frame: centered_chart_frame(),
            rotation: 0.0,
        },
        chart_type,
        data,
        None,
    )
    .map_err(|e| e.to_string())?;
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = Box::new(slides_core::AddChart::new(slide_id, chart));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Sets the chart type of a chart shape and returns the updated deck snapshot.
///
/// Switching between category-based types and scatter is rejected by the model
/// when the existing data does not match the new type; the error is returned
/// to the frontend.
#[tauri::command]
pub fn set_chart_type(
    slide_id: String,
    shape_index: usize,
    chart_type: ChartTypeDto,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let chart_type = chart_type_from_dto(chart_type);
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = Box::new(slides_core::SetChartType::new(
        slide_id,
        shape_index,
        chart_type,
    ));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Replaces the full data set of a chart shape and returns the updated deck
/// snapshot.
///
/// If the provided data kind does not match the chart's current type (for
/// example, sending XY data to a category chart), the command also updates the
/// type to a sensible default so the change can be applied atomically.
#[tauri::command]
pub fn set_chart_data(
    slide_id: String,
    shape_index: usize,
    data: ChartDataDto,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let data = chart_data_from_dto(data);
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;

    let needs_type_update = session
        .deck()
        .slide(&slide_id)
        .and_then(|slide| slide.shapes.get(shape_index))
        .and_then(|shape| match shape {
            slides_core::Shape::Chart(chart) => {
                let data_kind_matches = match &data {
                    slides_core::ChartData::Category { .. } => chart.chart_type.is_category(),
                    slides_core::ChartData::XY { .. } => chart.chart_type.is_xy(),
                };
                Some(!data_kind_matches)
            }
            _ => None,
        })
        .unwrap_or(false);

    let command: Box<dyn slides_core::Command> = if needs_type_update {
        let chart_type = match &data {
            slides_core::ChartData::Category { .. } => slides_core::ChartType::Column,
            slides_core::ChartData::XY { .. } => slides_core::ChartType::Scatter,
        };
        Box::new(SetChartDataAndType {
            slide_id,
            shape_index,
            data,
            chart_type,
        })
    } else {
        Box::new(slides_core::SetChartData::new(slide_id, shape_index, data))
    };

    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Sets or clears the title of a chart shape and returns the updated deck
/// snapshot. Pass an empty string to clear the title.
#[tauri::command]
pub fn set_chart_title(
    slide_id: String,
    shape_index: usize,
    title: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let title = if title.is_empty() { None } else { Some(title) };
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = Box::new(slides_core::SetChartTitle::new(
        slide_id,
        shape_index,
        title,
    ));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Sets or clears the transition for a slide and returns the updated deck snapshot.
///
/// Pass `kind: None` (or omit it) to clear the transition.
#[tauri::command]
pub fn set_transition(
    slide_id: String,
    kind: Option<TransitionKindDto>,
    duration_ms: u32,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let transition =
        kind.map(|k| slides_core::Transition::new(transition_kind_from_dto(k), duration_ms));
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = Box::new(slides_core::SetTransition::new(slide_id, transition));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Replaces the full build-in animation sequence for a slide and returns the
/// updated deck snapshot. Pass an empty step list to clear the animation.
#[tauri::command]
pub fn set_slide_animation(
    slide_id: String,
    steps: Vec<BuildStepDto>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let animation = if steps.is_empty() {
        None
    } else {
        Some(slides_core::Animation::new(
            steps.into_iter().map(build_step_from_dto).collect(),
        ))
    };
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = Box::new(slides_core::SetSlideAnimation::new(slide_id, animation));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Appends a build step to a slide's animation sequence and returns the updated
/// deck snapshot.
#[tauri::command]
pub fn add_build_step(
    slide_id: String,
    shape_index: usize,
    effect: BuildEffectDto,
    duration_ms: u32,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let step = slides_core::BuildStep::new(shape_index, build_effect_from_dto(effect), duration_ms);
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = Box::new(slides_core::AddBuildStep::new(slide_id, step));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Removes a build step from a slide's animation sequence by position and
/// returns the updated deck snapshot.
#[tauri::command]
pub fn remove_build_step(
    slide_id: String,
    step_index: usize,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = Box::new(slides_core::RemoveBuildStepAt::new(slide_id, step_index));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Reorders a build step in a slide's animation sequence and returns the
/// updated deck snapshot.
#[tauri::command]
pub fn move_build_step(
    slide_id: String,
    from: usize,
    to: usize,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = Box::new(slides_core::MoveBuildStep::new(slide_id, from, to));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Sets the trigger of a single build step and returns the updated deck
/// snapshot. The change is applied via the verified
/// [`slides_core::SetBuildStepTrigger`] command so it is undoable.
#[tauri::command]
pub fn set_build_step_trigger(
    slide_id: String,
    step_index: usize,
    trigger: TriggerDto,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = Box::new(slides_core::SetBuildStepTrigger::new(
        slide_id,
        step_index,
        trigger_from_dto(trigger),
    ));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Sets the delay (`delay_ms`) of a single build step and returns the updated
/// deck snapshot. The change is applied via the verified
/// [`slides_core::SetBuildStepDelay`] command so it is undoable.
#[tauri::command]
pub fn set_build_step_delay(
    slide_id: String,
    step_index: usize,
    delay_ms: u32,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = Box::new(slides_core::SetBuildStepDelay::new(
        slide_id, step_index, delay_ms,
    ));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Sets or clears the motion path of a single build step and returns the
/// updated deck snapshot. Waypoints are EMU rectangles relative to the shape's
/// position. Pass `None` to clear. The change is applied via the verified
/// [`slides_core::SetBuildStepMotionPath`] command so it is undoable.
#[tauri::command]
pub fn set_build_step_motion_path(
    slide_id: String,
    step_index: usize,
    path: Option<Vec<RectDto>>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let core_path = path.map(|rects| rects.into_iter().map(rect_to_core).collect());
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = Box::new(slides_core::SetBuildStepMotionPath::new(
        slide_id, step_index, core_path,
    ));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Sets or clears the per-slide reduce-motion override and returns the updated
/// deck snapshot. When `Some(true)`, the presenter renders this slide's
/// build-ins instantly. The change is applied via the verified
/// [`slides_core::SetSlideReduceMotion`] command so it is undoable.
#[tauri::command]
pub fn set_slide_reduce_motion(
    slide_id: String,
    reduce_motion: Option<bool>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = Box::new(slides_core::SetSlideReduceMotion::new(
        slide_id,
        reduce_motion,
    ));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Renders a single slide to a deterministic SVG string.
///
/// The slide's dimensions come from the deck's `slide_size` (aspect ratio),
/// falling back to the default 16:9. When the deck theme has high-contrast
/// enabled, a high-contrast palette (black background, white text, yellow
/// accents) overrides the theme before rendering.
#[tauri::command]
pub fn render_slide_svg(
    slide_id: String,
    code_active_step: Option<usize>,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_ref().ok_or("no deck is open")?;
    let deck = session.deck();
    let slide = deck.slide(&slide_id).ok_or("slide not found")?;
    let mut opts = render_options(deck);
    opts.code_active_step = code_active_step.unwrap_or(0);
    let theme = high_contrast_theme(deck);
    let rendered = slides_render::render_slide(slide, &theme, &deck.media, &opts);
    Ok(rendered.svg)
}

/// Exports the current slide as a standalone SVG document and writes it to
/// `file_path`.
///
/// The slide is rendered through the same pipeline as the editor (deck
/// `slide_size`, high-contrast override), then serialized as standalone SVG by
/// [`slides_pdf::export_slide_svg`] and written to disk.
#[tauri::command]
pub fn export_svg(
    slide_id: String,
    file_path: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let svg = {
        let guard = state.session.lock().map_err(|e| e.to_string())?;
        let session = guard.as_ref().ok_or("no deck is open")?;
        let deck = session.deck();
        let slide = deck.slide(&slide_id).ok_or("slide not found")?;
        let opts = render_options_export(deck);
        let theme = high_contrast_theme(deck);
        slides_pdf::export_slide_svg(slide, &theme, &deck.media, &opts)
    };
    fs::write(&file_path, svg).map_err(|e| e.to_string())?;
    Ok(())
}

/// Exports the current slide as a PNG image at the given scale and writes it to
/// `file_path`.
///
/// `scale = 1.0` renders at native EMU resolution (96 DPI); `2.0` is retina.
/// The SVG is rasterized via `slides_pdf` and the resulting PNG bytes are
/// written to disk.
#[tauri::command]
pub fn export_png(
    slide_id: String,
    scale: f64,
    file_path: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let bytes = {
        let guard = state.session.lock().map_err(|e| e.to_string())?;
        let session = guard.as_ref().ok_or("no deck is open")?;
        let deck = session.deck();
        let slide = deck.slide(&slide_id).ok_or("slide not found")?;
        let opts = render_options_export(deck);
        let theme = high_contrast_theme(deck);
        slides_pdf::export_slide_png(slide, &theme, &deck.media, &opts, scale)
            .map_err(|e| e.to_string())?
    };
    fs::write(&file_path, bytes).map_err(|e| e.to_string())?;
    Ok(())
}

/// Exports the entire deck as a multi-page PDF and writes it to `file_path`.
///
/// Each slide is rasterized at retina resolution and placed as a full-page
/// image in a `printpdf` document, one page per slide. The PDF bytes are then
/// written to disk. The session lock is released before the disk write so a
/// slow write does not block the editor.
#[tauri::command]
pub fn export_pdf(file_path: String, state: State<'_, AppState>) -> Result<(), String> {
    let bytes = {
        let guard = state.session.lock().map_err(|e| e.to_string())?;
        let session = guard.as_ref().ok_or("no deck is open")?;
        let deck = session.deck();
        let opts = render_options_export(deck);
        slides_pdf::export_deck_pdf(deck, &opts).map_err(|e| e.to_string())?
    };
    fs::write(&file_path, bytes).map_err(|e| e.to_string())?;
    Ok(())
}

/// Lists supported raster export font substitutions for one slide or the deck.
#[tauri::command]
pub fn get_export_font_warnings(
    slide_id: Option<String>,
    state: State<'_, AppState>,
) -> Result<Vec<WarningDto>, String> {
    let guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_ref().ok_or("no deck is open")?;
    let substitutions = slides_pdf::font_substitutions(session.deck(), slide_id.as_deref())
        .map_err(|e| e.to_string())?;
    Ok(substitutions
        .into_iter()
        .map(|substitution| WarningDto {
            slide_id: substitution.slide_id,
            message: format!(
                "Requested font “{}” will use “{}” in this export.",
                substitution.requested, substitution.substitute
            ),
        })
        .collect())
}

/// Lists known ODP conversion losses before the user chooses the destination.
#[tauri::command]
pub fn get_odp_export_warnings(state: State<'_, AppState>) -> Result<Vec<WarningDto>, String> {
    let guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_ref().ok_or("no deck is open")?;
    let document = state.document.lock().map_err(|e| e.to_string())?;
    Ok(odp_export_warnings(session.deck(), &document))
}

fn odp_export_warnings(deck: &slides_core::Deck, document: &DocumentStatus) -> Vec<WarningDto> {
    let mut warnings: Vec<_> = slides_odp::export_warnings(deck)
        .into_iter()
        .map(|warning| WarningDto {
            slide_id: warning.slide_id.unwrap_or_default(),
            message: warning.message,
        })
        .collect();
    if document.path.is_some() && document.import_source.is_none() {
        warnings.insert(0, WarningDto {
            slide_id: String::new(),
            message: "ODP removes the links to PowerPoint masters and layouts. Artwork inherited from them may be omitted.".into(),
        });
    }
    warnings
}

/// Writes an ODP copy atomically with the conversion losses the user reviewed.
#[tauri::command]
pub fn export_odp(
    file_path: String,
    expected_warnings: Vec<WarningDto>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    export_odp_copy(Path::new(&file_path), &expected_warnings, &state)
}

fn export_odp_copy(
    destination: &Path,
    expected_warnings: &[WarningDto],
    state: &AppState,
) -> Result<(), String> {
    if !has_extension(destination, "odp") {
        return Err("Choose an OpenDocument (.odp) file for export".into());
    }
    let guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_ref().ok_or("no deck is open")?;
    let document = state.document.lock().map_err(|e| e.to_string())?;
    protect_import_source(&document, destination)?;
    let deck = session.deck();
    if odp_export_warnings(deck, &document) != expected_warnings {
        return Err("The ODP conversion warnings changed. Review them and export again.".into());
    }
    let bytes = slides_odp::save(deck).map_err(|e| e.to_string())?;
    crate::document::atomic_save(destination, &bytes)
}

/// Builds render dimensions for a deck: the deck's `slide_size` when set, else
/// the default 16:9.
fn render_options(deck: &slides_core::Deck) -> slides_render::RenderOptions {
    if let Some(size) = &deck.slide_size {
        slides_render::RenderOptions {
            width_emu: size.width_emu,
            height_emu: size.height_emu,
            ..slides_render::RenderOptions::default()
        }
    } else {
        slides_render::RenderOptions::default()
    }
}

/// Builds render options for an export: identical to the editor preview, but
/// with bundled fonts embedded so exported files render identically on any
/// platform. The live editor preview keeps `embed_fonts: false` for speed.
fn render_options_export(deck: &slides_core::Deck) -> slides_render::RenderOptions {
    let mut opts = render_options(deck);
    opts.embed_fonts = true;
    opts
}

/// Returns the theme to render with. When high-contrast is enabled, returns an
/// overridden palette (black background, yellow accent) without mutating the
/// deck; otherwise returns the deck's theme by reference.
fn high_contrast_theme(deck: &slides_core::Deck) -> std::borrow::Cow<'_, slides_core::Theme> {
    if deck.theme.high_contrast {
        let mut theme = deck.theme.clone();
        theme.background = slides_core::Color::black();
        theme.accent_color = slides_core::Color::rgb(255, 215, 0);
        std::borrow::Cow::Owned(theme)
    } else {
        std::borrow::Cow::Borrowed(&deck.theme)
    }
}

/// Sets or clears the deck's slide size (aspect ratio) and returns the updated
/// deck snapshot. Pass `None` to revert to the default 16:9.
#[tauri::command]
pub fn set_slide_size(
    slide_size: Option<SlideSizeDto>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let core_size = slide_size.map(slide_size_from_dto);
    let command = Box::new(slides_core::SetSlideSize::new(core_size));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Replaces the deck's entire slide-section list and returns the updated deck
/// snapshot.
#[tauri::command]
pub fn set_sections(
    sections: Vec<SlideSectionDto>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let core_sections = sections.iter().map(section_from_dto).collect();
    let command = Box::new(slides_core::SetSections::new(core_sections));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Sets or clears the rich-text speaker notes for a slide and returns the
/// updated deck snapshot. Pass `None` to retain the notes as plain text.
#[tauri::command]
pub fn set_rich_notes(
    slide_id: String,
    rich_notes: Option<Vec<ParagraphDto>>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let core_notes =
        rich_notes.map(|paragraphs| paragraphs.iter().map(paragraph_from_dto).collect());
    let command = Box::new(slides_core::SetRichNotes::new(slide_id, core_notes));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Sets the deck theme's high-contrast accessibility mode and returns the
/// updated deck snapshot.
#[tauri::command]
pub fn set_high_contrast(
    high_contrast: bool,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = Box::new(slides_core::SetHighContrast::new(high_contrast));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Sets the deck's presenter settings (laser pointer and highlighter colors and
/// defaults) and returns the updated deck snapshot. The change is applied via
/// the verified [`slides_core::SetPresenterSettings`] command so it is undoable.
#[tauri::command]
pub fn set_presenter_settings(
    settings: PresenterSettingsDto,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = Box::new(slides_core::SetPresenterSettings::new(
        presenter_settings_from_dto(&settings),
    ));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Undoes the most recent command and returns the updated deck snapshot.
#[tauri::command]
pub fn undo(app: AppHandle, state: State<'_, AppState>) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    if !session.undo() {
        return Err("nothing to undo".to_string());
    }
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Re-applies the most recently undone edit.
#[tauri::command]
pub fn redo(app: AppHandle, state: State<'_, AppState>) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    if !session.redo() {
        return Err("nothing to redo".to_string());
    }
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Returns the current loss ledger warnings, if any.
#[tauri::command]
pub fn get_loss_ledger(state: State<'_, AppState>) -> Option<Vec<WarningDto>> {
    let guard = state.session.lock().ok()?;
    guard.as_ref().map(|session| {
        session
            .loss_ledger()
            .warnings()
            .iter()
            .map(warning_to_dto)
            .collect()
    })
}

/// Computes the morph timeline for a Magic Move transition from `prev_slide_id`
/// to `next_slide_id`.
///
/// Matches shapes by stable id and returns one [`MorphFrameDto`] per matched
/// shape: interpolating shapes carry both `from` and `to`, new shapes carry
/// only `to` (fade-in), and removed shapes carry only `from` (fade-out). The
/// presenter applies CSS transitions to the matching `data-shape-id` elements.
#[tauri::command]
pub fn compute_morph(
    prev_slide_id: String,
    next_slide_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<MorphFrameDto>, String> {
    let guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_ref().ok_or("no deck is open")?;
    let deck = session.deck();
    let prev = deck
        .slide(&prev_slide_id)
        .ok_or("previous slide not found")?;
    let next = deck.slide(&next_slide_id).ok_or("next slide not found")?;
    let frames = slides_animation::morph_timeline(prev, next);
    Ok(frames.into_iter().map(morph_frame_to_dto).collect())
}

/// Opens the presenter and its audience window from the current deck.
/// The audience uses a separate display when one is available; on a single
/// display it remains windowed so it cannot hide the presenter in a Space.
///
/// If the presenter windows are already open they are focused instead of being
/// recreated (window labels must be unique). Navigation is owned by the
/// presenter window; the audience window mirrors it over Tauri events.
#[tauri::command]
pub fn start_presenter(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    {
        let guard = state.session.lock().map_err(|e| e.to_string())?;
        if guard.is_none() {
            return Err("no deck is open".to_string());
        }
    }
    // If the presenter is already open, focus the existing windows instead of
    // erroring on a duplicate window label.
    if let Some(existing) = app.get_webview_window("presenter") {
        return existing.set_focus().map_err(|e| e.to_string());
    }
    *state.presenter_index.lock().map_err(|e| e.to_string())? = 0;

    let monitors = app.available_monitors().unwrap_or_default();
    let current_position = app
        .get_webview_window("main")
        .and_then(|window| window.current_monitor().ok().flatten())
        .map(|monitor| *monitor.position());
    let audience_monitor = if monitors.len() > 1 {
        monitors
            .iter()
            .find(|monitor| Some(*monitor.position()) != current_position)
    } else {
        None
    };

    let presenter = tauri::WebviewWindowBuilder::new(
        &app,
        "presenter",
        tauri::WebviewUrl::App("index.html#/presenter".into()),
    )
    .title("Presenter")
    .inner_size(1100.0, 700.0)
    .build()
    .map_err(|e| e.to_string())?;

    let audience = tauri::WebviewWindowBuilder::new(
        &app,
        "audience",
        tauri::WebviewUrl::App("index.html#/audience".into()),
    )
    .title("900Slides — Audience")
    .inner_size(960.0, 540.0)
    .focused(false)
    .build()
    .map_err(|e| e.to_string())?;
    if let Some(monitor) = audience_monitor {
        audience
            .set_position(*monitor.position())
            .map_err(|e| e.to_string())?;
        audience.set_fullscreen(true).map_err(|e| e.to_string())?;
    }
    presenter.set_focus().map_err(|e| e.to_string())?;
    Ok(())
}

/// Returns keyboard control to the presenter from the audience window.
#[tauri::command]
pub fn return_to_presenter(app: AppHandle) -> Result<(), String> {
    app.get_webview_window("presenter")
        .ok_or_else(|| "presenter window is not open".to_string())?
        .set_focus()
        .map_err(|e| e.to_string())
}

/// Closes presentation windows and returns focus to the editor.
#[tauri::command]
pub fn stop_presenter(app: AppHandle) -> Result<(), String> {
    let mut errors = Vec::new();
    for label in ["audience", "presenter"] {
        if let Some(window) = app.get_webview_window(label) {
            if let Err(error) = window.close() {
                errors.push(format!("could not close {label}: {error}"));
            }
        }
    }
    if let Some(main) = app.get_webview_window("main") {
        if let Err(error) = main.set_focus() {
            errors.push(format!("could not focus editor: {error}"));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

/// Returns the current presenter view state.
#[tauri::command]
pub fn get_presenter_state(state: State<'_, AppState>) -> Result<PresenterState, String> {
    presenter_state_at(&state)
}

/// Advances the presenter to the next slide.
#[tauri::command]
pub fn presenter_next(state: State<'_, AppState>) -> Result<PresenterState, String> {
    let len = {
        let guard = state.session.lock().map_err(|e| e.to_string())?;
        guard.as_ref().map(|s| s.deck().slides.len()).unwrap_or(0)
    };
    let mut idx = state.presenter_index.lock().map_err(|e| e.to_string())?;
    if *idx + 1 < len {
        *idx += 1;
    }
    drop(idx);
    presenter_state_at(&state)
}

/// Goes back one slide in presenter mode.
#[tauri::command]
pub fn presenter_previous(state: State<'_, AppState>) -> Result<PresenterState, String> {
    let mut idx = state.presenter_index.lock().map_err(|e| e.to_string())?;
    if *idx > 0 {
        *idx -= 1;
    }
    drop(idx);
    presenter_state_at(&state)
}

/// Lists available recovery snapshots, newest first.
#[tauri::command]
pub fn list_recovery_snapshots(
    state: State<'_, AppState>,
) -> Result<Vec<RecoverySnapshot>, String> {
    let tracker = state.recovery.lock().map_err(|e| e.to_string())?;
    let mut entries = Vec::new();
    for entry in fs::read_dir(&tracker.dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("pptx") {
            continue;
        }
        let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        if let Some(pos) = name.rfind('_') {
            let deck_id = name[..pos].to_string();
            let timestamp = name[pos + 1..].to_string();
            entries.push(RecoverySnapshot {
                id: format!("{name}.pptx"),
                timestamp,
                deck_id,
            });
        }
    }
    entries.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
    Ok(entries)
}

/// Restores a recovery snapshot as the current deck.
#[tauri::command]
pub fn restore_recovery(id: String, state: State<'_, AppState>) -> Result<DeckSnapshot, String> {
    restore_snapshot(id, &state)
}

fn restore_snapshot(id: String, state: &AppState) -> Result<DeckSnapshot, String> {
    if !is_recovery_snapshot_name(Path::new(&id)) {
        return Err("Invalid recovery snapshot filename".into());
    }
    let (bytes, digest, import_source) = {
        let tracker = state.recovery.lock().map_err(|e| e.to_string())?;
        let path = sanitize_recovery_id(&tracker.dir, &id)?;
        let bytes = fs::read(&path).map_err(|e| e.to_string())?;
        let digest: [u8; 32] = Sha256::digest(&bytes).into();
        let import_source = recovery_import_source(&path, &digest);
        (bytes, digest, import_source)
    };
    let session = slides_pptx::load(&bytes).map_err(|e| e.to_string())?;
    let source = RestoredSnapshot { id, digest };
    replace_session(
        state,
        session,
        DocumentStatus {
            import_source,
            is_dirty: true,
            ..DocumentStatus::default()
        },
        false,
        Some(source),
    )
}

/// Discards a recovery snapshot file.
#[tauri::command]
pub fn discard_recovery(id: String, state: State<'_, AppState>) -> Result<(), String> {
    if !is_recovery_snapshot_name(Path::new(&id)) {
        return Err("Invalid recovery snapshot filename".into());
    }
    let tracker = state.recovery.lock().map_err(|e| e.to_string())?;
    let path = sanitize_recovery_id(&tracker.dir, &id)?;
    remove_recovery_snapshot(&path).map_err(|e| e.to_string())
}

/// Checks `text` for en-US misspellings, returning each flagged word with its
/// byte span. Runs against the bundled dictionary plus the session's learned
/// user words. Runs on demand from the frontend (debounced by the caller).
#[tauri::command]
pub fn spell_check(
    text: String,
    state: State<'_, AppState>,
) -> Result<Vec<MisspellingDto>, String> {
    state.with_spell_checker(|checker| {
        checker
            .check(&text)
            .into_iter()
            .map(|m| MisspellingDto {
                word: m.word,
                byte_start: m.byte_start,
                byte_end: m.byte_end,
            })
            .collect()
    })
}

/// Returns up to `max` correction suggestions for `word`, ranked by edit
/// distance then alphabetical. An empty list is returned for known words.
#[tauri::command]
pub fn spell_suggest(
    word: String,
    max: usize,
    state: State<'_, AppState>,
) -> Result<Vec<String>, String> {
    state.with_spell_checker(|checker| checker.suggest(&word, max))
}

/// Learns `word` into the in-memory user dictionary and appends it to the
/// persisted user dictionary file so it survives restarts. A no-op for empty
/// input or words already present in the file.
#[tauri::command]
pub fn spell_add_word(word: String, state: State<'_, AppState>) -> Result<(), String> {
    let trimmed = word.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    state.with_spell_checker(|checker| checker.add_user_word(trimmed))?;
    let path = state.user_dictionary_path.clone();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    // Avoid duplicating an entry that was learned earlier (case-insensitive).
    let existing = fs::read_to_string(&path).unwrap_or_default();
    let already_known = existing
        .lines()
        .any(|line| line.trim().eq_ignore_ascii_case(trimmed));
    if !already_known {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| e.to_string())?;
        writeln!(file, "{trimmed}").map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn presenter_state_at(state: &AppState) -> Result<PresenterState, String> {
    let guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_ref().ok_or("no deck is open")?;
    let slides = &session.deck().slides;
    if slides.is_empty() {
        return Err("deck has no slides".to_string());
    }
    let mut idx = *state.presenter_index.lock().map_err(|e| e.to_string())?;
    if idx >= slides.len() {
        idx = 0;
    }
    let current = slide_to_dto(&slides[idx]);
    let next = slides.get(idx + 1).map(slide_to_dto);
    let notes = slides[idx].speaker_notes_text();
    Ok(PresenterState {
        body_font: session.deck().theme.body_font.clone(),
        heading_font: session.deck().theme.heading_font.clone(),
        background: color_to_dto(session.deck().theme.background),
        current_slide: current,
        next_slide: next,
        slide_number: idx + 1,
        total: slides.len(),
        notes,
        media: media_to_dto(&session.deck().media),
        slide_size: session.deck().slide_size.as_ref().map(slide_size_to_dto),
        high_contrast: session.deck().theme.high_contrast,
        presenter_settings: presenter_settings_to_dto(&session.deck().presenter_settings),
    })
}

/// Adds a new comment thread anchored to a slide, shape, or text range. The
/// root comment is authored by `author`. Returns the updated deck snapshot.
#[tauri::command]
pub fn add_comment(
    anchor: CommentAnchorDto,
    author: String,
    body: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = Box::new(slides_core::AddComment::new(
        comment_anchor_from_dto(&anchor),
        author,
        body,
    ));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Appends a reply to the comment thread `thread_id` (which lives on
/// `slide_id`). Returns the updated deck snapshot.
#[tauri::command]
pub fn reply_to_comment(
    thread_id: String,
    slide_id: String,
    author: String,
    body: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = Box::new(slides_core::ReplyToComment::new(
        thread_id, slide_id, author, body,
    ));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Sets or clears the resolved flag of a comment thread. Returns the updated
/// deck snapshot.
#[tauri::command]
pub fn set_comment_resolved(
    thread_id: String,
    slide_id: String,
    resolved: bool,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = Box::new(slides_core::SetCommentResolved::new(
        thread_id, slide_id, resolved,
    ));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Sets or clears the assignee of a comment thread. Pass `None` (or null from
/// the frontend) to clear. Returns the updated deck snapshot.
#[tauri::command]
pub fn assign_comment(
    thread_id: String,
    slide_id: String,
    assignee: Option<String>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = Box::new(slides_core::AssignComment::new(
        thread_id, slide_id, assignee,
    ));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

/// Removes a comment thread by id. Returns the updated deck snapshot.
#[tauri::command]
pub fn delete_comment_thread(
    thread_id: String,
    slide_id: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DeckSnapshot, String> {
    let mut guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_mut().ok_or("no deck is open")?;
    let command = Box::new(slides_core::DeleteCommentThread::new(thread_id, slide_id));
    session.execute(command).map_err(|e| e.to_string())?;
    let snapshot = state.changed_snapshot(session.deck());
    drop(guard);
    schedule_recovery(&app, &state);
    Ok(snapshot)
}

fn schedule_recovery(app: &AppHandle, state: &State<'_, AppState>) {
    let Some(guard) = state.session.lock().ok() else {
        return;
    };
    let Some(session) = guard.as_ref() else {
        return;
    };
    let deck_id = session.deck().id.clone();
    if !state
        .document
        .lock()
        .map(|document| document.is_dirty)
        .unwrap_or(true)
    {
        return;
    }

    let token = state.recovery_token.fetch_add(1, Ordering::SeqCst) + 1;
    let should_spawn = state
        .recovery
        .lock()
        .map(|mut tracker| tracker.schedule(token, deck_id, Instant::now()))
        .unwrap_or(false);
    drop(guard);
    if !should_spawn {
        return;
    }

    let app_handle = app.clone();
    std::thread::spawn(move || {
        loop {
            let Some(state) = app_handle.try_state::<AppState>() else {
                return;
            };
            let deadline = {
                let Ok(mut tracker) = state.recovery.lock() else {
                    return;
                };
                let Some(deadline) = tracker.next_deadline() else {
                    tracker.stop_if_idle();
                    return;
                };
                deadline
            };
            std::thread::sleep(deadline.saturating_duration_since(Instant::now()));

            let work = {
                let Ok(tracker) = state.recovery.lock() else {
                    return;
                };
                tracker.due_work(Instant::now())
            };
            let Some(work) = work else {
                continue;
            };

            // Expensive PPTX serialization happens only after the deck has
            // been idle for the full debounce interval.
            let recovery = {
                let Ok(guard) = state.session.lock() else {
                    return;
                };
                let Some(session) = guard.as_ref() else {
                    return;
                };
                if session.deck().id != work.deck_id {
                    None
                } else {
                    let Ok(document) = state.document.lock() else {
                        return;
                    };
                    slides_pptx::save(session)
                        .ok()
                        .map(|bytes| (bytes, document.import_source.clone()))
                }
            };

            let Ok(mut tracker) = state.recovery.lock() else {
                return;
            };
            if !tracker.is_current(&work) {
                continue;
            };
            let Some((bytes, import_source)) = recovery else {
                tracker.finish_if_current(&work);
                return;
            };
            // Keep the tracker locked through the atomic write. Deck switches
            // and manual saves cancel through this same mutex, so a canceled
            // generation cannot be written after the replacement/save.
            let _ = write_recovery_snapshot(
                &tracker.dir,
                &work.deck_id,
                &bytes,
                import_source.as_deref(),
            );
            if tracker.finish_if_current(&work) {
                return;
            }
        }
    });
}

fn cancel_pending_recovery(state: &AppState, tracker: &mut RecoveryTracker) {
    let token = state.recovery_token.fetch_add(1, Ordering::SeqCst) + 1;
    tracker.cancel(token);
}

fn sanitize_recovery_id(dir: &Path, id: &str) -> Result<PathBuf, String> {
    if id.is_empty() {
        return Err("recovery id is empty".to_string());
    }
    if id.contains('/') || id.contains('\\') || id.starts_with('.') || id.contains('\0') {
        return Err("recovery id contains invalid characters".to_string());
    }

    let canonical_dir = dir.canonicalize().map_err(|e| e.to_string())?;
    let joined = dir.join(id);
    let canonical_joined = joined.canonicalize().unwrap_or_else(|_| joined.clone());

    if !canonical_joined.starts_with(&canonical_dir) {
        return Err("recovery id escapes recovery directory".to_string());
    }
    Ok(canonical_joined)
}

fn write_recovery_snapshot(
    dir: &Path,
    deck_id: &str,
    bytes: &[u8],
    import_source: Option<&str>,
) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_millis() as u64;
    let mut path = dir.join(format!("{deck_id}_{timestamp}.pptx"));
    while path.exists() || path.with_extension("odp-source").exists() {
        timestamp += 1;
        path = dir.join(format!("{deck_id}_{timestamp}.pptx"));
    }
    let source_path = path.with_extension("odp-source");
    if let Some(import_source) = import_source {
        // Keep local source identity beside the recovery copy so it never
        // reaches the PPTX file the user saves or shares.
        let source = RecoveryImportSource {
            snapshot_digest: Sha256::digest(bytes).into(),
            path: import_source.into(),
        };
        let source_bytes = serde_json::to_vec(&source).map_err(|e| e.to_string())?;
        crate::document::atomic_save(&source_path, &source_bytes)?;
    }
    // Write atomically (temp file + fsync + rename) so a crash or power loss
    // during the write cannot truncate the snapshot. Only delete older
    // snapshots after the rename succeeds.
    if let Err(error) = crate::document::atomic_save(&path, bytes) {
        // A post-rename sync error may leave a readable recovery copy.
        if fs::metadata(&path).is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound) {
            let _ = fs::remove_file(source_path);
        }
        return Err(error);
    }
    retire_deck_snapshots_except(dir, deck_id, Some(&path));
    Ok(())
}

fn recovery_import_source(path: &Path, digest: &[u8; 32]) -> Option<String> {
    let bytes = fs::read(path.with_extension("odp-source")).ok()?;
    let source: RecoveryImportSource = serde_json::from_slice(&bytes).ok()?;
    (source.snapshot_digest == *digest && has_extension(Path::new(&source.path), "odp"))
        .then_some(source.path)
}

fn remove_recovery_snapshot(path: &Path) -> std::io::Result<()> {
    fs::remove_file(path)?;
    let _ = fs::remove_file(path.with_extension("odp-source"));
    Ok(())
}

fn retire_deck_snapshots(dir: &Path, deck_id: &str) {
    retire_deck_snapshots_except(dir, deck_id, None);
}

fn retire_deck_snapshots_except(dir: &Path, deck_id: &str, active_snapshot: Option<&Path>) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if active_snapshot == Some(path.as_path()) || !has_extension(&path, "pptx") {
                continue;
            }
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                if let Some(pos) = stem.rfind('_') {
                    if &stem[..pos] == deck_id {
                        let _ = remove_recovery_snapshot(&path);
                    }
                }
            }
        }
    }
}

fn is_recovery_snapshot_name(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pptx"))
        && path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .is_some_and(|stem| stem.contains('_'))
}

fn is_recovery_destination(dir: &Path, destination: &Path) -> bool {
    let Ok(recovery_dir) = dir.canonicalize() else {
        return false;
    };
    let parent = destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    (is_recovery_snapshot_name(destination)
        && parent.canonicalize().is_ok_and(|dir| dir == recovery_dir))
        || destination.canonicalize().is_ok_and(|path| {
            path.parent() == Some(recovery_dir.as_path()) && is_recovery_snapshot_name(&path)
        })
}

fn retire_restored_snapshot(dir: &Path, source: &RestoredSnapshot) -> std::io::Result<()> {
    let path = dir.join(&source.id);
    let mut file = fs::File::open(&path)?;
    let mut digest = Sha256::new();
    std::io::copy(&mut file, &mut digest)?;
    drop(file);
    let current: [u8; 32] = digest.finalize().into();
    if current == source.digest {
        remove_recovery_snapshot(&path)?;
    }
    Ok(())
}

fn theme_to_dto(theme: &slides_core::Theme) -> ThemeSnapshot {
    ThemeSnapshot {
        background: color_to_dto(theme.background),
        heading_font: theme.heading_font.clone(),
        body_font: theme.body_font.clone(),
        accent_color: color_to_dto(theme.accent_color),
        high_contrast: theme.high_contrast,
    }
}

/// Formats an RGBA color as an opaque CSS hex string (e.g. "#1a1a2e").
fn color_to_hex(color: slides_core::Color) -> String {
    format!("#{:02x}{:02x}{:02x}", color.r, color.g, color.b)
}

fn placeholder_to_dto(placeholder: &slides_core::PlaceholderDef) -> PlaceholderDefDto {
    PlaceholderDefDto {
        name: placeholder.name.clone(),
        frame: rect_to_dto(placeholder.frame),
    }
}

fn layout_to_dto(layout: &slides_core::Layout) -> LayoutDto {
    LayoutDto {
        name: layout.name.clone(),
        placeholders: layout.placeholders.iter().map(placeholder_to_dto).collect(),
    }
}

fn background_shape_to_dto(shape: &slides_core::BackgroundShape) -> BackgroundShapeDto {
    BackgroundShapeDto {
        geometry: geometry_to_dto(shape.geometry),
        style: style_to_dto(&shape.style),
        transform: transform_to_dto(shape.transform),
    }
}

fn master_to_dto(master: &slides_core::Master) -> MasterDto {
    MasterDto {
        background_shapes: master
            .background_shapes
            .iter()
            .map(background_shape_to_dto)
            .collect(),
        placeholders: master.placeholders.iter().map(placeholder_to_dto).collect(),
    }
}

/// Summarizes a built-in template definition for the template picker.
fn template_definition_to_dto(def: slides_core::TemplateDefinition) -> TemplateInfoDto {
    TemplateInfoDto {
        name: def.name.to_string(),
        display_name: def.display_name.to_string(),
        background_hex: color_to_hex(def.theme.background),
        accent_hex: color_to_hex(def.theme.accent_color),
        heading_font: def.theme.heading_font,
        body_font: def.theme.body_font,
    }
}

fn slide_size_to_dto(size: &slides_core::SlideSize) -> SlideSizeDto {
    SlideSizeDto {
        width_emu: size.width_emu,
        height_emu: size.height_emu,
    }
}

fn slide_size_from_dto(dto: SlideSizeDto) -> slides_core::SlideSize {
    slides_core::SlideSize {
        width_emu: dto.width_emu,
        height_emu: dto.height_emu,
    }
}

fn section_to_dto(section: &slides_core::SlideSection) -> SlideSectionDto {
    SlideSectionDto {
        name: section.name.clone(),
        start_slide_id: section.start_slide_id.clone(),
    }
}

fn section_from_dto(dto: &SlideSectionDto) -> slides_core::SlideSection {
    slides_core::SlideSection {
        name: dto.name.clone(),
        start_slide_id: dto.start_slide_id.clone(),
    }
}

fn color_to_dto(color: slides_core::Color) -> ColorDto {
    ColorDto {
        r: color.r,
        g: color.g,
        b: color.b,
        a: color.a,
    }
}

fn slide_to_dto(slide: &slides_core::Slide) -> SlideSnapshot {
    SlideSnapshot {
        id: slide.id.clone(),
        notes: slide.notes.clone(),
        shapes: slide.shapes.iter().map(shape_to_dto).collect(),
        background: slide.background.map(color_to_dto),
        transition: slide.transition.as_ref().map(transition_to_dto),
        animation: slide.animation.as_ref().map(animation_to_dto),
        rich_notes: slide
            .rich_notes
            .as_ref()
            .map(|paragraphs| paragraphs.iter().map(paragraph_to_dto).collect()),
        layout_ref: slide.layout_ref.clone(),
        reduce_motion: slide.reduce_motion,
        rehearsed_duration_ms: slide.rehearsed_duration_ms,
    }
}

fn shape_to_dto(shape: &slides_core::Shape) -> ShapeSnapshot {
    let id = shape.id().to_string();
    match shape {
        slides_core::Shape::TextBox(tb) => ShapeSnapshot::TextBox(TextBoxSnapshot {
            id,
            frame: rect_to_dto(tb.frame),
            paragraphs: tb.paragraphs.iter().map(paragraph_to_dto).collect(),
        }),
        slides_core::Shape::Passthrough(obj) => ShapeSnapshot::Passthrough(PassthroughSnapshot {
            id: obj.id.clone(),
            label: obj.label.clone(),
            source_part: obj.source_part.clone(),
            frame: obj.frame.map(rect_to_dto),
        }),
        slides_core::Shape::Image(image) => ShapeSnapshot::Image(ImageShapeSnapshot {
            id,
            transform: transform_to_dto(image.transform),
            media_ref: image.media_ref.clone(),
            alt_text: image.alt_text.clone(),
            crop: image.crop.as_ref().map(crop_to_dto),
        }),
        slides_core::Shape::Geometric(geometric) => {
            ShapeSnapshot::Geometric(GeometricShapeSnapshot {
                id,
                transform: transform_to_dto(geometric.transform),
                geometry: geometry_to_dto(geometric.geometry),
                style: style_to_dto(&geometric.style),
            })
        }
        slides_core::Shape::Table(table) => ShapeSnapshot::Table(table_to_dto(table)),
        slides_core::Shape::Chart(chart) => ShapeSnapshot::Chart(chart_to_dto(chart)),
    }
}

fn rect_to_dto(rect: slides_core::Rect) -> RectDto {
    RectDto {
        x: rect.x,
        y: rect.y,
        width: rect.width,
        height: rect.height,
    }
}

fn rect_to_core(rect: RectDto) -> slides_core::Rect {
    slides_core::Rect::new(rect.x, rect.y, rect.width, rect.height)
}

fn transform_to_dto(transform: slides_core::Transform) -> TransformDto {
    TransformDto {
        frame: rect_to_dto(transform.frame),
        rotation: transform.rotation,
    }
}

fn transform_to_core(transform: TransformDto) -> slides_core::Transform {
    slides_core::Transform {
        frame: rect_to_core(transform.frame),
        rotation: transform.rotation,
    }
}

fn color_to_core(color: ColorDto) -> slides_core::Color {
    slides_core::Color {
        r: color.r,
        g: color.g,
        b: color.b,
        a: color.a,
    }
}

fn geometry_to_dto(geometry: slides_core::Geometry) -> GeometryDto {
    match geometry {
        slides_core::Geometry::Rectangle => GeometryDto::Rectangle,
        slides_core::Geometry::RoundedRectangle { radius } => {
            GeometryDto::RoundedRectangle { radius }
        }
        slides_core::Geometry::Ellipse => GeometryDto::Ellipse,
        slides_core::Geometry::Triangle => GeometryDto::Triangle,
        slides_core::Geometry::Line => GeometryDto::Line,
        slides_core::Geometry::Arrow => GeometryDto::Arrow,
        slides_core::Geometry::RightArrowCallout => GeometryDto::RightArrowCallout,
        slides_core::Geometry::Star5 => GeometryDto::Star5,
    }
}

/// Maps a frontend geometry kind string to the model geometry.
fn geometry_from_kind(kind: &str) -> slides_core::Geometry {
    match kind {
        "rounded_rectangle" => slides_core::Geometry::RoundedRectangle { radius: 100_000.0 },
        "ellipse" => slides_core::Geometry::Ellipse,
        "triangle" => slides_core::Geometry::Triangle,
        "line" => slides_core::Geometry::Line,
        "arrow" => slides_core::Geometry::Arrow,
        "right_arrow_callout" => slides_core::Geometry::RightArrowCallout,
        "star5" => slides_core::Geometry::Star5,
        _ => slides_core::Geometry::Rectangle,
    }
}

fn fill_to_dto(fill: &slides_core::Fill) -> FillDto {
    match fill {
        slides_core::Fill::Solid(color) => FillDto::Solid(color_to_dto(*color)),
    }
}

fn fill_to_core(fill: FillDto) -> slides_core::Fill {
    match fill {
        FillDto::Solid(color) => slides_core::Fill::Solid(color_to_core(color)),
    }
}

fn outline_to_dto(outline: &slides_core::Outline) -> OutlineDto {
    OutlineDto {
        color: color_to_dto(outline.color),
        width_emu: outline.width_emu,
        dash: dash_to_dto(&outline.dash),
    }
}

fn outline_to_core(outline: OutlineDto) -> slides_core::Outline {
    slides_core::Outline {
        color: color_to_core(outline.color),
        width_emu: outline.width_emu,
        dash: dash_to_core(outline.dash),
    }
}

fn dash_to_dto(dash: &slides_core::DashStyle) -> DashStyleDto {
    match dash {
        slides_core::DashStyle::Solid => DashStyleDto::Solid,
        slides_core::DashStyle::Dash => DashStyleDto::Dash,
        slides_core::DashStyle::Dot => DashStyleDto::Dot,
        slides_core::DashStyle::DashDot => DashStyleDto::DashDot,
    }
}

fn dash_to_core(dash: DashStyleDto) -> slides_core::DashStyle {
    match dash {
        DashStyleDto::Solid => slides_core::DashStyle::Solid,
        DashStyleDto::Dash => slides_core::DashStyle::Dash,
        DashStyleDto::Dot => slides_core::DashStyle::Dot,
        DashStyleDto::DashDot => slides_core::DashStyle::DashDot,
    }
}

fn shadow_to_dto(shadow: &slides_core::Shadow) -> ShadowDto {
    ShadowDto {
        offset_x: shadow.offset_x,
        offset_y: shadow.offset_y,
        blur: shadow.blur,
        color: color_to_dto(shadow.color),
        opacity: shadow.opacity,
    }
}

fn shadow_to_core(shadow: ShadowDto) -> slides_core::Shadow {
    slides_core::Shadow {
        offset_x: shadow.offset_x,
        offset_y: shadow.offset_y,
        blur: shadow.blur,
        color: color_to_core(shadow.color),
        opacity: shadow.opacity,
    }
}

fn style_to_dto(style: &slides_core::Style) -> StyleDto {
    StyleDto {
        fill: style.fill.as_ref().map(fill_to_dto),
        outline: style.outline.as_ref().map(outline_to_dto),
        shadow: style.shadow.as_ref().map(shadow_to_dto),
    }
}

fn style_to_core(style: StyleDto) -> slides_core::Style {
    slides_core::Style {
        fill: style.fill.map(fill_to_core),
        outline: style.outline.map(outline_to_core),
        shadow: style.shadow.map(shadow_to_core),
    }
}

fn crop_to_dto(crop: &slides_core::Crop) -> CropDto {
    CropDto {
        left: crop.left,
        top: crop.top,
        right: crop.right,
        bottom: crop.bottom,
    }
}

/// Default style for newly added shapes: a solid accent fill with a thin dark
/// outline, so the shape is visible without an explicit style from the caller.
fn default_shape_style(theme: &slides_core::Theme) -> slides_core::Style {
    slides_core::Style {
        fill: Some(slides_core::Fill::Solid(theme.accent_color)),
        outline: Some(slides_core::Outline {
            color: slides_core::Color::black(),
            width_emu: 9_525.0,
            dash: slides_core::DashStyle::Solid,
        }),
        shadow: None,
    }
}

/// Builds a transform centered on the slide, scaling `native_w` x `native_h`
/// pixels to fit within 60% of the slide. A zero dimension falls back to a
/// default 4:3 box.
fn centered_transform(native_w: u32, native_h: u32) -> slides_core::Transform {
    let max_w = SLIDE_WIDTH_EMU * 0.6;
    let max_h = SLIDE_HEIGHT_EMU * 0.6;
    let (width, height) = if native_w == 0 || native_h == 0 {
        (max_w, max_w * 0.75)
    } else {
        let nw = native_w as f64;
        let nh = native_h as f64;
        let scale = (max_w / nw).min(max_h / nh);
        (nw * scale, nh * scale)
    };
    let x = (SLIDE_WIDTH_EMU - width) / 2.0;
    let y = (SLIDE_HEIGHT_EMU - height) / 2.0;
    slides_core::Transform {
        frame: slides_core::Rect::new(x, y, width, height),
        rotation: 0.0,
    }
}

/// Returns a centered, horizontal default line. Unlike filled shapes, a line
/// needs only a thin frame so a plain click does not create a large 4:3 box.
fn centered_line_transform() -> slides_core::Transform {
    const LINE_LENGTH_EMU: f64 = SLIDE_WIDTH_EMU * 0.45;
    const LINE_THICKNESS_EMU: f64 = 76_200.0;
    slides_core::Transform {
        frame: slides_core::Rect::new(
            (SLIDE_WIDTH_EMU - LINE_LENGTH_EMU) / 2.0,
            (SLIDE_HEIGHT_EMU - LINE_THICKNESS_EMU) / 2.0,
            LINE_LENGTH_EMU,
            LINE_THICKNESS_EMU,
        ),
        rotation: 0.0,
    }
}

/// Returns a centered frame for a new table, sized to ~70% of the slide width
/// and ~60% of the slide height.
fn centered_table_frame() -> slides_core::Rect {
    let width = SLIDE_WIDTH_EMU * 0.7;
    let height = SLIDE_HEIGHT_EMU * 0.6;
    let x = (SLIDE_WIDTH_EMU - width) / 2.0;
    let y = (SLIDE_HEIGHT_EMU - height) / 2.0;
    slides_core::Rect::new(x, y, width, height)
}

/// Returns a centered frame for a new chart, sized to ~60% of the slide width
/// and ~40% of the slide height.
fn centered_chart_frame() -> slides_core::Rect {
    let width = SLIDE_WIDTH_EMU * 0.6;
    let height = SLIDE_HEIGHT_EMU * 0.4;
    let x = (SLIDE_WIDTH_EMU - width) / 2.0;
    let y = (SLIDE_HEIGHT_EMU - height) / 2.0;
    slides_core::Rect::new(x, y, width, height)
}

/// Builds default sample data for a newly inserted chart.
fn sample_chart_data(chart_type: slides_core::ChartType) -> slides_core::ChartData {
    if chart_type.is_category() {
        slides_core::ChartData::Category {
            categories: vec!["Q1".to_string(), "Q2".to_string(), "Q3".to_string()],
            series: vec![
                slides_core::CategorySeries {
                    name: "2023".to_string(),
                    values: vec![10.0, 20.0, 30.0],
                },
                slides_core::CategorySeries {
                    name: "2024".to_string(),
                    values: vec![15.0, 25.0, 35.0],
                },
            ],
        }
    } else {
        slides_core::ChartData::XY {
            series: vec![slides_core::XYSeries {
                name: "Run A".to_string(),
                points: vec![
                    slides_core::XYPoint::new(0.0, 1.0),
                    slides_core::XYPoint::new(1.0, 2.0),
                    slides_core::XYPoint::new(2.0, 3.0),
                ],
            }],
        }
    }
}

/// Finds a table shape on a slide, returning `Err` if the slide or shape is
/// missing or is not a table.
fn lookup_table<'a>(
    deck: &'a slides_core::Deck,
    slide_id: &str,
    shape_index: usize,
) -> Result<&'a slides_core::TableShape, String> {
    let slide = deck.slide(slide_id).ok_or("slide not found")?;
    let shape = slide.shapes.get(shape_index).ok_or("shape not found")?;
    match shape {
        slides_core::Shape::Table(table) => Ok(table),
        _ => Err("shape is not a table".to_string()),
    }
}

/// Returns the column count and a representative row height (from the last
/// row, or a quarter of the slide height when the table is empty) for building
/// a new row that matches the table's grid.
fn table_grid_metrics(
    deck: &slides_core::Deck,
    slide_id: &str,
    shape_index: usize,
) -> Result<(usize, f64), String> {
    let table = lookup_table(deck, slide_id, shape_index)?;
    let col_count = table.col_count();
    let row_height = table
        .rows
        .last()
        .map(|row| row.height)
        .unwrap_or(SLIDE_HEIGHT_EMU / 4.0);
    Ok((col_count, row_height))
}

/// Returns the average column width of a table, used as the width of a newly
/// inserted column.
fn average_column_width(table: &slides_core::TableShape) -> f64 {
    let count = table.col_count();
    if count == 0 {
        return SLIDE_WIDTH_EMU / 4.0;
    }
    table.column_widths.iter().sum::<f64>() / count as f64
}

fn media_entry_to_dto(entry: &slides_core::MediaEntry) -> MediaEntryDto {
    let bytes = base64::engine::general_purpose::STANDARD.encode(&entry.bytes);
    MediaEntryDto {
        mime: entry.mime.clone(),
        bytes,
        width: entry.width,
        height: entry.height,
    }
}

fn media_to_dto(media: &slides_core::MediaStore) -> BTreeMap<String, MediaEntryDto> {
    media
        .iter()
        .map(|(key, entry)| (key.clone(), media_entry_to_dto(entry)))
        .collect()
}

fn cell_align_to_dto(align: slides_core::CellAlign) -> CellAlignDto {
    match align {
        slides_core::CellAlign::Left => CellAlignDto::Left,
        slides_core::CellAlign::Center => CellAlignDto::Center,
        slides_core::CellAlign::Right => CellAlignDto::Right,
    }
}

fn cell_align_to_core(align: CellAlignDto) -> slides_core::CellAlign {
    match align {
        CellAlignDto::Left => slides_core::CellAlign::Left,
        CellAlignDto::Center => slides_core::CellAlign::Center,
        CellAlignDto::Right => slides_core::CellAlign::Right,
    }
}

fn border_edge_to_dto(edge: &slides_core::BorderEdge) -> BorderEdgeDto {
    BorderEdgeDto {
        color: color_to_dto(edge.color),
        width_emu: edge.width_emu,
        dash: dash_to_dto(&edge.dash),
    }
}

fn border_edge_to_core(edge: BorderEdgeDto) -> slides_core::BorderEdge {
    slides_core::BorderEdge {
        color: color_to_core(edge.color),
        width_emu: edge.width_emu,
        dash: dash_to_core(edge.dash),
    }
}

fn table_borders_to_dto(borders: &slides_core::TableBorders) -> TableBordersDto {
    TableBordersDto {
        top: borders.top.as_ref().map(border_edge_to_dto),
        bottom: borders.bottom.as_ref().map(border_edge_to_dto),
        left: borders.left.as_ref().map(border_edge_to_dto),
        right: borders.right.as_ref().map(border_edge_to_dto),
    }
}

fn table_borders_to_core(borders: TableBordersDto) -> slides_core::TableBorders {
    slides_core::TableBorders {
        top: borders.top.map(border_edge_to_core),
        bottom: borders.bottom.map(border_edge_to_core),
        left: borders.left.map(border_edge_to_core),
        right: borders.right.map(border_edge_to_core),
    }
}

fn table_cell_to_dto(cell: &slides_core::TableCell) -> TableCellDto {
    TableCellDto {
        text: cell.text.clone(),
        rich_text: cell
            .rich_paragraphs()
            .map(|paragraphs| paragraphs.iter().map(paragraph_to_dto).collect()),
        fill: cell.fill.as_ref().map(fill_to_dto),
        borders: cell.borders.as_ref().map(table_borders_to_dto),
        align: cell_align_to_dto(cell.align),
    }
}

fn table_row_to_dto(row: &slides_core::TableRow) -> TableRowDto {
    TableRowDto {
        height: row.height,
        cells: row.cells.iter().map(table_cell_to_dto).collect(),
    }
}

fn table_to_dto(table: &slides_core::TableShape) -> TableShapeSnapshot {
    TableShapeSnapshot {
        id: table.id.clone(),
        transform: transform_to_dto(table.transform),
        rows: table.rows.iter().map(table_row_to_dto).collect(),
        column_widths: table.column_widths.clone(),
        default_borders: table_borders_to_dto(&table.default_borders),
        header_row: table.header_row,
    }
}

fn chart_to_dto(chart: &slides_core::ChartShape) -> ChartShapeSnapshot {
    ChartShapeSnapshot {
        id: chart.id.clone(),
        transform: transform_to_dto(chart.transform),
        chart_type: chart_type_to_dto(chart.chart_type),
        data: chart_data_to_dto(&chart.data),
        title: chart.title.clone(),
    }
}

fn chart_type_to_dto(chart_type: slides_core::ChartType) -> ChartTypeDto {
    match chart_type {
        slides_core::ChartType::Bar => ChartTypeDto::Bar,
        slides_core::ChartType::Column => ChartTypeDto::Column,
        slides_core::ChartType::Line => ChartTypeDto::Line,
        slides_core::ChartType::Area => ChartTypeDto::Area,
        slides_core::ChartType::Pie => ChartTypeDto::Pie,
        slides_core::ChartType::Scatter => ChartTypeDto::Scatter,
    }
}

fn chart_data_to_dto(data: &slides_core::ChartData) -> ChartDataDto {
    match data {
        slides_core::ChartData::Category { categories, series } => ChartDataDto::Category {
            categories: categories.clone(),
            series: series
                .iter()
                .map(|s| CategorySeriesDto {
                    name: s.name.clone(),
                    values: s.values.clone(),
                })
                .collect(),
        },
        slides_core::ChartData::XY { series } => ChartDataDto::XY {
            series: series
                .iter()
                .map(|s| XYSeriesDto {
                    name: s.name.clone(),
                    points: s
                        .points
                        .iter()
                        .map(|p| XYPointDto { x: p.x, y: p.y })
                        .collect(),
                })
                .collect(),
        },
    }
}

fn chart_type_from_dto(dto: ChartTypeDto) -> slides_core::ChartType {
    match dto {
        ChartTypeDto::Bar => slides_core::ChartType::Bar,
        ChartTypeDto::Column => slides_core::ChartType::Column,
        ChartTypeDto::Line => slides_core::ChartType::Line,
        ChartTypeDto::Area => slides_core::ChartType::Area,
        ChartTypeDto::Pie => slides_core::ChartType::Pie,
        ChartTypeDto::Scatter => slides_core::ChartType::Scatter,
    }
}

fn chart_data_from_dto(dto: ChartDataDto) -> slides_core::ChartData {
    match dto {
        ChartDataDto::Category { categories, series } => slides_core::ChartData::Category {
            categories,
            series: series
                .into_iter()
                .map(|s| slides_core::CategorySeries {
                    name: s.name,
                    values: s.values,
                })
                .collect(),
        },
        ChartDataDto::XY { series } => slides_core::ChartData::XY {
            series: series
                .into_iter()
                .map(|s| slides_core::XYSeries {
                    name: s.name,
                    points: s
                        .points
                        .into_iter()
                        .map(|p| slides_core::XYPoint::new(p.x, p.y))
                        .collect(),
                })
                .collect(),
        },
    }
}

fn transition_to_dto(transition: &slides_core::Transition) -> TransitionDto {
    TransitionDto {
        kind: transition_kind_to_dto(transition.kind),
        duration_ms: transition.duration_ms,
    }
}

fn transition_kind_to_dto(kind: slides_core::TransitionKind) -> TransitionKindDto {
    match kind {
        slides_core::TransitionKind::None => TransitionKindDto::None,
        slides_core::TransitionKind::Fade => TransitionKindDto::Fade,
        slides_core::TransitionKind::Slide => TransitionKindDto::Slide,
        slides_core::TransitionKind::Push => TransitionKindDto::Push,
        slides_core::TransitionKind::Wipe => TransitionKindDto::Wipe,
        slides_core::TransitionKind::Morph => TransitionKindDto::Morph,
    }
}

fn transition_kind_from_dto(dto: TransitionKindDto) -> slides_core::TransitionKind {
    match dto {
        TransitionKindDto::None => slides_core::TransitionKind::None,
        TransitionKindDto::Fade => slides_core::TransitionKind::Fade,
        TransitionKindDto::Slide => slides_core::TransitionKind::Slide,
        TransitionKindDto::Push => slides_core::TransitionKind::Push,
        TransitionKindDto::Wipe => slides_core::TransitionKind::Wipe,
        TransitionKindDto::Morph => slides_core::TransitionKind::Morph,
    }
}

fn animation_to_dto(animation: &slides_core::Animation) -> AnimationDto {
    AnimationDto {
        steps: animation.steps.iter().map(build_step_to_dto).collect(),
    }
}

fn build_step_to_dto(step: &slides_core::BuildStep) -> BuildStepDto {
    BuildStepDto {
        shape_index: step.shape_index,
        effect: build_effect_to_dto(step.effect),
        duration_ms: step.duration_ms,
        trigger: trigger_to_dto(step.trigger),
        delay_ms: step.delay_ms,
        motion_path: step
            .motion_path
            .as_ref()
            .map(|rects| rects.iter().copied().map(rect_to_dto).collect()),
    }
}

fn trigger_to_dto(trigger: slides_core::Trigger) -> TriggerDto {
    match trigger {
        slides_core::Trigger::OnClick => TriggerDto::OnClick,
        slides_core::Trigger::WithPrevious => TriggerDto::WithPrevious,
        slides_core::Trigger::AfterPrevious => TriggerDto::AfterPrevious,
    }
}

fn trigger_from_dto(dto: TriggerDto) -> slides_core::Trigger {
    match dto {
        TriggerDto::OnClick => slides_core::Trigger::OnClick,
        TriggerDto::WithPrevious => slides_core::Trigger::WithPrevious,
        TriggerDto::AfterPrevious => slides_core::Trigger::AfterPrevious,
    }
}

fn build_effect_to_dto(effect: slides_core::BuildEffect) -> BuildEffectDto {
    match effect {
        slides_core::BuildEffect::Fade => BuildEffectDto::Fade,
        slides_core::BuildEffect::SlideInLeft => BuildEffectDto::SlideInLeft,
        slides_core::BuildEffect::SlideInRight => BuildEffectDto::SlideInRight,
        slides_core::BuildEffect::SlideInTop => BuildEffectDto::SlideInTop,
        slides_core::BuildEffect::SlideInBottom => BuildEffectDto::SlideInBottom,
        slides_core::BuildEffect::Appear => BuildEffectDto::Appear,
        slides_core::BuildEffect::Disappear => BuildEffectDto::Disappear,
        slides_core::BuildEffect::MotionPath => BuildEffectDto::MotionPath,
    }
}

fn build_step_from_dto(dto: BuildStepDto) -> slides_core::BuildStep {
    let mut step = slides_core::BuildStep::new(
        dto.shape_index,
        build_effect_from_dto(dto.effect),
        dto.duration_ms,
    );
    step.trigger = trigger_from_dto(dto.trigger);
    step.delay_ms = dto.delay_ms;
    step.motion_path = dto
        .motion_path
        .map(|rects| rects.into_iter().map(rect_to_core).collect());
    step
}

fn build_effect_from_dto(dto: BuildEffectDto) -> slides_core::BuildEffect {
    match dto {
        BuildEffectDto::Fade => slides_core::BuildEffect::Fade,
        BuildEffectDto::SlideInLeft => slides_core::BuildEffect::SlideInLeft,
        BuildEffectDto::SlideInRight => slides_core::BuildEffect::SlideInRight,
        BuildEffectDto::SlideInTop => slides_core::BuildEffect::SlideInTop,
        BuildEffectDto::SlideInBottom => slides_core::BuildEffect::SlideInBottom,
        BuildEffectDto::Appear => slides_core::BuildEffect::Appear,
        BuildEffectDto::Disappear => slides_core::BuildEffect::Disappear,
        BuildEffectDto::MotionPath => slides_core::BuildEffect::MotionPath,
    }
}

fn paragraph_to_dto(paragraph: &slides_core::Paragraph) -> ParagraphDto {
    ParagraphDto {
        runs: paragraph.runs.iter().map(run_to_dto).collect(),
        list_style: match paragraph.list_style {
            slides_core::ListStyle::None => "none".to_string(),
            slides_core::ListStyle::Ordered => "ordered".to_string(),
            slides_core::ListStyle::Unordered => "unordered".to_string(),
        },
        style: paragraph_style_to_dto(&paragraph.style),
    }
}

fn paragraph_style_to_dto(style: &slides_core::ParagraphStyle) -> ParagraphStyleDto {
    ParagraphStyleDto {
        alignment: style.alignment,
        line_spacing: style.line_spacing,
        space_before: style.space_before,
        space_after: style.space_after,
        default_tab_size: style.default_tab_size,
        tab_stops: style.tab_stops.clone(),
        heading: style.heading.map(|level| match level {
            slides_core::HeadingLevel::H1 => HeadingLevelDto::H1,
            slides_core::HeadingLevel::H2 => HeadingLevelDto::H2,
            slides_core::HeadingLevel::H3 => HeadingLevelDto::H3,
            slides_core::HeadingLevel::H4 => HeadingLevelDto::H4,
            slides_core::HeadingLevel::H5 => HeadingLevelDto::H5,
            slides_core::HeadingLevel::H6 => HeadingLevelDto::H6,
        }),
        blockquote: style.blockquote,
        code_block: style.code_block,
        code_step_ranges: style.code_step_ranges.clone(),
        indent_level: style.indent_level,
    }
}

fn run_to_dto(run: &slides_core::Run) -> RunDto {
    RunDto {
        text: run.text.clone(),
        bold: run.bold,
        italic: run.italic,
        underline: run.underline,
        strikethrough: run.strikethrough,
        vertical_align: match run.vertical_align {
            slides_core::VerticalAlign::Baseline => VerticalAlignDto::Baseline,
            slides_core::VerticalAlign::Superscript => VerticalAlignDto::Superscript,
            slides_core::VerticalAlign::Subscript => VerticalAlignDto::Subscript,
        },
        link: run.link.as_ref().map(|link| LinkDto {
            url: link.url.clone(),
            display: link.display.clone(),
        }),
        code: run.code,
        font_family: run.font_family.clone(),
        font_size: run.font_size,
        color: run.color.map(color_to_dto),
    }
}

fn run_from_dto(run: &RunDto) -> slides_core::Run {
    slides_core::Run {
        text: run.text.clone(),
        bold: run.bold,
        italic: run.italic,
        underline: run.underline,
        strikethrough: run.strikethrough,
        vertical_align: match run.vertical_align {
            VerticalAlignDto::Baseline => slides_core::VerticalAlign::Baseline,
            VerticalAlignDto::Superscript => slides_core::VerticalAlign::Superscript,
            VerticalAlignDto::Subscript => slides_core::VerticalAlign::Subscript,
        },
        link: run.link.as_ref().and_then(|link| {
            let mut validated = slides_core::Link::new(link.url.clone()).ok()?;
            validated.display.clone_from(&link.display);
            Some(validated)
        }),
        code: run.code,
        font_family: run.font_family.clone(),
        color: run.color.as_ref().map(|color| slides_core::Color {
            r: color.r,
            g: color.g,
            b: color.b,
            a: color.a,
        }),
        font_size: run.font_size.filter(|size| size.is_finite() && *size > 0.0),
    }
}

fn paragraph_from_dto(dto: &ParagraphDto) -> slides_core::Paragraph {
    slides_core::Paragraph {
        runs: dto.runs.iter().map(run_from_dto).collect(),
        list_style: match dto.list_style.as_str() {
            "ordered" => slides_core::ListStyle::Ordered,
            "unordered" => slides_core::ListStyle::Unordered,
            _ => slides_core::ListStyle::None,
        },
        style: paragraph_style_to_core(&dto.style),
    }
}

fn paragraph_style_to_core(style: &ParagraphStyleDto) -> slides_core::ParagraphStyle {
    slides_core::ParagraphStyle {
        alignment: style.alignment,
        line_spacing: style.line_spacing,
        space_before: style.space_before,
        space_after: style.space_after,
        default_tab_size: style.default_tab_size,
        tab_stops: style.tab_stops.clone(),
        heading: style.heading.map(|level| match level {
            HeadingLevelDto::H1 => slides_core::HeadingLevel::H1,
            HeadingLevelDto::H2 => slides_core::HeadingLevel::H2,
            HeadingLevelDto::H3 => slides_core::HeadingLevel::H3,
            HeadingLevelDto::H4 => slides_core::HeadingLevel::H4,
            HeadingLevelDto::H5 => slides_core::HeadingLevel::H5,
            HeadingLevelDto::H6 => slides_core::HeadingLevel::H6,
        }),
        blockquote: style.blockquote,
        code_block: style.code_block,
        code_step_ranges: style.code_step_ranges.clone(),
        indent_level: style.indent_level,
    }
}

fn warning_to_dto(warning: &slides_pptx::LossWarning) -> WarningDto {
    WarningDto {
        slide_id: warning.slide_id.clone(),
        message: warning.message.clone(),
    }
}

fn morph_frame_to_dto(frame: slides_animation::MorphFrame) -> MorphFrameDto {
    MorphFrameDto {
        shape_id: frame.shape_id,
        from: frame.from.map(morph_transform_to_dto),
        to: frame.to.map(morph_transform_to_dto),
    }
}

fn morph_transform_to_dto(transform: slides_animation::MorphTransform) -> MorphTransformDto {
    MorphTransformDto {
        x: transform.x,
        y: transform.y,
        width: transform.width,
        height: transform.height,
        rotation: transform.rotation,
    }
}

/// One accessibility issue, ready for the frontend. Mirrors
/// [`slides_core::accessibility::AccessibilityIssue`] but carries severity and
/// category as lowercase strings so the UI can switch on them directly.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessibilityIssueDto {
    /// Severity: `"error"`, `"warning"`, or `"suggestion"`.
    pub severity: String,
    /// Issue category, snake_case (e.g. `"missing_alt_text"`).
    pub category: String,
    /// Id of the slide the issue was found on, if applicable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slide_id: Option<String>,
    /// Index of the offending shape within the slide, if applicable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape_index: Option<usize>,
    /// Human-readable description of the issue.
    pub message: String,
    /// Optional suggested remediation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix_hint: Option<String>,
}

/// Result of checking a deck for accessibility, with a WCAG 2.2 AA conformance
/// score. Mirrors [`slides_core::accessibility::AccessibilityReport`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessibilityReportDto {
    /// Every issue found, in document order.
    pub issues: Vec<AccessibilityIssueDto>,
    /// Heuristic document check score (0–100). 100 means no issues.
    pub score: u32,
    /// Total number of slides in the deck.
    pub total_slides: usize,
    /// Number of slides that have at least one issue.
    pub slides_with_issues: usize,
}

/// Lowercase string for an issue severity, for the frontend.
fn severity_to_str(severity: slides_core::accessibility::IssueSeverity) -> &'static str {
    match severity {
        slides_core::accessibility::IssueSeverity::Error => "error",
        slides_core::accessibility::IssueSeverity::Warning => "warning",
        slides_core::accessibility::IssueSeverity::Suggestion => "suggestion",
    }
}

/// Lowercase snake_case string for an issue category, for the frontend.
fn category_to_str(category: slides_core::accessibility::IssueCategory) -> &'static str {
    use slides_core::accessibility::IssueCategory;
    match category {
        IssueCategory::MissingAltText => "missing_alt_text",
        IssueCategory::LowContrast => "low_contrast",
        IssueCategory::MissingTitle => "missing_title",
        IssueCategory::ReadingOrder => "reading_order",
        IssueCategory::SmallText => "small_text",
        IssueCategory::EmptySlide => "empty_slide",
    }
}

/// Converts a model accessibility issue into its DTO.
fn accessibility_issue_to_dto(
    issue: &slides_core::accessibility::AccessibilityIssue,
) -> AccessibilityIssueDto {
    AccessibilityIssueDto {
        severity: severity_to_str(issue.severity).to_string(),
        category: category_to_str(issue.category).to_string(),
        slide_id: issue.slide_id.clone(),
        shape_index: issue.shape_index,
        message: issue.message.clone(),
        fix_hint: issue.fix_hint.clone(),
    }
}

/// Converts a model accessibility report into its DTO.
fn accessibility_report_to_dto(
    report: &slides_core::accessibility::AccessibilityReport,
) -> AccessibilityReportDto {
    AccessibilityReportDto {
        issues: report
            .issues
            .iter()
            .map(accessibility_issue_to_dto)
            .collect(),
        score: report.score,
        total_slides: report.total_slides,
        slides_with_issues: report.slides_with_issues,
    }
}

/// Checks the current deck for accessibility issues and returns a WCAG 2.2 AA
/// report. Runs entirely offline against the in-memory deck model — no network,
/// fully offline.
#[tauri::command]
pub fn check_accessibility(state: State<'_, AppState>) -> Result<AccessibilityReportDto, String> {
    let guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = guard.as_ref().ok_or("no deck is open")?;
    let report = slides_core::accessibility::check_accessibility(session.deck());
    Ok(accessibility_report_to_dto(&report))
}

#[cfg(test)]
mod tests {
    use super::{
        average_column_width, sanitize_recovery_id, shape_transform_from_frame, table_grid_metrics,
        table_to_dto, AppState, CellAlignDto, RecoveryTracker, RectDto,
    };
    use base64::Engine as _;
    use std::fs;
    use std::time::{Duration, Instant};

    fn test_app_dir(name: &str) -> std::path::PathBuf {
        std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("900slides-{name}-{}", std::process::id()))
    }

    fn write_sample_odp(path: &std::path::Path) -> Vec<u8> {
        use slides_core::{Deck, Paragraph, Rect, Run, Shape, Slide, SlideSize, TextBox};

        let mut deck = Deck::new();
        deck.slide_size = Some(SlideSize::standard_4_3());
        deck.slides.push(Slide {
            id: "sample-1".into(),
            shapes: vec![Shape::TextBox(TextBox {
                id: "title".into(),
                frame: Rect::new(360_000.0, 360_000.0, 3_600_000.0, 720_000.0),
                paragraphs: vec![Paragraph {
                    runs: vec![Run::new("Imported title")],
                    ..Paragraph::default()
                }],
            })],
            ..Slide::default()
        });
        deck.slides.push(Slide {
            id: "sample-2".into(),
            ..Slide::default()
        });
        let bytes = slides_odp::save(&deck).unwrap();
        fs::write(path, &bytes).unwrap();
        bytes
    }

    #[test]
    fn pptx_conflict_preserves_editor_and_recovery_then_save_as_rebases() {
        use crate::document::PPTX_SAVE_CONFLICT;

        let app_dir = test_app_dir("pptx-conflict");
        let state = AppState::with_app_dir(app_dir.clone());
        let source = app_dir.join("current.pptx");
        let source_path = source.to_string_lossy().into_owned();
        let original = slides_pptx::create_blank_pptx();
        fs::write(&source, &original).unwrap();
        let snapshot = super::open_presentation(source_path.clone(), false, &state).unwrap();
        let notes = "Notes edited in this session";
        {
            let mut session = state.session.lock().unwrap();
            let session = session.as_mut().unwrap();
            session
                .execute(Box::new(slides_core::SetRichNotes::new(
                    &snapshot.slides[0].id,
                    Some(vec![slides_core::Paragraph {
                        runs: vec![slides_core::Run::new(notes)],
                        ..slides_core::Paragraph::default()
                    }]),
                )))
                .unwrap();
            state.changed_snapshot(session.deck());
        }
        super::flush_current_recovery(&state).unwrap();
        let recovery = fs::read_dir(app_dir.join("recovery"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| super::is_recovery_snapshot_name(path))
            .unwrap();
        let recovered = fs::read(&recovery).unwrap();
        let work = {
            let mut tracker = state.recovery.lock().unwrap();
            let token = state.recovery_token.fetch_add(1, super::Ordering::SeqCst) + 1;
            let now = Instant::now();
            tracker.schedule(token, snapshot.id, now);
            tracker.due_work(now + Duration::from_secs(1)).unwrap()
        };

        fs::write(&source, b"externally modified").unwrap();
        for selected in [None, Some(source_path.clone())] {
            assert_eq!(
                super::save_current_deck(selected, &state).unwrap_err(),
                PPTX_SAVE_CONFLICT
            );
            assert_eq!(fs::read(&source).unwrap(), b"externally modified");
            let status = state.document.lock().unwrap();
            assert_eq!(status.path.as_deref(), Some(source_path.as_str()));
            assert!(status.is_dirty);
            assert_eq!(fs::read(&recovery).unwrap(), recovered);
            assert!(state.recovery.lock().unwrap().is_current(&work));
        }

        let destination = app_dir.join("copy.pptx");
        let destination_path = destination.to_string_lossy().into_owned();
        let saved = super::save_current_deck(Some(destination_path.clone()), &state).unwrap();
        assert_eq!(saved.path.as_deref(), Some(destination_path.as_str()));
        assert!(!saved.is_dirty);
        assert_eq!(fs::read(&source).unwrap(), b"externally modified");
        assert!(!recovery.exists());
        assert!(!state.recovery.lock().unwrap().is_current(&work));
        let reopened = slides_pptx::load(&fs::read(&destination).unwrap()).unwrap();
        assert_eq!(reopened.deck().slides[0].notes, notes);
        assert!(super::save_current_deck(None, &state).is_ok());
        fs::write(&destination, b"another external change").unwrap();
        assert_eq!(
            super::save_current_deck(None, &state).unwrap_err(),
            PPTX_SAVE_CONFLICT
        );
        fs::remove_dir_all(app_dir).unwrap();
    }

    #[test]
    fn odp_import_edits_save_and_reopen_in_native_format() {
        let app_dir = test_app_dir("odp-open-save");
        let state = AppState::with_app_dir(app_dir.clone());
        let original = app_dir.join("original.ODP");
        let odf_bytes = write_sample_odp(&original);
        let original_path = original.to_string_lossy().into_owned();
        let snapshot = super::open_presentation(original_path.clone(), false, &state).unwrap();
        assert_eq!(snapshot.slides.len(), 2);
        {
            let status = state.document.lock().unwrap();
            assert_eq!(
                status.import_source.as_deref(),
                Some(original_path.as_str())
            );
            assert!(status.path.is_none());
            assert!(status.is_dirty);
        }
        assert!(super::save_current_deck(None, &state).is_err());
        assert!(super::save_current_deck(Some(original_path), &state).is_err());

        let slide_id = snapshot.slides[0].id.clone();
        {
            let mut session = state.session.lock().unwrap();
            let session = session.as_mut().unwrap();
            session
                .execute(Box::new(slides_core::EditText::new(
                    &slide_id,
                    0,
                    0,
                    vec![slides_core::Run::new("Edited imported title")],
                )))
                .unwrap();
            session
                .execute(Box::new(slides_core::SetRichNotes::new(
                    &slide_id,
                    Some(vec![slides_core::Paragraph {
                        runs: vec![slides_core::Run::new("New speaker note")],
                        ..slides_core::Paragraph::default()
                    }]),
                )))
                .unwrap();
        }

        let destination = app_dir.join("native.pptx");
        let destination_path = destination.to_string_lossy().into_owned();
        let saved = super::save_current_deck(Some(destination_path.clone()), &state).unwrap();
        assert_eq!(saved.path.as_deref(), Some(destination_path.as_str()));
        assert!(!saved.is_dirty);
        let warning = super::export_odp_copy(&original, &[], &state).unwrap_err();
        assert!(warning.contains("preserve the original"));
        #[cfg(unix)]
        {
            let alias = app_dir.join("alias.odp");
            std::os::unix::fs::symlink(&original, &alias).unwrap();
            let warning = super::export_odp_copy(&alias, &[], &state).unwrap_err();
            assert!(warning.contains("preserve the original"));
        }
        assert_eq!(fs::read(&original).unwrap(), odf_bytes);

        let pptx_bytes = fs::read(&destination).unwrap();
        let reopened = slides_pptx::load(&pptx_bytes).unwrap();
        assert_eq!(reopened.deck().slides.len(), 2);
        assert_eq!(
            reopened.deck().slide_size,
            Some(slides_core::SlideSize::standard_4_3())
        );
        let slide = &reopened.deck().slides[0];
        let slides_core::Shape::TextBox(title) = &slide.shapes[0] else {
            panic!("the imported title should remain editable after native save");
        };
        assert_eq!(title.paragraphs[0].runs[0].text, "Edited imported title");
        assert_eq!(slide.speaker_notes_text(), "New speaker note");
        fs::remove_dir_all(app_dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn odp_import_still_protects_the_original_after_a_link_moves() {
        let app_dir = test_app_dir("odp-link-change");
        let state = AppState::with_app_dir(app_dir.clone());
        let original = app_dir.join("original.odp");
        let original_bytes = write_sample_odp(&original);
        for (link, target, source) in [
            ("link.odp", &original, app_dir.join("link.odp")),
            ("folder", &app_dir, app_dir.join("folder/original.odp")),
        ] {
            let alias = app_dir.join(link);
            std::os::unix::fs::symlink(target, &alias).unwrap();
            super::open_presentation(source.to_string_lossy().into_owned(), true, &state).unwrap();
            fs::remove_file(&alias).unwrap();
            std::os::unix::fs::symlink(app_dir.join("different"), &alias).unwrap();
            let error = super::export_odp_copy(&original, &[], &state).unwrap_err();
            assert!(error.contains("preserve the original"));
            assert_eq!(fs::read(&original).unwrap(), original_bytes);
        }
        fs::remove_dir_all(app_dir).unwrap();
    }

    #[test]
    fn odp_export_reviews_losses_and_preserves_active_document() {
        let app_dir = test_app_dir("odp-copy-export");
        let state = AppState::with_app_dir(app_dir.clone());
        let source = app_dir.join("original.odp");
        let original_bytes = write_sample_odp(&source);
        super::open_presentation(source.to_string_lossy().into_owned(), false, &state).unwrap();
        let warnings = {
            let mut session = state.session.lock().unwrap();
            let deck = session.as_mut().unwrap().deck_mut();
            deck.slides[0].transition = Some(slides_core::Transition::new(
                slides_core::TransitionKind::Fade,
                400,
            ));
            super::odp_export_warnings(deck, &state.document.lock().unwrap())
        };
        assert!(warnings
            .iter()
            .any(|issue| issue.message.contains("transition")));
        let destination = app_dir.join("copy.odp");
        fs::write(&destination, b"existing copy").unwrap();
        assert!(super::export_odp_copy(&destination, &[], &state).is_err());
        assert_eq!(fs::read(&destination).unwrap(), b"existing copy");
        super::export_odp_copy(&destination, &warnings, &state).unwrap();
        let exported = slides_odp::load(&fs::read(&destination).unwrap()).unwrap();
        assert_eq!(exported.slides.len(), 2);
        assert!(!exported.slides[0].shapes.is_empty());
        assert_eq!(fs::read(&source).unwrap(), original_bytes);
        {
            let status = state.document.lock().unwrap();
            assert!(status.path.is_none());
            assert!(status.is_dirty);
        }
        assert!(!fs::read_dir(&app_dir).unwrap().any(|entry| entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".900slides-save-")));
        fs::remove_dir_all(app_dir).unwrap();
    }

    #[test]
    fn odp_export_from_native_pptx_discloses_the_layout_conversion() {
        let app_dir = test_app_dir("odp-layout-export");
        let state = AppState::with_app_dir(app_dir.clone());
        let native = app_dir.join("original.pptx");
        fs::write(&native, slides_pptx::create_blank_pptx()).unwrap();
        super::open_presentation(native.to_string_lossy().into_owned(), false, &state).unwrap();
        let warnings = {
            let session = state.session.lock().unwrap();
            let document = state.document.lock().unwrap();
            super::odp_export_warnings(session.as_ref().unwrap().deck(), &document)
        };
        assert!(warnings[0].slide_id.is_empty());
        assert!(warnings[0]
            .message
            .contains("PowerPoint masters and layouts"));
        let export = app_dir.join("copy.odp");
        assert!(super::export_odp_copy(&export, &[], &state).is_err());
        assert!(!export.exists());
        super::export_odp_copy(&export, &warnings, &state).unwrap();
        assert!(export.is_file());
        fs::remove_dir_all(app_dir).unwrap();
    }

    #[test]
    fn failed_odp_and_unsupported_open_preserve_the_active_deck() {
        let app_dir = test_app_dir("odp-open-reject");
        let state = AppState::with_app_dir(app_dir.clone());
        let source = app_dir.join("original.odp");
        write_sample_odp(&source);
        let source = source.to_string_lossy().into_owned();
        let first = super::open_presentation(source.clone(), false, &state).unwrap();
        assert!(super::open_presentation(source.clone(), false, &state).is_err());
        for filename in ["corrupt.odp", "unsupported.odt"] {
            let candidate = app_dir.join(filename);
            fs::write(&candidate, b"invalid presentation").unwrap();
            assert!(super::open_presentation(
                candidate.to_string_lossy().into_owned(),
                true,
                &state
            )
            .is_err());
        }
        let session = state.session.lock().unwrap();
        assert_eq!(session.as_ref().unwrap().deck().id, first.id);
        let status = state.document.lock().unwrap();
        assert_eq!(status.import_source, Some(source));
        assert!(status.is_dirty);
        fs::remove_dir_all(app_dir).unwrap();
    }

    #[test]
    fn recovery_keeps_odp_source_protection_until_native_save() {
        let app_dir = test_app_dir("odp-recovery-source");
        let state = AppState::with_app_dir(app_dir.clone());
        let original = app_dir.join("original.odp");
        let original_path = original.to_string_lossy().into_owned();
        let original_bytes = write_sample_odp(&original);
        super::open_presentation(original_path.clone(), false, &state).unwrap();
        super::flush_current_recovery(&state).unwrap();
        drop(state);

        let recovery_dir = app_dir.join("recovery");
        let snapshot = fs::read_dir(&recovery_dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| super::is_recovery_snapshot_name(path))
            .unwrap();
        let provenance = snapshot.with_extension("odp-source");
        assert!(provenance.is_file());
        assert!(super::recovery_import_source(&snapshot, &[0; 32]).is_none());
        let id = snapshot.file_name().unwrap().to_string_lossy().into_owned();
        let state = AppState::with_app_dir(app_dir.clone());
        super::restore_snapshot(id, &state).unwrap();
        assert_eq!(
            state.document.lock().unwrap().import_source,
            Some(original_path)
        );
        let warning = super::export_odp_copy(&original, &[], &state).unwrap_err();
        assert!(warning.contains("preserve the original"));
        assert_eq!(fs::read(&original).unwrap(), original_bytes);

        let destination = app_dir.join("recovered.pptx");
        let status =
            super::save_current_deck(Some(destination.to_string_lossy().into_owned()), &state)
                .unwrap();
        assert!(!status.is_dirty);
        assert!(!snapshot.exists());
        assert!(!provenance.exists());
        slides_pptx::load(&fs::read(destination).unwrap()).unwrap();
        fs::remove_dir_all(app_dir).unwrap();
    }

    #[test]
    fn recovery_burst_uses_one_worker_and_only_latest_idle_generation() {
        let now = Instant::now();
        let mut tracker = RecoveryTracker {
            dir: test_app_dir("recovery-tracker"),
            restored_snapshot: None,
            pending_token: 0,
            pending_deck_id: None,
            deadline: None,
            worker_running: false,
        };

        assert!(tracker.schedule(1, "deck-a".to_string(), now));
        assert!(!tracker.schedule(2, "deck-a".to_string(), now + Duration::from_millis(100)));
        assert!(tracker.due_work(now + Duration::from_millis(849)).is_none());
        let work = tracker
            .due_work(now + Duration::from_millis(850))
            .expect("latest generation becomes due after 750 ms idle");
        assert_eq!(work.token, 2);
        assert_eq!(work.deck_id, "deck-a");
        assert!(tracker.finish_if_current(&work));
        assert!(!tracker.worker_running);
    }

    #[test]
    fn read_snapshots_do_not_dirty_the_document_but_mutations_do() {
        let state = AppState::with_app_dir(test_app_dir("document-dirty"));
        let deck = slides_core::Deck::new();
        state.snapshot(&deck);
        assert!(!state.document.lock().unwrap().is_dirty);
        state.changed_snapshot(&deck);
        assert!(state.document.lock().unwrap().is_dirty);
        state.document.lock().unwrap().is_dirty = false;
        state.snapshot_with_media(&deck);
        assert!(!state.document.lock().unwrap().is_dirty);
    }

    #[test]
    fn recovery_cancel_invalidates_deck_switch_and_manual_save_work() {
        let now = Instant::now();
        let mut tracker = RecoveryTracker {
            dir: test_app_dir("recovery-cancel"),
            restored_snapshot: None,
            pending_token: 0,
            pending_deck_id: None,
            deadline: None,
            worker_running: false,
        };
        tracker.schedule(10, "old-deck".to_string(), now);
        let stale = tracker
            .due_work(now + Duration::from_millis(750))
            .expect("work due");
        tracker.cancel(11);

        assert!(!tracker.is_current(&stale));
        assert!(tracker.due_work(now + Duration::from_secs(2)).is_none());
        assert!(tracker.stop_if_idle());
    }

    #[test]
    fn saving_restored_deck_retires_only_its_source_and_current_snapshots() {
        let app_dir = test_app_dir("recovery-restore-save");
        let state = AppState::with_app_dir(app_dir.clone());
        let recovery_dir = app_dir.join("recovery");
        let bytes = slides_pptx::create_blank_pptx();
        let source_id = "original_deck_100.pptx";
        let source = recovery_dir.join(source_id);
        let sibling = recovery_dir.join("original_deck_101.pptx");
        let unrelated = recovery_dir.join("other_deck_102.pptx");
        for path in [&source, &sibling, &unrelated] {
            fs::write(path, &bytes).unwrap();
        }

        let restored = super::restore_snapshot(source_id.into(), &state).unwrap();
        assert_ne!(restored.id, "original_deck");
        assert_eq!(fs::read(&source).unwrap(), bytes);
        let current = recovery_dir.join(format!("{}_103.pptx", restored.id));
        fs::write(&current, &bytes).unwrap();
        let alias = recovery_dir.join("..").join("recovery").join(source_id);
        for path in [&source, &alias, &current] {
            let path = path.to_str().unwrap().to_string();
            let error = super::save_current_deck(Some(path), &state).unwrap_err();
            assert!(error.contains("managed by recovery"));
        }
        assert_eq!(fs::read(&source).unwrap(), bytes);
        assert_eq!(fs::read(&current).unwrap(), bytes);
        let now = Instant::now();
        let work = {
            let mut tracker = state.recovery.lock().unwrap();
            let token = state.recovery_token.fetch_add(1, super::Ordering::SeqCst) + 1;
            tracker.schedule(token, restored.id, now);
            tracker.due_work(now + Duration::from_millis(750)).unwrap()
        };

        assert!(super::save_current_deck(None, &state).is_err());
        let blocked_destination = app_dir.join("blocked.pptx");
        fs::create_dir(&blocked_destination).unwrap();
        let blocked_path = blocked_destination.to_str().unwrap().to_string();
        assert!(super::save_current_deck(Some(blocked_path), &state).is_err());
        assert!(state.document.lock().unwrap().is_dirty);
        assert!(state.recovery.lock().unwrap().is_current(&work));
        assert_eq!(fs::read(&source).unwrap(), bytes);
        assert!(current.is_file());

        let destination = app_dir.join("saved.pptx");
        let destination_path = destination.to_str().unwrap().to_string();
        let status = super::save_current_deck(Some(destination_path.clone()), &state).unwrap();
        assert_eq!(status.path, Some(destination_path));
        assert!(!status.is_dirty);
        slides_pptx::load(&fs::read(destination).unwrap()).unwrap();
        assert!(!state.recovery.lock().unwrap().is_current(&work));
        assert!(!source.exists());
        assert!(!current.exists());
        assert_eq!(fs::read(sibling).unwrap(), bytes);
        assert_eq!(fs::read(unrelated).unwrap(), bytes);
        fs::remove_dir_all(app_dir).unwrap();
    }

    #[test]
    fn replacing_restored_deck_preserves_its_source_when_another_deck_is_saved() {
        let app_dir = test_app_dir("recovery-restore-switch");
        let state = AppState::with_app_dir(app_dir.clone());
        let bytes = slides_pptx::create_blank_pptx();
        let source_id = "original_deck_100.pptx";
        let source = app_dir.join("recovery").join(source_id);
        fs::write(&source, &bytes).unwrap();
        super::restore_snapshot(source_id.into(), &state).unwrap();
        let session = slides_pptx::load(&bytes).unwrap();
        super::replace_session(
            &state,
            session,
            super::DocumentStatus::default(),
            true,
            None,
        )
        .unwrap();

        let destination = app_dir.join("other.pptx");
        let path = destination.to_str().unwrap().to_string();
        super::save_current_deck(Some(path), &state).unwrap();
        assert_eq!(fs::read(source).unwrap(), bytes);
        fs::remove_dir_all(app_dir).unwrap();
    }

    #[test]
    fn saving_restored_deck_preserves_different_contents_at_the_source_filename() {
        let app_dir = test_app_dir("recovery-source-replaced");
        let state = AppState::with_app_dir(app_dir.clone());
        let source_id = "original_deck_100.pptx";
        let source = app_dir.join("recovery").join(source_id);
        fs::write(&source, slides_pptx::create_blank_pptx()).unwrap();
        super::restore_snapshot(source_id.into(), &state).unwrap();
        let replacement = b"replaced outside of this session";
        crate::document::atomic_save(&source, replacement).unwrap();

        let destination = app_dir.join("saved.pptx");
        let path = destination.to_str().unwrap().to_string();
        super::save_current_deck(Some(path), &state).unwrap();
        assert_eq!(fs::read(source).unwrap(), replacement);
        assert!(state.recovery.lock().unwrap().restored_snapshot.is_none());
        fs::remove_dir_all(app_dir).unwrap();
    }

    #[test]
    fn snapshots_omit_unchanged_media_and_advance_exact_revisions() {
        let state = AppState::with_app_dir(test_app_dir("media-revision"));
        let mut deck = slides_core::Deck::new();

        let first = state.snapshot(&deck);
        assert_eq!(first.media_revision, 1);
        assert_eq!(first.media.as_ref().map(|media| media.len()), Some(0));
        let unchanged = state.snapshot(&deck);
        assert_eq!(unchanged.media_revision, 1);
        assert!(unchanged.media.is_none());

        let bytes = vec![0x89, 0x50, 0x4e, 0x47];
        let key = slides_pptx::media_key(&bytes);
        deck.media.insert(
            key.clone(),
            slides_core::MediaEntry {
                mime: "image/png".to_string(),
                bytes,
                width: 16,
                height: 16,
            },
        );
        let inserted = state.snapshot(&deck);
        assert_eq!(inserted.media_revision, 2);
        assert!(inserted
            .media
            .as_ref()
            .is_some_and(|media| media.contains_key(&key)));
        let inserted_bytes = inserted
            .media
            .as_ref()
            .and_then(|media| media.get(&key))
            .map(|entry| entry.bytes.clone())
            .expect("inserted base64 payload");
        let forced = state.snapshot_with_media(&deck);
        assert_eq!(forced.media_revision, 2);
        assert!(forced.media.is_some());

        // Replacement under the same key with identical MIME, byte length,
        // and dimensions must still invalidate and re-encode the payload.
        let replacement_bytes = vec![0x89, 0x50, 0x4e, 0x48];
        deck.media.insert(
            key.clone(),
            slides_core::MediaEntry {
                mime: "image/png".to_string(),
                bytes: replacement_bytes,
                width: 16,
                height: 16,
            },
        );
        let replaced = state.snapshot(&deck);
        assert_eq!(replaced.media_revision, 3);
        let replaced_bytes = replaced
            .media
            .as_ref()
            .and_then(|media| media.get(&key))
            .map(|entry| entry.bytes.clone())
            .expect("replacement base64 payload");
        assert_ne!(replaced_bytes, inserted_bytes);
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(&replaced_bytes)
                .expect("decode replacement payload"),
            vec![0x89, 0x50, 0x4e, 0x48]
        );

        // Deserialization represents open/restore/version-load boundaries and
        // receives a fresh store generation even when content is identical.
        let serialized = serde_json::to_vec(&deck).expect("serialize deck");
        let reloaded: slides_core::Deck = serde_json::from_slice(&serialized).expect("reload deck");
        let reloaded_snapshot = state.snapshot(&reloaded);
        assert_eq!(reloaded_snapshot.media_revision, 4);
        assert!(reloaded_snapshot.media.is_some());
        let cloned_snapshot = state.snapshot(&reloaded.clone());
        assert_eq!(cloned_snapshot.media_revision, 4);
        assert!(cloned_snapshot.media.is_none());

        deck = reloaded;
        deck.media.remove(&key);
        let removed = state.snapshot(&deck);
        assert_eq!(removed.media_revision, 5);
        assert_eq!(removed.media.as_ref().map(|media| media.len()), Some(0));
    }

    #[test]
    fn spell_dictionary_loads_on_first_spell_operation() {
        let app_dir = test_app_dir("lazy-spell");
        fs::create_dir_all(&app_dir).unwrap();
        fs::write(app_dir.join("user-dictionary.txt"), "slidesword\n").unwrap();
        let state = AppState::with_app_dir(app_dir);

        assert!(state.spell.lock().unwrap().is_none());
        assert!(state
            .with_spell_checker(|checker| checker.is_user_word("SlidesWord"))
            .unwrap());
        assert!(state.spell.lock().unwrap().is_some());
    }

    #[test]
    fn sanitize_recovery_id_rejects_path_traversal() {
        let dir = std::env::temp_dir().join("900slides-test-sanitize");
        fs::create_dir_all(&dir).unwrap();
        let canonical_dir = dir.canonicalize().unwrap();

        assert!(sanitize_recovery_id(&canonical_dir, "../evil").is_err());
        assert!(sanitize_recovery_id(&canonical_dir, "./hidden").is_err());
        assert!(sanitize_recovery_id(&canonical_dir, "a/b").is_err());
        assert!(sanitize_recovery_id(&canonical_dir, "a\\b").is_err());
        assert!(sanitize_recovery_id(&canonical_dir, "").is_err());
        assert!(sanitize_recovery_id(&canonical_dir, "a\0b").is_err());

        let ok = sanitize_recovery_id(&canonical_dir, "deck_123.pptx").unwrap();
        assert_eq!(ok, canonical_dir.join("deck_123.pptx"));
    }

    #[test]
    fn shape_creation_uses_explicit_drag_frame() {
        let transform = shape_transform_from_frame(
            Some(RectDto {
                x: 190_500.0,
                y: 285_750.0,
                width: 1_905_000.0,
                height: 952_500.0,
            }),
            slides_core::Geometry::Rectangle,
            None,
        )
        .expect("valid canvas frame");
        assert_eq!(transform.frame.x, 190_500.0);
        assert_eq!(transform.frame.y, 285_750.0);
        assert_eq!(transform.frame.width, 1_905_000.0);
        assert_eq!(transform.frame.height, 952_500.0);
        assert!(shape_transform_from_frame(
            Some(RectDto {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            }),
            slides_core::Geometry::Rectangle,
            None,
        )
        .is_err());
    }

    #[test]
    fn line_creation_accepts_thin_horizontal_and_vertical_frames() {
        let horizontal = shape_transform_from_frame(
            Some(RectDto {
                x: 190_500.0,
                y: 247_650.0,
                width: 1_905_000.0,
                height: 76_200.0,
            }),
            slides_core::Geometry::Line,
            Some(0.0),
        )
        .expect("horizontal line frame");
        assert_eq!(horizontal.frame.width, 1_905_000.0);
        assert_eq!(horizontal.frame.height, 76_200.0);

        let vertical = shape_transform_from_frame(
            Some(RectDto {
                x: -762_000.0,
                y: 1_104_150.0,
                width: 1_905_000.0,
                height: 76_200.0,
            }),
            slides_core::Geometry::Line,
            Some(90.0),
        )
        .expect("vertical line frame");
        assert_eq!(vertical.frame.width, 1_905_000.0);
        assert_eq!(vertical.frame.height, 76_200.0);
        assert_eq!(vertical.rotation, 90.0);

        assert!(shape_transform_from_frame(
            Some(RectDto {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 76_200.0,
            }),
            slides_core::Geometry::Line,
            None,
        )
        .is_err());
    }

    #[test]
    fn text_edits_preserve_explicit_size_color_font_and_link_at_the_command_boundary() {
        let mut original = slides_core::Run::new("Original text");
        original.font_size = Some(457_200.0);
        original.color = Some(slides_core::Color::rgb(20, 80, 120));
        original.font_family = Some("Source Serif 4".to_string());
        let mut link = slides_core::Link::new("https://example.com").expect("valid link");
        link.display = Some("Example article".to_string());
        original.link = Some(link);
        let mut dto = super::run_to_dto(&original);
        dto.text = "Edited text".to_string();
        let edited = super::run_from_dto(&dto);
        assert_eq!(edited.text, "Edited text");
        assert_eq!(edited.font_size, original.font_size);
        assert_eq!(edited.color, original.color);
        assert_eq!(edited.font_family, original.font_family);
        assert_eq!(edited.link, original.link);
    }

    #[test]
    fn presenter_uses_the_editor_theme_background() {
        let state = AppState::new();
        let blank = slides_pptx::create_blank_pptx();
        let mut session = slides_pptx::load(&blank).expect("load blank pptx");
        let background = slides_core::Color::rgb(18, 32, 54);
        session.deck_mut().theme.background = background;
        *state.session.lock().unwrap() = Some(session);
        let presentation = super::presenter_state_at(&state).expect("presenter state");
        assert_eq!(presentation.background, super::color_to_dto(background));
    }

    #[test]
    fn presenter_state_at_errors_on_empty_deck() {
        let state = AppState::new();
        let blank = slides_pptx::create_blank_pptx();
        let mut session = slides_pptx::load(&blank).expect("load blank pptx");
        session.deck_mut().slides.clear();
        *state.session.lock().unwrap() = Some(session);

        assert_eq!(
            super::presenter_state_at(&state),
            Err("deck has no slides".to_string())
        );
    }

    fn sample_table() -> slides_core::TableShape {
        let mut table = slides_core::TableShape::default_grid(
            2,
            2,
            slides_core::Rect::new(0.0, 0.0, 200.0, 100.0),
        );
        table.cell_mut(0, 0).unwrap().text = "Name".to_string();
        table.cell_mut(0, 1).unwrap().text = "Value".to_string();
        table.cell_mut(1, 0).unwrap().text = "x".to_string();
        table.cell_mut(1, 1).unwrap().align = slides_core::CellAlign::Right;
        table.header_row = true;
        table
    }

    #[test]
    fn table_to_dto_round_trips_cells_and_header() {
        let table = sample_table();
        let dto = table_to_dto(&table);
        assert_eq!(dto.rows.len(), 2);
        assert_eq!(dto.column_widths, table.column_widths);
        assert!(dto.header_row);
        assert_eq!(dto.rows[0].cells[0].text, "Name");
        assert_eq!(dto.rows[1].cells[1].align, CellAlignDto::Right);
    }

    #[test]
    fn formatted_cell_edits_reach_presenter_and_undo_to_plain_text() {
        let mut session = slides_pptx::load(&slides_pptx::create_blank_pptx()).unwrap();
        let slide = &mut session.deck_mut().slides[0];
        let id = slide.id.clone();
        let index = slide.shapes.len();
        slide.shapes.push(slides_core::Shape::Table(sample_table()));
        let payload = serde_json::json!({
            "text": "Cost 42\nnet",
            "richText": [
                {"listStyle": "none", "style": {"alignment": "right"}, "runs": [
                    {"text": "Cost ", "bold": true, "italic": false, "underline": false},
                    {"text": "42", "bold": false, "italic": true, "underline": true,
                     "fontSize": 152400, "fontFamily": "Inter",
                     "color": {"r": 30, "g": 104, "b": 78, "a": 255}}
                ]},
                {"listStyle": "none", "runs": [
                    {"text": "net", "bold": false, "italic": false, "underline": false}
                ]}
            ]
        });
        let input: super::TableCellDto = serde_json::from_value(payload).unwrap();
        let command = super::cell_text_command(
            id.clone(),
            index,
            0,
            0,
            input.text.clone(),
            input.rich_text.clone(),
        );
        session.execute(Box::new(command)).unwrap();
        let slide_cell = |slide: &super::SlideSnapshot| {
            let super::ShapeSnapshot::Table(table) = &slide.shapes[index] else {
                panic!("expected the edited table");
            };
            table.rows[0].cells[0].clone()
        };
        let state = AppState::new();
        let cell = slide_cell(&state.snapshot(session.deck()).slides[0]);
        assert_eq!(cell.text, input.text);
        assert_eq!(cell.align, CellAlignDto::Right);
        assert_eq!(cell.rich_text, input.rich_text);
        assert!(session.undo());
        let plain = slide_cell(&state.snapshot(session.deck()).slides[0]);
        assert_eq!(plain.text, "Name");
        assert!(serde_json::to_value(plain)
            .unwrap()
            .get("richText")
            .is_none());
        assert!(session.redo());
        *state.session.lock().unwrap() = Some(session);
        let presenter = super::presenter_state_at(&state).unwrap();
        assert_eq!(slide_cell(&presenter.current_slide), cell);
    }

    #[test]
    fn office_table_fixture_keeps_rich_neighbors_when_the_desktop_rewrites_the_table() {
        let fixture =
            include_bytes!("../../../../crates/slides-fixtures/fixtures/wave-35-table.pptx");
        let mut session = slides_pptx::load(fixture).unwrap();
        let state = AppState::new();
        let second = &state.snapshot(session.deck()).slides[1];
        let (index, table) = second
            .shapes
            .iter()
            .enumerate()
            .find_map(|(i, shape)| {
                if let super::ShapeSnapshot::Table(table) = shape {
                    Some((i, table))
                } else {
                    None
                }
            })
            .expect("fixture table");
        let mut edited = table.rows[1].cells[0].clone();
        let runs = &mut edited.rich_text.as_mut().unwrap()[0].runs;
        assert_eq!(runs[0].text, "Rate ");
        assert!(runs[0].bold && runs[1].italic && runs[1].underline);
        assert_ne!(runs[0].color, runs[1].color);
        runs[1].text.push('!');
        edited.text.push('!');
        assert_eq!(table.rows[1].cells[1].text, "Café\nΔ 2");
        let command = super::cell_text_command(
            second.id.clone(),
            index,
            1,
            0,
            edited.text.clone(),
            edited.rich_text.clone(),
        );
        session.execute(Box::new(command)).unwrap();
        let bytes = slides_pptx::save(&session).unwrap();
        let reopened = slides_pptx::load(&bytes).unwrap();
        for deck in [
            reopened.deck(),
            &slides_odp::load(&slides_odp::save(session.deck()).unwrap()).unwrap(),
        ] {
            let snapshot = state.snapshot(deck);
            let saved = snapshot.slides[1]
                .shapes
                .iter()
                .find_map(|s| match s {
                    super::ShapeSnapshot::Table(table) => Some(table),
                    _ => None,
                })
                .unwrap();
            assert_eq!(saved.rows.len(), 10);
            assert_eq!(saved.rows[1].cells[0].rich_text, edited.rich_text);
            for (row, col) in [(0, 0), (1, 1), (2, 0), (9, 4)] {
                let expected = &table.rows[row].cells[col];
                let actual = &saved.rows[row].cells[col];
                assert_eq!(actual.text, expected.text);
                assert_eq!(actual.rich_text, expected.rich_text, "row {row} col {col}");
            }
        }
    }

    #[test]
    fn table_spacing_and_tabs_survive_desktop_edits_history_and_native_save() {
        let fixture =
            include_bytes!("../../../../crates/slides-fixtures/fixtures/wave-36-table.pptx");
        let mut session = slides_pptx::load(fixture).unwrap();
        assert!(session.loss_ledger().warnings().is_empty());
        let slide = &session.deck().slides[1];
        let (index, table) = slide
            .shapes
            .iter()
            .enumerate()
            .find_map(|(i, s)| match s {
                slides_core::Shape::Table(t) => Some((i, t)),
                _ => None,
            })
            .unwrap();
        let mut expected = super::table_to_dto(table);
        let original = expected.rows[1].cells[2].clone();
        let mut payload = serde_json::to_value(&original).unwrap();
        assert_eq!(payload["text"], "A\t12.5");
        let style = &mut payload["richText"][0]["style"];
        assert_eq!(style["lineSpacing"]["percent"], 115000);
        assert_eq!(style["spaceBefore"]["points"], 200);
        assert_eq!(style["spaceAfter"]["points"], 300);
        assert_eq!(style["defaultTabSize"], 228600);
        assert_eq!(style["tabStops"][0]["position"], 558800);
        assert_eq!(style["tabStops"][0]["alignment"], "decimal");
        style["spaceAfter"] = serde_json::json!({"points": 0});
        style["tabStops"][0]["position"] = serde_json::json!(609600);
        let edited: super::TableCellDto = serde_json::from_value(payload).unwrap();
        expected.rows[1].cells[2] = edited.clone();
        let command =
            super::cell_text_command(slide.id.clone(), index, 1, 2, edited.text, edited.rich_text);
        session.execute(Box::new(command)).unwrap();
        assert!(session.undo());
        let state = AppState::new();
        let snapshot = state.snapshot(session.deck());
        let super::ShapeSnapshot::Table(undone) = &snapshot.slides[1].shapes[index] else {
            panic!("expected table after undo");
        };
        assert_eq!(undone.rows[1].cells[2], original);
        assert!(session.redo());
        let reopened = slides_pptx::load(&slides_pptx::save(&session).unwrap()).unwrap();
        assert!(reopened.loss_ledger().warnings().is_empty());
        let snapshot = state.snapshot(reopened.deck());
        let super::ShapeSnapshot::Table(saved) = &snapshot.slides[1].shapes[index] else {
            panic!("expected table after reopening");
        };
        assert_eq!(saved.rows.len(), expected.rows.len());
        for (row, want) in saved.rows.iter().zip(&expected.rows) {
            assert_eq!(row.cells.len(), want.cells.len());
            for (cell, want) in row.cells.iter().zip(&want.cells) {
                assert_eq!(cell.rich_text, want.rich_text, "cell {:?}", want.text);
            }
        }
    }

    #[test]
    fn odp_copy_and_native_save_retain_relative_table_gaps_and_repeating_tabs() {
        let app_dir = test_app_dir("table-odp-spacing");
        let state = AppState::with_app_dir(app_dir.clone());
        let source = app_dir.join("source.pptx");
        let copy = app_dir.join("copy.odp");
        let native = app_dir.join("converted.pptx");
        let fixture =
            include_bytes!("../../../../crates/slides-fixtures/fixtures/wave-37-table.pptx");
        fs::write(&source, fixture).unwrap();
        let open_table = |path: &std::path::Path| {
            let snapshot =
                super::open_presentation(path.to_string_lossy().into_owned(), false, &state)
                    .unwrap();
            snapshot.slides[1]
                .shapes
                .iter()
                .find_map(|s| match s {
                    super::ShapeSnapshot::Table(table) => Some(table.rows.clone()),
                    _ => None,
                })
                .unwrap()
        };
        let original = open_table(&source);
        let warnings = super::odp_export_warnings(
            state.session.lock().unwrap().as_ref().unwrap().deck(),
            &state.document.lock().unwrap(),
        );
        assert!(warnings
            .iter()
            .any(|w| w.message.contains("fixed ODP margin")));
        super::export_odp_copy(&copy, &warnings, &state).unwrap();
        let imported = open_table(&copy);
        super::save_current_deck(Some(native.to_string_lossy().into_owned()), &state).unwrap();
        for rows in [imported, open_table(&native)] {
            assert_eq!(rows.len(), 10);
            assert_eq!(rows[2].cells[2].text, "A\tB\tC");
            for (row, want) in rows.iter().zip(&original) {
                assert_eq!(row.cells.len(), 5);
                for (cell, expected) in row.cells.iter().zip(&want.cells) {
                    assert_eq!(
                        cell.rich_text, expected.rich_text,
                        "cell {:?}",
                        expected.text
                    );
                }
            }
        }
        assert_eq!(fs::read(&source).unwrap(), fixture);
        fs::remove_dir_all(app_dir).unwrap();
    }

    #[test]
    fn legacy_table_cell_snapshots_still_accept_plain_edits() {
        let input: super::TableCellDto = serde_json::from_str(r#"{"text":"Plain"}"#).unwrap();
        let mut session = slides_pptx::load(&slides_pptx::create_blank_pptx()).unwrap();
        let slide = &mut session.deck_mut().slides[0];
        let index = slide.shapes.len();
        slide.shapes.push(slides_core::Shape::Table(sample_table()));
        let command =
            super::cell_text_command(slide.id.clone(), index, 0, 0, input.text, input.rich_text);
        session.execute(Box::new(command)).unwrap();
        let slides_core::Shape::Table(table) = &session.deck().slides[0].shapes[index] else {
            panic!("expected the edited table");
        };
        let cell = table.cell(0, 0).unwrap();
        assert_eq!(cell.text, "Plain");
        assert!(cell.rich_paragraphs().is_none());
    }

    #[test]
    fn average_column_width_matches_mean() {
        let mut table = slides_core::TableShape::default_grid(
            1,
            2,
            slides_core::Rect::new(0.0, 0.0, 300.0, 100.0),
        );
        table.column_widths = vec![100.0, 200.0];
        assert_eq!(average_column_width(&table), 150.0);
    }

    #[test]
    fn table_grid_metrics_reads_existing_table() {
        let table = sample_table();
        let mut deck = slides_core::Deck::new();
        let slide = slides_core::Slide {
            id: "slide-1".to_string(),
            shapes: vec![slides_core::Shape::Table(table)],
            ..Default::default()
        };
        let slide_id = slide.id.clone();
        deck.slides.push(slide);

        let (cols, height) = table_grid_metrics(&deck, &slide_id, 0).expect("table metrics");
        assert_eq!(cols, 2);
        assert_eq!(height, 50.0);

        assert!(table_grid_metrics(&deck, &slide_id, 1).is_err());
    }
}
