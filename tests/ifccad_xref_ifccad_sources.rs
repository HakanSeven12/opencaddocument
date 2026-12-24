#![cfg(all(feature = "ifccad", feature = "mline-pilot"))]
use opencaddocument::{ifccad::*, Ifccad};

fn source() -> IfccadDocument {
    let mut source = load_ifccad_bytes(
        include_bytes!("fixtures/hello-cad.ifcx"),
        Default::default(),
    )
    .unwrap()
    .into_document();
    source.length_unit = "m".into();
    source
}

#[test]
fn native_source_metadata_has_zero_origin_and_no_invented_fingerprint() {
    let source = source();
    let content = opencaddocument::ifccad_external_source_content(&source).unwrap();
    assert_eq!(
        content,
        IfccadExternalSourceContent::Ifccad {
            base_point: [0.; 3],
            insertion_unit: Some("m".into()),
        }
    );
    assert_eq!(content.fingerprint_guid(), None);
}

#[test]
fn native_source_with_its_own_external_sources_preserves_context() {
    let source = load_ifccad_bytes(
        include_bytes!("fixtures/xref/attachment.ifcx"),
        Default::default(),
    )
    .unwrap()
    .into_document();
    let content = opencaddocument::ifccad_external_source_content(&source).unwrap();
    assert_eq!(content.base_point(), Some([0.; 3]));
    let (imported, mut context) = Ifccad.import_ifccad_preserving(&source).unwrap();
    let saved = Ifccad
        .export_ifccad_preserving(&imported.document, &mut context)
        .unwrap();
    assert_eq!(saved.drawing.external_sources, source.external_sources);
}

#[test]
fn native_source_association_survives_edit_projection_and_refuses_cad_export() {
    let mut main = load_ifccad_bytes(
        include_bytes!("fixtures/xref/attachment.ifcx"),
        Default::default(),
    )
    .unwrap()
    .into_document();
    main.external_sources[0].source =
        opencaddocument::ifccad_external_source_content(&source()).unwrap();
    let (imported, mut context) = Ifccad.import_ifccad_preserving(&main).unwrap();
    let saved = Ifccad
        .export_ifccad_preserving(&imported.document, &mut context)
        .unwrap();
    assert_eq!(saved.drawing.external_sources, main.external_sources);
    assert!(Ifccad
        .import_ifccad(&main)
        .unwrap_err()
        .to_string()
        .contains("DWG"));
}

/// A block of another drawing can refer to a file that nobody opened yet.
#[test]
fn a_reference_is_of_the_kind_its_path_says() {
    use opencaddocument::{entities::Insert, tables::BlockRecord, Document, EntityType, Vector3};
    let formats = [
        ("C:\\site\\Plan.IFCX", IfccadExternalSourceFormat::Ifccad),
        ("../plan.ifccad", IfccadExternalSourceFormat::Ifccad),
        ("plan.cbor", IfccadExternalSourceFormat::Ifccad),
        ("plan.dxf", IfccadExternalSourceFormat::Dxf),
        ("plan.dwg", IfccadExternalSourceFormat::Dwg),
        ("plan.ifcx/plan", IfccadExternalSourceFormat::Dwg),
    ];
    for (path, format) in formats {
        let mut document = Document::new();
        let mut record = BlockRecord::new("Site");
        record.flags.is_xref = true;
        record.xref_path = path.into();
        document.block_records.add(record).unwrap();
        let insert = Insert::new("Site", Vector3::ZERO);
        document.add_entity(EntityType::Insert(insert)).unwrap();
        let drawing = Ifccad.export_ifccad(&document).unwrap().drawing;
        let [source] = drawing.external_sources.as_slice() else {
            panic!("{path}: {:?}", drawing.external_sources);
        };
        assert_eq!(source.source.format(), format, "{path}");
    }
}
