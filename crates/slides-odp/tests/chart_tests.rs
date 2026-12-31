//! Public ODP chart conversion tests with procedural data.

use std::io::{Cursor, Read, Write};

use slides_core::{
    CategorySeries, ChartData, ChartShape, ChartType, Deck, Rect, Shape, Slide, Transform,
};
use slides_odp::{export_warnings, load_with_warnings, save};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

const CHART_FRAME: Rect = Rect::new(360_000.0, 720_000.0, 4_320_000.0, 3_600_000.0);
const MIMETYPE: &str = "application/vnd.oasis.opendocument.presentation";
const PRESENTATION: &str = r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0" xmlns:xlink="http://www.w3.org/1999/xlink">
<office:body><office:presentation><draw:page draw:name="Chart">
<draw:frame svg:x="1cm" svg:y="2cm" svg:width="12cm" svg:height="10cm"><draw:object xlink:href="Object 1/"/></draw:frame>
</draw:page></office:presentation></office:body></office:document-content>"#;
const EMBEDDED_CHART: &str = r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:chart="urn:oasis:names:tc:opendocument:xmlns:chart:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0">
<office:automatic-styles>
<style:style style:name="OfficeChart" style:family="chart"><style:chart-properties chart:vertical="false" chart:stacked="false"/></style:style>
</office:automatic-styles>
<office:body><office:chart><chart:chart chart:class="chart:bar" chart:style-name="OfficeChart">
<chart:title><text:p>Local &amp; editable</text:p></chart:title>
<chart:plot-area>
<chart:axis chart:dimension="x"><chart:title><text:p>Axis only</text:p></chart:title><chart:categories table:cell-range-address="local-table.$C$2:.$C$3"/></chart:axis>
<chart:axis chart:dimension="y"/>
<chart:series chart:class="chart:bar" chart:label-cell-address="local-table.$A$1" chart:values-cell-range-address="local-table.$B$2:.$B$3"/>
</chart:plot-area>
<table:table table:name="local-table">
<table:table-header-rows><table:table-row><table:table-cell office:value-type="string" office:string-value="Series name"/></table:table-row></table:table-header-rows>
<table:table-row>
<table:table-cell/><table:table-cell office:value-type="float" office:value="-3.5"><text:p>Different display text</text:p></table:table-cell>
<table:table-cell office:value-type="string"><text:p>Observe</text:p></table:table-cell>
</table:table-row>
<table:table-row>
<table:table-cell/><table:table-cell office:value-type="float" office:value="1.25E2"/>
<table:table-cell office:value-type="string"><text:p>Act<text:s/>now</text:p></table:table-cell>
</table:table-row>
</table:table>
</chart:chart></office:chart></office:body></office:document-content>"#;

fn fixture(chart: &str) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (path, xml) in [
        ("mimetype", MIMETYPE),
        ("content.xml", PRESENTATION),
        ("Object 1/content.xml", chart),
    ] {
        zip.start_file(path, SimpleFileOptions::default()).unwrap();
        zip.write_all(xml.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn category_data() -> ChartData {
    ChartData::Category {
        categories: vec!["Prepare & share".into(), "  Practise\tmore".into()],
        series: vec![CategorySeries {
            name: "Invented lesson counts".into(),
            values: vec![-3.5, 125.0],
        }],
    }
}

fn deck_with_chart(chart_type: ChartType) -> Deck {
    let mut deck = Deck::new();
    let chart = ChartShape::new(
        Transform {
            frame: CHART_FRAME,
            rotation: 0.0,
        },
        chart_type,
        category_data(),
        Some("<Invented> chart".into()),
    )
    .unwrap();
    deck.slides.push(Slide {
        id: "chart".into(),
        shapes: vec![Shape::Chart(chart)],
        ..Slide::default()
    });
    deck
}

#[test]
fn imports_explicit_local_cell_ranges_and_editable_chart_data() {
    let (deck, warnings) = load_with_warnings(&fixture(EMBEDDED_CHART)).unwrap();
    let [Shape::Chart(chart)] = deck.slides[0].shapes.as_slice() else {
        panic!("expected editable chart, warnings: {warnings:?}");
    };
    assert_eq!(chart.transform.frame, CHART_FRAME);
    assert_eq!(chart.chart_type, ChartType::Column);
    assert_eq!(chart.title.as_deref(), Some("Local & editable"));
    assert_eq!(
        chart.data,
        ChartData::Category {
            categories: vec!["Observe".into(), "Act now".into()],
            series: vec![CategorySeries {
                name: "Series name".into(),
                values: vec![-3.5, 125.0]
            }],
        }
    );
}

#[test]
fn unsupported_charts_still_use_the_labeled_placeholder() {
    for unsupported in [
        EMBEDDED_CHART.replace(r#"chart:stacked="false""#, r#"chart:stacked="true""#),
        EMBEDDED_CHART.replace(
            r#"chart:style-name="OfficeChart""#,
            r#"chart:style-name="MissingStyle""#,
        ),
        EMBEDDED_CHART.replace("local-table.$B$2:.$B$3", "ExternalTable.$B$2:.$B$3"),
        EMBEDDED_CHART.replace("1.25E2", "NaN"),
    ] {
        let (deck, warnings) = load_with_warnings(&fixture(&unsupported)).unwrap();
        let [Shape::TextBox(text)] = deck.slides[0].shapes.as_slice() else {
            panic!("unsupported chart was not replaced by a labeled placeholder");
        };
        assert_eq!(text.paragraphs[0].runs[0].text, "Chart: Local & editable");
        assert!(warnings
            .iter()
            .any(|warning| warning.message.contains("placeholder")));
    }
    let deck = deck_with_chart(ChartType::Line);
    assert!(export_warnings(&deck)
        .iter()
        .any(|warning| warning.message.contains("placeholder")));
    let (loaded, _) = load_with_warnings(&save(&deck).unwrap()).unwrap();
    assert!(matches!(
        loaded.slides[0].shapes.as_slice(),
        [Shape::TextBox(_)]
    ));
}

#[test]
fn writes_deterministic_odf_embedded_charts_and_round_trips_both_orientations() {
    for chart_type in [ChartType::Bar, ChartType::Column] {
        let deck = deck_with_chart(chart_type);
        assert!(!export_warnings(&deck)
            .iter()
            .any(|warning| warning.message.contains("placeholder")));
        let bytes = save(&deck).unwrap();
        assert_eq!(save(&deck).unwrap(), bytes);
        let mut zip = ZipArchive::new(Cursor::new(&bytes)).unwrap();
        let mut manifest = String::new();
        zip.by_name("META-INF/manifest.xml")
            .unwrap()
            .read_to_string(&mut manifest)
            .unwrap();
        assert!(manifest.contains("application/vnd.oasis.opendocument.chart"));
        assert!(zip
            .file_names()
            .any(|name| name.starts_with("Object ") && name.ends_with("/content.xml")));
        let (loaded, warnings) = load_with_warnings(&bytes).unwrap();
        let [Shape::Chart(chart)] = loaded.slides[0].shapes.as_slice() else {
            panic!("expected editable chart, warnings: {warnings:?}");
        };
        assert_eq!(chart.chart_type, chart_type);
        assert_eq!(chart.transform.frame, CHART_FRAME);
        assert_eq!(chart.title.as_deref(), Some("<Invented> chart"));
        assert_eq!(chart.data, category_data());
    }
}
