# Wave 28 slide duplication and image alt text

Implemented on 2026-12-04 on the local 0.4 development track. The base revision
is `5e358f12` with the preceding local wave changes.

## Slide duplication

The slide list's **Duplicate** action inserts and selects an independently
editable copy immediately after the source. It flushes pending edits first,
and the insertion is one undoable change. The copy has fresh editor slide
and shape IDs. Imported slides keep their native layout and shared image
resources, while their notes and editable charts have separate package parts.

Regression tests cover native slide and relationship preservation, editing
the copy independently, undo and redo across saves, unsaved edits as the
source is deleted, and an opaque shape without a numeric ID. Generated-slide
layout persistence and broader PowerPoint and Impress fidelity remain part
of the document-fidelity work.

## Image alt text

The **Style** inspector's **Image description** field can set, edit or clear
an image's alt text. Changes use the editor's draft queue and undo history.
An image description is exposed in the canvas accessibility tree and saved
as a native PPTX picture attribute. Tests cover clearing, escaping, images
inserted into new decks, and preserving existing picture effects when only
the description changes.

## Verification

`./scripts/verify-local.sh` passed **417 workspace**, **28 desktop Rust** and
**56 frontend** tests. The typecheck, production frontend build and privacy
gate passed. `npm run tauri:dev --prefix apps/desktop` started Vite and launched
the native app on the arm64 development Mac.

A separate check using a generated 20-slide classroom deck duplicated its
first slide through the editing session, undid and redid the copy, and
saved and reopened a 21-slide PPTX. XML inspection confirmed independent
descriptions, identical image bytes, a matching slide layout and separate
notes parts. Clearing the copied image's description left the original
description in place. The classroom input SHA-256 was
`5372c32a9f84b27622cb16044e57d802387b41fd02b1563f378111a14c6ce5d0`.

The locked macOS console prevented the hands-on keyboard and accessibility
tree check in the native window. A screen-reader walkthrough and testing on
Windows and Linux remain open.
