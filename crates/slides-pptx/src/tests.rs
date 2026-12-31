//! Tests for the PPTX load/save boundary.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};

use slides_core::{
    AddShape, Animation, BuildEffect, BuildStep, Color, DashStyle, Deck, DeleteShape, EditText,
    Fill, GeometricShape, Geometry, InsertImage, InsertSlide, ListStyle, Master, MediaEntry,
    MediaStore, MoveShape, Outline, Paragraph, PassthroughObject, Rect, Run, SetImageAltText,
    SetShapeStyle, Shape, Slide, Style, TextBox, Theme, Transform, Transition, TransitionKind,
};
use zip::write::{FileOptions, ZipWriter};

use crate::ledger::LossLedger;
use crate::package::{ContentTypes, Rel};
use crate::session::Session;
use crate::{load, save};

const P_NS: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const REL_TYPE_MANIFEST: &str = "http://900labs.github.io/900Slides/1.0/relationships/manifest";
const REL_TYPE_IMAGE: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/image";
const CT_MANIFEST: &str = "application/vnd.900labs.900slides.manifest+xml";

fn build_minimal_pptx() -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut buf);
        let options =
            FileOptions::<()>::default().compression_method(zip::CompressionMethod::Deflated);

        writer.start_file("[Content_Types].xml", options).unwrap();
        writer.write_all(content_types_xml().as_bytes()).unwrap();

        writer.start_file("_rels/.rels", options).unwrap();
        writer.write_all(package_rels_xml().as_bytes()).unwrap();

        writer.start_file("ppt/presentation.xml", options).unwrap();
        writer.write_all(presentation_xml().as_bytes()).unwrap();

        writer
            .start_file("ppt/_rels/presentation.xml.rels", options)
            .unwrap();
        writer
            .write_all(presentation_rels_xml().as_bytes())
            .unwrap();

        writer.start_file("ppt/slides/slide1.xml", options).unwrap();
        writer.write_all(slide1_xml().as_bytes()).unwrap();

        writer
            .start_file("ppt/slides/_rels/slide1.xml.rels", options)
            .unwrap();
        writer.write_all(base_slide1_rels_xml().as_bytes()).unwrap();

        writer
            .start_file("ppt/slideLayouts/slideLayout1.xml", options)
            .unwrap();
        writer.write_all(slide_layout_xml().as_bytes()).unwrap();

        writer.start_file("ppt/theme/theme1.xml", options).unwrap();
        writer.write_all(theme_xml().as_bytes()).unwrap();

        writer.start_file("customXml/item1.xml", options).unwrap();
        writer.write_all(manifest_xml().as_bytes()).unwrap();

        writer.finish().unwrap();
    }
    buf.into_inner()
}

fn content_types_xml() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/ppt/presentation.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/>
  <Override PartName="/ppt/slides/slide1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/>
  <Override PartName="/ppt/slideLayouts/slideLayout1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml"/>
  <Override PartName="/ppt/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/>
  <Override PartName="/customXml/item1.xml" ContentType="{CT_MANIFEST}"/>
</Types>"#
    )
}

fn package_rels_xml() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="ppt/presentation.xml"/>
  <Relationship Id="rId2" Type="{REL_TYPE_MANIFEST}" Target="customXml/item1.xml"/>
</Relationships>"#
    )
}

fn presentation_rels_xml() -> String {
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme" Target="theme/theme1.xml"/>
</Relationships>"#
        .to_string()
}

fn presentation_xml() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:presentation xmlns:p="{P_NS}" xmlns:a="{A_NS}" xmlns:r="{R_NS}">
  <p:sldIdLst>
    <p:sldId id="256" r:id="rId1"/>
  </p:sldIdLst>
</p:presentation>"#
    )
}

fn slide1_xml() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld xmlns:p="{P_NS}" xmlns:a="{A_NS}" xmlns:r="{R_NS}">
  <p:cSld>
    <p:spTree>
      <p:nvGrpSpPr>
        <p:cNvPr id="0" name=""/>
        <p:cNvGrpSpPr/>
        <p:nvPr/>
      </p:nvGrpSpPr>
      <p:grpSpPr/>
      <p:sp>
        <p:nvSpPr>
          <p:cNvPr id="2" name="TextBox 1"/>
          <p:cNvSpPr/>
          <p:nvPr/>
        </p:nvSpPr>
        <p:spPr>
          <a:xfrm>
            <a:off x="914400" y="457200"/>
            <a:ext cx="4572000" cy="762000"/>
          </a:xfrm>
        </p:spPr>
        <p:txBody>
          <a:bodyPr/>
          <a:lstStyle/>
          <a:p>
            <a:pPr/>
            <a:r>
              <a:rPr b="1"/>
              <a:t xml:space="preserve">Hello</a:t>
            </a:r>
            <a:r>
              <a:rPr i="1"/>
              <a:t xml:space="preserve"> world</a:t>
            </a:r>
          </a:p>
        </p:txBody>
      </p:sp>
      <p:pic>
        <p:nvPicPr>
          <p:cNvPr id="3" name="Picture 1"/>
          <p:cNvPicPr/>
          <p:nvPr/>
        </p:nvPicPr>
        <p:blipFill/>
        <p:spPr/>
      </p:pic>
    </p:spTree>
  </p:cSld>
</p:sld>"#
    )
}

fn base_slide1_rels_xml() -> String {
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/>
</Relationships>"#
        .to_string()
}

fn slide_layout_xml() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sldLayout xmlns:p="{P_NS}" xmlns:a="{A_NS}" xmlns:r="{R_NS}" type="blank" preserve="1">
  <p:cSld name="Blank"><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/></p:spTree></p:cSld>
</p:sldLayout>"#
    )
}

fn theme_xml() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<a:theme xmlns:a="{A_NS}" name="Office Theme">
  <a:themeElements>
    <a:clrScheme name="Office">
      <a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1>
      <a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1>
      <a:dk2><a:srgbClr val="44546A"/></a:dk2>
      <a:lt2><a:srgbClr val="E7E6E6"/></a:lt2>
      <a:accent1><a:srgbClr val="4472C4"/></a:accent1>
      <a:accent2><a:srgbClr val="ED7D31"/></a:accent2>
    </a:clrScheme>
    <a:fontScheme name="Office">
      <a:majorFont><a:latin typeface="Calibri Light"/></a:majorFont>
      <a:minorFont><a:latin typeface="Calibri"/></a:minorFont>
    </a:fontScheme>
  </a:themeElements>
</a:theme>"#
    )
}

fn manifest_xml() -> String {
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<manifest xmlns="http://900labs.github.io/900Slides/1.0" appVersion="0.1.0" schemaVersion="1" deckId="fixture-deck-id"/>"#
        .to_string()
}

