//! Integration tests for the ODP writer (`slides_odp::save`).
//!
//! Each test builds a deck from model types and inspects the package or checks
//! that the written content can be read back.

use std::io::Read;

use slides_core::{
    Deck, Fill, GeometricShape, Geometry, ImageShape, MediaEntry, Paragraph, Rect, Run, Shape,
    Slide, Style, TableShape, TextBox, Transform,
};
use slides_odp::save;
use zip::ZipArchive;

const ODP_MIMETYPE: &str = "application/vnd.oasis.opendocument.presentation";

/// Reads a single decompressed entry from the archive as a UTF-8 string.
fn read_entry(bytes: &[u8], name: &str) -> String {
    let mut zip = ZipArchive::new(std::io::Cursor::new(bytes)).expect("valid zip");
    let mut text = String::new();
    zip.by_name(name)
        .expect("entry exists")
        .read_to_string(&mut text)
        .expect("utf8");
    text
}

/// Builds a deck with one slide holding a single text box.
fn one_text_box_deck() -> Deck {
    let mut deck = Deck::new();
    deck.slides.push(Slide {
        id: "slide-1".to_string(),
        shapes: vec![Shape::TextBox(TextBox {
            id: "tb-1".to_string(),
            frame: Rect::new(457_200.0, 457_200.0, 9_144_000.0, 1_371_600.0),
            paragraphs: vec![Paragraph {
                runs: vec![Run::new("Hello ODP")],
                ..Paragraph::default()
            }],
        })],
        ..Slide::default()
    });
    deck
}

#[test]
fn save_simple_deck_produces_valid_odp() {
    let bytes = save(&one_text_box_deck()).expect("save ok");

    // ZIP magic.
    assert_eq!(&bytes[..2], b"PK", "output must start with the ZIP magic");

    let mut zip = ZipArchive::new(std::io::Cursor::new(&bytes)).expect("valid zip");

    // The mimetype entry must be the first file in the archive.
    let first = zip
        .by_index(0)
        .expect("first entry exists")
        .name()
        .to_string();
    assert_eq!(first, "mimetype", "mimetype must be the first entry");

    // Its content must be the ODP presentation MIME type.
    let mut mime = String::new();
    zip.by_name("mimetype")
        .expect("mimetype entry exists")
        .read_to_string(&mut mime)
        .expect("utf8");
    assert_eq!(mime, ODP_MIMETYPE);
}

#[test]
fn save_text_box_content() {
    let bytes = save(&one_text_box_deck()).expect("save ok");
    let content = read_entry(&bytes, "content.xml");
    assert!(
        content.contains("Hello ODP"),
        "content.xml must contain the text-box text, got: {content}"
    );
}

