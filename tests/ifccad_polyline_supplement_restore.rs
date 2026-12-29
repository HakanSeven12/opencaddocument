#![cfg(feature = "mline-pilot")]
use opencaddocument::entities::{Polyline2D, Vertex2D};
use opencaddocument::ifccad::*;
use opencaddocument::{Document, EntityType, Ifccad, Vector3};

fn classic_document() -> Document {
    let mut source = Document::new();
    let mut p = Polyline2D::new();
    p.elevation = 5.0;
    p.vertices = [(0.0, 0.0), (12.0, 0.0), (12.0, 7.0), (0.0, 7.0)]
        .into_iter()
        .enumerate()
        .map(|(i, (x, y))| {
            let mut v = Vertex2D::new(Vector3::new(x, y, 0.0));
            v.id = [17, 0, 23, 31][i];
            v
        })
        .collect();
    source
        .add_entity(EntityType::Polyline2D(Box::new(p)))
        .unwrap();
    source
}

fn drawing() -> IfccadDocument {
    Ifccad.export_ifccad(&classic_document()).unwrap().drawing
}

#[test]
fn malformed_known_supplements_are_not_interpreted_as_complete_roots() {
    let original = drawing();
    for fault in 0..8 {
        let mut input = original.clone();
        let record = &mut input.preservation.as_mut().unwrap().records[0];
        match fault {
            0 => record.role = IfccadPreservationRole::Complete,
            1 => record.payload.as_mut().unwrap().bytes = vec![0xc1],
            2 => record.bindings[0].source_key = "another-root".into(),
            3 => record.bindings[0].slot = "another-slot".into(),
            4 => record.conditions[0].target = IfccadPreservationTarget::Entity(900),
            5 => record.conditions[0].baseline.push(0xc0),
            6 => record.conditions.push(record.conditions[0].clone()),
            _ => record.payload.as_mut().unwrap().schema = "another-provider.schema".into(),
        }
        assert!(
            Ifccad.import_ifccad_preserving(&input).is_err(),
            "accepted fault {fault}"
        );
    }
}

#[test]
fn unknown_payload_and_condition_versions_are_transport_only() {
    for payload in [false, true] {
        let mut input = drawing();
        let record = &mut input.preservation.as_mut().unwrap().records[0];
        if payload {
            record.payload.as_mut().unwrap().version = 2;
            record.payload.as_mut().unwrap().bytes = vec![0xc1];
        } else {
            record.conditions[0].version = 2;
            record.conditions[0].baseline = vec![0xc1];
        }
        let expected = input.preservation.clone();
        let (opened, mut context) = Ifccad.import_ifccad_preserving(&input).unwrap();
        assert!(opened
            .document
            .entities()
            .all(|e| !matches!(e, EntityType::Polyline2D(_))));
        let saved = Ifccad
            .export_ifccad_preserving(&opened.document, &mut context)
            .unwrap()
            .drawing;
        assert_eq!(saved.preservation, expected);
    }
}

#[test]
fn exact_guard_rejects_reorders_grips_and_other_geometry_edits() {
    for fault in 0..12 {
        let mut input = drawing();
        let IfccadEntityKind::PlanarPolyline {
            vertices,
            bulges,
            widths,
            closed,
            line_pattern_generation,
            thickness,
            placement,
            ..
        } = &mut input.model.entities[0].as_native_mut().unwrap().kind
        else {
            panic!()
        };
        match fault {
            0 => vertices.swap(0, 1),
            1 => vertices[1][0] += 1.0,
            2 => bulges[1] = 0.5,
            3 => *closed = !*closed,
            4 => *line_pattern_generation = IfccadLinePatternGeneration::Continuous,
            5 => *thickness = -2.0,
            6 => {
                if let IfccadPlanarPolylineWidths::PerVertex { widths } = widths {
                    widths[1][0] = 2.0;
                }
            }
            7 => {
                for v in vertices {
                    v[0] *= 2.0;
                    v[1] *= 2.0;
                }
            }
            8 => {
                for v in vertices {
                    let x = v[0];
                    v[0] = -v[1];
                    v[1] = x;
                }
            }
            9 => {
                vertices.push([3.0, 4.0]);
                bulges.push(0.0);
                if let IfccadPlanarPolylineWidths::PerVertex { widths } = widths {
                    widths.push([0.0, 0.0]);
                }
            }
            10 => {
                vertices.pop();
                bulges.pop();
                if let IfccadPlanarPolylineWidths::PerVertex { widths } = widths {
                    widths.pop();
                }
            }
            _ => placement.y_axis = [0.0, 0.0, 1.0],
        }
        let expected = input.preservation.clone();
        let (opened, mut context) = Ifccad.import_ifccad_preserving(&input).unwrap();
        assert!(
            matches!(
                opened
                    .document
                    .get_entity(opened.entity_handles[&input.model.entities[0].id()])
                    .unwrap(),
                EntityType::LwPolyline(_)
            ),
            "fault {fault}"
        );
        assert!(!opened.losses.is_empty());
        let saved = Ifccad
            .export_ifccad_preserving(&opened.document, &mut context)
            .unwrap()
            .drawing;
        assert_eq!(
            saved.preservation, expected,
            "fault {fault} rebased stale metadata"
        );
        let (again, _) = Ifccad.import_ifccad_preserving(&saved).unwrap();
        assert!(matches!(
            again
                .document
                .get_entity(*again.entity_handles.values().next().unwrap())
                .unwrap(),
            EntityType::LwPolyline(_)
        ));
    }
}