fn inheritance_fixture() -> Vec<u8> {
    let placeholder = |id, kind: &str, index: &str, placement: &str, text: &str| {
        format!(
            r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="Placeholder {id}"/><p:cNvSpPr/><p:nvPr><p:ph type="{kind}" {index}/></p:nvPr></p:nvSpPr>{placement}<p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>{text}</a:t></a:r></a:p></p:txBody></p:sp>"#
        )
    };
    let frame = |x, y, width, height| {
        format!(
            r#"<p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{width}" cy="{height}"/></a:xfrm></p:spPr>"#
        )
    };
    let tree = |parts: &[String]| {
        format!(
            r#"<p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>{}</p:spTree>"#,
            parts.join("")
        )
    };
    let part = |kind: &str, background: &str, shapes: &str, tail: &str| {
        format!(
            r#"<p:{kind} xmlns:p="{P_NS}" xmlns:a="{A_NS}" xmlns:r="{R_NS}"><p:cSld>{background}{shapes}</p:cSld>{tail}</p:{kind}>"#
        )
    };
    let relationships = |entries: &[(&str, &str, &str)]| {
        let rels: String = entries
            .iter()
            .map(|(id, kind, target)| {
                format!(r#"<Relationship Id="{id}" Type="{R_NS}/{kind}" Target="{target}"/>"#)
            })
            .collect();
        format!(
            r#"<Relationships xmlns="{}">{rels}</Relationships>"#,
            crate::package::NS_RELATIONSHIPS
        )
    };
    let master_bg = r#"<p:bg><p:bgRef idx="1001"><a:schemeClr val="bg1"/></p:bgRef></p:bg>"#;
    let layout_bg =
        r#"<p:bg><p:bgPr><a:solidFill><a:srgbClr val="FFFFAA"/></a:solidFill></p:bgPr></p:bg>"#;
    let local_bg =
        r#"<p:bg><p:bgPr><a:solidFill><a:schemeClr val="bg1"/></a:solidFill></p:bgPr></p:bg>"#;
    let gradient_bg = r#"<p:bg><p:bgPr><a:gradFill/></p:bgPr></p:bg>"#;
    let theme = |accent: &str| {
        theme_xml()
            .replace("4472C4", accent)
            .replace(
                "</a:themeElements>",
                r#"<a:fmtScheme><a:bgFillStyleLst><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:bgFillStyleLst></a:fmtScheme></a:themeElements>"#,
            )
    };
    let mut files = vec![
        ("[Content_Types].xml".to_string(), content_types_xml()),
        ("_rels/.rels".to_string(), package_rels_xml()),
        ("customXml/item1.xml".to_string(), manifest_xml()),
        (
            "ppt/presentation.xml".to_string(),
            format!(
                r#"<p:presentation xmlns:p="{P_NS}" xmlns:r="{R_NS}"><p:sldIdLst><p:sldId id="256" r:id="rId1"/><p:sldId id="257" r:id="rId2"/><p:sldId id="258" r:id="rId3"/><p:sldId id="259" r:id="rId4"/><p:sldId id="260" r:id="rId5"/></p:sldIdLst><p:sldSz cx="9144000" cy="6858000"/></p:presentation>"#
            ),
        ),
        (
            "ppt/_rels/presentation.xml.rels".to_string(),
            relationships(&[
                ("rId1", "slide", "slides/slide1.xml"),
                ("rId2", "slide", "slides/slide2.xml"),
                ("rId3", "slide", "slides/slide3.xml"),
                ("rId4", "slide", "slides/slide4.xml"),
                ("rId5", "slide", "slides/slide5.xml"),
            ]),
        ),
        ("ppt/theme/first.xml".to_string(), theme("112233")),
        ("ppt/theme/second.xml".to_string(), theme("445566")),
    ];

    for (name, x, theme_name) in [("first", 12000, "first"), ("second", 42000, "second")] {
        files.push((
            format!("ppt/slideMasters/{name}.xml"),
            part(
                "sldMaster",
                master_bg,
                &tree(&[placeholder(
                    2,
                    "title",
                    "",
                    &frame(x, 100, 80000, 7000),
                    "Master title prompt",
                )]),
                r#"<p:clrMap bg1="accent1"/>"#,
            ),
        ));
        let theme_path = format!("../theme/{theme_name}.xml");
        files.push((
            format!("ppt/slideMasters/_rels/{name}.xml.rels"),
            relationships(&[("rId1", "theme", &theme_path)]),
        ));
    }

    for (name, master, background) in [
        ("first", "first", ""),
        ("second", "second", ""),
        ("third", "first", layout_bg),
    ] {
        files.push((
            format!("ppt/slideLayouts/{name}.xml"),
            part(
                "sldLayout",
                background,
                &tree(&[
                    placeholder(2, "ctrTitle", "", "<p:spPr/>", "Layout title prompt"),
                    placeholder(
                        3,
                        "obj",
                        r#"idx="1""#,
                        &frame(1500, 10000, 26000, 42000),
                        "First layout column prompt",
                    ),
                    placeholder(
                        4,
                        "obj",
                        r#"idx="2""#,
                        &frame(32000, 10000, 26000, 42000),
                        "Second layout column prompt",
                    ),
                ]),
                r#"<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>"#,
            ),
        ));
        let master_path = format!("../slideMasters/{master}.xml");
        files.push((
            format!("ppt/slideLayouts/_rels/{name}.xml.rels"),
            relationships(&[("rId1", "slideMaster", &master_path)]),
        ));
    }

    let shapes = tree(&[
        placeholder(2, "ctrTitle", "", "<p:spPr/>", "Source title"),
        placeholder(3, "obj", r#"idx="2""#, "<p:spPr/>", "Right column"),
        placeholder(
            4,
            "obj",
            r#"idx="1""#,
            r#"<p:spPr><a:xfrm><a:off x="1600" y="13000"/></a:xfrm></p:spPr>"#,
            "Partial override",
        ),
    ]);
    for (number, layout, background, tail) in [
        (1, "first", "", ""),
        (2, "second", "", ""),
        (3, "third", "", ""),
        (
            4,
            "third",
            local_bg,
            r#"<p:clrMapOvr><a:overrideClrMapping bg1="accent2"/></p:clrMapOvr>"#,
        ),
        (5, "third", gradient_bg, ""),
    ] {
        files.push((
            format!("ppt/slides/slide{number}.xml"),
            part("sld", background, &shapes, tail),
        ));
        let layout_path = format!("../slideLayouts/{layout}.xml");
        files.push((
            format!("ppt/slides/_rels/slide{number}.xml.rels"),
            relationships(&[("rId1", "slideLayout", &layout_path)]),
        ));
    }
    let mut writer = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, content) in files {
        writer
            .start_file(name, FileOptions::<()>::default())
            .unwrap();
        writer.write_all(content.as_bytes()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn placeholder_at(slide: &Slide, index: usize) -> &TextBox {
    let Shape::TextBox(text) = &slide.shapes[index] else {
        panic!("expected an editable text placeholder at index {index}");
    };
    text
}

#[test]
fn pptx_inherits_placeholder_frames_and_opaque_backgrounds_from_each_layout_chain() {
    let session = load(&inheritance_fixture()).unwrap();
    let deck = session.deck();
    assert_eq!(
        deck.slide_size,
        Some(slides_core::SlideSize::standard_4_3())
    );
    assert_eq!(
        deck.slides
            .iter()
            .map(|slide| slide.background)
            .collect::<Vec<_>>(),
        [
            Some(Color::rgb(0x11, 0x22, 0x33)),
            Some(Color::rgb(0x44, 0x55, 0x66)),
            Some(Color::rgb(0xff, 0xff, 0xaa)),
            Some(Color::rgb(0xed, 0x7d, 0x31)),
            Some(Color::white()),
        ]
    );
    assert!(session
        .loss_ledger()
        .warnings()
        .iter()
        .any(|warning| warning.message.contains("unsupported slide background")));
    assert_eq!(
        placeholder_at(&deck.slides[0], 0).frame,
        Rect::new(12000.0, 100.0, 80000.0, 7000.0)
    );
    assert_eq!(
        placeholder_at(&deck.slides[1], 0).frame,
        Rect::new(42000.0, 100.0, 80000.0, 7000.0)
    );
    assert_eq!(
        placeholder_at(&deck.slides[0], 1).frame,
        Rect::new(32000.0, 10000.0, 26000.0, 42000.0)
    );
    assert_eq!(
        placeholder_at(&deck.slides[0], 2).frame,
        Rect::new(1600.0, 13000.0, 26000.0, 42000.0)
    );
}

#[test]
fn editing_moving_and_removing_a_sibling_keeps_native_placeholder_inheritance() {
    let original = inheritance_fixture();
    let mut session = load(&original).unwrap();
    let slide_id = session.deck().slides[0].id.clone();
    let original_title_frame = placeholder_at(&session.deck().slides[0], 0).frame;
    session
        .execute(Box::new(EditText::new(
            &slide_id,
            0,
            0,
            vec![Run::new("Updated title")],
        )))
        .unwrap();
    let moved_frame = Rect::new(33000.0, 11000.0, 28000.0, 43000.0);
    session
        .execute(Box::new(MoveShape::new(
            &slide_id,
            1,
            Transform {
                frame: moved_frame,
                rotation: 0.0,
            },
        )))
        .unwrap();
    session
        .execute(Box::new(DeleteShape::new(&slide_id, 2)))
        .unwrap();
    let saved = save(&session).unwrap();
    for path in [
        "ppt/slides/_rels/slide1.xml.rels",
        "ppt/slideLayouts/first.xml",
        "ppt/slideLayouts/_rels/first.xml.rels",
        "ppt/slideMasters/first.xml",
        "ppt/slideMasters/_rels/first.xml.rels",
        "ppt/theme/first.xml",
    ] {
        assert_eq!(
            entry_bytes(&original, path),
            entry_bytes(&saved, path),
            "{path}"
        );
    }
    let saved_xml = String::from_utf8(entry_bytes(&saved, "ppt/slides/slide1.xml")).unwrap();
    assert_eq!(saved_xml.matches("<p:ph").count(), 2);
    let title_xml = saved_xml.split("</p:sp>").next().unwrap();
    assert!(title_xml.contains("type=\"ctrTitle\""));
    assert!(!title_xml.contains("<a:xfrm"));
    let reopened = load(&saved).unwrap();
    let slide = &reopened.deck().slides[0];
    assert_eq!(slide.shapes.len(), 2);
    assert_eq!(placeholder_at(slide, 0).frame, original_title_frame);
    assert_eq!(
        placeholder_at(slide, 0).paragraphs[0].runs[0].text,
        "Updated title"
    );
    assert_eq!(placeholder_at(slide, 1).frame, moved_frame);
    assert!(saved_xml.contains("x=\"33000\" y=\"11000\""));
}

#[test]
fn native_slide_size_edits_preserve_slide_parts_and_reopen() {
    let original = inheritance_fixture();
    let mut session = load(&original).unwrap();
    let new_size = slides_core::SlideSize::widescreen_16_10();
    session
        .execute(Box::new(slides_core::SetSlideSize::new(Some(
            new_size.clone(),
        ))))
        .unwrap();
    let bytes = save(&session).unwrap();
    assert_eq!(
        entry_bytes(&original, "ppt/slides/slide1.xml"),
        entry_bytes(&bytes, "ppt/slides/slide1.xml")
    );
    assert_eq!(
        entry_bytes(&original, "ppt/_rels/presentation.xml.rels"),
        entry_bytes(&bytes, "ppt/_rels/presentation.xml.rels")
    );
    assert_eq!(load(&bytes).unwrap().deck().slide_size, Some(new_size));

    session.commit_save(bytes).unwrap();
    session
        .execute(Box::new(slides_core::SetSlideSize::new(None)))
        .unwrap();
    assert_eq!(
        load(&save(&session).unwrap()).unwrap().deck().slide_size,
        Some(slides_core::SlideSize::widescreen_16_9())
    );

    let mut session = load(&build_minimal_pptx()).unwrap();
    let size = slides_core::SlideSize::standard_4_3();
    session
        .execute(Box::new(slides_core::SetSlideSize::new(Some(size.clone()))))
        .unwrap();
    assert_eq!(
        load(&save(&session).unwrap()).unwrap().deck().slide_size,
        Some(size)
    );
}

#[test]
fn converted_deck_backgrounds_are_native_and_reopen() {
    let mut deck = Deck::new();
    let base = Color::rgb(221, 236, 244);
    deck.theme.background = base;
    deck.slides.push(Slide {
        id: "inherited-source-color".into(),
        ..Slide::default()
    });
    deck.slides.push(Slide {
        id: "source-slide-color".into(),
        background: Some(Color::white()),
        ..Slide::default()
    });
    let session = Session::from_converted_deck(deck, LossLedger::new()).unwrap();
    let bytes = save(&session).unwrap();
    let first = String::from_utf8(entry_bytes(&bytes, "ppt/slides/slide1.xml")).unwrap();
    let second = String::from_utf8(entry_bytes(&bytes, "ppt/slides/slide2.xml")).unwrap();
    assert!(first.contains(r#"<a:srgbClr val="DDECF4"/>"#));
    assert!(second.contains(r#"<a:srgbClr val="FFFFFF"/>"#));
    let reopened = load(&bytes).unwrap();
    assert_eq!(reopened.deck().slides[0].background, Some(base));
    assert_eq!(reopened.deck().slides[1].background, Some(Color::white()));
    assert!(reopened
        .deck()
        .slides
        .iter()
        .all(|slide| slide.shapes.is_empty()));
}

fn zip_entries(bytes: &[u8]) -> HashSet<String> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut set = HashSet::new();
    for i in 0..archive.len() {
        set.insert(archive.by_index(i).unwrap().name().to_string());
    }
    set
}

fn entry_bytes(bytes: &[u8], name: &str) -> Vec<u8> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut file = archive.by_name(name).unwrap();
    let mut out = Vec::new();
    std::io::copy(&mut file, &mut out).unwrap();
    out
}

#[test]
fn round_trip_preserves_untouched_parts() {
    let original = build_minimal_pptx();
    let session = load(&original).expect("load should succeed");
    let saved = save(&session).expect("save should succeed");

    let original_entries = zip_entries(&original);
    let saved_entries = zip_entries(&saved);
    assert_eq!(original_entries, saved_entries);

    for name in original_entries {
        if name == "[Content_Types].xml" || name == "customXml/item1.xml" {
            continue;
        }
        assert_eq!(
            entry_bytes(&original, &name),
            entry_bytes(&saved, &name),
            "{name} should be byte-identical"
        );
    }
}

#[test]
fn edit_changes_only_target_slide() {
    let original = build_minimal_pptx();
    let mut session = load(&original).expect("load should succeed");

    let slide_id = "ppt/slides/slide1.xml".to_string();
    session
        .execute(Box::new(EditText::new(
            slide_id.clone(),
            0,
            0,
            vec![Run::new("Goodbye").bold()],
        )))
        .expect("edit should apply");

    let saved = save(&session).expect("save should succeed");

    for name in zip_entries(&original) {
        if name == "[Content_Types].xml"
            || name == "customXml/item1.xml"
            || name == "ppt/slides/slide1.xml"
        {
            continue;
        }
        assert_eq!(
            entry_bytes(&original, &name),
            entry_bytes(&saved, &name),
            "{name} should be byte-identical"
        );
    }

    let original_slide =
        String::from_utf8(entry_bytes(&original, "ppt/slides/slide1.xml")).unwrap();
    let saved_slide = String::from_utf8(entry_bytes(&saved, "ppt/slides/slide1.xml")).unwrap();
    assert!(
        saved_slide.contains("Goodbye"),
        "edited slide should contain the new text"
    );
    assert_ne!(
        original_slide, saved_slide,
        "edited slide should have changed"
    );
}

const WAVE_32_ACCESSIBILITY: &[u8] =
    include_bytes!("../../slides-fixtures/fixtures/wave-32-accessibility.pptx");
const NOTES_MASTER_RELS: &str = "ppt/notesMasters/_rels/notesMaster1.xml.rels";
const WAVE_32_THEME: &str = "ppt/theme/theme1.xml";

#[test]
fn wave_32_clean_native_save_splits_shared_notes_theme_once() {
    let source = WAVE_32_ACCESSIBILITY;
    let mut session = load(source).unwrap();
    assert!(session.dirty_slides().is_empty());
    let saved = save(&session).unwrap();
    let theme_copy = "ppt/theme/theme2.xml";
    assert_eq!(
        entry_bytes(&saved, theme_copy),
        entry_bytes(source, WAVE_32_THEME)
    );
    let source_rels = String::from_utf8(entry_bytes(source, NOTES_MASTER_RELS)).unwrap();
    let expected_rels = source_rels.replace("../theme/theme1.xml", "../theme/theme2.xml");
    assert_eq!(
        entry_bytes(&saved, NOTES_MASTER_RELS),
        expected_rels.as_bytes()
    );
    let source_names = zip_entries(source);
    for name in &source_names {
        if matches!(
            name.as_str(),
            "[Content_Types].xml" | "_rels/.rels" | NOTES_MASTER_RELS
        ) {
            continue;
        }
        assert_eq!(
            entry_bytes(&saved, name),
            entry_bytes(source, name),
            "{name}"
        );
    }
    let saved_names = zip_entries(&saved);
    assert_eq!(
        saved_names.difference(&source_names).count(),
        2,
        "only the copied theme and the usual 900Slides manifest are added",
    );
    let types = String::from_utf8(entry_bytes(&saved, "[Content_Types].xml")).unwrap();
    assert_eq!(
        crate::package::parse_content_types(&types)
            .unwrap()
            .content_type_for(theme_copy),
        Some("application/vnd.openxmlformats-officedocument.theme+xml"),
    );

    let reopened = load(&saved).unwrap();
    assert_eq!(reopened.deck().slides, session.deck().slides);
    assert_eq!(reopened.deck().theme, session.deck().theme);
    session.commit_save(saved.clone()).unwrap();
    let saved_again = save(&session).unwrap();
    assert_eq!(zip_entries(&saved_again), saved_names);
    for name in saved_names {
        assert_eq!(
            entry_bytes(&saved_again, &name),
            entry_bytes(&saved, &name),
            "{name}"
        );
    }
}

#[test]
fn wave_32_first_save_keeps_an_edited_note_when_splitting_the_theme() {
    let source = WAVE_32_ACCESSIBILITY;
    let mut session = load(source).unwrap();
    let id = session.deck().slides[0].id.clone();
    let paragraphs = vec![Paragraph {
        runs: vec![Run::new("Wave 34 edited presenter note").bold()],
        ..Default::default()
    }];
    session
        .execute(Box::new(slides_core::SetRichNotes::new(
            id,
            Some(paragraphs.clone()),
        )))
        .unwrap();
    let saved = save(&session).unwrap();
    let reopened = load(&saved).unwrap();
    assert_eq!(reopened.deck().slides[0].rich_notes, Some(paragraphs));
    assert_eq!(
        entry_bytes(&saved, "ppt/theme/theme2.xml"),
        entry_bytes(source, WAVE_32_THEME),
    );
    for path in [
        "ppt/slides/slide1.xml",
        "ppt/notesSlides/notesSlide49.xml",
        "ppt/charts/chart1.xml",
    ] {
        assert_eq!(
            entry_bytes(&saved, path),
            entry_bytes(source, path),
            "{path}"
        );
    }
}

fn wave_32_with_parts(replacements: &[(&str, Option<&[u8]>)]) -> Vec<u8> {
    let mut source = zip::ZipArchive::new(std::io::Cursor::new(WAVE_32_ACCESSIBILITY)).unwrap();
    let mut writer = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for index in 0..source.len() {
        let part = source.by_index(index).unwrap();
        if !replacements.iter().any(|(name, _)| *name == part.name()) {
            writer.raw_copy_file(part).unwrap();
        }
    }
    for (name, bytes) in replacements {
        if let Some(bytes) = bytes {
            writer
                .start_file(*name, FileOptions::<()>::default())
                .unwrap();
            writer.write_all(bytes).unwrap();
        }
    }
    writer.finish().unwrap().into_inner()
}

#[test]
fn shared_notes_theme_resolves_aliases_and_preserves_dependency_sidecar() {
    let source_rels =
        String::from_utf8(entry_bytes(WAVE_32_ACCESSIBILITY, NOTES_MASTER_RELS)).unwrap();
    let alias = "/ppt/theme/../theme/./theme1.xml";
    let notes_rels = source_rels.replace("../theme/theme1.xml", alias);
    let theme_rels = br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rImage" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/image1.png"/></Relationships>"#;
    let source = wave_32_with_parts(&[
        (NOTES_MASTER_RELS, Some(notes_rels.as_bytes())),
        ("ppt/theme/_rels/theme1.xml.rels", Some(theme_rels)),
        ("ppt/theme/Theme2.xml", Some(b"preserve this existing part")),
        (
            "ppt/theme/_rels/theme3.xml.rels",
            Some(b"preserve this existing sidecar"),
        ),
    ]);
    let saved = save(&load(&source).unwrap()).unwrap();
    assert_eq!(
        entry_bytes(&saved, NOTES_MASTER_RELS),
        notes_rels.replace(alias, "../theme/theme4.xml").as_bytes()
    );
    assert_eq!(
        entry_bytes(&saved, "ppt/theme/theme4.xml"),
        entry_bytes(&source, WAVE_32_THEME)
    );
    assert_eq!(
        entry_bytes(&saved, "ppt/theme/_rels/theme4.xml.rels"),
        theme_rels
    );
    for name in [
        "ppt/theme/_rels/theme1.xml.rels",
        "ppt/theme/Theme2.xml",
        "ppt/theme/_rels/theme3.xml.rels",
        "ppt/media/image1.png",
    ] {
        assert_eq!(
            entry_bytes(&saved, name),
            entry_bytes(&source, name),
            "{name}"
        );
    }
}

#[test]
fn native_save_leaves_independent_missing_external_and_malformed_notes_theme_relationships() {
    let source_rels =
        String::from_utf8(entry_bytes(WAVE_32_ACCESSIBILITY, NOTES_MASTER_RELS)).unwrap();
    let external = source_rels.replace("Target=", "TargetMode=\"External\" Target=");
    let missing = source_rels.replace("../theme/theme1.xml", "../theme/missing.xml");
    let malformed = source_rels.replace("Target=", "Incorrect=");
    let independent = source_rels.replace("../theme/theme1.xml", "../theme/independent.xml");
    let theme = entry_bytes(WAVE_32_ACCESSIBILITY, WAVE_32_THEME);
    for notes_rels in [
        None,
        Some(external),
        Some(missing),
        Some(malformed),
        Some(independent),
    ] {
        let source = wave_32_with_parts(&[
            (NOTES_MASTER_RELS, notes_rels.as_deref().map(str::as_bytes)),
            ("ppt/theme/independent.xml", Some(&theme)),
        ]);
        let saved = save(&load(&source).unwrap()).unwrap();
        let original_names = zip_entries(&source);
        assert_eq!(zip_entries(&saved).difference(&original_names).count(), 1);
        if let Some(rels) = notes_rels {
            assert_eq!(entry_bytes(&saved, NOTES_MASTER_RELS), rels.as_bytes());
        } else {
            assert!(!zip_entries(&saved).contains(NOTES_MASTER_RELS));
        }
    }
}

#[test]
fn load_extracts_text_box_and_passthrough() {
    let original = build_minimal_pptx();
    let session = load(&original).expect("load should succeed");

    assert_eq!(session.deck().slides.len(), 1);
    let slide = &session.deck().slides[0];
    assert_eq!(slide.id, "ppt/slides/slide1.xml");
    assert_eq!(slide.shapes.len(), 2);

    match &slide.shapes[0] {
        Shape::TextBox(text_box) => {
            assert_eq!(text_box.paragraphs.len(), 1);
            assert_eq!(text_box.paragraphs[0].runs.len(), 2);
            assert!(text_box.paragraphs[0].runs[0].bold);
            assert!(!text_box.paragraphs[0].runs[0].italic);
            assert_eq!(text_box.paragraphs[0].runs[0].text, "Hello");
            assert!(text_box.paragraphs[0].runs[1].italic);
        }
        _ => panic!("first shape should be a text box"),
    }

    match &slide.shapes[1] {
        Shape::Passthrough(obj) => {
            assert_eq!(obj.label, "pic");
            assert!(!obj.raw_bytes.is_empty());
        }
        _ => panic!("second shape should be passthrough"),
    }
}

#[test]
fn load_extracts_theme() {
    let original = build_minimal_pptx();
    let session = load(&original).expect("load should succeed");

    assert_eq!(session.deck().theme.background, slides_core::Color::white());
    assert_eq!(
        session.deck().theme.accent_color,
        slides_core::Color::rgb(68, 114, 196)
    );
    assert_eq!(session.deck().theme.heading_font, "Calibri Light");
    assert_eq!(session.deck().theme.body_font, "Calibri");
}

#[test]
fn loss_ledger_records_passthrough_warning() {
    let original = build_minimal_pptx();
    let session = load(&original).expect("load should succeed");

    assert!(!session.loss_ledger().is_empty());
    let warnings = session.loss_ledger().warnings();
    assert!(warnings
        .iter()
        .any(|w| w.slide_id == "ppt/slides/slide1.xml"
            && w.message.contains("pic")
            && w.message.contains("opaque")));
}

#[test]
fn deck_round_trip_serialization() {
    let mut deck = Deck::new();
    deck.slides.push(slides_core::Slide {
        background: None,
        id: "slide-1".to_string(),
        notes: "note".to_string(),
        shapes: vec![Shape::TextBox(TextBox {
            id: String::new(),
            frame: Rect::new(0.0, 0.0, 100.0, 100.0),
            paragraphs: vec![Paragraph {
                runs: vec![Run::new("test").bold().italic().underline()],
                list_style: ListStyle::Unordered,
                ..Default::default()
            }],
        })],
        animation: None,
        transition: None,
        rich_notes: None,
        layout_ref: None,
        reduce_motion: None,
        rehearsed_duration_ms: None,
    });

    let json = serde_json::to_string(&deck).expect("serialize");
    let restored: Deck = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(deck, restored);
}

fn build_pptx_with_notes() -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut buf);
        let options =
            FileOptions::<()>::default().compression_method(zip::CompressionMethod::Deflated);

        writer.start_file("[Content_Types].xml", options).unwrap();
        writer
            .write_all(content_types_with_notes_xml().as_bytes())
            .unwrap();

        writer.start_file("_rels/.rels", options).unwrap();
        writer.write_all(package_rels_xml().as_bytes()).unwrap();

        writer.start_file("ppt/presentation.xml", options).unwrap();
        writer.write_all(presentation_xml().as_bytes()).unwrap();

        writer
            .start_file("ppt/_rels/presentation.xml.rels", options)
            .unwrap();
        writer
            .write_all(presentation_rels_xml().as_bytes())
            .unwrap();

        writer
            .start_file("ppt/slides/_rels/slide1.xml.rels", options)
            .unwrap();
        writer.write_all(slide1_rels_xml().as_bytes()).unwrap();

        writer.start_file("ppt/slides/slide1.xml", options).unwrap();
        writer.write_all(slide1_xml().as_bytes()).unwrap();

        writer
            .start_file("ppt/notesSlides/notesSlide1.xml", options)
            .unwrap();
        writer.write_all(notes_slide1_xml().as_bytes()).unwrap();

        writer.start_file("ppt/theme/theme1.xml", options).unwrap();
        writer.write_all(theme_xml().as_bytes()).unwrap();

        writer.start_file("customXml/item1.xml", options).unwrap();
        writer.write_all(manifest_xml().as_bytes()).unwrap();

        writer.finish().unwrap();
    }
    buf.into_inner()
}

fn content_types_with_notes_xml() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/ppt/presentation.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/>
  <Override PartName="/ppt/slides/slide1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/>
  <Override PartName="/ppt/notesSlides/notesSlide1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.notesSlide+xml"/>
  <Override PartName="/ppt/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/>
  <Override PartName="/customXml/item1.xml" ContentType="{CT_MANIFEST}"/>
</Types>"#
    )
}

fn slide1_rels_xml() -> String {
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesSlide" Target="../notesSlides/notesSlide1.xml"/>
</Relationships>"#
        .to_string()
}

fn notes_slide1_xml() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:notes xmlns:p="{P_NS}" xmlns:a="{A_NS}" xmlns:r="{R_NS}">
  <p:cSld>
    <p:spTree>
      <p:nvGrpSpPr>
        <p:cNvPr id="0" name=""/>
        <p:cNvGrpSpPr/>
        <p:nvPr/>
      </p:nvGrpSpPr>
      <p:grpSpPr/>
      <p:sp>
        <p:nvSpPr>
          <p:cNvPr id="2" name="Slide Image Placeholder 1"/>
          <p:cNvSpPr/>
          <p:nvPr/>
        </p:nvSpPr>
        <p:spPr/>
      </p:sp>
      <p:sp>
        <p:nvSpPr>
          <p:cNvPr id="3" name="Notes Placeholder 2"/>
          <p:cNvSpPr/>
          <p:nvPr><p:ph type="body" idx="1"/></p:nvPr>
        </p:nvSpPr>
        <p:spPr/>
        <p:txBody>
          <a:bodyPr/>
          <a:lstStyle/>
          <a:p>
            <a:r>
              <a:rPr/>
              <a:t>First note</a:t>
            </a:r>
          </a:p>
          <a:p>
            <a:r>
              <a:rPr/>
              <a:t>Second note</a:t>
            </a:r>
          </a:p>
        </p:txBody>
      </p:sp>
      <p:sp><p:nvSpPr><p:cNvPr id="4" name="Footer"/>
        <p:cNvSpPr/><p:nvPr><p:ph type="ftr" idx="2"/></p:nvPr></p:nvSpPr>
        <p:spPr/><p:txBody><a:bodyPr/><a:p><a:r><a:t>Unrelated footer</a:t></a:r></a:p></p:txBody>
      </p:sp>
    </p:spTree>
  </p:cSld>
</p:notes>"#
    )
}

