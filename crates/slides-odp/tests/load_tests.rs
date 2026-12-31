//! Integration tests for the ODP reader (`slides_odp::load`).
//!
//! Tests build hand-crafted ODP archives in memory and assert that `load`
//! converts them into the expected `slides-core` model.

use std::io::Write;

use slides_core::{
    Deck, Fill, GeometricShape, Geometry, ImageShape, MediaEntry, Paragraph, Rect, Run, Shape,
    Slide, Style, TextBox, Transform,
};
use slides_odp::{load, save};
use zip::write::FileOptions;
use zip::CompressionMethod;

const ODP_MIMETYPE: &str = "application/vnd.oasis.opendocument.presentation";
const NS: &str = concat!(
    "xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" ",
    "xmlns:style=\"urn:oasis:names:tc:opendocument:xmlns:style:1.0\" ",
    "xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\" ",
    "xmlns:draw=\"urn:oasis:names:tc:opendocument:xmlns:drawing:1.0\" ",
    "xmlns:fo=\"urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0\" ",
    "xmlns:svg=\"urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0\" ",
    "xmlns:presentation=\"urn:oasis:names:tc:opendocument:xmlns:presentation:1.0\" ",
    "xmlns:table=\"urn:oasis:names:tc:opendocument:xmlns:table:1.0\" ",
    "xmlns:xlink=\"http://www.w3.org/1999/xlink\"",
);

/// A minimal 1x1 PNG image.
fn tiny_png() -> Vec<u8> {
    vec![
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0xda, 0x63, 0xfc,
        0xcf, 0xc0, 0x50, 0x0f, 0x00, 0x04, 0x85, 0x01, 0x80, 0x84, 0xa9, 0x8c, 0x21, 0x00, 0x00,
        0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ]
}

/// Builds a minimal ODP archive from the supplied parts.
fn build_odp(parts: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut out);
        let stored = FileOptions::<()>::default().compression_method(CompressionMethod::Stored);
        let deflated = FileOptions::<()>::default().compression_method(CompressionMethod::Deflated);

        writer.start_file("mimetype", stored).unwrap();
        writer.write_all(ODP_MIMETYPE.as_bytes()).unwrap();

        for (path, bytes) in parts {
            writer.start_file(path, deflated).unwrap();
            writer.write_all(bytes).unwrap();
        }

        let manifest_entries = parts
            .iter()
            .map(|(path, _)| {
                format!(
                    r#"<manifest:file-entry manifest:media-type="text/xml" manifest:full-path="{path}"/>"#
                )
            })
            .collect::<String>();
        let manifest = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <manifest:manifest \
             xmlns:manifest=\"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0\" \
             manifest:version=\"1.2\">\
             <manifest:file-entry manifest:media-type=\"{ODP_MIMETYPE}\" \
             manifest:version=\"1.2\" manifest:full-path=\"/\"/>\
             {manifest_entries}</manifest:manifest>"
        );
        writer
            .start_file("META-INF/manifest.xml", deflated)
            .unwrap();
        writer.write_all(manifest.as_bytes()).unwrap();

        writer.finish().unwrap();
    }
    out.into_inner()
}

/// Builds a hand-crafted content.xml with the given body fragment inside a
/// single `draw:page`.
fn content_xml(body: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <office:document-content {NS} office:version=\"1.2\">\
         <office:automatic-styles/>\
         <office:body><office:presentation>\
         <draw:page draw:name=\"slide-1\" draw:master-page-name=\"Default\">\
         {body}</draw:page>\
         </office:presentation></office:body>\
         </office:document-content>"
    )
}

/// Builds a minimal styles.xml with the given optional page dimensions and
/// background color.
fn styles_xml(width_cm: f64, height_cm: f64, background: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <office:document-styles {NS} office:version=\"1.2\">\
         <office:styles/>\
         <office:automatic-styles>\
         <style:page-layout style:name=\"Mpm1\">\
         <style:page-layout-properties \
         fo:page-width=\"{width_cm:.4}cm\" \
         fo:page-height=\"{height_cm:.4}cm\" \
         fo:background-color=\"{background}\"/>\
         </style:page-layout>\
         </office:automatic-styles>\
         <office:master-styles>\
         <style:master-page style:name=\"Default\" style:page-layout-name=\"Mpm1\"/>\
         </office:master-styles>\
         </office:document-styles>"
    )
}

#[test]
fn load_simple_text_slide() {
    let body = r#"<draw:frame svg:x="1cm" svg:y="1cm" svg:width="10cm" svg:height="3cm">
  <draw:text-box>
    <text:p><text:span>Hello ODP</text:span></text:p>
  </draw:text-box>
</draw:frame>"#;
    let bytes = build_odp(&[
        ("content.xml", content_xml(body).as_bytes()),
        (
            "styles.xml",
            styles_xml(33.867, 19.05, "#ffffff").as_bytes(),
        ),
    ]);

    let deck = load(&bytes).expect("load should succeed");
    assert_eq!(deck.slides.len(), 1);
    assert_eq!(deck.slides[0].shapes.len(), 1);
    let Shape::TextBox(text_box) = &deck.slides[0].shapes[0] else {
        panic!("expected TextBox, got {:?}", deck.slides[0].shapes[0]);
    };
    assert_eq!(text_box.paragraphs.len(), 1);
    assert_eq!(text_box.paragraphs[0].runs.len(), 1);
    assert_eq!(text_box.paragraphs[0].runs[0].text, "Hello ODP");
}