#[test]
fn restored_root_keeps_parent_identity_and_live_classic_edits_are_fresh_data() {
    let input = drawing();
    let native_id = input.model.entities[0].id();
    let (mut opened, mut context) = Ifccad.import_ifccad_preserving(&input).unwrap();
    let handle = opened.entity_handles[&native_id];
    let EntityType::Polyline2D(p) = opened.document.get_entity_mut(handle).unwrap() else {
        panic!("expected classic source form")
    };
    p.vertices[1].location.x += 2.0;
    p.vertices[1].id = 47;
    let saved = Ifccad
        .export_ifccad_preserving(&opened.document, &mut context)
        .unwrap()
        .drawing;
    assert_eq!(saved.model.entities[0].id(), native_id);
    let (reopened, _) = Ifccad.import_ifccad_preserving(&saved).unwrap();
    let EntityType::Polyline2D(p) = reopened
        .document
        .get_entity(reopened.entity_handles[&native_id])
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(p.vertices[1].location.x, 14.0);
    assert_eq!(p.vertices[1].id, 47);
}

#[test]
fn translated_native_geometry_is_authoritative_with_original_vertex_ids() {
    let mut input = drawing();
    let native = input.model.entities[0].as_native_mut().unwrap();
    native.visible = false;
    native.line_pattern_scale = 2.0;
    let IfccadEntityKind::PlanarPolyline {
        vertices,
        placement,
        ..
    } = &mut native.kind
    else {
        panic!()
    };
    for v in vertices {
        v[0] += 8.0;
    }
    placement.origin[2] += 3.0;
    let (opened, _) = Ifccad.import_ifccad_preserving(&input).unwrap();
    let EntityType::Polyline2D(p) = opened
        .document
        .get_entity(opened.entity_handles[&input.model.entities[0].id()])
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(p.elevation, 8.0);
    assert_eq!(p.vertices[0].location.x, 8.0);
    assert!(p.common.invisible);
    assert_eq!(p.common.linetype_scale, 2.0);
    assert_eq!(
        p.vertices.iter().map(|v| v.id).collect::<Vec<_>>(),
        [17, 0, 23, 31]
    );
    assert!(p
        .vertices
        .iter()
        .all(|v| v.location.z == 0.0 && !v.handle.is_null()));
    assert!(p.seqend_handle.is_some_and(|h| !h.is_null()));
}

#[test]
fn deleted_target_stays_orphan_and_new_geometry_cannot_take_its_identity() {
    let mut input = drawing();
    let old_id = input.model.entities[0].id();
    input.model.entities.clear();
    let expected = input.preservation.clone();
    let (mut opened, mut context) = Ifccad.import_ifccad_preserving(&input).unwrap();
    assert!(opened.entity_handles.is_empty());
    let handle = opened
        .document
        .add_entity(EntityType::Line(opencaddocument::Line::from_points(
            Vector3::ZERO,
            Vector3::UNIT_X,
        )))
        .unwrap();
    let saved = Ifccad
        .export_ifccad_preserving(&opened.document, &mut context)
        .unwrap();
    assert_ne!(saved.entity_ids[&handle], old_id);
    assert_eq!(saved.drawing.preservation, expected);
    let (again, _) = Ifccad.import_ifccad_preserving(&saved.drawing).unwrap();
    assert_eq!(again.entity_handles.len(), 1);
    assert!(matches!(
        again
            .document
            .get_entity(*again.entity_handles.values().next().unwrap())
            .unwrap(),
        EntityType::Line(_)
    ));
}

#[test]
fn blocked_record_never_rebases_and_undo_restores_eligibility() {
    let original = drawing();
    let mut input = original.clone();
    let IfccadEntityKind::PlanarPolyline { vertices, .. } =
        &mut input.model.entities[0].as_native_mut().unwrap().kind
    else {
        panic!()
    };
    vertices.swap(0, 1);
    for _ in 0..3 {
        let (opened, mut context) = Ifccad.import_ifccad_preserving(&input).unwrap();
        assert!(matches!(
            opened
                .document
                .get_entity(opened.entity_handles[&input.model.entities[0].id()])
                .unwrap(),
            EntityType::LwPolyline(_)
        ));
        input = Ifccad
            .export_ifccad_preserving(&opened.document, &mut context)
            .unwrap()
            .drawing;
        assert_eq!(input.preservation, original.preservation);
        assert_eq!(input.model.entities.len(), 1);
    }
    input.model.entities[0].as_native_mut().unwrap().kind =
        original.model.entities[0].as_native().unwrap().kind.clone();
    let (opened, _) = Ifccad.import_ifccad_preserving(&input).unwrap();
    assert!(matches!(
        opened
            .document
            .get_entity(opened.entity_handles[&input.model.entities[0].id()])
            .unwrap(),
        EntityType::Polyline2D(_)
    ));
}

