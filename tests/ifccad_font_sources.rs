#![cfg(feature = "ifccad")]
use ifccad::text::{FontRequest, TextStyleProperties};
use ifccad::*;
use opencaddocument::Ifccad;

#[test]
fn absent_cad_font_selector_is_named_and_stays_absent_in_cad() {
    let mut cad = opencaddocument::Document::new();
    let style = cad.text_styles.get_mut("Standard").unwrap();
    style.font_file.clear();
    style.true_type_font.clear();
    let saved = Ifccad.export_ifccad(&cad).unwrap();
    assert!(saved.losses.is_empty(), "{:?}", saved.losses);
    let font = &saved.drawing.text_styles[0].properties.font;
    assert_eq!(font.cad_font_name.as_deref(), Some("txt"));
    let told = |remark: &opencaddocument::Loss| remark.message.contains("names no font");
    assert!(saved.remarks.iter().any(told), "{:?}", saved.remarks);

    let opened = Ifccad.import_ifccad(&saved.drawing).unwrap();
    assert!(opened.losses.is_empty(), "{:?}", opened.losses);
    let style = opened.document.text_styles.get("Standard").unwrap();
    assert_eq!((&*style.font_file, &*style.true_type_font), ("", ""));
}

#[test]
fn unsupported_style_descriptor_fields_are_located() {
    let mut drawing = load_ifccad_bytes(
        include_bytes!("fixtures/font-symbol-base.ifcx"),
        Default::default(),
    )
    .unwrap()
    .into_document();
    let id = drawing.id_counters.allocate_text_style_id().unwrap();
    drawing.text_styles.push(IfccadTextStyle {
        id,
        name: "Review".into(),
        annotation: Default::default(),
        properties: TextStyleProperties::new(FontRequest::family("Review")),
    });
    drawing.text_styles[0].properties.font = FontRequest {
        family: Some("Review".into()),
        charset: Some(256),
        ..Default::default()
    };
    assert!(Ifccad
        .import_ifccad(&drawing)
        .err()
        .unwrap()
        .to_string()
        .contains("/charset"));
    drawing.text_styles[0].properties.font.charset = Some(0);
    drawing.text_styles[0].properties.font.pitch = Some(4);
    assert!(Ifccad
        .import_ifccad(&drawing)
        .err()
        .unwrap()
        .to_string()
        .contains("/pitch"));
    let mut cad = opencaddocument::Document::new();
    let style = cad.text_styles.get_mut("Standard").unwrap();
    style.true_type_font = "Review".into();
    style.true_type_font_flags = 0x04000022;
    let result = Ifccad.export_ifccad(&cad).unwrap();
    assert!(result
        .losses
        .iter()
        .any(|l| l.message.contains("unknown TrueType flag bits 0x4000000")));
}

fn physical(document: &opencaddocument::Document, format: &str) -> opencaddocument::Document {
    use opencaddocument::{DwgReader, DwgWriter, DxfReader, DxfWriter};
    let bytes = match format {
        "dwg" => DwgWriter::write_to_vec(document).unwrap(),
        "binary" => DxfWriter::new_binary(document).write_to_vec().unwrap(),
        _ => DxfWriter::new(document).write_to_vec().unwrap(),
    };
    let read = if format == "dwg" {
        DwgReader::from_stream(std::io::Cursor::new(bytes))
            .read_with_stats()
            .unwrap()
    } else {
        DxfReader::from_reader(std::io::Cursor::new(bytes))
            .unwrap()
            .read_with_stats()
            .unwrap()
    };
    assert_eq!(read.stats.recovered_errors, 0);
    assert_eq!(read.stats.skipped_source_records, 0);
    read.document
}

#[test]
fn broken_marker_style_is_not_a_missing_external_file() {
    use opencaddocument::tables::{
        LineType, LineTypeComplexContent, LineTypeComplexData, LineTypeElement,
    };
    use opencaddocument::types::Handle;
    let mut cad = opencaddocument::Document::new();
    let mut pattern = LineType::new("BrokenShape");
    pattern.handle = cad.allocate_handle();
    pattern.elements.push(LineTypeElement {
        length: 10.,
        complex: Some(LineTypeComplexData {
            content: LineTypeComplexContent::Shape { shape_number: 42 },
            style_handle: Handle::NULL,
            scale: 1.,
            rotation: 0.,
            absolute_rotation: false,
            upright: false,
            source_flags: 0,
            offset: [0., 0.],
        }),
    });
    pattern.pattern_length = 10.;
    cad.line_types.add_or_replace(pattern);
    assert!(Ifccad.export_ifccad(&cad).is_err());
}