#[test]
fn load_simple_image_slide() {
    let image_name = "Pictures/tiny.png";
    let body = r#"<draw:frame svg:x="2cm" svg:y="2cm" svg:width="5cm" svg:height="5cm">
  <draw:image xlink:href="Pictures/tiny.png" xlink:type="simple" xlink:show="embed" xlink:actuate="onLoad"/>
</draw:frame>"#
        .to_string();
    let bytes = build_odp(&[
        ("content.xml", content_xml(&body).as_bytes()),
        (
            "styles.xml",
            styles_xml(33.867, 19.05, "#ffffff").as_bytes(),
        ),
        (image_name, &tiny_png()),
    ]);

    let deck = load(&bytes).expect("load should succeed");
    assert_eq!(deck.slides.len(), 1);
    assert_eq!(deck.slides[0].shapes.len(), 1);
    let Shape::Image(image) = &deck.slides[0].shapes[0] else {
        panic!("expected Image, got {:?}", deck.slides[0].shapes[0]);
    };
    assert_eq!(image.media_ref, "tiny.png");
    assert!(deck.media.contains_key("tiny.png"));
}

#[test]
fn load_extracts_slide_dimensions() {
    let bytes = build_odp(&[
        ("content.xml", content_xml("").as_bytes()),
        ("styles.xml", styles_xml(25.4, 19.05, "#112233").as_bytes()),
    ]);

    let deck = load(&bytes).expect("load should succeed");
    let slide_size = deck.slide_size.expect("slide size should be present");
    assert!((slide_size.width_emu - (25.4 * 360_000.0)).abs() < 1.0);
    assert!((slide_size.height_emu - (19.05 * 360_000.0)).abs() < 1.0);
    assert_eq!(
        deck.theme.background,
        slides_core::Color::rgb(0x11, 0x22, 0x33)
    );
}

#[test]
fn load_unknown_element_passes_through() {
    let body = r#"<draw:frame svg:x="1cm" svg:y="1cm" svg:width="2cm" svg:height="2cm">
  <draw:custom-shape draw:custom-shape-name="org-chart"/>
</draw:frame>"#;
    let bytes = build_odp(&[
        ("content.xml", content_xml(body).as_bytes()),
        (
            "styles.xml",
            styles_xml(33.867, 19.05, "#ffffff").as_bytes(),
        ),
    ]);

    let deck = load(&bytes).expect("load should succeed");
    assert_eq!(deck.slides[0].shapes.len(), 1);
    assert!(
        matches!(deck.slides[0].shapes[0], Shape::Passthrough(_)),
        "expected Passthrough, got {:?}",
        deck.slides[0].shapes[0]
    );
}

#[test]
fn load_empty_deck() {
    let content = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <office:document-content {NS} office:version=\"1.2\">\
         <office:automatic-styles/>\
         <office:body><office:presentation></office:presentation></office:body>\
         </office:document-content>"
    );
    let bytes = build_odp(&[
        ("content.xml", content.as_bytes()),
        (
            "styles.xml",
            styles_xml(33.867, 19.05, "#ffffff").as_bytes(),
        ),
    ]);

    let deck = load(&bytes).expect("load should succeed");
    assert!(deck.slides.is_empty());
}

#[test]
fn load_multiple_slides() {
    let content = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <office:document-content {NS} office:version=\"1.2\">\
         <office:automatic-styles/>\
         <office:body><office:presentation>\
         <draw:page draw:name=\"s1\" draw:master-page-name=\"Default\"/>\
         <draw:page draw:name=\"s2\" draw:master-page-name=\"Default\"/>\
         <draw:page draw:name=\"s3\" draw:master-page-name=\"Default\"/>\
         </office:presentation></office:body>\
         </office:document-content>"
    );
    let bytes = build_odp(&[
        ("content.xml", content.as_bytes()),
        (
            "styles.xml",
            styles_xml(33.867, 19.05, "#ffffff").as_bytes(),
        ),
    ]);

    let deck = load(&bytes).expect("load should succeed");
    assert_eq!(deck.slides.len(), 3);
}