#[test]
fn restoring_classic_form_keeps_incoming_hatch_reference_and_owner_membership() {
    use opencaddocument::entities::{BoundaryEdge, BoundaryPath, Hatch, LineEdge};
    use opencaddocument::types::Vector2;
    let mut source = classic_document();
    let parent = source.entities().next().unwrap().common().handle;
    let mut path = BoundaryPath::external();
    path.boundary_handles.push(parent);
    let corners = [(0.0, 0.0), (12.0, 0.0), (12.0, 7.0), (0.0, 7.0), (0.0, 0.0)];
    for points in corners.windows(2) {
        path.add_edge(BoundaryEdge::Line(LineEdge {
            start: Vector2::new(points[0].0, points[0].1),
            end: Vector2::new(points[1].0, points[1].1),
        }));
    }
    let mut hatch = Hatch::new();
    hatch.is_solid = true;
    hatch.is_associative = true;
    hatch.add_path(path);
    let hatch_handle = source
        .add_entity(EntityType::Hatch(Box::new(hatch)))
        .unwrap();
    let saved = Ifccad.export_ifccad(&source).unwrap();
    let native_parent = saved.entity_ids[&parent];
    let native_hatch = saved.entity_ids[&hatch_handle];
    let (opened, _) = Ifccad.import_ifccad_preserving(&saved.drawing).unwrap();
    let restored = opened.entity_handles[&native_parent];
    assert!(matches!(
        opened.document.get_entity(restored).unwrap(),
        EntityType::Polyline2D(_)
    ));
    let EntityType::Hatch(h) = opened
        .document
        .get_entity(opened.entity_handles[&native_hatch])
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(h.paths[0].boundary_handles, vec![restored]);
    let owner = opened.document.header.model_space_block_handle;
    let members = &opened
        .document
        .block_records
        .iter()
        .find(|r| r.handle == owner)
        .unwrap()
        .entity_handles;
    assert_eq!(members.iter().filter(|h| **h == restored).count(), 1);
    assert_eq!(opened.entity_handles.len(), 2);
}

#[test]
fn future_payload_keeps_uninterpreted_condition_targets() {
    let mut input = drawing();
    let record = &mut input.preservation.as_mut().unwrap().records[0];
    record.payload.as_mut().unwrap().version = 2;
    record.payload.as_mut().unwrap().bytes = vec![0xc1];
    record.conditions[0].target = IfccadPreservationTarget::Drawing;
    record.conditions[0].predicate = "future-predicate".into();
    record.conditions[0].baseline = vec![0xc1];
    let expected = input.preservation.clone();
    let (opened, mut context) = Ifccad.import_ifccad_preserving(&input).unwrap();
    let saved = Ifccad
        .export_ifccad_preserving(&opened.document, &mut context)
        .unwrap()
        .drawing;
    assert_eq!(saved.preservation, expected);
}

#[test]
fn combined_budget_precedes_typed_payload_decoding() {
    let mut input = drawing();
    let record = &mut input.preservation.as_mut().unwrap().records[0];
    let payload = record.payload.as_mut().unwrap();
    let mut body: serde_json::Value = rmp_serde::from_slice(&payload.bytes[15..]).unwrap();
    body["namespace"] = 99.into(); // scanner-valid, typed-invalid
    let encoded = rmp_serde::to_vec_named(&body).unwrap();
    payload.bytes.truncate(15);
    payload.bytes[11..15].copy_from_slice(&(encoded.len() as u32).to_be_bytes());
    payload.bytes.extend(encoded);
    // No huge allocation: array header declares more than the global container cap.
    record.conditions[0].baseline = vec![0xdd, 0x00, 0x04, 0x00, 0x01];
    let error = Ifccad.import_ifccad_preserving(&input).unwrap_err();
    assert!(error.to_string().contains("LimitExceeded"), "{error}");
}

#[test]
fn context_free_import_only_applies_proven_source() {
    let input = drawing();
    let plain = Ifccad.import_ifccad(&input).unwrap();
    assert!(matches!(
        plain
            .document
            .get_entity(plain.entity_handles[&input.model.entities[0].id()])
            .unwrap(),
        EntityType::Polyline2D(_)
    ));
    let mut blocked = input.clone();
    let IfccadEntityKind::PlanarPolyline { vertices, .. } =
        &mut blocked.model.entities[0].as_native_mut().unwrap().kind
    else {
        panic!()
    };
    vertices.swap(0, 1);
    assert!(Ifccad.import_ifccad(&blocked).is_err());
    let mut future = input;
    future.preservation.as_mut().unwrap().records[0]
        .payload
        .as_mut()
        .unwrap()
        .version = 2;
    assert!(Ifccad.import_ifccad(&future).is_err());
}

// Test-only preparation. Not part of the frozen first contract-test candidate.
fn definition(doc: &mut Document, name: &str) -> opencaddocument::Handle {
    let mut b = opencaddocument::tables::BlockRecord::new(name);
    b.handle = doc.allocate_handle();
    b.block_entity_handle = doc.allocate_handle();
    b.block_end_handle = doc.allocate_handle();
    let h = b.handle;
    doc.block_records.add(b).unwrap();
    h
}
fn paper_owner(doc: &Document, name: &str) -> opencaddocument::Handle {
    doc.objects
        .values()
        .find_map(|o| match o {
            opencaddocument::objects::ObjectType::Layout(l) if l.name == name => {
                Some(l.block_record)
            }
            _ => None,
        })
        .unwrap()
}