#[test]
fn load_extracts_notes() {
    let original = build_pptx_with_notes();
    let session = load(&original).expect("load should succeed");

    assert_eq!(session.deck().slides.len(), 1);
    assert_eq!(session.deck().slides[0].notes, "First note\nSecond note");
}

#[test]
fn rich_notes_round_trip_in_native_notes_without_rewriting_the_slide() {
    let source = build_pptx_with_notes();
    let mut session = load(&source).unwrap();
    let slide_id = session.deck().slides[0].id.clone();
    let notes_path = "ppt/notesSlides/notesSlide1.xml";
    let blank_save = save(&session).unwrap();
    assert_eq!(
        entry_bytes(&blank_save, notes_path),
        entry_bytes(&source, notes_path)
    );

    let mut styled = Run::new("Wave 27 <marker> & notes").bold();
    styled.italic = true;
    styled.underline = true;
    styled.strikethrough = true;
    let paragraphs = vec![
        Paragraph {
            runs: vec![Run::new("First note")],
            ..Default::default()
        },
        Paragraph {
            runs: vec![styled],
            list_style: ListStyle::Unordered,
            ..Default::default()
        },
    ];
    session
        .execute(Box::new(slides_core::SetRichNotes::new(
            &slide_id,
            Some(paragraphs.clone()),
        )))
        .unwrap();
    let saved = save(&session).unwrap();

    let notes = String::from_utf8(entry_bytes(&saved, notes_path)).unwrap();
    assert!(notes.contains("<a:rPr b=\"1\" i=\"1\" u=\"sng\" strike=\"sngStrike\"/>"));
    assert!(notes.contains("Wave 27 &lt;marker&gt; &amp; notes"));
    let source_notes = notes_slide1_xml();
    let footer = source_notes.split_once("name=\"Footer\"").unwrap().1;
    assert!(notes.ends_with(footer));
    for part in [
        "ppt/slides/slide1.xml",
        "ppt/slides/_rels/slide1.xml.rels",
        "ppt/presentation.xml",
        "ppt/theme/theme1.xml",
    ] {
        assert_eq!(
            entry_bytes(&saved, part),
            entry_bytes(&source, part),
            "{part}"
        );
    }
    let reloaded = load(&saved).unwrap();
    let slide = &reloaded.deck().slides[0];
    assert_eq!(slide.rich_notes.as_ref(), Some(&paragraphs));
    assert_eq!(
        slide.speaker_notes_text(),
        "First note\nWave 27 <marker> & notes"
    );

    session.commit_save(saved).unwrap();
    session
        .execute(Box::new(slides_core::SetRichNotes::new(&slide_id, None)))
        .unwrap();
    let plain = load(&save(&session).unwrap()).unwrap();
    assert!(plain.deck().slides[0].rich_notes.is_none());
    assert_eq!(
        plain.deck().slides[0].notes,
        "First note\nWave 27 <marker> & notes"
    );
    assert!(session.undo());
    assert_eq!(
        session.deck().slides[0].rich_notes.as_ref(),
        Some(&paragraphs)
    );
}

#[test]
fn newly_inserted_slide_notes_get_native_parts_and_reopen_in_rich_mode() {
    let blank = crate::create_blank_pptx();
    let mut session = load(&blank).unwrap();
    let slide = Slide {
        id: "new-slide-with-notes".into(),
        ..Default::default()
    };
    session
        .execute(Box::new(InsertSlide::new(1, slide)))
        .unwrap();
    let notes = vec![Paragraph {
        runs: vec![Run::new("New slide marker")],
        ..Default::default()
    }];
    session
        .execute(Box::new(slides_core::SetRichNotes::new(
            "new-slide-with-notes",
            Some(notes.clone()),
        )))
        .unwrap();
    let saved = save(&session).unwrap();

    let master_path = "ppt/notesMasters/notesMaster1.xml";
    let mut archive = crate::load::open_and_validate(&saved).unwrap();
    let read =
        |archive: &mut _, path: &str| crate::load::read_entry_to_string(archive, path).unwrap();
    assert!(read(&mut archive, master_path).contains("<p:notesMaster "));
    let master_rels = read(&mut archive, "ppt/notesMasters/_rels/notesMaster1.xml.rels");
    assert!(master_rels.contains("../theme/theme2.xml"));
    assert_eq!(
        read(&mut archive, "ppt/theme/theme2.xml"),
        read(&mut archive, "ppt/theme/theme1.xml")
    );
    assert!(read(&mut archive, "ppt/presentation.xml").contains("<p:notesMasterId "));
    let slide_rels = read(&mut archive, "ppt/slides/_rels/slide2.xml.rels");
    assert!(slide_rels.contains("../notesSlides/notesSlide1.xml"));
    assert!(slide_rels.contains("../slideLayouts/slideLayout1.xml"));
    let notes_rels = read(&mut archive, "ppt/notesSlides/_rels/notesSlide1.xml.rels");
    assert!(notes_rels.contains("../notesMasters/notesMaster1.xml"));
    assert!(notes_rels.contains("../slides/slide2.xml"));
    let content_types = read(&mut archive, "[Content_Types].xml");
    assert!(content_types.contains("presentationml.notesSlide+xml"));
    assert!(content_types.contains("presentationml.notesMaster+xml"));
    assert!(content_types.contains("/ppt/theme/theme2.xml"));
    assert!(read(&mut archive, "ppt/notesSlides/notesSlide1.xml")
        .contains("<a:t xml:space=\"preserve\">New slide marker</a:t>"));

    let reloaded = load(&saved).unwrap();
    assert!(reloaded.deck().slides[0].rich_notes.is_none());
    assert_eq!(reloaded.deck().slides[1].rich_notes.as_ref(), Some(&notes));
    assert_eq!(reloaded.deck().slides[1].notes, "New slide marker");
    session.commit_save(saved).unwrap();
    assert!(session.undo());
    let reloaded = load(&save(&session).unwrap()).unwrap();
    assert_eq!(reloaded.deck().slides[1].speaker_notes_text(), "");
    assert!(reloaded.deck().slides[1].rich_notes.is_none());
}

