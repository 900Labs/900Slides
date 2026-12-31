//! Tests for PPTX table load/save (Wave 3, components 3 & 4).

use std::collections::HashSet;
use std::io::Write;

use slides_core::{
    BorderEdge, CellAlign, Color, DashStyle, Fill, Link, ParagraphAlignment, ParagraphSpacing,
    Rect, ResizeTable, SetCellText, Shape, TabAlignment, TabStop, TableBorders, VerticalAlign,
};
use zip::write::{FileOptions, ZipWriter};

use crate::{load, save};

const P_NS: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const REL_TYPE_MANIFEST: &str = "http://900labs.github.io/900Slides/1.0/relationships/manifest";
const CT_MANIFEST: &str = "application/vnd.900labs.900slides.manifest+xml";

const COL_W: u32 = 2_133_600;
const ROW_H: u32 = 609_600;

/// Builds a PPTX package with one slide whose `<p:spTree>` body is `body`.
fn build_single_slide(body: &str) -> Vec<u8> {
    build_package(&[slide_wrapper(body)])
}

/// Builds a PPTX package with two slides carrying the given spTree bodies.
fn build_two_slides(body1: &str, body2: &str) -> Vec<u8> {
    build_package(&[slide_wrapper(body1), slide_wrapper(body2)])
}

fn build_package(slide_xmls: &[String]) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut buf);
        let options =
            FileOptions::<()>::default().compression_method(zip::CompressionMethod::Deflated);

        writer.start_file("[Content_Types].xml", options).unwrap();
        writer
            .write_all(content_types_xml(slide_xmls.len()).as_bytes())
            .unwrap();

        writer.start_file("_rels/.rels", options).unwrap();
        writer.write_all(package_rels_xml().as_bytes()).unwrap();

        writer.start_file("ppt/presentation.xml", options).unwrap();
        writer
            .write_all(presentation_xml(slide_xmls.len()).as_bytes())
            .unwrap();

        writer
            .start_file("ppt/_rels/presentation.xml.rels", options)
            .unwrap();
        writer
            .write_all(presentation_rels_xml(slide_xmls.len()).as_bytes())
            .unwrap();

        for (i, xml) in slide_xmls.iter().enumerate() {
            let n = i + 1;
            writer
                .start_file(format!("ppt/slides/slide{n}.xml"), options)
                .unwrap();
            writer.write_all(xml.as_bytes()).unwrap();
        }

        writer.start_file("ppt/theme/theme1.xml", options).unwrap();
        writer.write_all(theme_xml().as_bytes()).unwrap();

        writer.start_file("customXml/item1.xml", options).unwrap();
        writer.write_all(manifest_xml().as_bytes()).unwrap();

        writer.finish().unwrap();
    }
    buf.into_inner()
}

fn content_types_xml(slides: usize) -> String {
    let mut overrides = String::new();
    for n in 1..=slides {
        overrides.push_str(&format!(
            "<Override PartName=\"/ppt/slides/slide{n}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slide+xml\"/>"
        ));
    }
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/ppt/presentation.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/>
  {overrides}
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

fn presentation_rels_xml(slides: usize) -> String {
    let mut rels = String::new();
    for n in 1..=slides {
        rels.push_str(&format!(
            "<Relationship Id=\"rId{n}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide\" Target=\"slides/slide{n}.xml\"/>"
        ));
    }
    rels.push_str(
        "<Relationship Id=\"rIdTheme\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme\" Target=\"theme/theme1.xml\"/>",
    );
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  {rels}
</Relationships>"#
    )
}