#[test]
fn two_layouts_and_nested_blocks_retain_blocked_source_and_current_placements() {
    use opencaddocument::entities::Insert;
    use opencaddocument::Handle;
    let template = classic_document().entities().next().unwrap().clone();
    let mut source = Document::new();
    source.add_layout("Sheet B").unwrap();
    let inner = definition(&mut source, "Inner");
    let outer = definition(&mut source, "Outer");
    let mut child = Insert::new("Inner", Vector3::new(4.0, 5.0, 0.0));
    child.common.owner_handle = outer;
    source
        .add_entity(EntityType::Insert(Box::new(child)))
        .unwrap();
    for x in [50.0, 60.0] {
        source
            .add_entity(EntityType::Insert(Box::new(Insert::new(
                "Outer",
                Vector3::new(x, 10.0, 0.0),
            ))))
            .unwrap();
    }
    let owners = [
        source.header.model_space_block_handle,
        paper_owner(&source, "Layout1"),
        paper_owner(&source, "Sheet B"),
        inner,
    ];
    let mut pairs = Vec::new();
    for owner in owners {
        let mut handles = Vec::new();
        for _ in 0..2 {
            let mut p = template.clone();
            p.common_mut().handle = Handle::NULL;
            p.common_mut().owner_handle = owner;
            handles.push(source.add_entity(p).unwrap());
        }
        pairs.push(handles);
    }
    let exported = Ifccad.export_ifccad(&source).unwrap();
    let mut input = exported.drawing;
    let mut blocked = Vec::new();
    for handles in &pairs {
        let a = exported.entity_ids[&handles[0]];
        let b = exported.entity_ids[&handles[1]];
        let envelope = input.preservation.as_ref().unwrap();
        blocked.push(
            envelope
                .records
                .iter()
                .find(|r| r.bindings[0].target == IfccadPreservationTarget::Entity(b))
                .unwrap()
                .clone(),
        );
        for scope in std::iter::once(&mut input.model.entities)
            .chain(input.paper_layouts.iter_mut().map(|l| &mut l.entities))
            .chain(input.blocks.iter_mut().map(|b| &mut b.entities))
        {
            for e in scope {
                let Some(e) = e.as_native_mut() else { continue };
                if let IfccadEntityKind::PlanarPolyline { vertices, .. } = &mut e.kind {
                    if e.id == a {
                        for p in vertices {
                            p[0] += 8.0;
                        }
                    } else if e.id == b {
                        vertices.swap(0, 1);
                    }
                }
            }
        }
    }
    for e in input
        .model
        .entities
        .iter_mut()
        .filter_map(|e| e.as_native_mut())
    {
        if let IfccadEntityKind::BlockInstance { transform, .. } = &mut e.kind {
            if transform.placement.origin[0] == 50.0 {
                transform.placement.origin[0] += 8.0;
                transform.rotation += std::f64::consts::FRAC_PI_6;
            }
        }
    }
    let (opened, mut context) = Ifccad.import_ifccad_preserving(&input).unwrap();
    for handles in &pairs {
        let a = exported.entity_ids[&handles[0]];
        let b = exported.entity_ids[&handles[1]];
        assert!(matches!(
            opened
                .document
                .get_entity(opened.entity_handles[&a])
                .unwrap(),
            EntityType::Polyline2D(_)
        ));
        assert!(matches!(
            opened
                .document
                .get_entity(opened.entity_handles[&b])
                .unwrap(),
            EntityType::LwPolyline(_)
        ));
    }
    let saved = Ifccad
        .export_ifccad_preserving(&opened.document, &mut context)
        .unwrap()
        .drawing;
    for record in &blocked {
        assert_eq!(
            saved
                .preservation
                .as_ref()
                .unwrap()
                .records
                .iter()
                .find(|r| r.id == record.id)
                .unwrap(),
            record
        );
    }
    let json = encode_ifccad_document(&saved).unwrap();
    let json = load_ifccad_bytes(json.bytes(), Default::default()).unwrap();
    let cbor = encode_ifccad_cbor_document(&saved).unwrap();
    let cbor = load_ifccad_cbor_bytes(cbor.bytes(), Default::default()).unwrap();
    drop(context);
    drop(opened);
    drop(input);
    for fresh in [json.document(), cbor.document()] {
        let (opened, _) = Ifccad.import_ifccad_preserving(fresh).unwrap();
        for record in &blocked {
            let IfccadPreservationTarget::Entity(id) = record.bindings[0].target else {
                panic!()
            };
            assert!(matches!(
                opened
                    .document
                    .get_entity(opened.entity_handles[&id])
                    .unwrap(),
                EntityType::LwPolyline(_)
            ));
        }
        for format in [
            &opencaddocument::Dwg as &dyn opencaddocument::Format,
            &opencaddocument::Dxf,
        ] {
            let (bytes, _) = format.write(&opened.document).unwrap();
            let (cad, _) = format.read(&bytes).unwrap();
            let inner = cad.block_records.get("Inner").unwrap().handle;
            for owner in [
                cad.header.model_space_block_handle,
                paper_owner(&cad, "Layout1"),
                paper_owner(&cad, "Sheet B"),
                inner,
            ] {
                let paths: Vec<_> = cad
                    .entities()
                    .filter(|e| {
                        e.common().owner_handle == owner
                            && matches!(e, EntityType::Polyline2D(_) | EntityType::LwPolyline(_))
                    })
                    .collect();
                assert_eq!(paths.len(), 2);
            }
            let placements: Vec<_> = cad
                .entities()
                .filter_map(|e| match e {
                    EntityType::Insert(i) if i.block_name == "Outer" => {
                        Some((i.insert_point, i.rotation))
                    }
                    _ => None,
                })
                .collect();
            assert!(placements
                .iter()
                .any(|(p, r)| p.x == 58.0 && (*r - std::f64::consts::FRAC_PI_6).abs() < 1e-12));
            assert!(placements.iter().any(|(p, r)| p.x == 60.0 && *r == 0.0));
        }
    }
}