#[test]
fn load_save_round_trip() {
    let mut deck = Deck::new();
    deck.media.insert(
        "img1",
        MediaEntry {
            mime: "image/png".to_string(),
            bytes: tiny_png(),
            width: 1,
            height: 1,
        },
    );
    deck.slides.push(Slide {
        id: "slide-1".to_string(),
        shapes: vec![
            Shape::TextBox(TextBox {
                id: "tb-1".to_string(),
                frame: Rect::new(457_200.0, 457_200.0, 9_144_000.0, 1_371_600.0),
                paragraphs: vec![Paragraph {
                    runs: vec![Run::new("Round trip")],
                    ..Paragraph::default()
                }],
            }),
            Shape::Image(ImageShape {
                id: "img-1".to_string(),
                transform: Transform {
                    frame: Rect::new(0.0, 0.0, 1_000_000.0, 1_000_000.0),
                    rotation: 0.0,
                },
                media_ref: "img1".to_string(),
                crop: None,
                alt_text: None,
            }),
            Shape::Geometric(GeometricShape {
                id: "geo-1".to_string(),
                transform: Transform {
                    frame: Rect::new(914_400.0, 914_400.0, 2_000_000.0, 1_000_000.0),
                    rotation: 0.0,
                },
                geometry: Geometry::Rectangle,
                style: Style {
                    fill: Some(Fill::Solid(slides_core::Color::rgb(0, 0, 255))),
                    outline: None,
                    shadow: None,
                },
            }),
        ],
        ..Slide::default()
    });

    let saved = save(&deck).expect("save should succeed");
    let loaded = load(&saved).expect("load should succeed");

    assert_eq!(loaded.slides.len(), 1);
    let shapes = &loaded.slides[0].shapes;
    assert_eq!(shapes.len(), 3);

    assert!(
        matches!(shapes[0], Shape::TextBox(_)),
        "first shape should be TextBox"
    );
    let Shape::TextBox(tb) = &shapes[0] else {
        unreachable!()
    };
    assert_eq!(tb.paragraphs[0].runs[0].text, "Round trip");

    assert!(
        matches!(shapes[1], Shape::Image(_)),
        "second shape should be Image"
    );
    let Shape::Image(img) = &shapes[1] else {
        unreachable!()
    };
    assert!(loaded.media.contains_key(&img.media_ref));
    let Shape::Geometric(geometric) = &shapes[2] else {
        panic!("expected geometric shape")
    };
    assert_eq!(geometric.geometry, Geometry::Rectangle);
    assert_eq!(
        geometric.style.fill,
        Some(Fill::Solid(slides_core::Color::rgb(0, 0, 255)))
    );
}

#[test]
fn load_text_run_styles() {
    let body = r#"<office:automatic-styles>
  <style:style style:name="T0" style:family="text">
    <style:text-properties fo:font-weight="bold" fo:font-style="italic" style:text-underline-style="solid" fo:font-family="Arial"/>
  </style:style>
</office:automatic-styles>
<office:body><office:presentation>
  <draw:page draw:name="slide-1" draw:master-page-name="Default">
    <draw:frame svg:x="1cm" svg:y="1cm" svg:width="10cm" svg:height="3cm">
      <draw:text-box>
        <text:p><text:span text:style-name="T0">Styled text</text:span></text:p>
      </draw:text-box>
    </draw:frame>
  </draw:page>
</office:presentation></office:body>"#;
    let content = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <office:document-content {NS} office:version=\"1.2\">\
         {body}</office:document-content>"
    );
    let bytes = build_odp(&[
        ("content.xml", content.as_bytes()),
        (
            "styles.xml",
            styles_xml(33.867, 19.05, "#ffffff").as_bytes(),
        ),
    ]);

    let deck = load(&bytes).expect("load should succeed");
    let Shape::TextBox(tb) = &deck.slides[0].shapes[0] else {
        panic!("expected TextBox");
    };
    let run = &tb.paragraphs[0].runs[0];
    assert_eq!(run.text, "Styled text");
    assert!(run.bold);
    assert!(run.italic);
    assert!(run.underline);
    assert_eq!(run.font_family.as_deref(), Some("Arial"));
}