#[test]
fn save_preserves_non_text_xml() {
    let original = build_minimal_pptx();
    let mut session = load(&original).expect("load should succeed");

    let slide_id = "ppt/slides/slide1.xml".to_string();
    session
        .execute(Box::new(EditText::new(
            slide_id.clone(),
            0,
            0,
            vec![Run::new("Goodbye").bold()],
        )))
        .expect("edit should apply");

    let saved = save(&session).expect("save should succeed");
    let saved_slide = String::from_utf8(entry_bytes(&saved, "ppt/slides/slide1.xml")).unwrap();

    assert!(
        saved_slide.contains("Goodbye"),
        "edited slide should contain new text"
    );
    assert!(
        saved_slide.contains("<p:pic>"),
        "non-text shape should survive the save"
    );
}

#[test]
fn save_clears_dirty_and_updates_original_bytes() {
    let original = build_minimal_pptx();
    let mut session = load(&original).expect("load should succeed");

    let slide_id = "ppt/slides/slide1.xml".to_string();
    session
        .execute(Box::new(EditText::new(
            slide_id.clone(),
            0,
            0,
            vec![Run::new("First edit")],
        )))
        .expect("edit should apply");
    assert!(!session.dirty_slides().is_empty());

    let first_save = save(&session).expect("first save should succeed");
    session
        .commit_save(first_save.clone())
        .expect("commit should refresh metadata");
    assert!(session.dirty_slides().is_empty());

    session
        .execute(Box::new(EditText::new(
            slide_id.clone(),
            0,
            0,
            vec![Run::new("Second edit")],
        )))
        .expect("second edit should apply");

    let second_save = save(&session).expect("second save should succeed");
    let second_slide =
        String::from_utf8(entry_bytes(&second_save, "ppt/slides/slide1.xml")).unwrap();
    eprintln!("second_slide={second_slide}");
    assert!(
        second_slide.contains("Second edit"),
        "second edit should appear in the saved slide"
    );
    assert!(
        !second_slide.contains("First edit"),
        "first edit should be replaced by the second edit"
    );
}

#[test]
fn inserted_slide_saves_reopens_in_order_and_remains_editable() {
    let original = build_minimal_pptx();
    let mut session = load(&original).expect("load should succeed");
    let inserted_id = "inserted-slide".to_string();

    session
        .execute(Box::new(InsertSlide::new(
            1,
            Slide {
                id: inserted_id.clone(),
                ..Default::default()
            },
        )))
        .expect("slide insertion should apply");
    assert_eq!(session.deck().slides.len(), 2);
    assert!(session.undo(), "slide insertion should be undoable");
    assert_eq!(session.deck().slides.len(), 1);
    assert!(session.redo(), "slide insertion should be redoable");

    session
        .execute(Box::new(AddShape::new(
            inserted_id.clone(),
            Shape::TextBox(TextBox {
                id: "inserted-text".to_string(),
                frame: Rect::new(914_400.0, 457_200.0, 3_657_600.0, 762_000.0),
                paragraphs: vec![Paragraph {
                    runs: vec![Run::new("Created on the inserted slide").bold()],
                    ..Default::default()
                }],
            }),
        )))
        .expect("text on inserted slide should apply");

    let saved = save(&session).expect("save should emit inserted slide");
    let entries = zip_entries(&saved);
    assert!(entries.contains("ppt/slides/slide2.xml"));
    let content_types = String::from_utf8(entry_bytes(&saved, "[Content_Types].xml")).unwrap();
    assert!(content_types.contains("/ppt/slides/slide2.xml"));
    let presentation = String::from_utf8(entry_bytes(&saved, "ppt/presentation.xml")).unwrap();
    assert_eq!(presentation.matches("<p:sldId ").count(), 2);
    let presentation_rels =
        String::from_utf8(entry_bytes(&saved, "ppt/_rels/presentation.xml.rels")).unwrap();
    assert!(presentation_rels.contains("Target=\"slides/slide2.xml\""));
    let new_slide_rels =
        String::from_utf8(entry_bytes(&saved, "ppt/slides/_rels/slide2.xml.rels")).unwrap();
    assert!(new_slide_rels.contains("relationships/slideLayout"));
    assert!(new_slide_rels.contains("Target=\"../slideLayouts/slideLayout1.xml\""));

    let reopened = load(&saved).expect("saved deck should reopen");
    assert_eq!(reopened.deck().slides.len(), 2);
    assert_eq!(reopened.deck().slides[0].id, "ppt/slides/slide1.xml");
    assert_eq!(reopened.deck().slides[1].id, "ppt/slides/slide2.xml");
    let Shape::TextBox(text_box) = &reopened.deck().slides[1].shapes[0] else {
        panic!("inserted slide text box should reopen as editable text");
    };
    assert_eq!(
        text_box.paragraphs[0].runs[0].text,
        "Created on the inserted slide"
    );
    assert!(text_box.paragraphs[0].runs[0].bold);

    // Saving a recovery snapshot does not commit the session. A normal save
    // does; prove that the resulting new path is retained for later edits.
    session
        .commit_save(saved)
        .expect("commit should refresh inserted slide metadata");
    session
        .execute(Box::new(AddShape::new(
            inserted_id,
            Shape::TextBox(TextBox {
                id: "second-inserted-text".to_string(),
                frame: Rect::new(914_400.0, 1_371_600.0, 3_657_600.0, 762_000.0),
                paragraphs: vec![Paragraph {
                    runs: vec![Run::new("Persists after commit")],
                    ..Default::default()
                }],
            }),
        )))
        .expect("post-save edit should apply");
    let saved_again = save(&session).expect("post-save edit should persist");
    let reopened_again = load(&saved_again).expect("second save should reopen");
    assert_eq!(reopened_again.deck().slides[1].shapes.len(), 2);
    let Shape::TextBox(text_box) = &reopened_again.deck().slides[1].shapes[1] else {
        panic!("post-save text box should reopen as editable text");
    };
    assert_eq!(text_box.paragraphs[0].runs[0].text, "Persists after commit");
}

#[test]
fn slide_duplication_preserves_native_parts_and_isolates_edits() {
    let mut seed = load(&build_minimal_pptx()).unwrap();
    let source_id = seed.deck().slides[0].id.clone();
    let image_index = seed.deck().slides[0].shapes.len();
    let png = real_png(4, 4);
    seed.execute(Box::new(InsertImage::new(
        &source_id,
        crate::media_key(&png),
        MediaEntry {
            mime: "image/png".into(),
            bytes: png,
            width: 4,
            height: 4,
        },
        Transform::default(),
        None,
    )))
    .unwrap();
    let chart_index = image_index + 1;
    let chart = slides_core::ChartShape::new(
        Transform::default(),
        slides_core::ChartType::Column,
        slides_core::ChartData::Category {
            categories: vec!["January".into()],
            series: vec![slides_core::CategorySeries {
                name: "Sales".into(),
                values: vec![10.0],
            }],
        },
        Some("Source chart".into()),
    )
    .unwrap();
    seed.execute(Box::new(AddShape::new(&source_id, Shape::Chart(chart))))
        .unwrap();
    let animation = Some(Animation::new(vec![BuildStep::new(
        chart_index,
        BuildEffect::Fade,
        300,
    )]));
    seed.execute(Box::new(slides_core::SetSlideAnimation::new(
        &source_id,
        animation.clone(),
    )))
    .unwrap();
    let notes = Some(vec![Paragraph {
        runs: vec![Run::new("Source notes").bold()],
        ..Default::default()
    }]);
    seed.execute(Box::new(slides_core::SetRichNotes::new(
        &source_id,
        notes.clone(),
    )))
    .unwrap();
    let native = save(&seed).unwrap();
    let mut session = load(&native).unwrap();

    assert!(session.duplicate_slide("missing").is_err());
    assert_eq!(session.undo_len(), 0);
    let copy_id = session.duplicate_slide(&source_id).unwrap();
    let copy_path = session.slide_paths[&copy_id].clone();
    let copy = session.deck().slides[1].clone();
    assert_eq!(copy.id, copy_id);
    assert_eq!(copy.animation, animation);
    for (original, copied) in session.deck().slides[0].shapes.iter().zip(&copy.shapes) {
        assert_ne!(original.id(), copied.id());
    }

    assert_eq!(session.undo_len(), 1);
    assert!(session.undo());
    assert_eq!(session.deck().slides.len(), 1);
    let saved_while_undone = save(&session).unwrap();
    assert!(!zip_entries(&saved_while_undone).contains(&copy_path));
    session.commit_save(saved_while_undone).unwrap();
    assert!(session.redo());
    assert_eq!(session.deck().slides[1], copy);

    let saved = save(&session).unwrap();
    assert_eq!(
        entry_bytes(&saved, &copy_path),
        entry_bytes(&native, &source_id)
    );
    let reopened = load(&saved).unwrap();
    let native_target = |part: &str, kind: &str| {
        let rels_path = crate::load::rels_path_for(part);
        let xml = String::from_utf8(entry_bytes(&saved, &rels_path)).unwrap();
        let rels = crate::package::parse_rels(&xml).unwrap();
        let base = part.rsplit_once('/').unwrap().0;
        rels.iter()
            .find(|rel| rel.rel_type.ends_with(kind))
            .and_then(|rel| rel.resolve(base))
            .unwrap()
    };
    assert_eq!(
        native_target(&copy_path, "/slideLayout"),
        native_target(&source_id, "/slideLayout"),
    );
    assert_eq!(
        native_target(&copy_path, "/image"),
        native_target(&source_id, "/image"),
    );
    let copy_notes = native_target(&copy_path, "/notesSlide");
    let source_notes = native_target(&source_id, "/notesSlide");
    assert_ne!(copy_notes, source_notes);
    assert_eq!(native_target(&copy_notes, "/slide"), copy_path);
    assert_eq!(native_target(&source_notes, "/slide"), source_id);
    let copy_chart = native_target(&copy_path, "/chart");
    let source_chart = native_target(&source_id, "/chart");
    assert_ne!(copy_chart, source_chart);
    assert_eq!(
        entry_bytes(&saved, &copy_chart),
        entry_bytes(&saved, &source_chart)
    );
    assert_eq!(reopened.deck().slides[1].rich_notes, notes);
    assert_eq!(reopened.deck().slides[1].animation, animation);
    assert_eq!(reopened.deck().slides[1].shapes, copy.shapes);
    session.commit_save(saved).unwrap();

    // Saving a persisted duplicate's undo and then redoing must bring back
    // its original parts before a later edit to that slide.
    assert!(session.undo());
    session.commit_save(save(&session).unwrap()).unwrap();
    assert!(session.redo());
    session
        .execute(Box::new(EditText::new(
            &copy_id,
            0,
            0,
            vec![Run::new("Copy text")],
        )))
        .unwrap();
    session
        .execute(Box::new(slides_core::SetChartTitle::new(
            &copy_id,
            chart_index,
            Some("Copy chart".into()),
        )))
        .unwrap();
    session
        .execute(Box::new(slides_core::SetRichNotes::new(
            &copy_id,
            Some(vec![Paragraph {
                runs: vec![Run::new("Copy notes").italic()],
                ..Default::default()
            }]),
        )))
        .unwrap();
    let edited = save(&session).unwrap();
    assert_eq!(
        entry_bytes(&edited, &source_id),
        entry_bytes(&native, &source_id)
    );
    let edited = load(&edited).unwrap();
    let source = &edited.deck().slides[0];
    let edited_copy = &edited.deck().slides[1];
    assert_eq!(source.speaker_notes_text(), "Source notes");
    assert_eq!(edited_copy.speaker_notes_text(), "Copy notes");
    for (slide, title) in [(source, "Source chart"), (edited_copy, "Copy chart")] {
        let Shape::Chart(chart) = &slide.shapes[chart_index] else {
            panic!("chart should remain editable")
        };
        assert_eq!(chart.title.as_deref(), Some(title));
    }
    let Shape::TextBox(text) = &edited_copy.shapes[0] else {
        panic!("copy text should remain editable");
    };
    assert_eq!(text.paragraphs[0].runs[0].text, "Copy text");
}

#[test]
fn slide_duplication_snapshots_unsaved_changes_even_when_the_source_is_deleted() {
    let mut session = load(&build_minimal_pptx()).unwrap();
    let source_id = session.deck().slides[0].id.clone();
    session
        .execute(Box::new(EditText::new(
            &source_id,
            0,
            0,
            vec![Run::new("Pending source edit")],
        )))
        .unwrap();
    let copy_id = session.duplicate_slide(&source_id).unwrap();
    session
        .execute(Box::new(slides_core::DeleteSlide::new(&source_id)))
        .unwrap();
    let saved = load(&save(&session).unwrap()).unwrap();
    assert_eq!(saved.deck().slides.len(), 1);
    let copy = &saved.deck().slides[0];
    assert_ne!(copy.id, source_id);
    assert_eq!(copy.shapes[0].id(), session.deck().slides[0].shapes[0].id());
    let Shape::TextBox(text) = &copy.shapes[0] else {
        panic!("copy text should remain editable");
    };
    assert_eq!(text.paragraphs[0].runs[0].text, "Pending source edit");
    assert!(session.deck().slide(&copy_id).is_some());
}