#[test]
fn cad_destination_guard_tracks_blocked_unknown_and_deleted_supplements() {
    let input = drawing();
    let (mut opened, context) = Ifccad.import_ifccad_preserving(&input).unwrap();
    assert!(!context.requires_ifccad_preservation(&opened.document));
    let parent = opened.entity_handles[&input.model.entities[0].id()];
    // Change the current CAD kind without deleting membership. No source form
    // metadata remains in the editable line; the original supplement needs save.
    let mut line = opencaddocument::Line::from_points(Vector3::ZERO, Vector3::UNIT_X);
    line.common = opened.document.get_entity(parent).unwrap().common().clone();
    *opened.document.get_entity_mut(parent).unwrap() = EntityType::Line(line);
    assert!(context.requires_ifccad_preservation(&opened.document));
    let mut blocked = input.clone();
    let IfccadEntityKind::PlanarPolyline { vertices, .. } =
        &mut blocked.model.entities[0].as_native_mut().unwrap().kind
    else {
        panic!()
    };
    vertices.swap(0, 1);
    let (opened, context) = Ifccad.import_ifccad_preserving(&blocked).unwrap();
    assert!(
        context.blocked_entities().next().is_none(),
        "supplement still has CAD geometry"
    );
    assert!(context.requires_ifccad_preservation(&opened.document));
    let mut future = input;
    future.preservation.as_mut().unwrap().records[0]
        .payload
        .as_mut()
        .unwrap()
        .version = 2;
    let (opened, context) = Ifccad.import_ifccad_preserving(&future).unwrap();
    assert!(context.requires_ifccad_preservation(&opened.document));
}

fn add_known_snapshot_for_same_target(input: &mut IfccadDocument) {
    let id = input.id_counters.allocate_preservation_record_id().unwrap();
    let envelope = input.preservation.as_mut().unwrap();
    let mut source = envelope.sources[0].clone();
    source.id.push_str("-other");
    let mut record = envelope.records[0].clone();
    record.id = id;
    record.source_id = source.id.clone();
    let suffix = record.source_key.rsplit('/').next().unwrap().to_owned();
    record.source_key = format!("{}/entity/{suffix}", source.id);
    record.bindings[0].source_key = record.source_key.clone();
    let payload = record.payload.as_mut().unwrap();
    let mut body: serde_json::Value = rmp_serde::from_slice(&payload.bytes[15..]).unwrap();
    body["namespace"] = source.id.clone().into();
    let bytes = rmp_serde::to_vec_named(&body).unwrap();
    payload.bytes.truncate(15);
    payload.bytes[11..15].copy_from_slice(&(bytes.len() as u32).to_be_bytes());
    payload.bytes.extend(bytes);
    envelope.sources.push(source);
    envelope.records.push(record);
}
#[test]
fn two_known_snapshots_may_not_overlay_one_native_root() {
    let mut input = drawing();
    add_known_snapshot_for_same_target(&mut input);
    validate_ifccad_document(&input).unwrap();
    assert!(Ifccad.import_ifccad_preserving(&input).is_err());
}
#[test]
fn future_record_cannot_shadow_fresh_known_classic_capture() {
    let mut input = drawing();
    add_known_snapshot_for_same_target(&mut input);
    let record = &mut input.preservation.as_mut().unwrap().records[0];
    record.payload.as_mut().unwrap().version = 2;
    record.payload.as_mut().unwrap().bytes = vec![0xc1];
    let future = record.clone();
    let id = input.model.entities[0].id();
    let (mut opened, mut context) = Ifccad.import_ifccad_preserving(&input).unwrap();
    let parent = opened.entity_handles[&id];
    let EntityType::Polyline2D(p) = opened.document.get_entity_mut(parent).unwrap() else {
        panic!()
    };
    p.vertices[1].id = 47;
    let saved = Ifccad
        .export_ifccad_preserving(&opened.document, &mut context)
        .unwrap()
        .drawing;
    assert_eq!(
        saved
            .preservation
            .as_ref()
            .unwrap()
            .records
            .iter()
            .find(|r| r.id == future.id)
            .unwrap(),
        &future
    );
    let (again, _) = Ifccad.import_ifccad_preserving(&saved).unwrap();
    let EntityType::Polyline2D(p) = again
        .document
        .get_entity(again.entity_handles[&id])
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(p.vertices[1].id, 47);
}
#[test]
fn blocked_tabs_with_equal_file_ids_keep_their_own_source_packets() {
    let mut a = drawing();
    let mut second = classic_document();
    let parent = second.entities().next().unwrap().common().handle;
    let EntityType::Polyline2D(p) = second.get_entity_mut(parent).unwrap() else {
        panic!()
    };
    for v in &mut p.vertices {
        v.id += 100;
    }
    let mut b = Ifccad.export_ifccad(&second).unwrap().drawing;
    for input in [&mut a, &mut b] {
        let IfccadEntityKind::PlanarPolyline { vertices, .. } =
            &mut input.model.entities[0].as_native_mut().unwrap().kind
        else {
            panic!()
        };
        vertices.swap(0, 1);
    }
    let (first, mut ca) = Ifccad.import_ifccad_preserving(&a).unwrap();
    let (second, mut cb) = Ifccad.import_ifccad_preserving(&b).unwrap();
    for _ in 0..2 {
        let saved = Ifccad
            .export_ifccad_preserving(&first.document, &mut ca)
            .unwrap();
        assert_eq!(saved.drawing.preservation, a.preservation);
        let saved = Ifccad
            .export_ifccad_preserving(&second.document, &mut cb)
            .unwrap();
        assert_eq!(saved.drawing.preservation, b.preservation);
    }
}
#[test]
fn changed_native_kind_keeps_current_line_and_original_supplement() {
    let mut input = drawing();
    let id = input.model.entities[0].id();
    let expected = input.preservation.clone();
    input.model.entities[0].as_native_mut().unwrap().kind = IfccadEntityKind::LineSegment {
        start: [1.0, 2.0, 3.0],
        end: [4.0, 5.0, 6.0],
        thickness: 0.0,
        extrusion_direction: [0.0, 0.0, 1.0],
    };
    let (opened, mut context) = Ifccad.import_ifccad_preserving(&input).unwrap();
    assert!(matches!(
        opened
            .document
            .get_entity(opened.entity_handles[&id])
            .unwrap(),
        EntityType::Line(_)
    ));
    let saved = Ifccad
        .export_ifccad_preserving(&opened.document, &mut context)
        .unwrap()
        .drawing;
    assert_eq!(saved.preservation, expected);
    let (again, _) = Ifccad.import_ifccad_preserving(&saved).unwrap();
    assert!(matches!(
        again
            .document
            .get_entity(again.entity_handles[&id])
            .unwrap(),
        EntityType::Line(_)
    ));
}
#[test]
fn restored_vertex_ids_survive_actual_dwg_and_modern_dxf() {
    let input = drawing();
    let id = input.model.entities[0].id();
    let (opened, _) = Ifccad.import_ifccad_preserving(&input).unwrap();
    for format in [
        &opencaddocument::Dwg as &dyn opencaddocument::Format,
        &opencaddocument::Dxf,
    ] {
        let (bytes, _) = format.write(&opened.document).unwrap();
        let (cad, _) = format.read(&bytes).unwrap();
        let root = cad
            .entities()
            .find(|e| {
                e.common().owner_handle == cad.header.model_space_block_handle
                    && matches!(e, EntityType::Polyline2D(_) | EntityType::LwPolyline(_))
            })
            .unwrap();
        // Restored children have real CAD identities, so the current codec
        // retains classic form in both DWG and modern DXF.
        let EntityType::Polyline2D(polyline) = root else {
            panic!("{} must retain restored classic POLYLINE", format.name());
        };
        let ids = polyline.vertices.iter().map(|v| v.id).collect::<Vec<_>>();
        assert_eq!(ids, [17, 0, 23, 31]);
        assert!(matches!(
            opened
                .document
                .get_entity(opened.entity_handles[&id])
                .unwrap(),
            EntityType::Polyline2D(_)
        ));
    }
}

