#![cfg(feature = "ifccad")]

use opencaddocument::ifccad::*;
use opencaddocument::{Document, Dwg, Dxf, Format, Ifccad};

const V3_DXF: &[u8] = include_bytes!("fixtures/ifc_xref/saved-v3-xref.dxf");

fn ifc_definition(drawing: &IfccadDocument) -> &IfccadIfcXrefDefinition {
    let [definition] = drawing.ifc_xref_definitions.as_slice() else {
        panic!("expected exactly one tracked IFC definition");
    };
    definition
}

fn anchors(drawing: &IfccadDocument) -> Vec<(u64, IfccadIfcLineAnchorPoint)> {
    drawing
        .model
        .entities
        .iter()
        .filter_map(IfccadEntity::as_native)
        .filter_map(|entity| match &entity.kind {
            IfccadEntityKind::Dimension(dimension) => Some(dimension.ifc_xref_anchors.iter()),
            _ => None,
        })
        .flatten()
        .map(|anchor| (anchor.source_line_handle, anchor.point))
        .collect()
}

fn xref_block(document: &Document) -> opencaddocument::Handle {
    document
        .block_records
        .iter()
        .find(|block| block.flags.is_xref && block.xref_path.ends_with(".ifc"))
        .unwrap()
        .handle
}

#[test]
fn saved_v3_dxf_can_pass_through_native_formats_and_both_physical_cad_formats() {
    let (source, _) = Dxf.read(V3_DXF).unwrap();
    let original_block = xref_block(&source);
    let exported = Ifccad.export_ifccad(&source).unwrap();
    let packets = exported.losses.iter();
    assert_eq!(
        packets
            .filter(|loss| loss.message.contains("XRecord"))
            .count(),
        0
    );
    let original = &exported.drawing;
    let original_definition = ifc_definition(original);
    let packet = original_definition.continuity.as_ref().unwrap();
    assert_eq!(packet.generation, 3);
    assert_eq!(packet.bytes.len(), 10_013);
    assert_eq!(
        original_definition.reload_choice,
        Some(IfccadIfcXrefReloadChoice::Current)
    );
    let wanted_anchors = anchors(original);
    assert_eq!(wanted_anchors.len(), 3);
    assert!(wanted_anchors
        .iter()
        .all(|(_, point)| *point == IfccadIfcLineAnchorPoint::Start));
    let json = encode_ifccad_document(original).unwrap();
    let json_read = load_ifccad_bytes(json.bytes(), Default::default()).unwrap();
    let cbor = encode_ifccad_cbor_document(json_read.document()).unwrap();
    let cbor_read = load_ifccad_cbor_bytes(cbor.bytes(), Default::default()).unwrap();
    let cad = Ifccad.import_ifccad(cbor_read.document()).unwrap().document;
    assert_eq!(xref_block(&cad), original_block);
    for format in [&Dwg as &dyn Format, &Dxf] {
        let (bytes, _) = format.write(&cad).unwrap();
        let (decoded, _) = format.read(&bytes).unwrap();
        let native_again = Ifccad.export_ifccad(&decoded).unwrap().drawing;
        let regenerated_definition = ifc_definition(&native_again);
        assert_eq!(regenerated_definition.continuity.as_ref().unwrap(), packet);
        assert_eq!(
            regenerated_definition.reload_choice,
            original_definition.reload_choice
        );
        assert_eq!(anchors(&native_again), wanted_anchors);
    }
}

#[test]
fn midpoint_overlay_and_clip_survive_physical_cad_roundtrip() {
    let (source, _) = Dxf.read(V3_DXF).unwrap();
    let mut exported = Ifccad.export_ifccad(&source).unwrap().drawing;
    let dimension = exported
        .model
        .entities
        .iter_mut()
        .filter_map(IfccadEntity::as_native_mut)
        .find_map(|entity| match &mut entity.kind {
            IfccadEntityKind::Dimension(dimension) if !dimension.ifc_xref_anchors.is_empty() => {
                Some(dimension)
            }
            _ => None,
        })
        .unwrap();
    dimension.ifc_xref_anchors[0].point = IfccadIfcLineAnchorPoint::Midpoint;
    let clip = IfccadInstanceClip {
        boundary: IfccadClipBoundary::Regular(IfccadClipOutline::Rectangle {
            corners: [[0., 0.], [7000., 3000.]],
        }),
        placement: IfccadClipPlacement::Rigid(IfccadPlacement {
            origin: [0.; 3],
            x_axis: [1., 0., 0.],
            y_axis: [0., 1., 0.],
        }),
        enabled: true,
        front_clip: None,
        back_clip: None,
    };
    for entity in exported
        .model
        .entities
        .iter_mut()
        .filter_map(IfccadEntity::as_native_mut)
    {
        if let IfccadEntityKind::Xref(xref) = &mut entity.kind {
            xref.reference_type = IfccadXrefReferenceType::Overlay;
            xref.clip = Some(Box::new(clip.clone()));
        }
    }
    let wanted = anchors(&exported);
    let cad = Ifccad.import_ifccad(&exported).unwrap().document;
    for format in [&Dwg as &dyn Format, &Dxf] {
        let (bytes, _) = format.write(&cad).unwrap();
        let (document, _) = format.read(&bytes).unwrap();
        let decoded = Ifccad.export_ifccad(&document).unwrap().drawing;
        assert_eq!(anchors(&decoded), wanted);
        let placement = decoded
            .model
            .entities
            .iter()
            .filter_map(IfccadEntity::as_native)
            .find_map(|entity| match &entity.kind {
                IfccadEntityKind::Xref(xref) => Some(xref),
                _ => None,
            })
            .unwrap();
        assert_eq!(placement.reference_type, IfccadXrefReferenceType::Overlay);
        let actual_clip = placement.clip.as_deref().unwrap();
        assert_eq!(actual_clip.boundary, clip.boundary);
        assert_eq!(actual_clip.enabled, clip.enabled);
        assert_eq!(actual_clip.front_clip, clip.front_clip);
        assert_eq!(actual_clip.back_clip, clip.back_clip);
        for point in [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]] {
            assert_eq!(
                actual_clip.placement.transform_point(point).unwrap(),
                clip.placement.transform_point(point).unwrap(),
            );
        }
    }
}