#[test]
fn slide_duplication_preserves_opaque_shapes_without_nonvisual_ids() {
    let opaque = r#"<p:contentPart r:id="rId9"><p:extLst/></p:contentPart>"#;
    let slide_xml = slide1_xml().replace("</p:spTree>", &format!("{opaque}</p:spTree>"));
    let rels = base_slide1_rels_xml().replace(
        "</Relationships>",
        &format!(
            r#"<Relationship Id="rId9" Type="{R_NS}/customXml" Target="../opaque.bin"/></Relationships>"#
        ),
    );
    let mut session = load(&build_pptx(
        &slide_xml,
        Some(&rels),
        &[("ppt/opaque.bin", b"Opaque slide resource")],
    ))
    .unwrap();
    let source = session.deck().slides[0].id.clone();
    let copy_id = session.duplicate_slide(&source).unwrap();
    let copy_path = session.slide_paths[&copy_id].clone();
    let copy_shape = session.deck().slides[1].shapes[2].id().to_string();
    let saved = save(&session).unwrap();
    assert_eq!(entry_bytes(&saved, &copy_path), slide_xml.as_bytes());
    session
        .execute(Box::new(EditText::new(
            &copy_id,
            0,
            0,
            vec![Run::new("Updated before the first save")],
        )))
        .unwrap();
    let saved = save(&session).unwrap();
    let archived_copy = String::from_utf8(entry_bytes(&saved, &copy_path)).unwrap();
    assert!(archived_copy.contains(opaque));
    let copy_rels = crate::load::rels_path_for(&copy_path);
    let rels = String::from_utf8(entry_bytes(&saved, &copy_rels)).unwrap();
    assert!(rels.contains(r#"Id="rId9""#) && rels.contains(r#"Target="../opaque.bin""#));
    assert_eq!(
        entry_bytes(&saved, "ppt/opaque.bin"),
        b"Opaque slide resource"
    );
    let saved = load(&saved).unwrap();
    assert_eq!(saved.deck().slides[1].shapes[2].id(), copy_shape);
}

#[test]
fn slide_duplication_saves_when_all_remaining_slides_were_created_locally() {
    let mut session = load(&build_minimal_pptx()).unwrap();
    let original = session.deck().slides[0].id.clone();
    let draft = "unsaved-draft";
    session
        .execute(Box::new(InsertSlide::new(
            1,
            Slide {
                id: draft.into(),
                ..Default::default()
            },
        )))
        .unwrap();
    session.duplicate_slide(draft).unwrap();
    session
        .execute(Box::new(slides_core::DeleteSlide::new(original)))
        .unwrap();
    let saved = load(&save(&session).unwrap()).unwrap();
    assert_eq!(saved.deck().slides.len(), 2);
    assert!(saved
        .deck()
        .slides
        .iter()
        .all(|slide| slide.shapes.is_empty()));
}

#[test]
fn undoing_a_persisted_slide_insertion_removes_package_structure() {
    let original = build_minimal_pptx();
    let mut session = load(&original).expect("load should succeed");
    session
        .execute(Box::new(InsertSlide::new(
            1,
            Slide {
                id: "temporary-slide".to_string(),
                ..Default::default()
            },
        )))
        .expect("insert should apply");
    let inserted = save(&session).expect("inserted slide should save");
    session
        .commit_save(inserted)
        .expect("commit should refresh the inserted slide path");

    assert!(session.undo(), "persisted insertion should undo");
    let removed = save(&session).expect("undo should remove package structure");
    assert_eq!(
        load(&removed)
            .expect("undo save should reopen")
            .deck()
            .slides
            .len(),
        1
    );
    let entries = zip_entries(&removed);
    assert!(!entries.contains("ppt/slides/slide2.xml"));
    assert!(!entries.contains("ppt/slides/_rels/slide2.xml.rels"));
    let content_types = String::from_utf8(entry_bytes(&removed, "[Content_Types].xml")).unwrap();
    assert!(!content_types.contains("/ppt/slides/slide2.xml"));
    let presentation = String::from_utf8(entry_bytes(&removed, "ppt/presentation.xml")).unwrap();
    assert_eq!(presentation.matches("<p:sldId ").count(), 1);
    let rels = String::from_utf8(entry_bytes(&removed, "ppt/_rels/presentation.xml.rels")).unwrap();
    assert!(!rels.contains("slides/slide2.xml"));

    session
        .commit_save(removed)
        .expect("commit after undo should refresh the remaining structure");
    assert!(session.redo(), "persisted insertion should redo");
    let redone = save(&session).expect("redo should save a replacement slide part");
    assert_eq!(
        load(&redone)
            .expect("redo save should reopen")
            .deck()
            .slides
            .len(),
        2
    );
    assert!(zip_entries(&redone).contains("ppt/slides/slide2.xml"));
}

#[test]
fn numeric_package_shape_ids_preserve_model_identity_and_animation_targets() {
    let slide_xml = slide1_xml().replace("</p:spTree>", r#"<p:grpSp><p:nvGrpSpPr><p:cNvPr id="100000" name="Opaque group"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/><p:sp><p:nvSpPr><p:cNvPr id="4" name="Nested reserved ID"/></p:nvSpPr><p:spPr/></p:sp></p:grpSp></p:spTree>"#);
    let mut session = load(&build_pptx(&slide_xml, Some(&base_slide1_rels_xml()), &[])).unwrap();
    let slide_id = session.deck().slides[0].id.clone();
    let start = session.deck().slides[0].shapes.len();
    let text_id = "ab102030405060708090aabbccddeeff0";
    let table_id = "table-model-uuid";
    let chart_id = "chart-model-uuid";
    let mut table = slides_core::TableShape::default_grid(1, 1, Rect::new(0.0, 0.0, 300.0, 200.0));
    table.id = table_id.into();
    let mut chart = slides_core::ChartShape::new(
        Transform::default(),
        slides_core::ChartType::Column,
        slides_core::ChartData::Category {
            categories: vec!["A".into()],
            series: vec![slides_core::CategorySeries {
                name: "Series".into(),
                values: vec![1.0],
            }],
        },
        Some("Chart".into()),
    )
    .unwrap();
    chart.id = chart_id.into();
    let shapes = [
        Shape::TextBox(TextBox {
            id: text_id.into(),
            frame: Rect::new(0.0, 0.0, 300.0, 100.0),
            paragraphs: vec![Paragraph {
                runs: vec![Run::new("New text")],
                ..Default::default()
            }],
        }),
        Shape::Geometric(GeometricShape {
            id: "4".into(),
            transform: Transform::default(),
            geometry: Geometry::Rectangle,
            style: Style::default(),
        }),
        Shape::Table(table),
        Shape::Chart(chart),
    ];
    for shape in shapes {
        session
            .execute(Box::new(AddShape::new(slide_id.clone(), shape)))
            .unwrap();
    }
    session.deck_mut().slides[0].animation = Some(Animation::new(
        (start..start + 4)
            .map(|index| BuildStep::new(index, BuildEffect::Fade, 300))
            .collect(),
    ));
    session
        .deck_mut()
        .comments
        .push(slides_core::CommentThread {
            id: "comment".into(),
            anchor: slides_core::CommentAnchor::Shape {
                slide_id: slide_id.clone(),
                shape_id: text_id.into(),
            },
            comments: vec![],
            assigned_to: None,
            resolved: false,
        });
    let saved = save(&session).unwrap();
    let check_ids = |bytes: &[u8]| {
        let xml = String::from_utf8(entry_bytes(bytes, "ppt/slides/slide1.xml")).unwrap();
        let mut reader = quick_xml::Reader::from_str(&xml);
        let mut buf = Vec::new();
        let mut ids = Vec::new();
        let mut targets = Vec::new();
        loop {
            match reader.read_event_into(&mut buf).unwrap() {
                quick_xml::events::Event::Start(e) | quick_xml::events::Event::Empty(e) => {
                    let local = crate::load::qname_str(e.name());
                    if local == "cNvPr" {
                        ids.push(
                            crate::load::attr_by_local_name(&e, "id")
                                .unwrap()
                                .parse::<u32>()
                                .unwrap(),
                        );
                    }
                    if local == "spTgt" {
                        targets.push(
                            crate::load::attr_by_local_name(&e, "spid")
                                .unwrap()
                                .parse::<u32>()
                                .unwrap(),
                        );
                    }
                }
                quick_xml::events::Event::Eof => break,
                _ => {}
            }
            buf.clear();
        }
        let unique: HashSet<_> = ids.iter().copied().collect();
        assert_eq!(ids.len(), unique.len());
        for id in [0, 2, 3, 4, 100000] {
            assert!(unique.contains(&id));
        }
        assert_eq!(targets.len(), 4);
        assert!(targets.iter().all(|id| unique.contains(id)));
        ids
    };
    let original_ids = check_ids(&saved);
    let reloaded = load(&saved).unwrap();
    assert_eq!(reloaded.deck().slides[0].shapes[start].id(), text_id);
    assert_eq!(reloaded.deck().slides[0].shapes[start + 1].id(), "4");
    assert_eq!(reloaded.deck().slides[0].shapes[start + 2].id(), table_id);
    assert_eq!(reloaded.deck().slides[0].shapes[start + 3].id(), chart_id);
    assert_eq!(
        reloaded.deck().slides[0]
            .animation
            .as_ref()
            .unwrap()
            .steps
            .iter()
            .map(|step| step.shape_index)
            .collect::<Vec<_>>(),
        (start..start + 4).collect::<Vec<_>>()
    );
    assert_eq!(reloaded.deck().comments, session.deck().comments);
    session.commit_save(saved).unwrap();
    session
        .execute(Box::new(EditText::new(
            slide_id,
            start,
            0,
            vec![Run::new("Edited again")],
        )))
        .unwrap();
    let second = save(&session).unwrap();
    assert_eq!(check_ids(&second), original_ids);
    assert_eq!(
        load(&second).unwrap().deck().slides[0].shapes[start].id(),
        text_id
    );
}

#[test]
fn new_slide_reserves_nested_passthrough_ids_before_allocating() {
    let mut session = load(&crate::create_blank_pptx()).unwrap();
    let raw = br#"<p:grpSp><p:nvGrpSpPr><p:cNvPr id="2" name="Group"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/><p:sp><p:nvSpPr><p:cNvPr id="3" name="Child"/></p:nvSpPr><p:spPr/></p:sp></p:grpSp>"#;
    session
        .execute(Box::new(InsertSlide::new(
            1,
            Slide {
                id: "new-slide".into(),
                shapes: vec![
                    Shape::TextBox(TextBox {
                        id: "new-text-uuid".into(),
                        frame: Rect::new(0.0, 0.0, 100.0, 100.0),
                        paragraphs: vec![Paragraph {
                            runs: vec![Run::new("New")],
                            ..Default::default()
                        }],
                    }),
                    Shape::Passthrough(PassthroughObject {
                        id: "opaque-model-id".into(),
                        label: "grpSp".into(),
                        source_part: "new-slide".into(),
                        raw_bytes: raw.to_vec(),
                        frame: None,
                    }),
                ],
                ..Default::default()
            },
        )))
        .unwrap();
    let saved = save(&session).unwrap();
    let xml = String::from_utf8(entry_bytes(&saved, "ppt/slides/slide2.xml")).unwrap();
    assert!(xml.contains(r#"id="4" name="TextBox 1""#));
    assert_eq!(xml.matches(r#"id="2""#).count(), 1);
    assert_eq!(xml.matches(r#"id="3""#).count(), 1);
    let reloaded = load(&saved).unwrap();
    assert_eq!(reloaded.deck().slides[1].shapes[0].id(), "new-text-uuid");
    assert_eq!(reloaded.deck().slides[1].shapes[1].id(), "opaque-model-id");
}

#[test]
fn blank_theme_font_scheme_is_outside_color_scheme() {
    let bytes = crate::create_blank_pptx();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut file = archive.by_name("ppt/theme/theme1.xml").unwrap();
    let mut xml = String::new();
    file.read_to_string(&mut xml).unwrap();

    let clr_close = xml
        .find("</a:clrScheme>")
        .expect("clrScheme close tag should exist");
    let font_open = xml
        .find("<a:fontScheme")
        .expect("fontScheme open tag should exist");
    assert!(
        clr_close < font_open,
        "fontScheme must not be nested inside clrScheme"
    );

    let session = load(crate::create_blank_pptx().as_slice()).expect("load should succeed");
    assert_eq!(session.deck().theme.heading_font, "Calibri Light");
    assert_eq!(session.deck().theme.body_font, "Calibri");
}

#[test]
fn load_extracts_passthrough_frame() {
    let original = build_minimal_pptx();
    let session = load(&original).expect("load should succeed");

    match &session.deck().slides[0].shapes[1] {
        Shape::Passthrough(obj) => {
            // The fixture picture does not have an xfrm, so the frame is None.
            assert!(obj.frame.is_none());
        }
        _ => panic!("second shape should be passthrough"),
    }
}

// ---------------------------------------------------------------------------
// Image and geometric-shape loading and saving (Wave 1 components 4 & 5)
// ---------------------------------------------------------------------------

/// Encodes a solid red PNG of the given dimensions for use in fixtures.
fn real_png(width: u32, height: u32) -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(width, height, image::Rgba([255, 0, 0, 255]));
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("encode png");
    out
}

/// Assembles a single-slide PPTX package from a slide body, an optional slide
/// relationships part, and a set of media parts.
fn build_pptx(slide_xml: &str, slide_rels: Option<&str>, media: &[(&str, &[u8])]) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut buf);
        let options =
            FileOptions::<()>::default().compression_method(zip::CompressionMethod::Deflated);

        writer.start_file("[Content_Types].xml", options).unwrap();
        let ct = if media.is_empty() {
            content_types_xml()
        } else {
            image_content_types_xml()
        };
        writer.write_all(ct.as_bytes()).unwrap();

        writer.start_file("_rels/.rels", options).unwrap();
        writer.write_all(package_rels_xml().as_bytes()).unwrap();

        writer.start_file("ppt/presentation.xml", options).unwrap();
        writer.write_all(presentation_xml().as_bytes()).unwrap();

        writer
            .start_file("ppt/_rels/presentation.xml.rels", options)
            .unwrap();
        writer
            .write_all(presentation_rels_xml().as_bytes())
            .unwrap();

        if let Some(rels) = slide_rels {
            writer
                .start_file("ppt/slides/_rels/slide1.xml.rels", options)
                .unwrap();
            writer.write_all(rels.as_bytes()).unwrap();
        }

        writer.start_file("ppt/slides/slide1.xml", options).unwrap();
        writer.write_all(slide_xml.as_bytes()).unwrap();

        for (name, bytes) in media {
            writer.start_file(name, options).unwrap();
            writer.write_all(bytes).unwrap();
        }

        writer.start_file("ppt/theme/theme1.xml", options).unwrap();
        writer.write_all(theme_xml().as_bytes()).unwrap();

        writer.start_file("customXml/item1.xml", options).unwrap();
        writer.write_all(manifest_xml().as_bytes()).unwrap();

        writer.finish().unwrap();
    }
    buf.into_inner()
}

fn image_content_types_xml() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Default Extension="png" ContentType="image/png"/>
  <Override PartName="/ppt/presentation.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/>
  <Override PartName="/ppt/slides/slide1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/>
  <Override PartName="/ppt/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/>
  <Override PartName="/customXml/item1.xml" ContentType="{CT_MANIFEST}"/>
</Types>"#
    )
}

fn image_slide_rels_xml() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId3" Type="{REL_TYPE_IMAGE}" Target="../media/image1.png"/>
</Relationships>"#
    )
}

fn pic_xml(id: i64, name: &str, embed: &str) -> String {
    format!(
        r#"<p:pic>
  <p:nvPicPr>
    <p:cNvPr id="{id}" name="{name}"/>
    <p:cNvPicPr><a:picLocks noChangeAspect="1"/></p:cNvPicPr>
    <p:nvPr/>
  </p:nvPicPr>
  <p:blipFill>
    <a:blip r:embed="{embed}"/>
    <a:srcRect l="10000" t="0" r="10000" b="0"/>
  </p:blipFill>
  <p:spPr>
    <a:xfrm rot="750000">
      <a:off x="1000000" y="500000"/>
      <a:ext cx="2000000" cy="1500000"/>
    </a:xfrm>
    <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
  </p:spPr>
</p:pic>"#
    )
}

/// Like [`pic_xml`] but emits a `<p:cNvPr descr="...">` accessibility attribute.
fn pic_xml_with_descr(id: i64, name: &str, embed: &str, descr: &str) -> String {
    format!(
        r#"<p:pic>
  <p:nvPicPr>
    <p:cNvPr id="{id}" name="{name}" descr="{descr}"/>
    <p:cNvPicPr><a:picLocks noChangeAspect="1"/></p:cNvPicPr>
    <p:nvPr/>
  </p:nvPicPr>
  <p:blipFill>
    <a:blip r:embed="{embed}"/>
  </p:blipFill>
  <p:spPr>
    <a:xfrm>
      <a:off x="1000000" y="500000"/>
      <a:ext cx="2000000" cy="1500000"/>
    </a:xfrm>
    <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
  </p:spPr>
</p:pic>"#
    )
}

fn slide_wrapper(body: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld xmlns:p="{P_NS}" xmlns:a="{A_NS}" xmlns:r="{R_NS}">
  <p:cSld>
    <p:spTree>
      <p:nvGrpSpPr>
        <p:cNvPr id="0" name=""/>
        <p:cNvGrpSpPr/>
        <p:nvPr/>
      </p:nvGrpSpPr>
      <p:grpSpPr/>
      {body}
    </p:spTree>
  </p:cSld>
</p:sld>"#
    )
}