#[test]
fn production_projection_restores_negative_and_oblique_normals() {
    for normal in [
        Vector3::UNIT_Z,
        Vector3::new(0.0, 0.0, -1.0),
        -Vector3::UNIT_Z,
        Vector3::new(0.0, 0.6, 0.8),
    ] {
        let mut source = classic_document();
        let parent = source.entities().next().unwrap().common().handle;
        let EntityType::Polyline2D(p) = source.get_entity_mut(parent).unwrap() else {
            panic!()
        };
        p.normal = normal;
        let input = Ifccad.export_ifccad(&source).unwrap().drawing;
        let native_id = input.model.entities[0].id();
        let (opened, _) = Ifccad.import_ifccad_preserving(&input).unwrap();
        let EntityType::Polyline2D(p) = opened
            .document
            .get_entity(opened.entity_handles[&native_id])
            .unwrap()
        else {
            panic!(
                "unchanged projection blocked: {normal:?}; {:?}",
                opened.losses
            )
        };
        assert_eq!(
            p.vertices.iter().map(|v| v.id).collect::<Vec<_>>(),
            [17, 0, 23, 31]
        );
        let mut plain = input.clone();
        plain.preservation = None;
        let control = Ifccad.import_ifccad(&plain).unwrap();
        let EntityType::LwPolyline(current) = control
            .document
            .get_entity(control.entity_handles[&native_id])
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(p.normal, current.normal);
        assert_eq!(p.elevation.to_bits(), current.elevation.to_bits());
        for (v, live) in p.vertices.iter().zip(&current.vertices) {
            assert_eq!(
                [v.location.x.to_bits(), v.location.y.to_bits()],
                [live.location.x.to_bits(), live.location.y.to_bits()]
            );
        }
        let reprojected = Ifccad.export_ifccad(&opened.document).unwrap().drawing;
        let expected = Ifccad.export_ifccad(&control.document).unwrap().drawing;
        let mut expected_kind = expected.model.entities[0].as_native().unwrap().kind.clone();
        // A constant zero width and four explicit zero pairs mean the same
        // current geometry; source width metadata stays in the supplement.
        if let IfccadEntityKind::PlanarPolyline { widths, .. } = &mut expected_kind {
            *widths = IfccadPlanarPolylineWidths::PerVertex {
                widths: vec![[0.0, 0.0]; 4],
            };
        }
        assert_eq!(
            reprojected.model.entities[0].as_native().unwrap().kind,
            expected_kind
        );
    }
}

#[test]
fn current_layer_and_color_replace_snapshot_common_properties() {
    let mut input = drawing();
    let id = input.id_counters.allocate_layer_id().unwrap();
    let mut layer = input.layers[0].clone();
    layer.id = id;
    layer.name = "Current layer".into();
    input.layers.push(layer);
    let native = input.model.entities[0].as_native_mut().unwrap();
    native.layer_id = id;
    native.appearance.color = IfccadMode::Explicit(IfccadColor::rgb(20, 40, 60));
    let native_id = native.id;
    let (opened, _) = Ifccad.import_ifccad_preserving(&input).unwrap();
    let EntityType::Polyline2D(p) = opened
        .document
        .get_entity(opened.entity_handles[&native_id])
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(p.common.layer, "Current layer");
    assert_eq!(
        p.common.color,
        opencaddocument::Color::Rgb {
            r: 20,
            g: 40,
            b: 60
        }
    );
}

