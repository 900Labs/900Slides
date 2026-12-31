# 900Slides roadmap

Last updated 2026-12-27. Priorities follow the qualification evidence.

The current source is on the 0.4 development track. It includes text, images,
shapes, tables, charts, local history/comments, templates, presenter tools,
animations, and common exports. Feature presence does not establish everyday
usability, platform compatibility, or performance on older computers.

The next milestone is **a reliable everyday presentation editor for modest
computers**. The [competitive research](COMPETITIVE_ANALYSIS.md),
[product specification](../PRODUCT_SPEC.md), and
[low-resource acceptance matrix](LOW_RESOURCE_REQUIREMENTS.md) define the bar.

## 1. Protect work and make core editing predictable

Current audit remediation is recorded in [Wave 23](sprint-records/wave-23.md):
Save/Save As, unsaved-work prompts, atomic file replacement, draft recovery,
chart save/undo fidelity, bounded caches, presenter backgrounds, template
selection and small-screen navigation. Preserve these with regression tests.

[Wave 24](sprint-records/wave-24.md) verified title and table recovery and two
failed-save cases on a packaged macOS build. The same run found issues
with rich-note input, recovery snapshot retirement, and PNG/PDF output.
[Wave 25](sprint-records/wave-25.md) repaired blank PNG/PDF output, and
[Wave 26](sprint-records/wave-26.md) verified body text wrapping in packaged
raster exports. [Wave 27](sprint-records/wave-27.md) fixed rich-note editing
and recovery snapshot retirement, with automated regressions passing.
Packaged macOS saved, reopened, and recovered formatted notes. Snapshot
retirement also passed on a clean relaunch after saving a restored deck.

Before calling this milestone complete:

- Qualify failed writes, forced exits, restart recovery and dirty-document
  transitions on packaged applications (LR-08).
- Exercise complete create/edit/save/reopen/present/export workflows, including
  chart/table/image edits and unsupported PPTX content (LR-09).
- Validate controls, dialogs and keyboard navigation at 1024×768, 1366×768,
  and increased UI scaling (LR-06, LR-11).
- Have target users produce and hand over a five-slide lesson or community
  update. Use observed blockers to order the next work (LR-14).

## 2. Qualify real installations and constrained devices

Installable Windows and Linux packages belong in the next usable milestone.
The workflows now configure Windows NSIS with offline WebView2, Linux `.deb`
and `.AppImage` on an older build baseline, and macOS `.app`. All require
successful artifact builds plus clean-machine installation evidence.

- Test the complete offline installation path, including dependencies (LR-01).
- Measure cold start, process-tree memory, editing latency and idle CPU on the
  4 GB primary and 2 GB constrained profiles (LR-02–05).
- Publish executable, download, installed and runtime sizes separately (LR-07).
- Stress large or malformed documents and make slow operations understandable
  and recoverable (LR-13).

The current byte-bounded caches reduce one source of growth; they are not
whole-process memory limits. Do not claim support for an obsolete OS because
its hardware is old, or infer compatibility from the Tauri framework minimum.

## 3. Make good slides easier to produce

Prioritize coherent authoring over more animation controls:

- Useful starter content/layouts, predictable title/body editing, alignment,
  and spacing; validate that previews match editor, presenter and exports.
- Better master/layout fidelity and font substitution notices.
- Verify image-description editing with screen readers and improve the
  accessibility of error and recovery dialogs. The existing weighted document score is not WCAG
  conformance measurement.
- Externalize UI strings, then validate translations, text expansion, RTL,
  Devanagari and CJK with actual font/script fixtures (LR-10–12).

## 4. Later capabilities

These remain design candidates, after the usability and installation gates:

- Portable brand kits, local outline-to-slides, CSV/JSON template variables,
  batch generation and spreadsheet-linked charts.
- More complete local version comparison and review workflows.
- Optional layout reflow and a simpler presentation-focused editor view,
  subject to usability evidence.
- A curated, open-licensed template gallery and documented extension format.
- Signed Windows and notarized macOS distributions.
- On-device captions, rehearsal feedback, recording or AI assistance only if
  they meet quality and hardware budgets without remote calls.

Real-time collaboration, cloud synchronization, mobile/web clients and automatic
updates are deferred. Accounts, subscriptions, viewer tracking, analytics,
remote inference and remotely fetched assets are excluded from application code.

## Proposed feature order before distribution

The sequence approved on 2026-12-04 puts these editor changes and their
verification before macOS notarization and Windows installer work. Use native
development builds on the available platforms for cross-platform checks during
this work.

1. **Slide duplication and image alt text.** [Wave 28](sprint-records/wave-28.md)
   implemented both workflows and passed automated PPTX round-trip tests.
   The hands-on keyboard and screen-reader checks remain open.
2. **Mixed-style text.** [Wave 29](sprint-records/wave-29.md) implemented
   exact-range formatting across differently styled runs and paragraphs,
   with one undo step per formatting action. [Wave 33](sprint-records/wave-33.md)
   added font family, point size, color, alignment, lists and indentation.
   Moving focus out of the text area displays the full styling. Live mixed
   typography during native text entry remains open.
3. **ODP and document fidelity.** [Wave 30](sprint-records/wave-30.md)
   added desktop ODP import and export, conversion warnings, and bundled-font
   substitution reports for PNG and PDF. PPTX remains the native save format.
   The supported conversion paths and remaining limits are in the
   [Office round-trip results](sprint-records/wave-30.md#office-round-trips).
   [Wave 34](sprint-records/wave-34.md#office-round-trips) fixed the
   PowerPoint repair prompt on native saves of the shared Wave 32 deck
   and the two affected Wave 33 copies. [Wave 35](sprint-records/wave-35.md)
   preserves mixed formatting in table cells when a slide is edited.
   [Wave 36](sprint-records/wave-36.md) adds table paragraph spacing
   and tab stops to the inspector, previews, exports and PPTX rewrites.
   [Wave 37](sprint-records/wave-37.md) exports percentage gaps in table
   cells as fixed ODP margins with the original percentages for reimport
   and writes the per-paragraph default tab interval for Impress.
   Extend testing to more Office versions, inherited table styles and
   master layouts.
4. **Accessibility and languages.** [Wave 31](sprint-records/wave-31.md) began
   the macOS audit across editing, file dialogs, and Presenter.
   [Wave 32](sprint-records/wave-32.md) improved chart labels and read-only
   canvas accessibility and established the shared desktop test deck. Live
   VoiceOver traversal and the native Windows and Linux walkthroughs remain
   open. Put interface strings in
   translation catalogs, choose the first locales, and test right-to-left and
   CJK text through editing, save/reopen, Presenter, and export. Verify spell
   checking separately for any language that claims dictionary support.
5. **Protect external edits.** [Wave 33](sprint-records/wave-33.md)
   checks the active PPTX before replacement and lets the user save a copy
   on conflict. Cross-platform file-system checks remain open under LR-08.

## Release decisions

A release report links the exact revision, artifact checksums, automated checks,
manual smoke results, target-device measurements and remaining limitations.
Historical feature work is in the [changelog](../CHANGELOG.md) and sprint records.
A check marked "not verified" is an open release gate; it is not an implicit pass.