fn presentation_xml(slides: usize) -> String {
    let mut ids = String::new();
    for n in 1..=slides {
        ids.push_str(&format!(
            "<p:sldId id=\"{}\" r:id=\"rId{n}\"/>",
            256 + n - 1
        ));
    }
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:presentation xmlns:p="{P_NS}" xmlns:a="{A_NS}" xmlns:r="{R_NS}">
  <p:sldIdLst>
    {ids}
  </p:sldIdLst>
</p:presentation>"#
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

/// A header cell (centered, blue fill).
fn header_tc(text: &str) -> String {
    format!(
        r#"<a:tc>
  <a:txBody><a:bodyPr/><a:lstStyle/><a:p><a:pPr algn="ctr"/><a:r><a:rPr lang="en-US"/><a:t>{text}</a:t></a:r></a:p></a:txBody>
  <a:tcPr><a:solidFill><a:srgbClr val="4472C4"/></a:solidFill></a:tcPr>
</a:tc>"#
    )
}

/// A plain cell (left aligned by default), with optional fill hex.
fn plain_tc(text: &str, fill_hex: Option<&str>, algn: Option<&str>) -> String {
    let ppr = match algn {
        Some(a) => format!("<a:pPr algn=\"{a}\"/>"),
        None => String::new(),
    };
    let fill = match fill_hex {
        Some(hex) => format!("<a:solidFill><a:srgbClr val=\"{hex}\"/></a:solidFill>"),
        None => String::new(),
    };
    format!(
        r#"<a:tc>
  <a:txBody><a:bodyPr/><a:lstStyle/><a:p>{ppr}<a:r><a:rPr lang="en-US"/><a:t>{text}</a:t></a:r></a:p></a:txBody>
  <a:tcPr>{fill}</a:tcPr>
</a:tc>"#
    )
}

/// Builds the body of a 3x3 table graphicFrame fixture.
fn table_body() -> String {
    let mut grid = String::new();
    for _ in 0..3 {
        grid.push_str(&format!("<a:gridCol w=\"{COL_W}\"/>"));
    }

    let row0 = format!(
        "<a:tr h=\"{ROW_H}\">{}{}{}</a:tr>",
        header_tc("Name"),
        header_tc("Value"),
        header_tc("Note"),
    );
    let row1 = format!(
        "<a:tr h=\"{ROW_H}\">{}{}{}</a:tr>",
        plain_tc("Alpha", None, None),
        plain_tc("1", Some("FFE699"), None),
        plain_tc("x", None, Some("r")),
    );
    // Row 2, cell 0 carries a left red dashed edge and a bottom green edge.
    let bordered = r#"<a:tc>
  <a:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang="en-US"/><a:t>Beta</a:t></a:r></a:p></a:txBody>
  <a:tcPr><a:lnL w="9525"><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill><a:prstDash val="dash"/></a:lnL><a:lnB w="9525"><a:solidFill><a:srgbClr val="00B050"/></a:solidFill></a:lnB></a:tcPr>
</a:tc>"#
        .to_string();
    let row2 = format!(
        "<a:tr h=\"{ROW_H}\">{}{}{}</a:tr>",
        bordered,
        plain_tc("2", None, None),
        plain_tc("y", None, None),
    );

    format!(
        r#"<p:graphicFrame>
  <p:nvGraphicFramePr><p:cNvPr id="7" name="Table 1"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr>
  <p:xfrm><a:off x="914400" y="914400"/><a:ext cx="6400800" cy="1828800"/></p:xfrm>
  <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table">
    <a:tbl>
      <a:tblPr firstRow="1" bandRow="1"/>
      <a:tblGrid>{grid}</a:tblGrid>
      {row0}{row1}{row2}
    </a:tbl>
  </a:graphicData></a:graphic>
</p:graphicFrame>"#
    )
}

fn build_table_pptx() -> Vec<u8> {
    build_single_slide(&table_body())
}

// ---------------------------------------------------------------------------
// Load
// ---------------------------------------------------------------------------

#[test]
fn load_extracts_table_shape() {
    let original = build_table_pptx();
    let session = load(&original).expect("load should succeed");
    let slide = &session.deck().slides[0];
    assert_eq!(slide.shapes.len(), 1);

    let table = match &slide.shapes[0] {
        Shape::Table(t) => t,
        _ => panic!("expected a table shape, got {:?}", slide.shapes[0]),
    };
    assert!(table.header_row, "header_row should be detected");
    assert_eq!(
        table.column_widths,
        vec![COL_W as f64, COL_W as f64, COL_W as f64]
    );
    assert_eq!(table.row_count(), 3);
    assert_eq!(table.col_count(), 3);
    assert_eq!(table.rows[0].height, ROW_H as f64);

    // Header row: centered, blue fill.
    assert_eq!(table.cell(0, 0).unwrap().text, "Name");
    assert_eq!(table.cell(0, 0).unwrap().align, CellAlign::Center);
    assert_eq!(
        table.cell(0, 0).unwrap().fill,
        Some(Fill::Solid(Color::rgb(0x44, 0x72, 0xC4)))
    );

    // (1,0) plain left-aligned, no fill.
    let c = table.cell(1, 0).unwrap();
    assert_eq!(c.text, "Alpha");
    assert_eq!(c.align, CellAlign::Left);
    assert!(c.fill.is_none());
    assert!(c.borders.is_none());

    // (1,1) yellow fill.
    assert_eq!(
        table.cell(1, 1).unwrap().fill,
        Some(Fill::Solid(Color::rgb(0xFF, 0xE6, 0x99)))
    );

    // (1,2) right aligned.
    assert_eq!(table.cell(1, 2).unwrap().align, CellAlign::Right);
    assert_eq!(table.cell(1, 2).unwrap().text, "x");

    // (2,0) border overrides.
    let c = table.cell(2, 0).unwrap();
    assert_eq!(c.text, "Beta");
    let borders = c.borders.as_ref().expect("cell should carry borders");
    let left = borders.left.as_ref().expect("left edge");
    assert_eq!(left.color, Color::rgb(0xFF, 0x00, 0x00));
    assert_eq!(left.dash, DashStyle::Dash);
    assert!((left.width_emu - 9525.0).abs() < 1e-6);
    let bottom = borders.bottom.as_ref().expect("bottom edge");
    assert_eq!(bottom.color, Color::rgb(0x00, 0xB0, 0x50));
    assert_eq!(bottom.dash, DashStyle::Solid);
    assert!(borders.top.is_none());
    assert!(borders.right.is_none());

    // (2,1) and (2,2) have no borders -> inherit.
    assert!(table.cell(2, 1).unwrap().borders.is_none());
    assert!(table.cell(2, 2).unwrap().borders.is_none());

    // Transform.
    assert_eq!(
        table.transform.frame,
        Rect::new(914_400.0, 914_400.0, 6_400_800.0, 1_828_800.0)
    );
}

#[test]
fn load_clamps_oversized_table_and_warns() {
    // A 51-row, 1-column table exceeds the 50-row cap.
    let mut rows = String::new();
    for i in 0..51 {
        rows.push_str(&format!(
            "<a:tr h=\"100000\"><a:tc><a:txBody><a:bodyPr/><a:lstStyle/>\
             <a:p><a:r><a:t>r{i}</a:t></a:r></a:p></a:txBody><a:tcPr/></a:tc></a:tr>"
        ));
    }
    let body = format!(
        r#"<p:graphicFrame>
  <p:nvGraphicFramePr><p:cNvPr id="7" name="Big"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr>
  <p:xfrm><a:off x="0" y="0"/><a:ext cx="1000000" cy="5000000"/></p:xfrm>
  <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table">
    <a:tbl><a:tblPr/><a:tblGrid><a:gridCol w="1000000"/></a:tblGrid>{rows}</a:tbl>
  </a:graphicData></a:graphic>
</p:graphicFrame>"#
    );

    let pptx = build_single_slide(&body);
    let session = load(&pptx).expect("load should succeed");
    let slide = &session.deck().slides[0];
    let table = match &slide.shapes[0] {
        Shape::Table(t) => t,
        _ => panic!("oversized table should still load as a table (clamped)"),
    };
    assert_eq!(table.row_count(), 50, "rows should be clamped to 50");
    assert_eq!(table.cell(49, 0).unwrap().text, "r49");
    assert!(session
        .loss_ledger()
        .warnings()
        .iter()
        .any(|w| w.message.contains("50x50") && w.message.contains("truncated")));
}

#[test]
fn load_chart_graphic_frame_stays_passthrough() {
    // A graphicFrame whose graphicData is a chart (no a:tbl) must be preserved
    // opaquely, not modeled as a table.
    let body = r#"<p:graphicFrame>
  <p:nvGraphicFramePr><p:cNvPr id="8" name="Chart 1"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr>
  <p:xfrm><a:off x="0" y="0"/><a:ext cx="1000000" cy="1000000"/></p:xfrm>
  <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart">
    <c:chart xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart"/>
  </a:graphicData></a:graphic>
</p:graphicFrame>"#;
    let pptx = build_single_slide(body);
    let session = load(&pptx).expect("load should succeed");
    let slide = &session.deck().slides[0];
    match &slide.shapes[0] {
        Shape::Passthrough(obj) => {
            assert_eq!(obj.label, "graphicFrame");
            let s = String::from_utf8_lossy(&obj.raw_bytes);
            assert!(s.contains("chart"), "chart graphicData should survive");
            // It must NOT be modeled as a table: no <a:tbl element.
            assert!(
                !s.contains("<a:tbl"),
                "chart frame should not contain a table element"
            );
        }
        _ => panic!("chart graphicFrame should be preserved as passthrough"),
    }
}

const RICH_CELL: &str = r#"<a:tc>
  <a:txBody><a:bodyPr/><a:lstStyle/><a:p>
    <a:pPr algn="ctr"/>
    <a:r><a:rPr b="1" i="1" u="sng" strike="sngStrike" baseline="30000" sz="1635">
      <a:solidFill><a:srgbClr val="123456"><a:alpha val="40000"/></a:srgbClr></a:solidFill>
      <a:latin typeface="Menlo"/>
    </a:rPr><a:t xml:space="preserve"> Bold &amp; linked </a:t></a:r>
    <a:br><a:rPr i="1"/></a:br><a:r><a:t>plain &lt;text&gt;</a:t></a:r>
  </a:p><a:p/><a:p><a:pPr algn="r"/><a:r><a:t>last</a:t></a:r></a:p></a:txBody>
  <a:tcPr/>
</a:tc>"#;

fn rich_table_pptx(cell: &str) -> Vec<u8> {
    let legacy_cell = plain_tc("Alpha", None, None);
    build_single_slide(&table_body().replace(&legacy_cell, cell))
}

#[test]
fn rich_cell_preserves_runs_paragraphs_and_links_after_dirty_save() {
    let mut session = load(&rich_table_pptx(RICH_CELL)).expect("load should succeed");
    let slide_id = session.deck().slides[0].id.clone();
    let Shape::Table(table) = &session.deck().slides[0].shapes[0] else {
        panic!("expected a table");
    };
    let cell = table.cell(1, 0).unwrap();
    assert_eq!(cell.text, " Bold & linked \nplain <text>\n\nlast");
    assert_eq!(cell.align, CellAlign::Center);
    let rich = cell.rich_paragraphs().unwrap();
    assert_eq!(rich.len(), 3);
    assert_eq!(rich[0].style.alignment, ParagraphAlignment::Center);
    assert!(rich[1].runs.is_empty());
    assert_eq!(rich[2].style.alignment, ParagraphAlignment::Right);
    let first = &rich[0].runs[0];
    assert_eq!(first.text, " Bold & linked ");
    assert!(first.bold && first.italic && first.underline && first.strikethrough);
    assert!(!first.code, "a monospace font alone is not inline code");
    assert_eq!(first.vertical_align, VerticalAlign::Superscript);
    assert_eq!(first.font_family.as_deref(), Some("Menlo"));
    assert_eq!(first.font_size, Some(1635.0 * 127.0));
    assert_eq!(
        first.color,
        Some(Color {
            r: 0x12,
            g: 0x34,
            b: 0x56,
            a: 102
        })
    );
    let line_break = &rich[0].runs[1];
    assert_eq!(line_break.text, "\n");
    assert!(line_break.italic);
    assert!(!rich[0].runs[2].bold);
    assert!(session.loss_ledger().warnings().is_empty());

    let mut widths = table.column_widths.clone();
    widths[0] += 100_000.0;
    let heights = table.rows.iter().map(|row| row.height).collect();
    let mut edited = rich.to_vec();
    edited[0].runs[0].text = " Edited ".to_string();
    edited[0].runs[0].code = true;
    edited[0].runs[0].link = Some(Link::new("https://example.com/?a=1&b=2").unwrap());
    session
        .execute(Box::new(ResizeTable::new(
            slide_id.clone(),
            0,
            widths.clone(),
            heights,
        )))
        .unwrap();
    session
        .execute(Box::new(SetCellText::new(
            slide_id.clone(),
            0,
            1,
            1,
            "neighbor",
        )))
        .unwrap();
    let saved = save(&session).unwrap();
    let mut reopened = load(&saved).unwrap();
    let Shape::Table(table) = &reopened.deck().slides[0].shapes[0] else {
        panic!("expected a table");
    };
    let Shape::Table(original_table) = &session.deck().slides[0].shapes[0] else {
        panic!("expected a table");
    };
    assert_eq!(table.cell(1, 0), original_table.cell(1, 0));
    assert_eq!(table.cell(1, 1).unwrap().text, "neighbor");
    assert_eq!(table.column_widths, widths);

    reopened
        .execute(Box::new(SetCellText::rich(
            slide_id,
            0,
            1,
            0,
            edited.clone(),
        )))
        .unwrap();
    let mut result = load(&save(&reopened).unwrap()).unwrap();
    // Saving another dirty slide version must reuse the imported link target.
    result
        .execute(Box::new(SetCellText::new(
            result.deck().slides[0].id.clone(),
            0,
            1,
            2,
            "second edit",
        )))
        .unwrap();
    let result = load(&save(&result).unwrap()).unwrap();
    let Shape::Table(table) = &result.deck().slides[0].shapes[0] else {
        panic!("expected a table");
    };
    let cell = table.cell(1, 0).unwrap();
    assert_eq!(cell.rich_paragraphs(), Some(edited.as_slice()));
    assert_eq!(cell.text, " Edited \nplain <text>\n\nlast");
    assert_eq!(table.cell(1, 1).unwrap().text, "neighbor");
    assert_eq!(table.cell(1, 2).unwrap().text, "second edit");
}

#[test]
fn rich_cell_reports_unsupported_native_text_features() {
    let cell = RICH_CELL
        .replace("algn=\"ctr\"", "algn=\"just\"")
        .replace("a:srgbClr val=\"123456\"", "a:schemeClr val=\"accent1\"")
        .replace("</a:srgbClr>", "</a:schemeClr>");
    let session = load(&rich_table_pptx(&cell)).unwrap();
    assert!(session.loss_ledger().warnings().iter().any(|w| w
        .message
        .contains("table cell contains unsupported text formatting")));
}

#[test]
fn rich_cell_warns_for_only_list_properties_that_change_on_save() {
    let standard = r#"<a:pPr lvl="1" marL="720000" indent="-360000"><a:buAutoNum type="arabicPeriod" startAt="1"/></a:pPr>"#;
    for (properties, expects_warning) in [
        (standard.to_string(), false),
        (
            standard.replace(
                r#"<a:buAutoNum type="arabicPeriod" startAt="1"/>"#,
                r#"<a:buChar char="•"/>"#,
            ),
            false,
        ),
        (standard.replace("arabicPeriod", "romanUcPeriod"), true),
        (standard.replace(r#"startAt="1""#, r#"startAt="3""#), true),
        (standard.replace("720000", "812800"), true),
        (standard.replace("-360000", "-160000"), true),
        (
            standard.replace(
                r#"<a:buAutoNum type="arabicPeriod" startAt="1"/>"#,
                r#"<a:buChar char="★"/>"#,
            ),
            true,
        ),
    ] {
        let cell = format!(
            "<a:tc><a:txBody><a:bodyPr/><a:lstStyle/><a:p>{properties}\
             <a:r><a:t>List item</a:t></a:r></a:p></a:txBody><a:tcPr/></a:tc>"
        );
        let session = load(&rich_table_pptx(&cell)).unwrap();
        let warned = session.loss_ledger().warnings().iter().any(|w| {
            w.message
                .contains("table cell contains unsupported text formatting")
        });
        assert_eq!(warned, expects_warning, "{properties}");
    }
}

#[test]
fn table_rewrite_omits_the_indent_that_resets_impress_tab_stops() {
    let fixture = include_bytes!("../../slides-fixtures/fixtures/wave-36-table.pptx");
    let mut session = load(fixture).unwrap();
    let slide = &session.deck().slides[1];
    let index = slide
        .shapes
        .iter()
        .position(|shape| matches!(shape, Shape::Table(_)))
        .unwrap();
    session
        .execute(Box::new(SetCellText::new(
            slide.id.clone(),
            index,
            9,
            4,
            "56",
        )))
        .unwrap();
    let data = save(&session).unwrap();
    let xml = String::from_utf8(entry_bytes(&data, "ppt/slides/slide49.xml")).unwrap();
    let (_, table) = xml.split_once("<a:tbl>").unwrap();
    let table = table.split_once("</a:tbl>").unwrap().0;
    assert_eq!(table.matches("<a:pPr ").count(), 51);
    assert!(!table.contains(r#" indent="0""#));
    assert!(table.contains(r#"<a:tab pos="558800" algn="dec"/>"#));
    assert!(table.contains(r#"<a:tab pos="0" algn="l"/>"#));

    // Unedited text boxes on the fixture can be copied verbatim. Exercise
    // the writer used when those boxes or speaker notes are actually edited.
    let mut writer = quick_xml::Writer::new(Vec::new());
    crate::save::write_paragraph(&mut writer, &Default::default(), &Default::default()).unwrap();
    let text_xml = String::from_utf8(writer.into_inner()).unwrap();
    assert!(text_xml.contains(r#" indent="0""#));
}

#[test]
fn native_cell_spacing_and_tabs_survive_a_dirty_slide_save() {
    let impress = r#"<a:tc><a:txBody><a:bodyPr/><a:lstStyle/><a:p>
      <a:pPr><a:lnSpc><a:spcPct val="100000"/></a:lnSpc>
        <a:tabLst><a:tab pos="0" algn="l"/></a:tabLst></a:pPr>
      <a:r><a:rPr b="1"/><a:t>Neighbor</a:t></a:r>
    </a:p></a:txBody><a:tcPr/></a:tc>"#;
    let diverse = r#"<a:tc><a:txBody><a:bodyPr/><a:lstStyle/>
      <a:p><a:pPr algn="ctr" defTabSz="0">
        <a:lnSpc><a:spcPts val="1234"/></a:lnSpc>
        <a:spcBef><a:spcPts val="0"/></a:spcBef>
        <a:spcAft><a:spcPct val="50000"/></a:spcAft>
        <a:buChar char="•"/>
        <a:tabLst><a:tab pos="-12700" algn="l"/><a:tab pos="144000" algn="ctr"/>
          <a:tab pos="288000" algn="r"/><a:tab pos="432000" algn="dec"/></a:tabLst>
      </a:pPr><a:r><a:rPr i="1"/><a:t xml:space="preserve">  A&#9;B TAB C </a:t></a:r></a:p>
      <a:p><a:pPr defTabSz="360000"><a:lnSpc><a:spcPct val="0"/></a:lnSpc>
        <a:spcBef><a:spcPct val="75250"/></a:spcBef><a:spcAft><a:spcPts val="300"/></a:spcAft>
        <a:tabLst/></a:pPr></a:p>
      <a:p><a:pPr defTabSz="720000"/><a:r><a:t>Last</a:t></a:r></a:p>
    </a:txBody><a:tcPr/></a:tc>"#
        .replace(" TAB ", "\t");
    let slide_xml = table_body()
        .replace(&plain_tc("Alpha", None, None), &diverse)
        .replace(&plain_tc("1", Some("FFE699"), None), impress);
    let mut session = load(&build_single_slide(&slide_xml)).unwrap();
    assert!(session.loss_ledger().is_empty());
    let slide = &session.deck().slides[0];
    let slide_id = slide.id.clone();
    let Shape::Table(table) = &slide.shapes[0] else {
        panic!("expected a table");
    };
    let neighbor = table.cell(1, 1).unwrap().clone();
    let impress_style = &neighbor.rich_paragraphs().unwrap()[0].style;
    assert_eq!(
        impress_style.line_spacing,
        Some(ParagraphSpacing::Percent(100_000))
    );
    assert_eq!(
        impress_style.tab_stops,
        Some(vec![TabStop {
            position: 0,
            alignment: TabAlignment::Left
        }])
    );
    let mut edited = table
        .cell(1, 0)
        .unwrap()
        .rich_paragraphs()
        .unwrap()
        .to_vec();
    assert_eq!(edited.len(), 3);
    assert_eq!(edited[0].runs[0].text, "  A\tB\tC ");
    assert!(edited[0].runs[0].italic);
    let style = &edited[0].style;
    assert_eq!(style.alignment, ParagraphAlignment::Center);
    assert_eq!(style.line_spacing, Some(ParagraphSpacing::Points(1_234)));
    assert_eq!(style.space_before, Some(ParagraphSpacing::Points(0)));
    assert_eq!(style.space_after, Some(ParagraphSpacing::Percent(50_000)));
    assert_eq!(style.default_tab_size, Some(0));
    assert_eq!(
        style.tab_stops.as_deref(),
        Some(
            [
                TabStop {
                    position: -12_700,
                    alignment: TabAlignment::Left
                },
                TabStop {
                    position: 144_000,
                    alignment: TabAlignment::Center
                },
                TabStop {
                    position: 288_000,
                    alignment: TabAlignment::Right
                },
                TabStop {
                    position: 432_000,
                    alignment: TabAlignment::Decimal
                },
            ]
            .as_slice()
        )
    );
    assert_eq!(edited[1].style.tab_stops, Some(Vec::new()));
    assert_eq!(
        edited[1].style.line_spacing,
        Some(ParagraphSpacing::Percent(0))
    );
    assert_eq!(
        edited[1].style.space_before,
        Some(ParagraphSpacing::Percent(75_250))
    );
    assert_eq!(
        edited[1].style.space_after,
        Some(ParagraphSpacing::Points(300))
    );
    assert_eq!(edited[1].style.default_tab_size, Some(360_000));
    assert_eq!(edited[2].style.tab_stops, None);
    assert_eq!(edited[2].style.line_spacing, None);
    assert_eq!(edited[2].style.default_tab_size, Some(720_000));
    assert_eq!(impress_style.default_tab_size, None);

    edited[0].runs[0].text.push('!');
    session
        .execute(Box::new(SetCellText::rich(
            slide_id,
            0,
            1,
            0,
            edited.clone(),
        )))
        .unwrap();
    let bytes = save(&session).unwrap();
    let xml = String::from_utf8(entry_bytes(&bytes, "ppt/slides/slide1.xml")).unwrap();
    assert!(xml.contains(r#" indent="-360000""#));
    assert!(xml.contains(concat!(
        r#"<a:lnSpc><a:spcPts val="1234"/></a:lnSpc>"#,
        r#"<a:spcBef><a:spcPts val="0"/></a:spcBef>"#,
        r#"<a:spcAft><a:spcPct val="50000"/></a:spcAft>"#,
        r#"<a:buChar char="•"/><a:tabLst>"#,
    )));
    let reopened = load(&bytes).unwrap();
    assert!(reopened.loss_ledger().is_empty());
    let Shape::Table(table) = &reopened.deck().slides[0].shapes[0] else {
        panic!("expected a table");
    };
    assert_eq!(
        table.cell(1, 0).unwrap().rich_paragraphs(),
        Some(edited.as_slice())
    );
    assert_eq!(table.cell(1, 1), Some(&neighbor));
}

#[test]
fn malformed_cell_layout_warns_but_imports_usable_text_and_layout_values() {
    let cell = r#"<a:tc><a:txBody><a:bodyPr/><a:lstStyle/><a:p>
      <a:pPr defTabSz="invalid"><a:lnSpc><a:spcPct val="invalid"/></a:lnSpc>
        <a:spcBef/><a:spcAft><a:spcPts val="0"/></a:spcAft>
        <a:tabLst><a:tab pos="0" algn="invalid"/><a:tab pos="123" algn="dec"/></a:tabLst>
      </a:pPr><a:r><a:t>Text</a:t></a:r>
    </a:p></a:txBody><a:tcPr/></a:tc>"#;
    let session = load(&rich_table_pptx(cell)).unwrap();
    assert_eq!(session.loss_ledger().len(), 1);
    assert!(session.loss_ledger().warnings()[0]
        .message
        .contains("spacing or tab settings"));
    let Shape::Table(table) = &session.deck().slides[0].shapes[0] else {
        panic!("expected a table");
    };
    let cell = table.cell(1, 0).unwrap();
    assert_eq!(cell.text, "Text");
    let style = &cell.rich_paragraphs().unwrap()[0].style;
    assert_eq!(style.line_spacing, None);
    assert_eq!(style.space_before, None);
    assert_eq!(style.space_after, Some(ParagraphSpacing::Points(0)));
    assert_eq!(style.default_tab_size, None);
    assert_eq!(
        style.tab_stops,
        Some(vec![TabStop {
            position: 123,
            alignment: TabAlignment::Decimal
        }])
    );
}

#[test]
fn inherited_cell_layout_still_warns_when_it_cannot_be_round_tripped() {
    let cell = r#"<a:tc><a:txBody><a:bodyPr/><a:lstStyle>
      <a:lvl1pPr defTabSz="144000"><a:lnSpc><a:spcPct val="50000"/></a:lnSpc>
        <a:tabLst><a:tab pos="144000" algn="l"/></a:tabLst></a:lvl1pPr>
    </a:lstStyle><a:p><a:r><a:t>Text</a:t></a:r></a:p></a:txBody><a:tcPr/></a:tc>"#;
    let session = load(&rich_table_pptx(cell)).unwrap();
    assert_eq!(session.loss_ledger().len(), 1);
    assert!(session.loss_ledger().warnings()[0]
        .message
        .contains("table cell contains unsupported text formatting"));
}

// ---------------------------------------------------------------------------
// Save round-trip
// ---------------------------------------------------------------------------

#[test]
fn save_edits_cell_text_and_column_widths() {
    let original = build_table_pptx();
    let mut session = load(&original).expect("load should succeed");
    let slide_id = "ppt/slides/slide1.xml".to_string();

    session
        .execute(Box::new(SetCellText::new(
            slide_id.clone(),
            0,
            0,
            0,
            "Renamed",
        )))
        .expect("set cell text");

    let table = match &session.deck().slides[0].shapes[0] {
        Shape::Table(t) => t,
        _ => panic!("table"),
    };
    let new_widths: Vec<f64> = table.column_widths.iter().map(|w| w + 100_000.0).collect();
    let new_heights: Vec<f64> = table.rows.iter().map(|r| r.height).collect();
    session
        .execute(Box::new(ResizeTable::new(
            slide_id.clone(),
            0,
            new_widths.clone(),
            new_heights,
        )))
        .expect("resize table");

    let saved = save(&session).expect("save should succeed");
    let again = load(&saved).expect("reload should succeed");
    let table = match &again.deck().slides[0].shapes[0] {
        Shape::Table(t) => t,
        _ => panic!("table after reload"),
    };
    assert_eq!(table.cell(0, 0).unwrap().text, "Renamed");
    assert_eq!(table.column_widths, new_widths);
    // Untouched cells survive.
    assert_eq!(table.cell(1, 1).unwrap().text, "1");
    assert_eq!(
        table.cell(0, 1).unwrap().fill,
        Some(Fill::Solid(Color::rgb(0x44, 0x72, 0xC4)))
    );
}

// ---------------------------------------------------------------------------
// Lossless passthrough (§4.9)
// ---------------------------------------------------------------------------

#[test]
fn untouched_table_slide_is_byte_identical() {
    // Slide 1 carries a table; slide 2 carries a plain text box. Editing slide
    // 2's text must leave slide 1 (and every other part) byte-for-byte identical.
    let original = build_two_slides(&table_body(), &text_box_body("Original"));

    let mut session = load(&original).expect("load should succeed");
    let slide2 = "ppt/slides/slide2.xml".to_string();
    session
        .execute(Box::new(slides_core::EditText::new(
            slide2.clone(),
            0,
            0,
            vec![slides_core::Run::new("Edited")],
        )))
        .expect("edit slide 2");

    let saved = save(&session).expect("save should succeed");

    // Every part except slide2 (and the regenerated manifest/content-types)
    // must be byte-identical. Crucially, the table slide1 is untouched.
    for name in zip_entries(&original) {
        if name == "ppt/slides/slide2.xml"
            || name == "[Content_Types].xml"
            || name == "customXml/item1.xml"
        {
            continue;
        }
        assert_eq!(
            entry_bytes(&original, &name),
            entry_bytes(&saved, &name),
            "{name} should be byte-identical (§4.9)"
        );
    }

    // slide2 changed.
    let edited = String::from_utf8(entry_bytes(&saved, "ppt/slides/slide2.xml")).unwrap();
    assert!(edited.contains("Edited"));
}

#[test]
fn save_no_edit_keeps_table_slide_byte_identical() {
    // Loading and saving without any edit must reproduce the package (except
    // the manifest/content-types) byte-for-byte.
    let original = build_table_pptx();
    let session = load(&original).expect("load should succeed");
    let saved = save(&session).expect("save should succeed");

    for name in zip_entries(&original) {
        if name == "[Content_Types].xml" || name == "customXml/item1.xml" {
            continue;
        }
        assert_eq!(
            entry_bytes(&original, &name),
            entry_bytes(&saved, &name),
            "{name} should be byte-identical with no edits"
        );
    }
}

fn text_box_body(text: &str) -> String {
    format!(
        r#"<p:sp>
  <p:nvSpPr><p:cNvPr id="2" name="TextBox 1"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr>
  <p:spPr><a:xfrm><a:off x="914400" y="457200"/><a:ext cx="4572000" cy="762000"/></a:xfrm></p:spPr>
  <p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>{text}</a:t></a:r></a:p></p:txBody>
</p:sp>"#
    )
}

#[test]
fn inserted_table_round_trips() {
    // Inserting a brand-new table onto a blank slide and saving must reload it
    // as a table with the same structure.
    let blank = crate::create_blank_pptx();
    let mut session = load(&blank).expect("load blank");
    let slide_id = "ppt/slides/slide1.xml".to_string();

    let mut table = slides_core::TableShape::default_grid(
        2,
        2,
        Rect::new(1_000_000.0, 1_000_000.0, 4_000_000.0, 1_000_000.0),
    );
    table.header_row = true;
    table.cell_mut(0, 0).unwrap().text = "A".to_string();
    table.cell_mut(0, 0).unwrap().align = CellAlign::Center;
    table.cell_mut(1, 1).unwrap().borders = Some(TableBorders {
        top: Some(BorderEdge {
            color: Color::rgb(0, 0, 0),
            width_emu: 9525.0,
            dash: DashStyle::Dot,
        }),
        bottom: None,
        left: None,
        right: None,
    });

    session
        .execute(Box::new(slides_core::AddTable::new(
            slide_id.clone(),
            table,
        )))
        .expect("add table");

    let saved = save(&session).expect("save");
    let again = load(&saved).expect("reload");
    let tbl = match &again.deck().slides[0]
        .shapes
        .iter()
        .find(|s| matches!(s, Shape::Table(_)))
        .unwrap()
    {
        Shape::Table(t) => t,
        _ => unreachable!(),
    };
    assert_eq!(tbl.row_count(), 2);
    assert_eq!(tbl.col_count(), 2);
    assert!(tbl.header_row);
    assert_eq!(tbl.cell(0, 0).unwrap().text, "A");
    assert_eq!(tbl.cell(0, 0).unwrap().align, CellAlign::Center);
    let top = tbl
        .cell(1, 1)
        .unwrap()
        .borders
        .as_ref()
        .unwrap()
        .top
        .as_ref();
    assert_eq!(top.unwrap().dash, DashStyle::Dot);
}