#[test]
fn width_defaults_are_reused_only_when_physical_effective_geometry_agrees() {
    for explicit in [false, true] {
        let mut source = classic_document();
        let parent = source.entities().next().unwrap().common().handle;
        let EntityType::Polyline2D(p) = source.get_entity_mut(parent).unwrap() else {
            panic!()
        };
        p.start_width = 2.0;
        p.end_width = 3.0;
        if explicit {
            for v in &mut p.vertices {
                v.start_width = 4.0;
                v.end_width = 5.0;
            }
        }
        let input = Ifccad.export_ifccad(&source).unwrap().drawing;
        let (opened, mut context) = Ifccad.import_ifccad_preserving(&input).unwrap();
        let root = opened
            .document
            .get_entity(opened.entity_handles[&input.model.entities[0].id()])
            .unwrap();
        if explicit {
            let EntityType::Polyline2D(p) = root else {
                panic!()
            };
            assert_eq!((p.start_width, p.end_width), (2.0, 3.0));
            assert!(p
                .vertices
                .iter()
                .all(|v| v.start_width == 4.0 && v.end_width == 5.0));
        } else {
            assert!(matches!(root, EntityType::LwPolyline(_)));
            assert!(context.requires_ifccad_preservation(&opened.document));
            let saved = Ifccad
                .export_ifccad_preserving(&opened.document, &mut context)
                .unwrap()
                .drawing;
            assert_eq!(saved.preservation, input.preservation);
        }
    }
}
#[test]
fn baseline_named_map_is_closed_and_matches_its_source_projection() {
    for fault in 0..7 {
        let mut input = drawing();
        let bytes = &mut input.preservation.as_mut().unwrap().records[0].conditions[0].baseline;
        let mut value: serde_json::Value = rmp_serde::from_slice(bytes).unwrap();
        match fault {
            0 => {
                value["unexpected"] = true.into();
            }
            1 => {
                value["vertices"].as_array_mut().unwrap().pop();
            }
            2 => {
                value["normal"][2] = 0u64.into();
            }
            3 => {
                value["vertices"][0][0] = 1.0f64.to_bits().into();
            }
            4 => {
                value["widths"][0][0] = f64::INFINITY.to_bits().into();
            }
            5 => {
                value = value
                    .as_object()
                    .unwrap()
                    .values()
                    .cloned()
                    .collect::<Vec<_>>()
                    .into();
            }
            _ => {
                // fixmap with an extra duplicate bool key; strict Deserialize
                // must reject it rather than silently accepting a last value.
                assert_eq!(bytes[0], 0x88);
                bytes[0] = 0x89;
                bytes.extend(rmp_serde::to_vec(&"closed").unwrap());
                bytes.push(0xc2);
            }
        }
        if fault != 6 {
            *bytes = rmp_serde::to_vec_named(&value).unwrap();
        }
        assert!(
            Ifccad.import_ifccad_preserving(&input).is_err(),
            "baseline fault {fault}"
        );
    }
}

#[test]
fn future_provider_revision_is_transported_without_parsing_private_bytes() {
    let mut input = drawing();
    let envelope = input.preservation.as_mut().unwrap();
    envelope.sources[0].provider_revision = "polyline2d-supplement-2".into();
    envelope.records[0].payload.as_mut().unwrap().bytes = vec![0xc1];
    envelope.records[0].conditions[0].baseline = vec![0xc1];
    let expected = input.preservation.clone();
    let (opened, mut context) = Ifccad.import_ifccad_preserving(&input).unwrap();
    assert!(context.requires_ifccad_preservation(&opened.document));
    let saved = Ifccad
        .export_ifccad_preserving(&opened.document, &mut context)
        .unwrap()
        .drawing;
    assert_eq!(saved.preservation, expected);
}
#[test]
fn supplements_coexist_with_complete_roots_and_native_xref_state() {
    use opencaddocument::entities::{MLine, Ray, XLine};
    let original = load_ifccad_bytes(
        include_bytes!("fixtures/xref/attachment.ifcx"),
        Default::default(),
    )
    .unwrap()
    .into_document();
    let (mut host, mut context) = Ifccad.import_ifccad_preserving(&original).unwrap();
    let mut polyline = classic_document().entities().next().unwrap().clone();
    polyline.common_mut().handle = opencaddocument::Handle::NULL;
    polyline.common_mut().owner_handle = host.document.header.model_space_block_handle;
    host.document.add_entity(polyline).unwrap();
    for root in [
        EntityType::MLine(Box::new(MLine::from_points(&[
            Vector3::ZERO,
            Vector3::UNIT_X,
        ]))),
        EntityType::Ray(Ray::new(Vector3::ZERO, Vector3::UNIT_X)),
        EntityType::XLine(XLine::new(Vector3::ZERO, Vector3::UNIT_Y)),
    ] {
        host.document.add_entity(root).unwrap();
    }
    let mut input = Ifccad
        .export_ifccad_preserving(&host.document, &mut context)
        .unwrap()
        .drawing;
    let target = input
        .model
        .entities
        .iter_mut()
        .filter_map(|e| e.as_native_mut())
        .find(|e| matches!(e.kind, IfccadEntityKind::PlanarPolyline { .. }))
        .unwrap();
    let IfccadEntityKind::PlanarPolyline { vertices, .. } = &mut target.kind else {
        panic!()
    };
    vertices.swap(0, 1);
    let old = input
        .preservation
        .as_ref()
        .unwrap()
        .records
        .iter()
        .find(|r| r.role == IfccadPreservationRole::Supplement)
        .unwrap()
        .clone();
    let (opened, mut context) = Ifccad.import_ifccad_preserving(&input).unwrap();
    for _ in 0..2 {
        let saved = Ifccad
            .export_ifccad_preserving(&opened.document, &mut context)
            .unwrap()
            .drawing;
        let bytes = encode_ifccad_cbor_document(&saved).unwrap();
        let read = load_ifccad_cbor_bytes(bytes.bytes(), Default::default()).unwrap();
        assert_eq!(read.document().external_sources, original.external_sources);
        assert!(read
            .document()
            .preservation
            .as_ref()
            .unwrap()
            .records
            .contains(&old));
        let (again, _) = Ifccad.import_ifccad_preserving(read.document()).unwrap();
        assert_eq!(
            again
                .document
                .entities()
                .filter(|e| matches!(e, EntityType::MLine(_)))
                .count(),
            1
        );
        assert_eq!(
            again
                .document
                .entities()
                .filter(|e| matches!(e, EntityType::Ray(_)))
                .count(),
            1
        );
        assert_eq!(
            again
                .document
                .entities()
                .filter(|e| matches!(e, EntityType::XLine(_)))
                .count(),
            1
        );
        assert_eq!(
            again
                .document
                .entities()
                .filter(|e| matches!(e, EntityType::LwPolyline(_)))
                .count(),
            1
        );
        let xref = read
            .document()
            .model
            .entities
            .iter()
            .filter_map(|e| e.as_native())
            .find(|e| matches!(e.kind, IfccadEntityKind::Xref(_)))
            .unwrap();
        // The first CAD projection may move a frame rotation into the explicit
        // angle. Compare the current native input, not its earlier spelling.
        let expected = input
            .model
            .entities
            .iter()
            .filter_map(|e| e.as_native())
            .find(|e| matches!(e.kind, IfccadEntityKind::Xref(_)))
            .unwrap();
        assert_eq!(xref, expected);
    }
}