fn image_slide_xml() -> String {
    slide_wrapper(&pic_xml(3, "Picture 1", "rId3"))
}

fn duplicate_image_slide_xml() -> String {
    slide_wrapper(&format!(
        "{}\n{}",
        pic_xml(3, "Picture 1", "rId3"),
        pic_xml(4, "Picture 2", "rId3")
    ))
}

fn dangling_image_slide_xml() -> String {
    slide_wrapper(&pic_xml(3, "Picture 1", "rId99"))
}

fn geometric_slide_xml() -> String {
    let body = r#"<p:sp>
  <p:nvSpPr>
    <p:cNvPr id="2" name="Oval 1"/>
    <p:cNvSpPr><a:spLocks/></p:cNvSpPr>
    <p:nvPr/>
  </p:nvSpPr>
  <p:spPr>
    <a:xfrm>
      <a:off x="100000" y="100000"/>
      <a:ext cx="914400" cy="914400"/>
    </a:xfrm>
    <a:prstGeom prst="ellipse"><a:avLst/></a:prstGeom>
    <a:solidFill><a:srgbClr val="4472C4"/></a:solidFill>
    <a:ln w="9525"><a:solidFill><a:srgbClr val="000000"/></a:solidFill><a:prstDash val="dash"/></a:ln>
    <a:effectLst><a:outerShdw blurRad="40000" dist="20000" dir="2700000" rotWithShape="0"><a:srgbClr val="000000"><a:alpha val="40000"/></a:srgbClr></a:outerShdw></a:effectLst>
  </p:spPr>
  <p:txBody><a:bodyPr/><a:lstStyle/><a:p/></p:txBody>
</p:sp>
<p:sp>
  <p:nvSpPr>
    <p:cNvPr id="3" name="Rectangle 2"/>
    <p:cNvSpPr><a:spLocks/></p:cNvSpPr>
    <p:nvPr/>
  </p:nvSpPr>
  <p:spPr>
    <a:xfrm>
      <a:off x="200000" y="200000"/>
      <a:ext cx="1828800" cy="914400"/>
    </a:xfrm>
    <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
  </p:spPr>
  <p:txBody><a:bodyPr/><a:lstStyle/><a:p/></p:txBody>
</p:sp>
<p:sp>
  <p:nvSpPr>
    <p:cNvPr id="4" name="Rounded Rectangle 3"/>
    <p:cNvSpPr><a:spLocks/></p:cNvSpPr>
    <p:nvPr/>
  </p:nvSpPr>
  <p:spPr>
    <a:xfrm>
      <a:off x="300000" y="300000"/>
      <a:ext cx="1000000" cy="500000"/>
    </a:xfrm>
    <a:prstGeom prst="roundRect"><a:avLst><a:gd name="adj" fmla="val 25000"/></a:avLst></a:prstGeom>
  </p:spPr>
  <p:txBody><a:bodyPr/><a:lstStyle/><a:p/></p:txBody>
</p:sp>
<p:sp>
  <p:nvSpPr>
    <p:cNvPr id="5" name="Triangle 4"/>
    <p:cNvSpPr><a:spLocks/></p:cNvSpPr>
    <p:nvPr/>
  </p:nvSpPr>
  <p:spPr>
    <a:xfrm>
      <a:off x="400000" y="400000"/>
      <a:ext cx="800000" cy="800000"/>
    </a:xfrm>
    <a:prstGeom prst="triangle"><a:avLst/></a:prstGeom>
  </p:spPr>
  <p:txBody><a:bodyPr/><a:lstStyle/><a:p/></p:txBody>
</p:sp>
<p:sp>
  <p:nvSpPr>
    <p:cNvPr id="6" name="Line 5"/>
    <p:cNvSpPr><a:spLocks/></p:cNvSpPr>
    <p:nvPr/>
  </p:nvSpPr>
  <p:spPr>
    <a:xfrm>
      <a:off x="500000" y="500000"/>
      <a:ext cx="1200000" cy="0"/>
    </a:xfrm>
    <a:prstGeom prst="line"><a:avLst/></a:prstGeom>
  </p:spPr>
  <p:txBody><a:bodyPr/><a:lstStyle/><a:p/></p:txBody>
</p:sp>"#;
    slide_wrapper(body)
}

fn build_pptx_with_image() -> Vec<u8> {
    let png = real_png(4, 4);
    build_pptx(
        &image_slide_xml(),
        Some(&image_slide_rels_xml()),
        &[("ppt/media/image1.png", png.as_slice())],
    )
}

fn build_pptx_with_duplicate_image() -> Vec<u8> {
    let png = real_png(4, 4);
    build_pptx(
        &duplicate_image_slide_xml(),
        Some(&image_slide_rels_xml()),
        &[("ppt/media/image1.png", png.as_slice())],
    )
}

fn build_pptx_with_dangling_image() -> Vec<u8> {
    build_pptx(&dangling_image_slide_xml(), None, &[])
}

fn build_pptx_with_geometric() -> Vec<u8> {
    build_pptx(&geometric_slide_xml(), None, &[])
}

#[test]
fn load_extracts_image_shape() {
    let original = build_pptx_with_image();
    let session = load(&original).expect("load should succeed");
    let slide = &session.deck().slides[0];
    assert_eq!(slide.shapes.len(), 1);

    let img = match &slide.shapes[0] {
        Shape::Image(i) => i,
        _ => panic!("expected an image shape"),
    };
    assert_eq!(
        img.transform.frame,
        Rect::new(1_000_000.0, 500_000.0, 2_000_000.0, 1_500_000.0)
    );
    assert!((img.transform.rotation - 12.5).abs() < 1e-9);
    let crop = img.crop.as_ref().expect("image should carry a crop");
    assert!((crop.left - 0.1).abs() < 1e-9);
    assert!((crop.right - 0.1).abs() < 1e-9);
    assert_eq!(crop.top, 0.0);
    assert_eq!(crop.bottom, 0.0);

    assert_eq!(session.deck().media.len(), 1);
    let entry = session
        .deck()
        .media
        .get(&img.media_ref)
        .expect("media entry should exist");
    assert_eq!(entry.mime, "image/png");
    assert_eq!(entry.width, 4);
    assert_eq!(entry.height, 4);
    assert!(entry.bytes.starts_with(&[0x89, 0x50, 0x4e, 0x47]));
}

#[test]
fn load_reads_image_alt_text_from_descr() {
    let png = real_png(4, 4);
    let body = pic_xml_with_descr(3, "Picture 1", "rId3", "A diagram of the pipeline");
    let original = build_pptx(
        &slide_wrapper(&body),
        Some(&image_slide_rels_xml()),
        &[("ppt/media/image1.png", png.as_slice())],
    );
    let session = load(&original).expect("load should succeed");
    let img = match &session.deck().slides[0].shapes[0] {
        Shape::Image(i) => i,
        _ => panic!("expected an image shape"),
    };
    assert_eq!(
        img.alt_text.as_deref(),
        Some("A diagram of the pipeline"),
        "loader must carry <p:cNvPr descr> into alt_text"
    );
}

#[test]
fn image_alt_text_round_trip_and_clear_preserves_picture_properties() {
    let png = real_png(4, 4);
    let body = pic_xml_with_descr(3, "Picture 1", "rId3", "Old")
        .replace("name=\"Picture 1\"", "name=\"Picture 1\" title=\"Keep me\"")
        .replace(
            "<a:blip r:embed=\"rId3\"/>",
            "<a:blip r:embed=\"rId3\"><a:alphaModFix amt=\"50000\"/></a:blip>",
        )
        .replace(
            "</p:spPr>",
            "<a:effectLst><a:blur rad=\"1000\"/></a:effectLst></p:spPr>",
        );
    let original = build_pptx(
        &slide_wrapper(&body),
        Some(&image_slide_rels_xml()),
        &[("ppt/media/image1.png", png.as_slice())],
    );
    let mut session = load(&original).unwrap();
    let Shape::Image(image) = &mut session.deck_mut().slides[0].shapes[0] else {
        panic!("image")
    };
    image.alt_text = Some("A & <B> \"quoted\"\nnext".into());
    let slide_id = session.deck().slides[0].id.clone();
    session.mark_slide_dirty(&slide_id);
    let saved = save(&session).unwrap();
    let xml = String::from_utf8(entry_bytes(&saved, "ppt/slides/slide1.xml")).unwrap();
    assert!(xml.contains("title=\"Keep me\""));
    assert!(xml.contains("<a:alphaModFix amt=\"50000\"/>"));
    assert!(xml.contains("<a:blur rad=\"1000\"/>"));
    let mut reopened = load(&saved).unwrap();
    let Shape::Image(image) = &mut reopened.deck_mut().slides[0].shapes[0] else {
        panic!("image")
    };
    assert_eq!(image.alt_text.as_deref(), Some("A & <B> \"quoted\"\nnext"));
    image.alt_text = None;
    reopened.mark_slide_dirty(&slide_id);
    let cleared = save(&reopened).unwrap();
    let xml = String::from_utf8(entry_bytes(&cleared, "ppt/slides/slide1.xml")).unwrap();
    assert!(xml.contains("title=\"Keep me\""));
    assert!(!xml.contains("descr="));
    let again = load(&cleared).unwrap();
    let Shape::Image(image) = &again.deck().slides[0].shapes[0] else {
        panic!("image")
    };
    assert_eq!(image.alt_text, None);
}

#[test]
fn load_image_without_descr_has_no_alt_text() {
    let original = build_pptx_with_image();
    let session = load(&original).expect("load should succeed");
    let img = match &session.deck().slides[0].shapes[0] {
        Shape::Image(i) => i,
        _ => panic!("expected an image shape"),
    };
    assert!(img.alt_text.is_none(), "no descr means no alt text");
}

#[test]
fn load_dedups_identical_image_media() {
    let original = build_pptx_with_duplicate_image();
    let session = load(&original).expect("load should succeed");
    let slide = &session.deck().slides[0];
    assert_eq!(slide.shapes.len(), 2);
    let key_a = match &slide.shapes[0] {
        Shape::Image(i) => &i.media_ref,
        _ => panic!("first shape should be an image"),
    };
    let key_b = match &slide.shapes[1] {
        Shape::Image(i) => &i.media_ref,
        _ => panic!("second shape should be an image"),
    };
    assert_eq!(key_a, key_b, "identical media should dedup to one key");
    assert_eq!(session.deck().media.len(), 1);
}