#[test]
fn import_impress_notes_and_inherited_text_preserves_order_and_spaces() {
    let styles = format!(
        r##"<office:document-styles {NS}>
      <office:font-face-decls><style:font-face style:name="NoteFace" svg:font-family="'Source Serif 4'"/></office:font-face-decls>
      <office:styles>
        <style:style style:name="Base" style:family="paragraph">
          <style:text-properties style:font-name="NoteFace" fo:font-size="16pt"/>
        </style:style>
      </office:styles>
      <office:automatic-styles>
        <style:page-layout style:name="SlidePage">
          <style:page-layout-properties fo:page-width="30cm" fo:page-height="17cm"/>
        </style:page-layout>
        <style:page-layout style:name="NotesPage">
          <style:page-layout-properties fo:page-width="21cm" fo:page-height="29.7cm"/>
        </style:page-layout>
        <style:style style:name="Blue" style:family="drawing-page">
          <style:drawing-page-properties draw:fill="solid" draw:fill-color="#E1EEFA"/>
        </style:style>
      </office:automatic-styles>
      <office:master-styles>
        <style:master-page style:name="Standard" style:page-layout-name="SlidePage" draw:style-name="Blue">
          <presentation:notes style:page-layout-name="NotesPage"/>
        </style:master-page>
      </office:master-styles>
    </office:document-styles>"##
    );
    let content = format!(
        r##"<office:document-content {NS}>
      <office:automatic-styles>
        <style:style style:name="P" style:family="paragraph" style:parent-style-name="Base"/>
        <style:style style:name="T" style:family="text">
          <style:text-properties fo:color="#852E63" fo:font-weight="bold" fo:font-style="italic"/>
        </style:style>
      </office:automatic-styles>
      <office:body><office:presentation><draw:page draw:name="A" draw:master-page-name="Standard">
        <draw:frame svg:x="1cm" svg:y="1cm" svg:width="20cm" svg:height="3cm">
          <draw:text-box><text:p text:style-name="P">Unstyled <text:span text:style-name="T">before<text:s text:c="2"/>after</text:span><text:tab/>plain<text:line-break/>next</text:p></draw:text-box>
        </draw:frame>
        <presentation:notes>
          <draw:page-thumbnail draw:page-number="1"/>
          <draw:frame presentation:class="notes">
            <draw:text-box><text:p text:style-name="P">Presenter <text:span text:style-name="T">only</text:span></text:p><text:p/><text:p>Last line</text:p></draw:text-box>
          </draw:frame>
          <draw:frame presentation:class="page-number">
            <draw:text-box><text:p>666</text:p></draw:text-box>
          </draw:frame>
        </presentation:notes>
      </draw:page></office:presentation></office:body>
    </office:document-content>"##
    );
    let bytes = build_odp(&[
        ("styles.xml", styles.as_bytes()),
        ("content.xml", content.as_bytes()),
    ]);
    let (deck, warnings) = slides_odp::load_with_warnings(&bytes).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(deck.slide_size.unwrap().width_emu, 10_800_000.0);
    assert_eq!(
        deck.theme.background,
        slides_core::Color::rgb(0xe1, 0xee, 0xfa)
    );
    let slide = &deck.slides[0];
    assert_eq!(slide.notes, "Presenter only\n\nLast line");
    assert_eq!(slide.speaker_notes_text(), slide.notes);
    let notes_runs = &slide.rich_notes.as_ref().unwrap()[0].runs;
    assert!(notes_runs[1].bold && notes_runs[1].italic);
    assert_eq!(
        notes_runs[1].color,
        Some(slides_core::Color::rgb(0x85, 0x2e, 0x63))
    );
    assert_eq!(notes_runs[1].font_family.as_deref(), Some("Source Serif 4"));
    assert_eq!(notes_runs[1].font_size, Some(203_200.0));
    let Shape::TextBox(text) = &slide.shapes[0] else {
        panic!("expected text");
    };
    let runs = &text.paragraphs[0].runs;
    assert_eq!(runs[0].text, "Unstyled ");
    assert_eq!(runs[1].text, "before  after");
    assert_eq!(runs[2].text, "\tplain\nnext");
}

#[test]
fn import_warns_for_groups_remote_images_and_animated_content() {
    let content = content_xml(
        r#"
      <draw:g><draw:rect svg:x="1cm" svg:y="1cm" svg:width="2cm" svg:height="1cm"/></draw:g>
      <draw:frame svg:width="2cm" svg:height="1cm"><draw:image xlink:href="https://invalid.example/photo.png"/></draw:frame>
      <presentation:animations/>
    "#,
    );
    let bytes = build_odp(&[("content.xml", content.as_bytes())]);
    let (deck, warnings) = slides_odp::load_with_warnings(&bytes).unwrap();
    assert_eq!(deck.slides[0].shapes.len(), 2);
    assert!(deck.slides[0]
        .shapes
        .iter()
        .all(|s| matches!(s, Shape::Passthrough(_))));
    assert_eq!(warnings.len(), 3);
    assert!(warnings
        .iter()
        .all(|warning| warning.slide_id.as_deref() == Some("slide-1")));
    let output = save(&deck).unwrap();
    let loaded = load(&output).unwrap();
    assert!(loaded.slides[0].shapes.is_empty());
}