#[test]
fn restoration_reuses_reserved_children_without_changing_parent_or_draw_order() {
    let input = drawing();
    let id = input.model.entities[0].id();
    // Both imports reserve the same children before allocating native roots.
    // Block restoration in the control so it keeps the assigned native parent;
    // comparing with an import without any supplement would compare unrelated
    // allocator histories rather than identity before/after restoration.
    let mut blocked = input.clone();
    let IfccadEntityKind::PlanarPolyline { vertices, .. } =
        &mut blocked.model.entities[0].as_native_mut().unwrap().kind
    else {
        panic!()
    };
    vertices[1][0] += 1.0;
    let (mut control, _) = Ifccad.import_ifccad_preserving(&blocked).unwrap();
    assert!(matches!(
        control.document.get_entity(control.entity_handles[&id]),
        Some(EntityType::LwPolyline(_))
    ));
    let (restored, _) = Ifccad.import_ifccad_preserving(&input).unwrap();
    let parent = restored.entity_handles[&id];
    assert_eq!(parent, control.entity_handles[&id]);
    let EntityType::Polyline2D(p) = restored.document.get_entity(parent).unwrap() else {
        panic!()
    };
    assert_eq!(
        &p.common,
        control.document.get_entity(parent).unwrap().common()
    );
    let children = p
        .vertices
        .iter()
        .map(|v| v.handle)
        .chain(p.seqend_handle)
        .collect::<Vec<_>>();
    assert_eq!(children.len(), p.vertices.len() + 1);
    assert_eq!(
        children
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        children.len()
    );
    assert!(children.iter().all(|handle| !handle.is_null()
        && restored
            .document
            .entities()
            .all(|entity| entity.common().handle != *handle)
        && !restored.document.objects.contains_key(handle)));
    for block in restored.document.block_records.iter() {
        assert_eq!(
            block.entity_handles,
            control
                .document
                .block_records
                .get(&block.name)
                .unwrap()
                .entity_handles
        );
    }
    let mut restored_doc = restored.document;
    assert_eq!(
        restored_doc
            .try_reserve_handles(1)
            .unwrap()
            .into_iter()
            .next(),
        control
            .document
            .try_reserve_handles(1)
            .unwrap()
            .into_iter()
            .next()
    );
}

#[test]
fn fresh_native_import_restores_classic_children_beside_other_native_families() {
    use opencaddocument::entities::{Leader, LeaderCreationType, Table};
    let mut source = classic_document();
    source
        .add_entity(EntityType::Table(Box::new(Table::new(
            Vector3::new(30., 0., 0.),
            1,
            1,
        ))))
        .unwrap();
    source
        .add_entity(EntityType::Leader(Box::new(
            Leader::two_point(Vector3::ZERO, Vector3::new(4., 7., 0.))
                .with_creation_type(LeaderCreationType::NoAnnotation),
        )))
        .unwrap();
    let native = Ifccad.export_ifccad(&source).unwrap().drawing;
    let opened = Ifccad.import_ifccad(&native).expect(
        "fresh native construction must restore a classic supplement beside a table and leader",
    );
    let polyline = opened
        .document
        .entities()
        .find_map(|entity| match entity {
            EntityType::Polyline2D(p) => Some(p),
            _ => None,
        })
        .expect("source form is restored");
    assert_eq!(
        polyline.vertices.iter().map(|v| v.id).collect::<Vec<_>>(),
        [17, 0, 23, 31]
    );
    let children = polyline
        .vertices
        .iter()
        .map(|v| v.handle)
        .chain(polyline.seqend_handle)
        .collect::<Vec<_>>();
    assert_eq!(children.len(), 5);
    assert_eq!(
        children
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        5
    );
    assert!(children.iter().all(|handle| !handle.is_null()
        && opened
            .document
            .entities()
            .all(|entity| entity.common().handle != *handle)
        && !opened.document.objects.contains_key(handle)));
    let mut document = opened.document;
    assert!(document.try_reserve_handles(1).is_err(), "arbitrary existing-document reconstruction still refuses unqualified table/leader carriers");
    let next = document.allocate_handle();
    assert!(
        !children.contains(&next),
        "later construction never reissues the reserved children"
    );
}