#[test]
fn physical_cad_export_refuses_an_anchor_outside_its_ifc_scope() {
    let (source, _) = Dxf.read(V3_DXF).unwrap();
    let mut native = Ifccad.export_ifccad(&source).unwrap().drawing;
    let anchor = native
        .model
        .entities
        .iter_mut()
        .filter_map(IfccadEntity::as_native_mut)
        .find_map(|entity| match &mut entity.kind {
            IfccadEntityKind::Dimension(dimension) => dimension.ifc_xref_anchors.first_mut(),
            _ => None,
        })
        .unwrap();
    anchor.source_line_handle = u64::MAX;
    let error = Ifccad.import_ifccad(&native).unwrap_err();
    assert!(error.to_string().contains("outside its definition scope"));
}

#[cfg(feature = "mline-pilot")]
#[test]
fn native_edit_keeps_ifc_definition_view_and_source_ids() {
    let (source, _) = Dxf.read(V3_DXF).unwrap();
    let mut native = Ifccad.export_ifccad(&source).unwrap().drawing;
    let saved_id = native
        .id_counters
        .allocate_ifc_xref_definition_id()
        .unwrap();
    native.ifc_xref_definitions[0].id = saved_id;
    for entity in native
        .model
        .entities
        .iter_mut()
        .filter_map(IfccadEntity::as_native_mut)
    {
        if let IfccadEntityKind::Xref(xref) = &mut entity.kind {
            xref.target = IfccadXrefTarget::IfcView(saved_id);
        }
    }
    let mut unused = native.ifc_views[0].clone();
    unused.id = native.id_counters.allocate_ifc_view_id().unwrap();
    unused.cut_offset_m = -0.0;
    native.ifc_views.push(unused);
    let (opened, mut context) = Ifccad.import_ifccad_preserving(&native).unwrap();
    for _ in 0..2 {
        let saved = Ifccad
            .export_ifccad_preserving(&opened.document, &mut context)
            .unwrap()
            .drawing;
        assert_eq!(
            saved
                .external_sources
                .iter()
                .find(|source| matches!(source.source, IfccadExternalSourceContent::Ifc { .. })),
            native
                .external_sources
                .iter()
                .find(|source| matches!(source.source, IfccadExternalSourceContent::Ifc { .. })),
        );
        assert_eq!(saved.ifc_xref_definitions, native.ifc_xref_definitions);
        assert_eq!(saved.ifc_views, native.ifc_views);
        assert_eq!(
            saved.ifc_views[1].cut_offset_m.to_bits(),
            (-0.0_f64).to_bits()
        );
        assert_eq!(anchors(&saved), anchors(&native));
        encode_ifccad_document(&saved).unwrap();
    }
}

#[cfg(feature = "mline-pilot")]
#[test]
fn imported_ifc_sources_are_exposed_with_their_owning_native_identity() {
    let (source, _) = Dxf.read(V3_DXF).unwrap();
    let original = Ifccad.export_ifccad(&source).unwrap().drawing;
    for name in ["first drawing IFC", "second drawing IFC"] {
        let mut native = original.clone();
        let definition = ifc_definition(&native);
        let source_id = native
            .ifc_views
            .iter()
            .find(|v| v.id == definition.view_id)
            .unwrap()
            .source_id;
        let expected = native
            .external_sources
            .iter_mut()
            .find(|s| s.id == source_id)
            .unwrap();
        expected.name = name.into();
        let expected = expected.clone();
        let (opened, mut context) = Ifccad.import_ifccad_preserving(&native).unwrap();
        let handle = xref_block(&opened.document);
        assert_eq!(context.external_source(handle), Some(&expected));
        assert_eq!(
            context
                .external_source_definitions()
                .find(|(h, _)| *h == handle)
                .unwrap()
                .1,
            &expected
        );
        assert_eq!(
            context
                .external_source_for_path(handle, "building.ifc")
                .unwrap()
                .unwrap()
                .id,
            source_id
        );
        assert!(context
            .external_source(opencaddocument::Handle::new(u64::MAX))
            .is_none());
        assert_eq!(
            Ifccad
                .export_ifccad_preserving(&opened.document, &mut context)
                .unwrap()
                .drawing
                .ifc_xref_definitions,
            native.ifc_xref_definitions
        );
    }
}