#[test]
fn import_and_export_pixel_assets_and_page_overrides_round_trip() {
    let content = format!(
        r##"<office:document-content {NS}>
      <office:automatic-styles><style:style style:name="Blue" style:family="drawing-page">
        <style:drawing-page-properties draw:fill="solid" draw:fill-color="#E1EEFA"/>
      </style:style></office:automatic-styles>
      <office:body><office:presentation><draw:page draw:name="White"/><draw:page draw:name="Blue" draw:style-name="Blue">
        <draw:frame svg:width="2cm" svg:height="2cm">
          <draw:image xlink:href="media/image1.png"/><svg:title>Short name</svg:title><svg:desc>Original &amp; full description</svg:desc>
        </draw:frame>
      </draw:page></office:presentation></office:body>
    </office:document-content>"##
    );
    let png = tiny_png();
    let bytes = build_odp(&[
        ("content.xml", content.as_bytes()),
        ("media/image1.png", &png),
    ]);
    let imported = load(&bytes).unwrap();
    let exported = load(&save(&imported).unwrap()).unwrap();
    for deck in [imported, exported] {
        assert_eq!(deck.theme.background, slides_core::Color::white());
        assert_eq!(
            deck.slides[1].background,
            Some(slides_core::Color::rgb(0xe1, 0xee, 0xfa))
        );
        assert_eq!(deck.slides[1].shapes.len(), 1);
        let Shape::Image(image) = &deck.slides[1].shapes[0] else {
            panic!("expected image")
        };
        assert_eq!(
            image.alt_text.as_deref(),
            Some("Original & full description")
        );
        assert_eq!(deck.media.get(&image.media_ref).unwrap().bytes, png);
    }
}

#[test]
fn import_paragraph_alignment_uses_style_inheritance_and_empty_paragraphs() {
    use slides_core::ParagraphAlignment;
    let content = format!(
        r#"<office:document-content {NS} office:version="1.2">
        <office:styles>
          <style:style style:name="Base" style:family="paragraph"><style:paragraph-properties fo:text-align="center"/></style:style>
          <style:style style:name="Child" style:family="paragraph" style:parent-style-name="Base"/>
        </office:styles>
        <office:automatic-styles><style:style style:name="Right" style:family="paragraph"><style:paragraph-properties fo:text-align="right"/></style:style></office:automatic-styles>
        <office:body><office:presentation><draw:page draw:name="slide-1"><draw:frame svg:x="1cm" svg:y="1cm" svg:width="10cm" svg:height="3cm"><draw:text-box>
          <text:p text:style-name="Child">Center</text:p><text:p text:style-name="Right"/><text:p>Left</text:p>
        </draw:text-box></draw:frame></draw:page></office:presentation></office:body></office:document-content>"#
    );
    let bytes = build_odp(&[("content.xml", content.as_bytes())]);
    let deck = load(&bytes).unwrap();
    let Shape::TextBox(text_box) = &deck.slides[0].shapes[0] else {
        panic!("expected a text box")
    };
    assert_eq!(
        text_box.paragraphs[0].style.alignment,
        ParagraphAlignment::Center
    );
    assert_eq!(
        text_box.paragraphs[1].style.alignment,
        ParagraphAlignment::Right
    );
    assert_eq!(
        text_box.paragraphs[2].style.alignment,
        ParagraphAlignment::Left
    );
}

#[test]
fn table_import_cascades_text_styles_and_reports_unsupported_cells() {
    use slides_core::{CellAlign, Color, ParagraphAlignment};

    let body = r##"<draw:frame svg:x="0cm" svg:y="0cm" svg:width="10cm" svg:height="5cm">
       <table:table>
         <table:table-row table:default-cell-style-name="RowCell">
          <table:table-cell table:number-columns-repeated="2">
           <text:p text:style-name="Center">One <text:span text:style-name="Italic">two</text:span></text:p>
           <text:p>Three</text:p>
          </table:table-cell>
          <table:table-cell table:formula="of:=1"><text:p text:style-name="Justify"><text:a xlink:href="file:///tmp/hidden">Four</text:a></text:p></table:table-cell>
         </table:table-row>
       </table:table>
    </draw:frame>"##;
    let content = content_xml(body).replace(
        "<office:automatic-styles/>",
        r##"<office:automatic-styles>
          <style:style style:name="CellBase" style:family="table-cell">
            <style:text-properties fo:font-weight="bold" fo:font-size="14pt"/>
          </style:style>
          <style:style style:name="RowCell" style:family="table-cell" style:parent-style-name="CellBase">
            <style:paragraph-properties fo:text-align="end"/>
          </style:style>
          <style:style style:name="Center" style:family="paragraph">
            <style:paragraph-properties fo:text-align="center"/>
            <style:text-properties fo:color="#1280ab"/>
          </style:style>
          <style:style style:name="Italic" style:family="text">
            <style:text-properties fo:font-style="italic"/>
          </style:style>
          <style:style style:name="Justify" style:family="paragraph">
            <style:paragraph-properties fo:text-align="justify"/>
          </style:style>
        </office:automatic-styles>"##,
    );
    let bytes = build_odp(&[("content.xml", content.as_bytes())]);
    let (deck, warnings) = slides_odp::load_with_warnings(&bytes).unwrap();
    assert!(warnings
        .iter()
        .any(|warning| warning.message.contains("simplified")));
    let Shape::Table(table) = &deck.slides[0].shapes[0] else {
        panic!("expected an editable table");
    };
    let cells = &table.rows[0].cells;
    assert_eq!(cells[0], cells[1]);
    assert_eq!(cells[0].text, "One two\nThree");
    assert_eq!(cells[0].align, CellAlign::Center);
    let rich = cells[0].rich_paragraphs().unwrap();
    assert_eq!(rich[1].style.alignment, ParagraphAlignment::Right);
    assert_eq!(rich[0].runs[0].text, "One ");
    assert_eq!(rich[0].runs[1].text, "two");
    assert!(rich[0].runs[0].bold);
    assert!(!rich[0].runs[0].italic);
    assert!(rich[0].runs[1].italic);
    assert_eq!(rich[0].runs[1].color, Some(Color::rgb(0x12, 0x80, 0xab)));
    assert_eq!(rich[1].runs[0].font_size, Some(177_800.0));
    let unsafe_link = &cells[2].rich_paragraphs().unwrap()[0].runs[0];
    assert_eq!(unsafe_link.text, "Four");
    assert!(unsafe_link.link.is_none());
}