fn requested_descriptor(drawing: &IfccadDocument) -> FontRequest {
    let mut font = drawing
        .text_styles
        .iter()
        .find(|s| s.name == "Requested")
        .unwrap()
        .properties
        .font
        .clone();
    for (id, expected) in [
        (
            font.primary_source.take().unwrap(),
            IfccadExternalSourceFormat::Font,
        ),
        (
            font.big_font_source.take().unwrap(),
            IfccadExternalSourceFormat::Shx,
        ),
    ] {
        assert_eq!(
            drawing
                .external_sources
                .iter()
                .find(|s| s.id == id)
                .unwrap()
                .source
                .format(),
            expected
        );
    }
    font
}

#[test]
fn style_font_names_and_face_fields_survive() {
    // Literal flags from ODA DWG specification 5.4.1, section20.4.56.
    for (bold, italic, charset, pitch, flags) in [
        (false, false, 0, 34, 34),
        (false, true, 0, 34, 16777250),
        (true, false, 0, 34, 33554466),
        (true, true, 0, 34, 50331682),
        (false, true, 128, 49, 16810033),
        (false, false, 255, 0, 65280),
    ] {
        let mut drawing = load_ifccad_bytes(
            include_bytes!("fixtures/font-symbol-base.ifcx"),
            Default::default(),
        )
        .unwrap()
        .into_document();
        let font = FontRequest {
            family: Some("Requested Family".into()),
            cad_font_name: Some("requested.ttf".into()),
            big_font_name: Some("requested-big.shx".into()),
            bold: Some(bold),
            italic: Some(italic),
            charset: Some(charset),
            pitch: Some(pitch),
            primary_source: None,
            big_font_source: None,
        };
        let id = drawing.id_counters.allocate_text_style_id().unwrap();
        drawing.text_styles.push(IfccadTextStyle {
            id,
            name: "Requested".into(),
            annotation: Default::default(),
            properties: TextStyleProperties::new(font.clone()),
        });
        let cad = Ifccad.import_ifccad(&drawing).unwrap();
        let style = cad.document.text_styles.get("Requested").unwrap();
        assert_eq!(style.true_type_font_flags, flags);
        let native = Ifccad.export_ifccad(&cad.document).unwrap();
        assert_eq!(requested_descriptor(&native.drawing), font);
        for format in ["dwg", "ascii", "binary"] {
            let reopened = physical(&cad.document, format);
            let native = Ifccad.export_ifccad(&reopened).unwrap();
            assert_eq!(requested_descriptor(&native.drawing), font, "{format}");
            let wire = encode_ifccad_document(&native.drawing).unwrap();
            assert!(load_ifccad_bytes(wire.bytes(), Default::default()).is_ok());
        }
    }
}