#[test]
fn save_text_box_formats_runs() {
    let mut deck = Deck::new();
    deck.slides.push(Slide {
        id: "slide-1".to_string(),
        shapes: vec![Shape::TextBox(TextBox {
            id: "tb-1".to_string(),
            frame: Rect::new(0.0, 0.0, 1_000_000.0, 500_000.0),
            paragraphs: vec![Paragraph {
                runs: vec![Run::new("bold").bold()],
                ..Paragraph::default()
            }],
        })],
        ..Slide::default()
    });

    let bytes = save(&deck).expect("save ok");
    let content = read_entry(&bytes, "content.xml");
    assert!(
        content.contains(r#"fo:font-weight="bold""#),
        "bold run must emit fo:font-weight, got: {content}"
    );
    assert!(
        content.contains(r#"<text:span text:style-name="T"#),
        "formatted run must reference an automatic style, got: {content}"
    );
}

#[test]
fn save_image_writes_picture() {
    let mut deck = Deck::new();
    deck.media.insert(
        "img1",
        MediaEntry {
            mime: "image/png".to_string(),
            bytes: vec![0x89, b'P', b'N', b'G'],
            width: 10,
            height: 10,
        },
    );
    deck.slides.push(Slide {
        id: "slide-1".to_string(),
        shapes: vec![Shape::Image(ImageShape {
            id: "img-1".to_string(),
            transform: Transform {
                frame: Rect::new(0.0, 0.0, 1_000_000.0, 1_000_000.0),
                rotation: 0.0,
            },
            media_ref: "img1".to_string(),
            crop: None,
            alt_text: None,
        })],
        ..Slide::default()
    });

    let bytes = save(&deck).expect("save ok");
    let zip = ZipArchive::new(std::io::Cursor::new(&bytes)).expect("valid zip");
    let has_picture = zip.file_names().any(|name| name.starts_with("Pictures/"));
    assert!(has_picture, "archive must contain a Pictures/ entry");

    let content = read_entry(&bytes, "content.xml");
    assert!(
        content.contains("Pictures/img1"),
        "content.xml must reference the embedded image, got: {content}"
    );
}

#[test]
fn save_deterministic() {
    let deck = one_text_box_deck();
    let first = save(&deck).expect("save ok");
    let second = save(&deck).expect("save ok");
    assert_eq!(
        first, second,
        "saving the same deck twice must produce identical bytes"
    );
}

#[test]
fn save_multiple_slides() {
    let mut deck = Deck::new();
    for i in 0..3 {
        deck.slides.push(Slide {
            id: format!("slide-{i}"),
            shapes: vec![Shape::TextBox(TextBox {
                id: format!("tb-{i}"),
                frame: Rect::new(0.0, 0.0, 1_000_000.0, 500_000.0),
                paragraphs: vec![Paragraph {
                    runs: vec![Run::new(format!("Slide {i}"))],
                    ..Paragraph::default()
                }],
            })],
            ..Slide::default()
        });
    }

    let bytes = save(&deck).expect("save ok");
    let content = read_entry(&bytes, "content.xml");
    let page_count = content.matches("<draw:page").count();
    assert_eq!(
        page_count, 3,
        "expected 3 draw:page elements, got {page_count}"
    );
}

#[test]
fn save_geometric_shape() {
    let mut deck = Deck::new();
    deck.slides.push(Slide {
        id: "slide-1".to_string(),
        shapes: vec![Shape::Geometric(GeometricShape {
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
        })],
        ..Slide::default()
    });

    let bytes = save(&deck).expect("save ok");
    let content = read_entry(&bytes, "content.xml");
    assert!(
        content.contains("<draw:rect"),
        "rectangle geometry must emit draw:rect, got: {content}"
    );
    assert!(
        content.contains("draw:fill-color=\"#0000FF\""),
        "rectangle fill color must be emitted, got: {content}"
    );
}

#[test]
fn save_table_shape() {
    let mut deck = Deck::new();
    let table = TableShape::default_grid(2, 2, Rect::new(0.0, 0.0, 4_000_000.0, 2_000_000.0));
    deck.slides.push(Slide {
        id: "slide-1".to_string(),
        shapes: vec![Shape::Table(table)],
        ..Slide::default()
    });

    let bytes = save(&deck).expect("save ok");
    let content = read_entry(&bytes, "content.xml");
    assert!(
        content.contains("<table:table>"),
        "table shape must emit table:table, got: {content}"
    );
}

#[test]
fn save_validates_as_zip_and_xml() {
    // Sanity: every declared entry can be read, and the manifest references
    // the core parts.
    let bytes = save(&one_text_box_deck()).expect("save ok");
    let zip = ZipArchive::new(std::io::Cursor::new(&bytes)).expect("valid zip");

    let names: Vec<String> = zip.file_names().map(str::to_string).collect();
    for required in [
        "mimetype",
        "content.xml",
        "styles.xml",
        "meta.xml",
        "META-INF/manifest.xml",
    ] {
        assert!(
            names.iter().any(|n| n == required),
            "archive must contain {required}, got {names:?}"
        );
    }

    let manifest = read_entry(&bytes, "META-INF/manifest.xml");
    assert!(manifest.contains(ODP_MIMETYPE));
    assert!(manifest.contains("content.xml"));
}

#[test]
fn save_preserves_plain_and_rich_notes_in_impress_notes_frames() {
    let mut deck = one_text_box_deck();
    deck.slides[0].notes = "  lead\tend  \n\nLast note".into();
    let mut run = Run::new("Rich & styled")
        .bold()
        .italic()
        .underline()
        .strikethrough();
    run.font_family = Some("Source Serif 4".into());
    run.font_size = Some(152_400.0);
    run.color = Some(slides_core::Color::rgb(10, 30, 70));
    run.vertical_align = slides_core::VerticalAlign::Superscript;
    deck.slides.push(Slide {
        id: "Rich notes".into(),
        notes: "stale plain fallback".into(),
        rich_notes: Some(vec![
            Paragraph {
                runs: vec![run.clone()],
                ..Paragraph::default()
            },
            Paragraph::default(),
            Paragraph {
                runs: vec![Run::new("First numbered item")],
                list_style: slides_core::ListStyle::Ordered,
                ..Paragraph::default()
            },
        ]),
        ..Slide::default()
    });
    let bytes = save(&deck).unwrap();
    let content = read_entry(&bytes, "content.xml");
    assert_eq!(content.matches("<presentation:notes>").count(), 2);
    assert_eq!(content.matches(r#"presentation:class="notes""#).count(), 2);
    assert!(!content.contains("stale plain fallback"));
    let loaded = slides_odp::load(&bytes).unwrap();
    assert_eq!(loaded.slides[0].speaker_notes_text(), deck.slides[0].notes);
    assert_eq!(
        loaded.slides[1].speaker_notes_text(),
        "Rich & styled\n\nFirst numbered item"
    );
    let rich = loaded.slides[1].rich_notes.as_ref().unwrap();
    assert_eq!(rich[0].runs, vec![run]);
    assert!(rich[1].runs.is_empty());
    assert_eq!(rich[2].list_style, slides_core::ListStyle::Ordered);
}

#[test]
fn save_preserves_basic_editable_table_cells_and_grid() {
    use slides_core::{BorderEdge, CellAlign, Color, TableBorders};

    let mut deck = Deck::new();
    let mut table = TableShape::default_grid(2, 2, Rect::new(0.0, 0.0, 4_000_000.0, 2_000_000.0));
    table.column_widths = vec![3_000_000.0, 1_000_000.0];
    table.rows[0].height = 800_000.0;
    let cell = &mut table.rows[0].cells[0];
    cell.text = "A  value\nwith another line  ".into();
    cell.align = CellAlign::Center;
    cell.fill = Some(Fill::Solid(Color::rgb(0xE1, 0xEE, 0xFA)));
    cell.borders = Some(TableBorders {
        top: Some(BorderEdge {
            color: Color::rgb(0x11, 0x22, 0x33),
            width_emu: 36_000.0,
            dash: slides_core::DashStyle::Dot,
        }),
        ..TableBorders::default()
    });
    deck.slides.push(Slide {
        shapes: vec![Shape::Table(table.clone())],
        ..Slide::default()
    });
    assert!(slides_odp::export_warnings(&deck).is_empty());
    let bytes = save(&deck).unwrap();
    let xml = read_entry(&bytes, "content.xml");
    assert_eq!(
        xml.matches(r#"fo:background-color="transparent""#).count(),
        1
    );
    assert_eq!(
        xml.matches(r#"<table:table-cell table:style-name="#)
            .count(),
        4
    );
    let loaded = slides_odp::load(&bytes).unwrap();
    let Shape::Table(restored) = &loaded.slides[0].shapes[0] else {
        panic!("expected an editable table")
    };
    let actual = &restored.rows[0].cells[0];
    let expected = &table.rows[0].cells[0];
    assert_eq!(actual.text, expected.text);
    assert_eq!(actual.align, expected.align);
    assert_eq!(restored.rows[1].cells[0].fill, None);
    assert_eq!(actual.fill, expected.fill);
    assert_eq!(actual.borders, expected.borders);
    assert_eq!(
        actual.rich_paragraphs().unwrap()[0].runs[0].font_size,
        Some(139_700.0)
    );
    assert!((restored.rows[0].height - 800_000.0).abs() <= 18.0);
    assert!((restored.column_widths[0] - 3_000_000.0).abs() <= 18.0);
    assert_eq!(restored.rows.len(), 2);
}

#[test]
fn text_box_alignment_and_run_formatting_round_trip() {
    use slides_core::{Color, ListStyle, ParagraphAlignment};

    let mut deck = one_text_box_deck();
    let Shape::TextBox(text_box) = &mut deck.slides[0].shapes[0] else {
        unreachable!()
    };
    let mut run = Run::new("Styled item");
    run.font_family = Some("Source Serif 4".into());
    run.font_size = Some(228_600.0);
    run.color = Some(Color::rgb(10, 30, 70));
    let mut centered = Paragraph {
        runs: vec![run],
        list_style: ListStyle::Ordered,
        ..Paragraph::default()
    };
    centered.style.alignment = ParagraphAlignment::Center;
    let mut right = Paragraph::default();
    right.style.alignment = ParagraphAlignment::Right;
    let mut bullet = Paragraph {
        runs: vec![Run::new("Bullet")],
        list_style: ListStyle::Unordered,
        ..Paragraph::default()
    };
    bullet.style.indent_level = 1;
    text_box.paragraphs = vec![Paragraph::default(), centered, right, bullet];
    let original = text_box.paragraphs.clone();
    assert!(slides_odp::export_warnings(&deck)
        .iter()
        .any(|warning| warning.message.contains("indentation")));
    let bytes = save(&deck).unwrap();
    let loaded = slides_odp::load(&bytes).unwrap();
    let Shape::TextBox(restored) = &loaded.slides[0].shapes[0] else {
        panic!("expected a text box")
    };
    assert_eq!(restored.paragraphs[..3], original[..3]);
    assert_eq!(restored.paragraphs[3].list_style, ListStyle::Unordered);
    assert_eq!(restored.paragraphs[3].style.indent_level, 0);
}

#[test]
fn editable_table_round_trips_mixed_runs_and_paragraphs() {
    use slides_core::{CellAlign, Color, Link, ParagraphAlignment, VerticalAlign};

    let mut deck = Deck::new();
    let mut table = TableShape::default_grid(1, 2, Rect::new(0.0, 0.0, 4_000_000.0, 2_000_000.0));
    let mut formatted = Run::new("  First  ");
    formatted.bold = true;
    formatted.italic = true;
    formatted.underline = true;
    formatted.strikethrough = true;
    formatted.vertical_align = VerticalAlign::Superscript;
    formatted.font_family = Some("Source Serif 4".into());
    formatted.font_size = Some(228_600.0);
    formatted.color = Some(Color::rgb(10, 30, 70));
    formatted.link = Some(Link::new("https://example.com/?a=1&b=2").unwrap());
    let mut first = Paragraph {
        runs: vec![formatted, Run::new(" part\t&\nline ")],
        ..Paragraph::default()
    };
    first.style.alignment = ParagraphAlignment::Center;
    let mut last = Paragraph {
        runs: vec![Run::new("Next")],
        ..Paragraph::default()
    };
    last.style.alignment = ParagraphAlignment::Right;
    let rich = &mut table.rows[0].cells[0];
    rich.set_rich_text(vec![first, Paragraph::default(), last]);
    let mut expected = rich.clone();
    let stale = &mut table.rows[0].cells[1];
    stale.set_rich_text(expected.rich_paragraphs().unwrap().to_vec());
    stale.text = "replacement".into();
    let mut expected_paragraphs = expected.rich_paragraphs().unwrap().to_vec();
    expected_paragraphs[0].runs[1].font_size = Some(139_700.0);
    expected_paragraphs[2].runs[0].font_size = Some(139_700.0);
    expected.set_rich_text(expected_paragraphs);
    deck.slides.push(Slide {
        shapes: vec![Shape::Table(table)],
        ..Slide::default()
    });

    assert!(slides_odp::export_warnings(&deck).is_empty());
    let bytes = save(&deck).unwrap();
    let (loaded, warnings) = slides_odp::load_with_warnings(&bytes).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let Shape::Table(restored) = &loaded.slides[0].shapes[0] else {
        panic!("expected an editable table");
    };
    assert_eq!(restored.rows[0].cells[0], expected);
    assert_eq!(restored.rows[0].cells[0].align, CellAlign::Center);
    assert_eq!(
        restored.rows[0].cells[0].text,
        "  First   part\t&\nline \n\nNext"
    );
    assert_eq!(restored.rows[0].cells[1].text, "replacement");
    let fallback = &restored.rows[0].cells[1].rich_paragraphs().unwrap()[0].runs[0];
    assert_eq!(fallback.text, "replacement");
    assert_eq!(fallback.font_size, Some(139_700.0));
    assert!(!fallback.bold);
    assert!(fallback.link.is_none());
}

#[test]
fn editable_table_export_warns_for_code_and_indentation() {
    let mut deck = Deck::new();
    let mut table = TableShape::default_grid(1, 1, Rect::new(0.0, 0.0, 4_000_000.0, 2_000_000.0));
    let mut paragraph = Paragraph {
        runs: vec![Run::new("Styled")],
        ..Paragraph::default()
    };
    paragraph.runs[0].code = true;
    table.rows[0].cells[0].set_rich_text(vec![paragraph.clone()]);
    deck.slides.push(Slide {
        shapes: vec![Shape::Table(table)],
        ..Slide::default()
    });
    let warnings = slides_odp::export_warnings(&deck);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].message.contains("code styling"));

    let Shape::Table(table) = &mut deck.slides[0].shapes[0] else {
        unreachable!();
    };
    paragraph.runs[0].code = false;
    paragraph.style.indent_level = 1;
    table.rows[0].cells[0].set_rich_text(vec![paragraph]);
    let warnings = slides_odp::export_warnings(&deck);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].message.contains("indentation"));
}

#[test]
fn table_exports_native_paragraph_spacing_tab_stops_and_tab_characters() {
    use slides_core::{ParagraphSpacing, TabAlignment, TabStop};

    let mut deck = Deck::new();
    let mut table = TableShape::default_grid(1, 1, Rect::new(0.0, 0.0, 4_000_000.0, 2_000_000.0));
    let mut run = Run::new("one\ttwo\t123.45");
    run.font_size = Some(228_600.0);
    let mut first = Paragraph {
        runs: vec![run],
        ..Paragraph::default()
    };
    first.style.line_spacing = Some(ParagraphSpacing::Percent(132_375));
    first.style.space_before = Some(ParagraphSpacing::Points(125));
    first.style.space_after = Some(ParagraphSpacing::Points(200));
    first.style.default_tab_size = Some(127_010);
    first.style.tab_stops = Some(vec![
        TabStop {
            position: 127_001,
            alignment: TabAlignment::Left,
        },
        TabStop {
            position: 254_000,
            alignment: TabAlignment::Center,
        },
        TabStop {
            position: 381_000,
            alignment: TabAlignment::Right,
        },
        TabStop {
            position: 508_000,
            alignment: TabAlignment::Decimal,
        },
    ]);
    let mut last = Paragraph::default();
    last.style.line_spacing = Some(ParagraphSpacing::Points(1650));
    last.style.tab_stops = Some(Vec::new());
    let expected = vec![first, last];
    table.rows[0].cells[0].set_rich_text(expected.clone());
    deck.slides.push(Slide {
        shapes: vec![Shape::Table(table)],
        ..Slide::default()
    });
    assert!(slides_odp::export_warnings(&deck).is_empty());

    let bytes = save(&deck).unwrap();
    let xml = read_entry(&bytes, "content.xml");
    for native in [
        r#"fo:line-height="132.375%""#,
        r#"fo:line-height="16.50pt""#,
        r#"fo:margin-top="1.25pt""#,
        r#"fo:margin-bottom="2.00pt""#,
        r#"style:tab-stop-distance="10.00078740pt""#,
        r#"loext:tab-stop-distance="10.00078740pt""#,
        r#"style:type="left" style:position="10.00007874pt""#,
        r#"style:type="center" style:position="20.00000000pt""#,
        r#"style:type="right" style:position="30.00000000pt""#,
        r#"style:type="char" style:position="40.00000000pt" style:char=".""#,
        "<style:tab-stops></style:tab-stops>",
        "one<text:tab/>two<text:tab/>123.45",
    ] {
        assert!(xml.contains(native), "missing {native}");
    }

    let (loaded, warnings) = slides_odp::load_with_warnings(&bytes).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let Shape::Table(table) = &loaded.slides[0].shapes[0] else {
        panic!("expected an editable table");
    };
    let cell = &table.rows[0].cells[0];
    assert_eq!(cell.text, "one\ttwo\t123.45\n");
    assert_eq!(cell.rich_paragraphs(), Some(expected.as_slice()));
}

#[test]
fn table_export_reports_line_relative_margins_and_unsupported_tab_values() {
    use slides_core::{ParagraphSpacing, TabAlignment, TabStop};

    let mut deck = Deck::new();
    let mut table = TableShape::default_grid(1, 1, Rect::new(0.0, 0.0, 4_000_000.0, 2_000_000.0));
    let mut paragraph = Paragraph {
        runs: vec![Run::new("A\tB")],
        ..Paragraph::default()
    };
    paragraph.style.space_before = Some(ParagraphSpacing::Percent(12_500));
    paragraph.style.default_tab_size = Some(0);
    paragraph.style.tab_stops = Some(vec![TabStop {
        position: -127,
        alignment: TabAlignment::Left,
    }]);
    table.rows[0].cells[0].set_rich_text(vec![paragraph]);
    deck.slides.push(Slide {
        shapes: vec![Shape::Table(table)],
        ..Slide::default()
    });

    let warnings = slides_odp::export_warnings(&deck);
    assert_eq!(warnings.len(), 2);
    assert!(warnings
        .iter()
        .any(|warning| warning.message.contains("Line-relative")));
    assert!(warnings
        .iter()
        .any(|warning| warning.message.contains("Out-of-range")));
    let xml = read_entry(&save(&deck).unwrap(), "content.xml");
    assert!(xml.contains(r#"fo:margin-top="1.38pt""#));
    assert!(xml.contains(r#"slides900:space-before="12500:138""#));
    assert!(!xml.contains("tab-stop-distance"));
    assert!(!xml.contains("<style:tab-stop "));
    assert!(xml.contains("A<text:tab/>B"));
}

#[test]
fn default_tab_interval_exports_for_impress_without_inventing_stops_or_line_spacing() {
    let mut deck = Deck::new();
    let mut table = TableShape::default_grid(1, 1, Rect::new(0.0, 0.0, 4_000_000.0, 2_000_000.0));
    let mut paragraph = Paragraph {
        runs: vec![Run::new("A\tB\tC")],
        ..Paragraph::default()
    };
    paragraph.style.default_tab_size = Some(457_200);
    table.rows[0].cells[0].set_rich_text(vec![paragraph.clone()]);
    deck.slides.push(Slide {
        shapes: vec![Shape::Table(table)],
        ..Slide::default()
    });
    let bytes = save(&deck).unwrap();
    let xml = read_entry(&bytes, "content.xml");
    for attr in [
        r#"xmlns:loext="urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0""#,
        r#"style:tab-stop-distance="36.00000000pt""#,
        r#"loext:tab-stop-distance="36.00000000pt""#,
        r#"fo:line-height="normal""#,
        "A<text:tab/>B<text:tab/>C",
    ] {
        assert!(xml.contains(attr), "missing {attr}");
    }
    assert!(!xml.contains("<style:tab-stops"));
    let (loaded, warnings) = slides_odp::load_with_warnings(&bytes).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let Shape::Table(table) = &loaded.slides[0].shapes[0] else {
        panic!("expected an editable table");
    };
    let restored = &table.rows[0].cells[0].rich_paragraphs().unwrap()[0];
    assert_eq!(restored.style, paragraph.style);

    // An unsupported line height must not take a valid interval with it.
    paragraph.style.line_spacing = Some(slides_core::ParagraphSpacing::Percent(0));
    let Shape::Table(table) = &mut deck.slides[0].shapes[0] else {
        unreachable!();
    };
    table.rows[0].cells[0].set_rich_text(vec![paragraph]);
    let xml = read_entry(&save(&deck).unwrap(), "content.xml");
    assert!(xml.contains(r#"fo:line-height="normal""#));
    assert!(xml.contains(r#"loext:tab-stop-distance="36.00000000pt""#));
}