#[test]
fn table_import_limits_expanded_rich_repeats() {
    let content = content_xml(
        r#"<draw:frame svg:width="10cm" svg:height="5cm">
          <table:table>
            <table:table-row table:number-rows-repeated="10">
              <table:table-cell table:number-columns-repeated="10">
                <text:p><text:s text:c="100000"/></text:p><text:p>End</text:p>
              </table:table-cell>
            </table:table-row>
          </table:table>
        </draw:frame>"#,
    );
    let bytes = build_odp(&[("content.xml", content.as_bytes())]);
    let (deck, warnings) = slides_odp::load_with_warnings(&bytes).unwrap();
    assert!(matches!(deck.slides[0].shapes[0], Shape::Passthrough(_)));
    assert!(warnings
        .iter()
        .any(|warning| warning.message.contains("supported grid size")));
}

#[test]
fn table_imports_native_spacing_and_tabs_from_the_style_cascade() {
    use slides_core::{ParagraphSpacing, TabAlignment, TabStop};

    let body = r#"<draw:frame svg:width="10cm" svg:height="5cm">
      <table:table>
        <table:table-row table:default-cell-style-name="TableCell">
          <table:table-cell>
            <text:p text:style-name="Derived">Item<text:tab/>Amount</text:p>
            <text:p text:style-name="Cleared"><text:tab/>Balance</text:p>
          </table:table-cell>
        </table:table-row>
      </table:table>
    </draw:frame>"#;
    let content = content_xml(body).replace(
        "<office:automatic-styles/>",
        r#"<office:automatic-styles>
          <style:style style:name="Derived" style:parent-style-name="Base" style:family="paragraph">
            <style:paragraph-properties fo:margin-bottom="0pt" fo:line-height="125.125%"/>
          </style:style>
          <style:style style:name="Cleared" style:parent-style-name="Base" style:family="paragraph">
            <style:paragraph-properties fo:line-height="18pt">
              <style:tab-stops/>
            </style:paragraph-properties>
          </style:style>
        </office:automatic-styles>"#,
    );
    let styles = format!(
        r#"<office:document-styles {NS}><office:styles>
          <style:default-style style:family="paragraph">
            <style:paragraph-properties fo:margin-top="2pt" style:tab-stop-distance="12pt"/>
          </style:default-style>
          <style:style style:name="TableCell" style:family="table-cell">
            <style:paragraph-properties fo:margin-top="3.5pt"/>
          </style:style>
          <style:style style:name="Base" style:family="paragraph">
            <style:paragraph-properties fo:margin-bottom="4pt">
              <style:tab-stops>
                <style:tab-stop style:position="36pt" style:type="center"/>
                <style:tab-stop style:position="1in" style:type="char" style:char="."/>
              </style:tab-stops>
            </style:paragraph-properties>
          </style:style>
        </office:styles></office:document-styles>"#
    );
    let bytes = build_odp(&[
        ("content.xml", content.as_bytes()),
        ("styles.xml", styles.as_bytes()),
    ]);
    let (deck, warnings) = slides_odp::load_with_warnings(&bytes).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let Shape::Table(table) = &deck.slides[0].shapes[0] else {
        panic!("expected an editable table");
    };
    let cell = &table.rows[0].cells[0];
    assert_eq!(cell.text, "Item\tAmount\n\tBalance");
    let paragraphs = cell.rich_paragraphs().unwrap();
    assert_eq!(
        paragraphs[0].style.line_spacing,
        Some(ParagraphSpacing::Percent(125_125))
    );
    assert_eq!(
        paragraphs[0].style.space_before,
        Some(ParagraphSpacing::Points(350))
    );
    assert_eq!(
        paragraphs[0].style.space_after,
        Some(ParagraphSpacing::Points(0))
    );
    assert_eq!(paragraphs[0].style.default_tab_size, Some(152_400));
    assert_eq!(
        paragraphs[0].style.tab_stops.as_deref(),
        Some(
            [
                TabStop {
                    position: 457_200,
                    alignment: TabAlignment::Center
                },
                TabStop {
                    position: 914_400,
                    alignment: TabAlignment::Decimal
                },
            ]
            .as_slice()
        )
    );
    assert_eq!(
        paragraphs[1].style.line_spacing,
        Some(ParagraphSpacing::Points(1800))
    );
    assert_eq!(
        paragraphs[1].style.space_before,
        Some(ParagraphSpacing::Points(350))
    );
    assert_eq!(
        paragraphs[1].style.space_after,
        Some(ParagraphSpacing::Points(400))
    );
    assert_eq!(paragraphs[1].style.tab_stops, Some(Vec::new()));
}