#[test]
fn load_dangling_image_is_passthrough() {
    let original = build_pptx_with_dangling_image();
    let session = load(&original).expect("load should succeed");
    let slide = &session.deck().slides[0];
    assert!(
        matches!(slide.shapes[0], Shape::Passthrough(_)),
        "an image with no resolvable relationship must be preserved opaquely"
    );
    assert!(session
        .loss_ledger()
        .warnings()
        .iter()
        .any(|w| w.message.contains("pic")));
}

#[test]
fn load_extracts_geometric_shapes() {
    let original = build_pptx_with_geometric();
    let session = load(&original).expect("load should succeed");
    let shapes = &session.deck().slides[0].shapes;
    assert_eq!(shapes.len(), 5);
    assert!(
        shapes.iter().all(|s| matches!(s, Shape::Geometric(_))),
        "all fixture shapes should load as geometric"
    );

    let ellipse = match &shapes[0] {
        Shape::Geometric(g) => g,
        _ => panic!("ellipse"),
    };
    assert_eq!(ellipse.geometry, Geometry::Ellipse);
    assert_eq!(
        ellipse.transform.frame,
        Rect::new(100_000.0, 100_000.0, 914_400.0, 914_400.0)
    );
    let fill = match &ellipse.style.fill {
        Some(Fill::Solid(c)) => *c,
        _ => panic!("ellipse should have a solid fill"),
    };
    assert_eq!(fill, Color::rgb(0x44, 0x72, 0xC4));
    let outline = ellipse.style.outline.as_ref().expect("ellipse outline");
    assert_eq!(outline.color, Color::black());
    assert_eq!(outline.dash, DashStyle::Dash);
    let shadow = ellipse.style.shadow.as_ref().expect("ellipse shadow");
    assert_eq!(shadow.color, Color::black());
    assert!((shadow.opacity - 0.4).abs() < 1e-9);
    assert!((shadow.blur - 40_000.0).abs() < 1e-9);

    let rect = match &shapes[1] {
        Shape::Geometric(g) => g,
        _ => panic!("rectangle"),
    };
    assert_eq!(rect.geometry, Geometry::Rectangle);

    let round = match &shapes[2] {
        Shape::Geometric(g) => g,
        _ => panic!("rounded rectangle"),
    };
    match round.geometry {
        Geometry::RoundedRectangle { radius } => {
            // adj 25000 -> 0.25 of the smaller side (500000) = 125000.
            assert!((radius - 125_000.0).abs() < 1.0, "radius was {radius}");
        }
        _ => panic!("expected a rounded rectangle"),
    }

    let triangle = match &shapes[3] {
        Shape::Geometric(g) => g,
        _ => panic!("triangle"),
    };
    assert_eq!(triangle.geometry, Geometry::Triangle);

    let line = match &shapes[4] {
        Shape::Geometric(g) => g,
        _ => panic!("line"),
    };
    assert_eq!(line.geometry, Geometry::Line);
}

#[test]
fn round_trip_image_no_edit_is_stable() {
    let original = build_pptx_with_image();
    let session = load(&original).expect("load");
    let saved = save(&session).expect("save");

    // No edits: the media part is copied byte-for-byte.
    assert_eq!(
        entry_bytes(&original, "ppt/media/image1.png"),
        entry_bytes(&saved, "ppt/media/image1.png"),
        "untouched media must be byte-identical"
    );

    let again = load(&saved).expect("reload");
    let first = match &session.deck().slides[0].shapes[0] {
        Shape::Image(i) => i,
        _ => panic!("image"),
    };
    let second = match &again.deck().slides[0].shapes[0] {
        Shape::Image(i) => i,
        _ => panic!("image"),
    };
    assert_eq!(first.media_ref, second.media_ref);
    assert_eq!(first.transform, second.transform);
    assert_eq!(first.crop, second.crop);
    assert!(again.deck().media.contains_key(&second.media_ref));
}

#[test]
fn round_trip_move_image() {
    let original = build_pptx_with_image();
    let mut session = load(&original).expect("load");
    let slide_id = "ppt/slides/slide1.xml".to_string();
    let idx = session.deck().slides[0]
        .shapes
        .iter()
        .position(|s| matches!(s, Shape::Image(_)))
        .unwrap();
    let new_transform = Transform {
        frame: Rect::new(5_000_000.0, 3_000_000.0, 800_000.0, 600_000.0),
        rotation: 45.0,
    };
    session
        .execute(Box::new(MoveShape::new(
            slide_id.clone(),
            idx,
            new_transform,
        )))
        .expect("move");
    let saved = save(&session).expect("save");

    // The media part is untouched even though the slide was edited.
    assert_eq!(
        entry_bytes(&original, "ppt/media/image1.png"),
        entry_bytes(&saved, "ppt/media/image1.png")
    );

    let again = load(&saved).expect("reload");
    let img = match &again.deck().slides[0].shapes[idx] {
        Shape::Image(i) => i,
        _ => panic!("image"),
    };
    assert_eq!(img.transform, new_transform);
    let crop = img.crop.as_ref().expect("crop preserved");
    assert!((crop.left - 0.1).abs() < 1e-9);
    assert!(again.deck().media.contains_key(&img.media_ref));
}

#[test]
fn round_trip_move_geometric() {
    let original = build_pptx_with_geometric();
    let mut session = load(&original).expect("load");
    let slide_id = "ppt/slides/slide1.xml".to_string();
    let idx = 0; // ellipse
    let new_transform = Transform {
        frame: Rect::new(7_000_000.0, 4_000_000.0, 1_000_000.0, 1_000_000.0),
        rotation: 12.5,
    };
    session
        .execute(Box::new(MoveShape::new(
            slide_id.clone(),
            idx,
            new_transform,
        )))
        .expect("move");
    let saved = save(&session).expect("save");

    let again = load(&saved).expect("reload");
    let g = match &again.deck().slides[0].shapes[idx] {
        Shape::Geometric(g) => g,
        _ => panic!("geometric"),
    };
    assert_eq!(g.transform, new_transform);
    assert_eq!(g.geometry, Geometry::Ellipse);
}

#[test]
fn round_trip_change_geometric_style() {
    let original = build_pptx_with_geometric();
    let mut session = load(&original).expect("load");
    let slide_id = "ppt/slides/slide1.xml".to_string();
    let new_style = Style {
        fill: Some(Fill::Solid(Color::rgb(255, 128, 0))),
        outline: Some(Outline {
            color: Color::rgb(10, 20, 30),
            width_emu: 19050.0,
            dash: DashStyle::Dot,
        }),
        shadow: None,
    };
    session
        .execute(Box::new(SetShapeStyle::new(
            slide_id.clone(),
            0,
            new_style.clone(),
        )))
        .expect("set style");
    let saved = save(&session).expect("save");

    let again = load(&saved).expect("reload");
    let g = match &again.deck().slides[0].shapes[0] {
        Shape::Geometric(g) => g,
        _ => panic!("geometric"),
    };
    assert_eq!(g.style, new_style);
}

#[test]
fn new_image_description_round_trips_through_generated_picture() {
    let mut session = load(&crate::create_blank_pptx()).expect("load blank deck");
    let slide_id = session.deck().slides[0].id.clone();
    let shape_index = session.deck().slides[0].shapes.len();
    session
        .execute(Box::new(InsertImage::new(
            slide_id.clone(),
            "new-image",
            MediaEntry {
                mime: "image/png".into(),
                bytes: real_png(3, 5),
                width: 3,
                height: 5,
            },
            Transform::default(),
            None,
        )))
        .expect("insert image");
    let description = "A & <diagram> \"quoted\"\nsecond line";
    session
        .execute(Box::new(SetImageAltText::new(
            slide_id,
            shape_index,
            Some(description.into()),
        )))
        .expect("set description");
    let saved = save(&session).expect("save");
    let reopened = load(&saved).expect("reload");
    let Shape::Image(image) = &reopened.deck().slides[0].shapes[shape_index] else {
        panic!("expected image")
    };
    assert_eq!(image.alt_text.as_deref(), Some(description));
}

#[test]
fn insert_image_then_save_round_trips() {
    let blank = crate::create_blank_pptx();
    let mut session = load(&blank).expect("load blank");
    let slide_id = "ppt/slides/slide1.xml".to_string();
    let png = real_png(3, 5);
    let entry = MediaEntry {
        mime: "image/png".to_string(),
        bytes: png,
        width: 3,
        height: 5,
    };
    let transform = Transform {
        frame: Rect::new(1_000_000.0, 500_000.0, 2_000_000.0, 1_500_000.0),
        rotation: 0.0,
    };
    session
        .execute(Box::new(InsertImage::new(
            slide_id.clone(),
            "img-inserted".to_string(),
            entry,
            transform,
            None,
        )))
        .expect("insert image");

    let saved = save(&session).expect("save");
    let entries = zip_entries(&saved);
    assert!(
        entries.iter().any(|n| n.starts_with("ppt/media/image")),
        "a media part should be written, got {entries:?}"
    );
    assert!(entries.contains("ppt/slides/_rels/slide1.xml.rels"));
    let content_types = String::from_utf8(entry_bytes(&saved, "[Content_Types].xml")).unwrap();
    assert!(
        content_types.contains("Extension=\"png\""),
        "png content-type default should be registered"
    );

    let again = load(&saved).expect("reload");
    let slide = &again.deck().slides[0];
    let inserted = slide
        .shapes
        .iter()
        .find_map(|s| match s {
            Shape::Image(i) => Some(i),
            _ => None,
        })
        .expect("inserted image should reload");
    assert_eq!(inserted.transform.frame.width, 2_000_000.0);
    let entry = again
        .deck()
        .media
        .get(&inserted.media_ref)
        .expect("media entry should reload");
    assert_eq!(entry.mime, "image/png");
    assert_eq!(entry.width, 3);
}

#[test]
fn insert_geometric_then_save_round_trips() {
    let blank = crate::create_blank_pptx();
    let mut session = load(&blank).expect("load blank");
    let slide_id = "ppt/slides/slide1.xml".to_string();
    let geo = GeometricShape {
        id: String::new(),
        transform: Transform {
            frame: Rect::new(100_000.6, 100_000.1, 914_400.4, 914_400.0),
            rotation: 0.0,
        },
        geometry: Geometry::Ellipse,
        style: Style {
            fill: Some(Fill::Solid(Color::rgb(255, 0, 0))),
            outline: None,
            shadow: None,
        },
    };
    session
        .execute(Box::new(AddShape::new(
            slide_id.clone(),
            Shape::Geometric(geo),
        )))
        .expect("add shape");

    let saved = save(&session).expect("save");
    let again = load(&saved).expect("reload");
    let g = again.deck().slides[0]
        .shapes
        .iter()
        .find_map(|s| match s {
            Shape::Geometric(g) => Some(g),
            _ => None,
        })
        .expect("inserted geometric should reload");
    assert_eq!(g.geometry, Geometry::Ellipse);
    assert_eq!(
        g.transform.frame,
        Rect::new(100_001.0, 100_000.0, 914_400.0, 914_400.0)
    );
}

#[test]
fn inserted_rotated_line_saves_and_reopens_with_its_direction() {
    let blank = crate::create_blank_pptx();
    let mut session = load(&blank).expect("load blank");
    let slide_id = "ppt/slides/slide1.xml".to_string();
    let line = GeometricShape {
        id: String::new(),
        transform: Transform {
            frame: Rect::new(300_000.0, 400_000.0, 1_200_000.0, 76_200.0),
            rotation: 37.5,
        },
        geometry: Geometry::Line,
        style: Style {
            fill: None,
            outline: Some(Outline {
                color: Color::black(),
                width_emu: 9_525.0,
                dash: DashStyle::Solid,
            }),
            shadow: None,
        },
    };
    session
        .execute(Box::new(AddShape::new(slide_id, Shape::Geometric(line))))
        .expect("add rotated line");

    let saved = save(&session).expect("save");
    let slide_xml = String::from_utf8(entry_bytes(&saved, "ppt/slides/slide1.xml")).unwrap();
    assert!(slide_xml.contains("prst=\"line\""));
    assert!(slide_xml.contains("rot=\"2250000\""));

    let reopened = load(&saved).expect("reload");
    let line = reopened.deck().slides[0]
        .shapes
        .iter()
        .find_map(|shape| match shape {
            Shape::Geometric(geometric) if geometric.geometry == Geometry::Line => Some(geometric),
            _ => None,
        })
        .expect("rotated line should reopen");
    assert!((line.transform.rotation - 37.5).abs() < f64::EPSILON);
    assert_eq!(line.transform.frame.width, 1_200_000.0);
    assert_eq!(line.transform.frame.height, 76_200.0);
}

#[test]
fn delete_shape_is_persisted_on_save() {
    // The geometric fixture loads five geometric shapes. Deleting the middle
    // one must remove it from the saved PPTX (the positional patch path used
    // to misalign and leave the deleted element in place).
    let original = build_pptx_with_geometric();
    let mut session = load(&original).expect("load");
    let slide_id = "ppt/slides/slide1.xml".to_string();
    session
        .execute(Box::new(DeleteShape::new(slide_id.clone(), 2)))
        .expect("delete middle shape");
    assert_eq!(session.deck().slides[0].shapes.len(), 4);

    let saved = save(&session).expect("save");
    let again = load(&saved).expect("reload");
    let slide = &again.deck().slides[0];
    // The deleted shape is gone: 4 shapes remain, and reloading produced a
    // deck whose shape count matches the model after deletion.
    assert_eq!(
        slide.shapes.len(),
        4,
        "deleted shape must not be present in the saved PPTX"
    );
    // Every remaining shape is still geometric (no misalignment corruption).
    assert!(
        slide
            .shapes
            .iter()
            .all(|s| matches!(s, Shape::Geometric(_))),
        "remaining shapes must stay geometric, not be misaligned"
    );
}