#[test]
fn equal_named_shx_sources_keep_distinct_style_records() {
    let mut drawing = load_ifccad_bytes(
        include_bytes!("fixtures/font-symbol-base.ifcx"),
        Default::default(),
    )
    .unwrap()
    .into_document();
    drawing.id_counters.next_external_source_id = 3;
    for id in [1, 2] {
        drawing.external_sources.push(IfccadExternalSource {
            id: IfccadExternalSourceId(id),
            name: "missing.shx".into(),
            location: IfccadExternalSourceLocation::SearchFileName {
                file_name: "missing.shx".into(),
            },
            cad_path_spelling: None,
            source: IfccadExternalSourceContent::Shx {},
        });
    }
    drawing.id_counters.next_line_pattern_id = 2;
    drawing.line_patterns.push(IfccadLinePattern {
        id: IfccadLinePatternId(1),
        name: "SharedSource".into(),
        description: None,
        pattern: vec![1, 1, 2]
            .into_iter()
            .map(|source| ifccad::line_pattern::LinePatternElement {
                length: 10.,
                marker: Some(IfccadLinePatternMarker::Symbol {
                    symbol_source_id: IfccadExternalSourceId(source),
                    shape_number: 42,
                    transform: Default::default(),
                }),
            })
            .collect(),
    });
    let converted = Ifccad.import_ifccad(&drawing).unwrap();
    let styles: Vec<_> = converted
        .document
        .text_styles
        .iter()
        .filter(|s| s.is_shape_file)
        .collect();
    assert_eq!(styles.len(), 2);
    assert_ne!(styles[0].handle, styles[1].handle);
    for format in ["dwg", "ascii", "binary"] {
        let reopened = physical(&converted.document, format);
        let restored = Ifccad.export_ifccad(&reopened).unwrap().drawing;
        assert_eq!(
            restored
                .external_sources
                .iter()
                .filter(|s| matches!(s.source, IfccadExternalSourceContent::Shx {}))
                .count(),
            2,
            "{format}"
        );
        let pattern = restored
            .line_patterns
            .iter()
            .find(|p| p.name == "SharedSource")
            .unwrap();
        let refs: Vec<_> = pattern
            .pattern
            .iter()
            .map(|e| match e.marker.as_ref().unwrap() {
                IfccadLinePatternMarker::Symbol {
                    symbol_source_id, ..
                } => *symbol_source_id,
                _ => panic!("symbol role"),
            })
            .collect();
        assert_eq!(refs[0], refs[1], "{format}: shared source");
        assert_ne!(refs[0], refs[2], "{format}: independent consumed source");
    }
}

#[test]
fn original_shx_path_is_retained_in_both_directions() {
    let mut drawing = load_ifccad_bytes(
        include_bytes!("fixtures/font-symbol-base.ifcx"),
        Default::default(),
    )
    .unwrap()
    .into_document();
    drawing.id_counters.next_external_source_id = 2;
    drawing.external_sources.push(IfccadExternalSource {
        id: IfccadExternalSourceId(1),
        name: "missing.shx".into(),
        location: IfccadExternalSourceLocation::UriReference {
            uri: "file:///C:/project/missing.shx".into(),
        },
        cad_path_spelling: Some(r"C:\project\missing.shx".into()),
        source: IfccadExternalSourceContent::Shx {},
    });
    drawing.id_counters.next_line_pattern_id = 2;
    drawing.line_patterns.push(IfccadLinePattern {
        id: IfccadLinePatternId(1),
        name: "Path consumer".into(),
        description: None,
        pattern: vec![ifccad::line_pattern::LinePatternElement {
            length: 1.,
            marker: Some(IfccadLinePatternMarker::Symbol {
                symbol_source_id: IfccadExternalSourceId(1),
                shape_number: 42,
                transform: Default::default(),
            }),
        }],
    });
    let converted = Ifccad.import_ifccad(&drawing).unwrap();
    let style = converted
        .document
        .text_styles
        .iter()
        .find(|s| s.is_shape_file)
        .unwrap();
    assert_eq!(style.font_file, r"C:\project\missing.shx");
    let restored = Ifccad.export_ifccad(&converted.document).unwrap();
    assert_eq!(
        restored
            .drawing
            .external_sources
            .iter()
            .find(|s| matches!(s.source, IfccadExternalSourceContent::Shx {}))
            .unwrap()
            .location,
        drawing.external_sources[0].location
    );
    for format in ["dwg", "ascii", "binary"] {
        let reopened = physical(&converted.document, format);
        let restored = Ifccad.export_ifccad(&reopened).unwrap();
        assert_eq!(
            restored
                .drawing
                .external_sources
                .iter()
                .find(|s| matches!(s.source, IfccadExternalSourceContent::Shx {}))
                .unwrap()
                .location,
            drawing.external_sources[0].location,
            "{format}"
        );
    }
}

#[test]
fn literal_font_descriptor_is_read_without_using_our_writer() {
    let cad = opencaddocument::DxfReader::from_reader(std::io::Cursor::new(include_bytes!(
        "fixtures/font-source-flags.dxf"
    )))
    .unwrap()
    .read()
    .unwrap();
    let drawing = Ifccad.export_ifccad(&cad).unwrap().drawing;
    let font = &drawing
        .text_styles
        .iter()
        .find(|s| s.name == "Charset128")
        .unwrap()
        .properties
        .font;
    assert_eq!(font.charset, Some(128));
    assert_eq!(font.pitch, Some(49));
    assert_eq!(font.bold, Some(false));
    assert_eq!(font.italic, Some(true));
}