#[test]
fn table_import_warns_about_unsupported_spacing_and_tab_details() {
    use slides_core::{ParagraphSpacing, TabAlignment, TabStop};

    let body = r#"<draw:frame svg:width="10cm" svg:height="5cm">
      <table:table><table:table-row><table:table-cell>
        <text:p text:style-name="Limited">A<text:tab/>B</text:p>
      </table:table-cell></table:table-row></table:table>
    </draw:frame>"#;
    let content = content_xml(body).replace(
        "<office:automatic-styles/>",
        r#"<office:automatic-styles>
          <style:style style:name="Limited" style:family="paragraph">
            <style:paragraph-properties fo:margin-top="10%" fo:margin-bottom="4pt"
                style:line-height-at-least="18pt">
              <style:tab-stops>
                <style:tab-stop style:type="char" style:char="," style:position="12pt"
                    style:leader-style="dotted" style:leader-text="."/>
                <style:tab-stop style:type="left" style:position="invalid"/>
              </style:tab-stops>
            </style:paragraph-properties>
          </style:style>
        </office:automatic-styles>"#,
    );
    let bytes = build_odp(&[("content.xml", content.as_bytes())]);
    let (deck, warnings) = slides_odp::load_with_warnings(&bytes).unwrap();
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].message.contains("tab leaders"));
    let Shape::Table(table) = &deck.slides[0].shapes[0] else {
        panic!("expected an editable table");
    };
    let cell = &table.rows[0].cells[0];
    assert_eq!(cell.text, "A\tB");
    let style = &cell.rich_paragraphs().unwrap()[0].style;
    assert_eq!(style.line_spacing, None);
    assert_eq!(style.space_before, None);
    assert_eq!(style.space_after, Some(ParagraphSpacing::Points(400)));
    assert_eq!(
        style.tab_stops,
        Some(vec![TabStop {
            position: 152_400,
            alignment: TabAlignment::Decimal,
        }])
    );
}