#[test]
fn delete_shape_then_undo_round_trips() {
    let original = build_pptx_with_geometric();
    let mut session = load(&original).expect("load");
    let slide_id = "ppt/slides/slide1.xml".to_string();
    session
        .execute(Box::new(DeleteShape::new(slide_id.clone(), 0)))
        .expect("delete");
    assert!(session.undo(), "undo should restore the shape");

    // After undo the model has 5 shapes again; the patch path runs (equal
    // counts) and must keep all parts byte-identical except the slide.
    let saved = save(&session).expect("save");
    let again = load(&saved).expect("reload");
    assert_eq!(again.deck().slides[0].shapes.len(), 5);
}

// ---------------------------------------------------------------------------
// Wave 5 — transition and animation saver (Component 5)
// ---------------------------------------------------------------------------

const ORIGINAL_SHAPE_XML: &str = r#"<p:sp>
  <p:nvSpPr>
    <p:cNvPr id="2" name="Shape 1"/>
    <p:cNvSpPr/>
    <p:nvPr/>
  </p:nvSpPr>
  <p:spPr>
    <a:xfrm>
      <a:off x="100000" y="100000"/>
      <a:ext cx="1000000" cy="1000000"/>
    </a:xfrm>
  </p:spPr>
</p:sp>"#;

fn slide_with_transition_and_timing(
    transition_xml: Option<&str>,
    timing_xml: Option<&str>,
) -> String {
    let transition = transition_xml.unwrap_or("");
    let timing = timing_xml.unwrap_or("");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld xmlns:p="{P_NS}" xmlns:a="{A_NS}" xmlns:r="{R_NS}">
  <p:cSld>
    <p:spTree>
      <p:nvGrpSpPr>
        <p:cNvPr id="0" name=""/>
        <p:cNvGrpSpPr/>
        <p:nvPr/>
      </p:nvGrpSpPr>
      <p:grpSpPr/>
      {ORIGINAL_SHAPE_XML}
    </p:spTree>
    {transition}
  </p:cSld>
  {timing}
</p:sld>"#
    )
}

fn passthrough_shape() -> Shape {
    Shape::Passthrough(PassthroughObject {
        id: "2".to_string(),
        label: "sp".to_string(),
        source_part: "ppt/slides/slide1.xml".to_string(),
        raw_bytes: ORIGINAL_SHAPE_XML.as_bytes().to_vec(),
        frame: Some(Rect::new(100000.0, 100000.0, 1000000.0, 1000000.0)),
    })
}

fn session_from_slide_xml(slide_xml: &str, slide: Slide) -> Session {
    let original = build_pptx(slide_xml, None, &[]);
    let mut slide_paths = HashMap::new();
    slide_paths.insert(slide.id.clone(), slide.id.clone());
    let package_rels = vec![Rel {
        id: "rId2".to_string(),
        rel_type: REL_TYPE_MANIFEST.to_string(),
        target: "customXml/item1.xml".to_string(),
        target_mode: None,
    }];
    let mut content_types = ContentTypes::default();
    content_types.defaults.insert(
        "rels".to_string(),
        "application/vnd.openxmlformats-package.relationships+xml".to_string(),
    );
    content_types
        .defaults
        .insert("xml".to_string(), "application/xml".to_string());
    content_types.overrides.insert(
        "/ppt/presentation.xml".to_string(),
        "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"
            .to_string(),
    );
    content_types.overrides.insert(
        "/ppt/slides/slide1.xml".to_string(),
        "application/vnd.openxmlformats-officedocument.presentationml.slide+xml".to_string(),
    );
    content_types.overrides.insert(
        "/ppt/theme/theme1.xml".to_string(),
        "application/vnd.openxmlformats-officedocument.theme+xml".to_string(),
    );
    content_types
        .overrides
        .insert("/customXml/item1.xml".to_string(), CT_MANIFEST.to_string());

    Session::new(
        Deck {
            schema_version: 1,
            id: "fixture-deck-id".to_string(),
            theme: Theme::default(),
            slides: vec![slide],
            slide_size: None,
            sections: Vec::new(),
            media: MediaStore::default(),
            presenter_settings: slides_core::PresenterSettings::default(),
            template: None,
            layouts: Vec::new(),
            master: Master::default(),
            comments: Vec::new(),
        },
        original,
        package_rels,
        content_types,
        slide_paths,
        HashMap::new(),
        None,
        LossLedger::new(),
    )
}

#[test]
fn save_no_edit_keeps_byte_identical() {
    let slide_xml = slide_with_transition_and_timing(
        Some(r#"<p:transition spd="500"><p:fade/></p:transition>"#),
        None,
    );
    let slide = Slide {
        background: None,
        id: "ppt/slides/slide1.xml".to_string(),
        notes: String::new(),
        shapes: vec![passthrough_shape()],
        animation: None,
        transition: Some(Transition::new(TransitionKind::Fade, 500)),
        rich_notes: None,
        layout_ref: None,
        reduce_motion: None,
        rehearsed_duration_ms: None,
    };
    let session = session_from_slide_xml(&slide_xml, slide);
    let saved = save(&session).expect("save should succeed");

    let original_entries = zip_entries(&session.original_bytes);
    let saved_entries = zip_entries(&saved);
    assert_eq!(original_entries, saved_entries);

    for name in original_entries {
        if name == "[Content_Types].xml" || name == "customXml/item1.xml" {
            continue;
        }
        assert_eq!(
            entry_bytes(&session.original_bytes, &name),
            entry_bytes(&saved, &name),
            "{name} should be byte-identical"
        );
    }
}

#[test]
fn save_edits_transition_preserves_other_parts() {
    let slide_xml = slide_with_transition_and_timing(
        Some(r#"<p:transition spd="500"><p:fade/></p:transition>"#),
        None,
    );
    let slide = Slide {
        background: None,
        id: "ppt/slides/slide1.xml".to_string(),
        notes: String::new(),
        shapes: vec![passthrough_shape()],
        animation: None,
        transition: Some(Transition::new(TransitionKind::Push, 750)),
        rich_notes: None,
        layout_ref: None,
        reduce_motion: None,
        rehearsed_duration_ms: None,
    };
    let mut session = session_from_slide_xml(&slide_xml, slide);
    session.mark_slide_dirty("ppt/slides/slide1.xml");
    let saved = save(&session).expect("save should succeed");

    for name in zip_entries(&session.original_bytes) {
        if name == "[Content_Types].xml"
            || name == "customXml/item1.xml"
            || name == "ppt/slides/slide1.xml"
        {
            continue;
        }
        assert_eq!(
            entry_bytes(&session.original_bytes, &name),
            entry_bytes(&saved, &name),
            "{name} should be byte-identical"
        );
    }

    let original_slide = String::from_utf8(entry_bytes(
        &session.original_bytes,
        "ppt/slides/slide1.xml",
    ))
    .unwrap();
    let saved_slide = String::from_utf8(entry_bytes(&saved, "ppt/slides/slide1.xml")).unwrap();
    assert!(
        saved_slide.contains("<p:push/>"),
        "saved slide should have push transition"
    );
    assert!(
        !saved_slide.contains("<p:fade/>"),
        "saved slide should not have old fade transition"
    );
    assert!(
        saved_slide.contains(r#"spd="750""#),
        "saved transition should use new duration"
    );
    assert_ne!(
        original_slide, saved_slide,
        "edited slide should have changed"
    );
}

#[test]
fn save_edits_animation_patches_timing() {
    let slide_xml = slide_with_transition_and_timing(None, None);
    let slide = Slide {
        background: None,
        id: "ppt/slides/slide1.xml".to_string(),
        notes: String::new(),
        shapes: vec![passthrough_shape()],
        animation: Some(Animation::new(vec![BuildStep::new(
            0,
            BuildEffect::Fade,
            500,
        )])),
        transition: None,
        rich_notes: None,
        layout_ref: None,
        reduce_motion: None,
        rehearsed_duration_ms: None,
    };
    let mut session = session_from_slide_xml(&slide_xml, slide);
    session.mark_slide_dirty("ppt/slides/slide1.xml");
    let saved = save(&session).expect("save should succeed");

    let saved_slide = String::from_utf8(entry_bytes(&saved, "ppt/slides/slide1.xml")).unwrap();
    assert!(
        saved_slide.contains("<p:timing>"),
        "saved slide should have p:timing"
    );
    assert!(
        saved_slide.contains(r#"filter="fade""#),
        "timing should reflect fade effect"
    );
    assert!(
        saved_slide.contains(r#"spid="2""#),
        "timing should target the shape's cNvPr id"
    );
}

#[test]
fn clear_transition_then_save() {
    let slide_xml = slide_with_transition_and_timing(
        Some(r#"<p:transition spd="500"><p:fade/></p:transition>"#),
        None,
    );
    let slide = Slide {
        background: None,
        id: "ppt/slides/slide1.xml".to_string(),
        notes: String::new(),
        shapes: vec![passthrough_shape()],
        animation: None,
        transition: None,
        rich_notes: None,
        layout_ref: None,
        reduce_motion: None,
        rehearsed_duration_ms: None,
    };
    let mut session = session_from_slide_xml(&slide_xml, slide);
    session.mark_slide_dirty("ppt/slides/slide1.xml");
    let saved = save(&session).expect("save should succeed");

    let saved_slide = String::from_utf8(entry_bytes(&saved, "ppt/slides/slide1.xml")).unwrap();
    assert!(
        !saved_slide.contains("<p:transition"),
        "cleared transition should be removed"
    );
}

#[test]
fn save_morph_transition_round_trips() {
    // Start from a slide carrying a fade transition; the model switches to
    // Morph. Saving must emit a `p:morph` element with the model duration.
    let slide_xml = slide_with_transition_and_timing(
        Some(r#"<p:transition spd="500"><p:fade/></p:transition>"#),
        None,
    );
    let slide = Slide {
        background: None,
        id: "ppt/slides/slide1.xml".to_string(),
        notes: String::new(),
        shapes: vec![passthrough_shape()],
        animation: None,
        transition: Some(Transition::new(TransitionKind::Morph, 800)),
        rich_notes: None,
        layout_ref: None,
        reduce_motion: None,
        rehearsed_duration_ms: None,
    };
    let mut session = session_from_slide_xml(&slide_xml, slide);
    session.mark_slide_dirty("ppt/slides/slide1.xml");
    let saved = save(&session).expect("save should succeed");

    let saved_slide = String::from_utf8(entry_bytes(&saved, "ppt/slides/slide1.xml")).unwrap();
    assert!(
        saved_slide.contains(r#"<p:morph option="byObject"/>"#),
        "saved slide should emit a p:morph transition"
    );
    assert!(
        saved_slide.contains(r#"spd="800""#),
        "saved morph transition should use the model duration"
    );
    assert!(
        !saved_slide.contains("<p:fade/>"),
        "saved slide should not keep the old fade transition"
    );
}

#[test]
fn save_morph_preserves_other_parts() {
    let original_transition = r#"<p:transition spd="500"><p:fade/></p:transition>"#;
    let slide_xml = slide_with_transition_and_timing(Some(original_transition), None);
    let slide = Slide {
        background: None,
        id: "ppt/slides/slide1.xml".to_string(),
        notes: String::new(),
        shapes: vec![passthrough_shape()],
        animation: None,
        transition: Some(Transition::new(TransitionKind::Morph, 750)),
        rich_notes: None,
        layout_ref: None,
        reduce_motion: None,
        rehearsed_duration_ms: None,
    };
    let mut session = session_from_slide_xml(&slide_xml, slide);
    session.mark_slide_dirty("ppt/slides/slide1.xml");
    let saved = save(&session).expect("save should succeed");

    // Every part except the edited slide (and the rewritten manifest/content
    // types) must be byte-identical to the original package.
    for name in zip_entries(&session.original_bytes) {
        if name == "[Content_Types].xml"
            || name == "customXml/item1.xml"
            || name == "ppt/slides/slide1.xml"
        {
            continue;
        }
        assert_eq!(
            entry_bytes(&session.original_bytes, &name),
            entry_bytes(&saved, &name),
            "{name} should be byte-identical"
        );
    }

    // Within the edited slide, only the transition element should have
    // changed: the rest of the XML is unchanged.
    let original_slide = String::from_utf8(entry_bytes(
        &session.original_bytes,
        "ppt/slides/slide1.xml",
    ))
    .unwrap();
    let saved_slide = String::from_utf8(entry_bytes(&saved, "ppt/slides/slide1.xml")).unwrap();
    let expected_slide = original_slide.replace(
        original_transition,
        r#"<p:transition spd="750"><p:morph option="byObject"/></p:transition>"#,
    );
    assert_eq!(
        saved_slide, expected_slide,
        "only the transition element should differ"
    );
}

#[test]
fn load_save_morph_byte_identical() {
    // Load a deck whose only slide uses a p:morph transition, then save with
    // no edits. The morph transition is modeled, so nothing is dirty and the
    // whole package must round-trip byte-for-byte.
    let slide_xml = slide_with_transition_and_timing(
        Some(r#"<p:transition spd="500"><p:morph option="byObject"/></p:transition>"#),
        None,
    );
    let original = build_pptx(&slide_xml, None, &[]);
    let session = load(&original).expect("load should succeed");
    assert_eq!(
        session.deck().slides[0]
            .transition
            .as_ref()
            .expect("morph should be modeled on load"),
        &Transition::new(TransitionKind::Morph, 500),
    );

    let saved = save(&session).expect("save should succeed");
    assert_eq!(
        zip_entries(&original),
        zip_entries(&saved),
        "no-edit save must not change the part set"
    );
    for name in zip_entries(&original) {
        if name == "[Content_Types].xml" || name == "customXml/item1.xml" {
            continue;
        }
        assert_eq!(
            entry_bytes(&original, &name),
            entry_bytes(&saved, &name),
            "{name} should be byte-identical after a no-edit save"
        );
    }
}