#[test]
fn table_percentage_margins_use_native_points_and_restore_only_matching_metadata() {
    use slides_core::{ParagraphSpacing, TableShape};
    use std::io::Read;

    let mut deck = Deck::new();
    let mut table = TableShape::default_grid(1, 1, Rect::new(0.0, 0.0, 4_000_000.0, 2_000_000.0));
    let mut small = Run::new("Small");
    small.font_size = Some(88_900.0);
    let mut large = Run::new("Large");
    large.font_size = Some(254_000.0);
    let mut mixed = Paragraph {
        runs: vec![small.clone(), large],
        ..Paragraph::default()
    };
    mixed.style.space_before = Some(ParagraphSpacing::Percent(22_275));
    mixed.style.space_after = Some(ParagraphSpacing::Percent(0));
    mixed.style.line_spacing = Some(ParagraphSpacing::Percent(130_000));
    let mut default_font = Paragraph {
        runs: vec![small.clone(), Run::new("Default")],
        ..Paragraph::default()
    };
    default_font.style.space_after = Some(ParagraphSpacing::Percent(12_500));
    let mut smaller_than_default = Paragraph {
        runs: vec![small],
        ..Paragraph::default()
    };
    smaller_than_default.style.space_before = Some(ParagraphSpacing::Percent(50_000));
    let mut empty = Paragraph::default();
    empty.style.space_after = Some(ParagraphSpacing::Percent(70_000));
    table.rows[0].cells[0].set_rich_text(vec![mixed, default_font, smaller_than_default, empty]);
    deck.slides.push(Slide {
        shapes: vec![Shape::Table(table)],
        ..Slide::default()
    });

    let warnings = slides_odp::export_warnings(&deck);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].message.contains("fixed ODP margin"));
    let bytes = save(&deck).unwrap();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut xml = String::new();
    archive
        .by_name("content.xml")
        .unwrap()
        .read_to_string(&mut xml)
        .unwrap();
    for native in [
        r#"fo:margin-top="4.46pt""#,
        r#"fo:margin-bottom="0.00pt""#,
        r#"fo:margin-bottom="1.38pt""#,
        r#"fo:margin-top="3.50pt""#,
        r#"fo:margin-bottom="7.70pt""#,
        r#"fo:line-height="130.000%""#,
    ] {
        assert!(xml.contains(native), "missing {native}");
    }

    let inspect = |content: &str| {
        let bytes = build_odp(&[("content.xml", content.as_bytes())]);
        let (loaded, warnings) = slides_odp::load_with_warnings(&bytes).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let Shape::Table(table) = &loaded.slides[0].shapes[0] else {
            panic!("expected an editable table");
        };
        table.rows[0].cells[0]
            .rich_paragraphs()
            .unwrap()
            .iter()
            .map(|paragraph| (paragraph.style.space_before, paragraph.style.space_after))
            .collect::<Vec<_>>()
    };
    let expected = vec![
        (
            Some(ParagraphSpacing::Percent(22_275)),
            Some(ParagraphSpacing::Percent(0)),
        ),
        (None, Some(ParagraphSpacing::Percent(12_500))),
        (Some(ParagraphSpacing::Percent(50_000)), None),
        (None, Some(ParagraphSpacing::Percent(70_000))),
    ];
    assert_eq!(inspect(&xml), expected);

    let renamed = xml
        .replace("slides900:", "extension:")
        .replace("xmlns:slides900", "xmlns:extension");
    assert_eq!(inspect(&renamed), expected);

    let stale = xml.replace(r#"fo:margin-top="4.46pt""#, r#"fo:margin-top="9.00pt""#);
    let mut expected_after_edit = expected.clone();
    expected_after_edit[0].0 = Some(ParagraphSpacing::Points(900));
    assert_eq!(inspect(&stale), expected_after_edit);

    let spoofed = xml.replace(
        "urn:900slides:names:odf:paragraph-spacing:1.0",
        "urn:unrelated",
    );
    assert_eq!(
        inspect(&spoofed),
        vec![
            (
                Some(ParagraphSpacing::Points(446)),
                Some(ParagraphSpacing::Points(0))
            ),
            (None, Some(ParagraphSpacing::Points(138))),
            (Some(ParagraphSpacing::Points(350)), None),
            (None, Some(ParagraphSpacing::Points(770))),
        ]
    );

    let missing = xml.replace(r#" fo:margin-top="4.46pt""#, "");
    assert_eq!(
        inspect(&missing)[0],
        (None, Some(ParagraphSpacing::Percent(0)))
    );
}

#[test]
fn impress_table_intervals_and_rounded_margins_preserve_the_intended_units() {
    use slides_core::ParagraphSpacing::{Percent, Points};

    let body = r#"<draw:frame svg:width="10cm" svg:height="5cm">
      <table:table><table:table-row><table:table-cell>
        <text:p text:style-name="Rounded">A<text:tab/>B</text:p>
        <text:p text:style-name="Edited">C</text:p>
        <text:p text:style-name="Explicit">D</text:p>
        <text:p text:style-name="Standard">E</text:p>
      </table:table-cell></table:table-row></table:table>
    </draw:frame>"#;
    let xml = content_xml(body).replace(
        "<office:automatic-styles/>",
        r#"<office:automatic-styles
            xmlns:lo="urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0"
            xmlns:custom="urn:900slides:names:odf:paragraph-spacing:1.0"
            xmlns:other="urn:unrelated">
          <style:style style:name="Rounded" style:family="paragraph">
            <style:paragraph-properties lo:tab-stop-distance="0.635cm"
                custom:space-before="15000:143" fo:margin-top="0.05cm"
                custom:space-after="25000:275" fo:margin-bottom="0.097cm"/>
          </style:style>
          <style:style style:name="Edited" style:family="paragraph">
            <style:paragraph-properties other:tab-stop-distance="19pt"
                custom:space-before="15000:143" fo:margin-top="0.051cm"
                custom:space-after="25000:275" fo:margin-bottom="1.25pt"/>
          </style:style>
          <style:style style:name="Explicit" style:family="paragraph">
            <style:paragraph-properties lo:tab-stop-distance="0cm">
              <style:tab-stops><style:tab-stop style:position="1cm"/></style:tab-stops>
            </style:paragraph-properties>
          </style:style>
          <style:style style:name="Standard" style:family="paragraph">
            <style:paragraph-properties lo:tab-stop-distance="18pt" style:tab-stop-distance="36pt"/>
          </style:style>
        </office:automatic-styles>"#,
    );
    let bytes = build_odp(&[("content.xml", xml.as_bytes())]);
    let (deck, warnings) = slides_odp::load_with_warnings(&bytes).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let Shape::Table(table) = &deck.slides[0].shapes[0] else {
        panic!("expected an editable table");
    };
    let p = table.rows[0].cells[0].rich_paragraphs().unwrap();
    assert_eq!(p[0].style.default_tab_size, Some(228_600));
    assert_eq!(p[0].style.space_before, Some(Percent(15_000)));
    assert_eq!(p[0].style.space_after, Some(Percent(25_000)));
    assert_eq!(p[1].style.default_tab_size, None);
    assert_eq!(p[1].style.space_before, Some(Points(145)));
    assert_eq!(p[1].style.space_after, Some(Points(125)));
    assert_eq!(p[2].style.default_tab_size, None);
    assert_eq!(p[2].style.tab_stops.as_ref().unwrap()[0].position, 360_000);
    assert_eq!(p[3].style.default_tab_size, Some(457_200));
}
