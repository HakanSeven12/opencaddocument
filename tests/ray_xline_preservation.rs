#![cfg(feature = "mline-pilot")]
use opencaddocument::{
    entities::{Line, Ray, XLine},
    Document, EntityType, Ifccad, Vector3,
};

#[test]
fn rejects_profile_frame_mismatch() {
    let mut source = Document::new();
    source
        .add_entity(EntityType::Ray(Ray::new(Vector3::ZERO, Vector3::UNIT_X)))
        .unwrap();
    let original = Ifccad.export_ifccad(&source).unwrap().drawing;
    assert!(
        original.preservation.is_some(),
        "RAY must have preservation"
    );
    for fault in 0..3 {
        let mut drawing = original.clone();
        let envelope = drawing.preservation.as_mut().unwrap();
        match fault {
            0 => envelope.sources[0].provider_revision = "mline-selection-1".into(),
            1 => {
                envelope
                    .records
                    .iter_mut()
                    .find_map(|r| r.payload.as_mut())
                    .unwrap()
                    .version = 1
            }
            _ => envelope.sources[0].provider_revision = "unknown-profile".into(),
        }
        assert!(
            Ifccad.import_ifccad_preserving(&drawing).is_err(),
            "accepted mismatch {fault}"
        );
    }
}

#[test]
fn legacy_mline_provider_and_owner_versions_stay_unchanged() {
    use opencaddocument::entities::MLine;
    let mut source = Document::new();
    source
        .add_entity(EntityType::MLine(Box::new(MLine::from_points(&[
            Vector3::ZERO,
            Vector3::UNIT_X,
        ]))))
        .unwrap();
    let drawing = Ifccad.export_ifccad(&source).unwrap().drawing;
    let envelope = drawing.preservation.as_ref().unwrap();
    assert_eq!(envelope.sources[0].provider_revision, "mline-selection-1");
    assert_eq!(
        envelope
            .records
            .iter()
            .find_map(|r| r.payload.as_ref())
            .unwrap()
            .version,
        1
    );
    assert!(Ifccad.import_ifccad_preserving(&drawing).is_ok());
}

#[test]
fn ray_xline_capture_is_opaque_and_uses_v4() {
    let mut document = Document::new();
    document
        .add_entity(EntityType::Ray(Ray::new(
            Vector3::new(2., 3., 0.),
            Vector3::UNIT_X,
        )))
        .unwrap();
    document
        .add_entity(EntityType::XLine(XLine::new(
            Vector3::new(5., 7., 0.),
            Vector3::UNIT_Y,
        )))
        .unwrap();
    let saved = Ifccad.export_ifccad(&document).unwrap();
    assert_eq!(
        saved
            .drawing
            .model
            .entities
            .iter()
            .filter(|e| e.as_opaque().is_some())
            .count(),
        2
    );
    let envelope = saved.drawing.preservation.as_ref().unwrap();
    assert_eq!(envelope.sources.len(), 1);
    assert_eq!(envelope.sources[0].provider_revision, "typed-selection-1");
    let payload = envelope
        .records
        .iter()
        .find_map(|r| r.payload.as_ref())
        .unwrap();
    assert_eq!(payload.version, 4);
    let (opened, context) = Ifccad.import_ifccad_preserving(&saved.drawing).unwrap();
    assert_eq!(context.blocked_entities().count(), 0);
    assert_eq!(
        opened
            .document
            .entities()
            .filter(|e| matches!(e, EntityType::Ray(_) | EntityType::XLine(_)))
            .count(),
        2
    );
}

#[test]
fn two_cycles_keep_blocked_roots_in_each_owner() {
    use opencaddocument::ifccad::{
        encode_ifccad_cbor_document, encode_ifccad_document, load_ifccad_bytes,
        load_ifccad_cbor_bytes, IfccadLinePatternId, IfccadPreservationBinding,
        IfccadPreservationTarget,
    };
    use opencaddocument::tables::BlockRecord;
    for ray in [true, false] {
        for scope in ["Model", "Layout1", "Sheet B", "Inner"] {
            let mut source = Document::new();
            source.add_layout("Sheet B").unwrap();
            let mut block = BlockRecord::new("Inner");
            block.handle = source.allocate_handle();
            block.block_entity_handle = source.allocate_handle();
            block.block_end_handle = source.allocate_handle();
            let owner = block.handle;
            source.block_records.add(block).unwrap();
            for x in [2., 12., 22.] {
                let point = Vector3::new(x, 3., 0.);
                let mut entity = if ray {
                    EntityType::Ray(Ray::new(point, Vector3::UNIT_X))
                } else {
                    EntityType::XLine(XLine::new(point, Vector3::UNIT_Y))
                };
                match scope {
                    "Model" => {
                        source.add_entity(entity).unwrap();
                    }
                    "Inner" => {
                        entity.common_mut().owner_handle = owner;
                        source.add_entity(entity).unwrap();
                    }
                    layout => {
                        source.add_entity_to_layout(entity, layout).unwrap();
                    }
                }
            }
            let mut drawing = Ifccad.export_ifccad(&source).unwrap().drawing;
            drop(source);
            let roots = match scope {
                "Model" => &drawing.model.entities,
                "Inner" => {
                    &drawing
                        .blocks
                        .iter()
                        .find(|b| b.name == scope)
                        .unwrap()
                        .entities
                }
                _ => {
                    &drawing
                        .paper_layouts
                        .iter()
                        .find(|p| p.name == scope)
                        .unwrap()
                        .entities
                }
            };
            let a = roots[0].as_opaque().expect("A preserved").clone();
            let b = roots[1].as_opaque().expect("B preserved").clone();
            let deleted = roots[2].id();
            drawing.id_counters.next_line_pattern_id = 251;
            let envelope = drawing.preservation.as_mut().unwrap();
            let record = envelope
                .records
                .iter_mut()
                .find(|r| r.id == b.preservation_record_id)
                .unwrap();
            record.bindings.push(IfccadPreservationBinding {
                slot: "root-linetype".into(),
                source_key: "missing-pattern".into(),
                target: IfccadPreservationTarget::LinePattern(IfccadLinePatternId(250)),
            });
            let record = record.clone();
            let backing = envelope
                .records
                .iter()
                .find(|r| Some(r.id) == record.storage_backing)
                .unwrap()
                .clone();
            let mut repaired = drawing.clone();
            let mut pattern = repaired.line_patterns[0].clone();
            pattern.id = IfccadLinePatternId(250);
            pattern.name = "Returned pattern".into();
            repaired.line_patterns.push(pattern);
            let (available, available_context) =
                Ifccad.import_ifccad_preserving(&repaired).unwrap();
            assert!(available.entity_handles.contains_key(&b.id));
            assert_eq!(available_context.blocked_entities().count(), 0);
            for cycle in 0..2 {
                let json = encode_ifccad_document(&drawing).unwrap();
                let json = load_ifccad_bytes(json.bytes(), Default::default()).unwrap();
                let cbor = encode_ifccad_cbor_document(&drawing).unwrap();
                let cbor = load_ifccad_cbor_bytes(cbor.bytes(), Default::default()).unwrap();
                for loaded in [json.document(), cbor.document()] {
                    let (imported, context) = Ifccad.import_ifccad_preserving(loaded).unwrap();
                    assert!(imported.entity_handles.contains_key(&a.id));
                    assert!(!imported.entity_handles.contains_key(&b.id));
                    assert_eq!(
                        context
                            .blocked_entities()
                            .map(|(id, _)| id)
                            .collect::<Vec<_>>(),
                        [b.id]
                    );
                }
                let (mut imported, mut context) =
                    Ifccad.import_ifccad_preserving(json.document()).unwrap();
                if cycle == 0 {
                    imported
                        .document
                        .remove_entity(imported.entity_handles[&deleted])
                        .unwrap();
                } else {
                    assert!(!imported.entity_handles.contains_key(&deleted));
                }
                let entity = imported
                    .document
                    .get_entity_mut(imported.entity_handles[&a.id])
                    .unwrap();
                let point = match entity {
                    EntityType::Ray(r) => &mut r.base_point,
                    EntityType::XLine(r) => &mut r.base_point,
                    _ => panic!("wrong restored family"),
                };
                assert_eq!(point.x, 2. + 8. * f64::from(cycle));
                point.x += 8.;
                drawing = Ifccad
                    .export_ifccad_preserving(&imported.document, &mut context)
                    .unwrap()
                    .drawing;
                let roots = match scope {
                    "Model" => &drawing.model.entities,
                    "Inner" => {
                        &drawing
                            .blocks
                            .iter()
                            .find(|b| b.name == scope)
                            .unwrap()
                            .entities
                    }
                    _ => {
                        &drawing
                            .paper_layouts
                            .iter()
                            .find(|p| p.name == scope)
                            .unwrap()
                            .entities
                    }
                };
                assert_eq!(roots.len(), 2);
                assert_eq!(roots[1].as_opaque(), Some(&b));
                let envelope = drawing.preservation.as_ref().unwrap();
                assert!(envelope.records.contains(&record));
                assert!(envelope.records.contains(&backing));
            }
        }
    }
}

#[test]
fn nested_block_ray_restore_and_retain_in_their_definition() {
    use opencaddocument::entities::Insert;
    use opencaddocument::ifccad::{
        encode_ifccad_cbor_document, encode_ifccad_document, load_ifccad_bytes,
        load_ifccad_cbor_bytes, IfccadLinePatternId, IfccadPreservationBinding,
        IfccadPreservationTarget,
    };
    use opencaddocument::tables::BlockRecord;
    use opencaddocument::Handle;

    let mut source = Document::new();
    source.header.insertion_units = 4;
    let [inner, outer] = ["Inner", "Outer"].map(|name| {
        let mut block = BlockRecord::new(name);
        block.handle = source.allocate_handle();
        block.block_entity_handle = source.allocate_handle();
        block.block_end_handle = source.allocate_handle();
        let owner = block.handle;
        source.block_records.add(block).unwrap();
        owner
    });
    for x in [2.0, 12.0] {
        let mut mline = Ray::new(Vector3::new(x, 3.0, 0.0), Vector3::UNIT_X);
        mline.common.owner_handle = inner;
        mline.common.linetype = "ByBlock".into();
        source.add_entity(EntityType::Ray(mline)).unwrap();
    }
    let mut line = Line::from_points(Vector3::ZERO, Vector3::new(1.0, 0.0, 0.0));
    line.common.owner_handle = inner;
    source.add_entity(EntityType::Line(line)).unwrap();
    let mut nested = Insert::new("Inner", Vector3::new(4.0, 5.0, 0.0));
    nested.common.owner_handle = outer;
    source
        .add_entity(EntityType::Insert(Box::new(nested)))
        .unwrap();
    for x in [50.0, 60.0] {
        source
            .add_entity(EntityType::Insert(Box::new(Insert::new(
                "Outer",
                Vector3::new(x, 10.0, 0.0),
            ))))
            .unwrap();
    }

    let mut drawing = Ifccad.export_ifccad(&source).unwrap().drawing;
    let block_index = |drawing: &opencaddocument::ifccad::IfccadDocument, name| {
        drawing
            .blocks
            .iter()
            .position(|block| block.name == name)
            .unwrap()
    };
    let inner = &drawing.blocks[block_index(&drawing, "Inner")];
    let inner_id = inner.id;
    let outer_id = drawing.blocks[block_index(&drawing, "Outer")].id;
    let a = inner.entities[0]
        .as_opaque()
        .expect("inner block preserves MLINE A")
        .clone();
    let b = inner.entities[1]
        .as_opaque()
        .expect("inner block preserves MLINE B")
        .clone();
    let line_id = inner.entities[2].id();
    let moved = drawing.model.entities[0].id();
    let stationary = drawing.model.entities[1].id();
    let missing = IfccadLinePatternId(250);
    drawing.id_counters.next_line_pattern_id = 251;
    let envelope = drawing.preservation.as_mut().unwrap();
    let record = envelope
        .records
        .iter_mut()
        .find(|r| r.id == b.preservation_record_id)
        .unwrap();
    record.bindings.push(IfccadPreservationBinding {
        slot: "root-linetype".into(),
        source_key: "missing-block-pattern".into(),
        target: IfccadPreservationTarget::LinePattern(missing),
    });
    let b_record = record.clone();
    let b_backing = envelope
        .records
        .iter()
        .find(|r| Some(r.id) == b_record.storage_backing)
        .unwrap()
        .clone();
    assert_eq!(b_backing.payload.as_ref().unwrap().version, 4);
    assert_eq!(
        envelope
            .records
            .iter()
            .find(|r| r.id == a.preservation_record_id)
            .unwrap()
            .storage_backing,
        Some(b_backing.id)
    );
    let input_bytes = encode_ifccad_document(&drawing).unwrap();
    let input = load_ifccad_bytes(input_bytes.bytes(), Default::default()).unwrap();
    let (mut imported, mut context) = Ifccad.import_ifccad_preserving(input.document()).unwrap();
    assert!(!imported.entity_handles.contains_key(&b.id));
    assert_eq!(
        context
            .blocked_entities()
            .map(|(id, _)| id)
            .collect::<Vec<_>>(),
        [b.id]
    );
    let mut missing_owner = imported.document.clone();
    missing_owner.block_records.remove("Inner").unwrap();
    let before_context = format!("{context:?}");
    assert!(Ifccad
        .export_ifccad_preserving(&missing_owner, &mut context)
        .is_err());
    assert_eq!(format!("{context:?}"), before_context);
    let edit_insert = |doc: &mut Document, handle: Handle| {
        let Some(EntityType::Insert(insert)) = doc.get_entity_mut(handle) else {
            panic!("missing outer placement");
        };
        insert.insert_point = Vector3::new(35.0, -15.0, 4.0);
        insert.rotation = std::f64::consts::FRAC_PI_3;
    };
    edit_insert(&mut imported.document, imported.entity_handles[&moved]);
    let saved = Ifccad
        .export_ifccad_preserving(&imported.document, &mut context)
        .unwrap()
        .drawing;
    let ifcx = encode_ifccad_document(&saved).unwrap();
    let ifcx = load_ifccad_bytes(ifcx.bytes(), Default::default()).unwrap();
    let cbor = encode_ifccad_cbor_document(&saved).unwrap();
    let cbor = load_ifccad_cbor_bytes(cbor.bytes(), Default::default()).unwrap();
    for saved in [ifcx.document(), cbor.document()] {
        let inner = &saved.blocks[block_index(saved, "Inner")];
        let outer = &saved.blocks[block_index(saved, "Outer")];
        assert_eq!((inner.id, outer.id), (inner_id, outer_id));
        assert_eq!(
            inner.entities.iter().map(|e| e.id()).collect::<Vec<_>>(),
            [a.id, b.id, line_id]
        );
        assert_eq!(inner.entities[1].as_opaque(), Some(&b));
        assert!(outer.entities.iter().all(|e| e.as_opaque().is_none()));
        let envelope = saved.preservation.as_ref().unwrap();
        assert!(envelope.records.contains(&b_record));
        assert!(envelope.records.contains(&b_backing));
        let (reopened, context) = Ifccad.import_ifccad_preserving(saved).unwrap();
        assert_eq!(
            context
                .blocked_entities()
                .map(|(id, _)| id)
                .collect::<Vec<_>>(),
            [b.id]
        );
        let Some(EntityType::Ray(line)) =
            reopened.document.get_entity(reopened.entity_handles[&a.id])
        else {
            panic!("missing restored MLINE A");
        };
        assert_eq!(
            line.common.owner_handle,
            reopened.document.block_records.get("Inner").unwrap().handle
        );
        assert_eq!(line.base_point, Vector3::new(2.0, 3.0, 0.0));
        assert!(line.common.linetype.eq_ignore_ascii_case("ByBlock"));
        assert_current_placements_in_cad(&opencaddocument::Dwg, &reopened.document);
        assert_current_placements_in_cad(&opencaddocument::Dxf, &reopened.document);
        for (id, point, rotation) in [
            (
                moved,
                Vector3::new(35.0, -15.0, 4.0),
                std::f64::consts::FRAC_PI_3,
            ),
            (stationary, Vector3::new(60.0, 10.0, 0.0), 0.0),
        ] {
            let Some(EntityType::Insert(insert)) =
                reopened.document.get_entity(reopened.entity_handles[&id])
            else {
                panic!("missing outer placement");
            };
            assert_eq!(insert.block_name, "Outer");
            assert_eq!(insert.insert_point, point);
            assert!((insert.rotation - rotation).abs() < 1e-12);
        }
    }
}

#[test]
fn nested_block_xline_restore_and_retain_in_their_definition() {
    use opencaddocument::entities::Insert;
    use opencaddocument::ifccad::{
        encode_ifccad_cbor_document, encode_ifccad_document, load_ifccad_bytes,
        load_ifccad_cbor_bytes, IfccadLinePatternId, IfccadPreservationBinding,
        IfccadPreservationTarget,
    };
    use opencaddocument::tables::BlockRecord;
    use opencaddocument::Handle;

    let mut source = Document::new();
    source.header.insertion_units = 4;
    let [inner, outer] = ["Inner", "Outer"].map(|name| {
        let mut block = BlockRecord::new(name);
        block.handle = source.allocate_handle();
        block.block_entity_handle = source.allocate_handle();
        block.block_end_handle = source.allocate_handle();
        let owner = block.handle;
        source.block_records.add(block).unwrap();
        owner
    });
    for x in [2.0, 12.0] {
        let mut mline = XLine::new(Vector3::new(x, 3.0, 0.0), Vector3::UNIT_X);
        mline.common.owner_handle = inner;
        mline.common.linetype = "ByBlock".into();
        source.add_entity(EntityType::XLine(mline)).unwrap();
    }
    let mut line = Line::from_points(Vector3::ZERO, Vector3::new(1.0, 0.0, 0.0));
    line.common.owner_handle = inner;
    source.add_entity(EntityType::Line(line)).unwrap();
    let mut nested = Insert::new("Inner", Vector3::new(4.0, 5.0, 0.0));
    nested.common.owner_handle = outer;
    source
        .add_entity(EntityType::Insert(Box::new(nested)))
        .unwrap();
    for x in [50.0, 60.0] {
        source
            .add_entity(EntityType::Insert(Box::new(Insert::new(
                "Outer",
                Vector3::new(x, 10.0, 0.0),
            ))))
            .unwrap();
    }

    let mut drawing = Ifccad.export_ifccad(&source).unwrap().drawing;
    let block_index = |drawing: &opencaddocument::ifccad::IfccadDocument, name| {
        drawing
            .blocks
            .iter()
            .position(|block| block.name == name)
            .unwrap()
    };
    let inner = &drawing.blocks[block_index(&drawing, "Inner")];
    let inner_id = inner.id;
    let outer_id = drawing.blocks[block_index(&drawing, "Outer")].id;
    let a = inner.entities[0]
        .as_opaque()
        .expect("inner block preserves MLINE A")
        .clone();
    let b = inner.entities[1]
        .as_opaque()
        .expect("inner block preserves MLINE B")
        .clone();
    let line_id = inner.entities[2].id();
    let moved = drawing.model.entities[0].id();
    let stationary = drawing.model.entities[1].id();
    let missing = IfccadLinePatternId(250);
    drawing.id_counters.next_line_pattern_id = 251;
    let envelope = drawing.preservation.as_mut().unwrap();
    let record = envelope
        .records
        .iter_mut()
        .find(|r| r.id == b.preservation_record_id)
        .unwrap();
    record.bindings.push(IfccadPreservationBinding {
        slot: "root-linetype".into(),
        source_key: "missing-block-pattern".into(),
        target: IfccadPreservationTarget::LinePattern(missing),
    });
    let b_record = record.clone();
    let b_backing = envelope
        .records
        .iter()
        .find(|r| Some(r.id) == b_record.storage_backing)
        .unwrap()
        .clone();
    assert_eq!(b_backing.payload.as_ref().unwrap().version, 4);
    assert_eq!(
        envelope
            .records
            .iter()
            .find(|r| r.id == a.preservation_record_id)
            .unwrap()
            .storage_backing,
        Some(b_backing.id)
    );
    let input_bytes = encode_ifccad_document(&drawing).unwrap();
    let input = load_ifccad_bytes(input_bytes.bytes(), Default::default()).unwrap();
    let (mut imported, mut context) = Ifccad.import_ifccad_preserving(input.document()).unwrap();
    assert!(!imported.entity_handles.contains_key(&b.id));
    assert_eq!(
        context
            .blocked_entities()
            .map(|(id, _)| id)
            .collect::<Vec<_>>(),
        [b.id]
    );
    let mut missing_owner = imported.document.clone();
    missing_owner.block_records.remove("Inner").unwrap();
    let before_context = format!("{context:?}");
    assert!(Ifccad
        .export_ifccad_preserving(&missing_owner, &mut context)
        .is_err());
    assert_eq!(format!("{context:?}"), before_context);
    let edit_insert = |doc: &mut Document, handle: Handle| {
        let Some(EntityType::Insert(insert)) = doc.get_entity_mut(handle) else {
            panic!("missing outer placement");
        };
        insert.insert_point = Vector3::new(35.0, -15.0, 4.0);
        insert.rotation = std::f64::consts::FRAC_PI_3;
    };
    edit_insert(&mut imported.document, imported.entity_handles[&moved]);
    let saved = Ifccad
        .export_ifccad_preserving(&imported.document, &mut context)
        .unwrap()
        .drawing;
    let ifcx = encode_ifccad_document(&saved).unwrap();
    let ifcx = load_ifccad_bytes(ifcx.bytes(), Default::default()).unwrap();
    let cbor = encode_ifccad_cbor_document(&saved).unwrap();
    let cbor = load_ifccad_cbor_bytes(cbor.bytes(), Default::default()).unwrap();
    for saved in [ifcx.document(), cbor.document()] {
        let inner = &saved.blocks[block_index(saved, "Inner")];
        let outer = &saved.blocks[block_index(saved, "Outer")];
        assert_eq!((inner.id, outer.id), (inner_id, outer_id));
        assert_eq!(
            inner.entities.iter().map(|e| e.id()).collect::<Vec<_>>(),
            [a.id, b.id, line_id]
        );
        assert_eq!(inner.entities[1].as_opaque(), Some(&b));
        assert!(outer.entities.iter().all(|e| e.as_opaque().is_none()));
        let envelope = saved.preservation.as_ref().unwrap();
        assert!(envelope.records.contains(&b_record));
        assert!(envelope.records.contains(&b_backing));
        let (reopened, context) = Ifccad.import_ifccad_preserving(saved).unwrap();
        assert_eq!(
            context
                .blocked_entities()
                .map(|(id, _)| id)
                .collect::<Vec<_>>(),
            [b.id]
        );
        let Some(EntityType::XLine(line)) =
            reopened.document.get_entity(reopened.entity_handles[&a.id])
        else {
            panic!("missing restored MLINE A");
        };
        assert_eq!(
            line.common.owner_handle,
            reopened.document.block_records.get("Inner").unwrap().handle
        );
        assert_eq!(line.base_point, Vector3::new(2.0, 3.0, 0.0));
        assert!(line.common.linetype.eq_ignore_ascii_case("ByBlock"));
        assert_current_placements_in_cad(&opencaddocument::Dwg, &reopened.document);
        assert_current_placements_in_cad(&opencaddocument::Dxf, &reopened.document);
        for (id, point, rotation) in [
            (
                moved,
                Vector3::new(35.0, -15.0, 4.0),
                std::f64::consts::FRAC_PI_3,
            ),
            (stationary, Vector3::new(60.0, 10.0, 0.0), 0.0),
        ] {
            let Some(EntityType::Insert(insert)) =
                reopened.document.get_entity(reopened.entity_handles[&id])
            else {
                panic!("missing outer placement");
            };
            assert_eq!(insert.block_name, "Outer");
            assert_eq!(insert.insert_point, point);
            assert!((insert.rotation - rotation).abs() < 1e-12);
        }
    }
}

fn assert_current_placements_in_cad(format: &impl opencaddocument::Format, document: &Document) {
    let (bytes, losses) = format.write(document).unwrap();
    assert!(losses.is_empty(), "{losses:?}");
    let (opened, losses) = format.read(&bytes).unwrap();
    assert!(losses.is_empty(), "{losses:?}");
    let owner = opened.block_records.get("Inner").unwrap().handle;
    let roots = opened
        .entities()
        .filter(|e| matches!(e, EntityType::Ray(_) | EntityType::XLine(_)))
        .collect::<Vec<_>>();
    assert_eq!(roots.len(), 1);
    assert_eq!(roots[0].common().owner_handle, owner);
    let (point, direction) = match roots[0] {
        EntityType::Ray(r) => (r.base_point, r.direction),
        EntityType::XLine(r) => (r.base_point, r.direction),
        _ => unreachable!(),
    };
    assert_eq!(point, Vector3::new(2., 3., 0.));
    assert_eq!(direction, Vector3::UNIT_X);
    let inserts = opened
        .model_space_entities()
        .filter_map(|e| {
            if let EntityType::Insert(i) = e {
                Some(i)
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(inserts.len(), 2);
    for (point, rotation) in [
        (Vector3::new(35., -15., 4.), std::f64::consts::FRAC_PI_3),
        (Vector3::new(60., 10., 0.), 0.),
    ] {
        assert!(inserts.iter().any(|i| i.block_name == "Outer"
            && i.insert_point == point
            && (i.rotation - rotation).abs() < 1e-12));
    }
}

#[test]
fn mixed_capture_and_native_policy_remain_distinct() {
    use opencaddocument::entities::{Circle, MLine};
    let mut source = Document::new();
    source
        .add_entity(EntityType::MLine(Box::new(MLine::from_points(&[
            Vector3::ZERO,
            Vector3::UNIT_X,
        ]))))
        .unwrap();
    source
        .add_entity(EntityType::Ray(Ray::new(Vector3::ZERO, Vector3::UNIT_X)))
        .unwrap();
    source
        .add_entity(EntityType::XLine(XLine::new(
            Vector3::ZERO,
            Vector3::UNIT_Y,
        )))
        .unwrap();
    source
        .add_entity(EntityType::Circle(Circle::new()))
        .unwrap();
    let drawing = Ifccad.export_ifccad(&source).unwrap().drawing;
    assert_eq!(drawing.model.entities.len(), 4);
    assert_eq!(
        drawing
            .model
            .entities
            .iter()
            .filter(|e| e.as_opaque().is_some())
            .count(),
        3
    );
    let envelope = drawing.preservation.as_ref().unwrap();
    assert_eq!(envelope.sources.len(), 1);
    assert_eq!(
        envelope
            .records
            .iter()
            .filter(|r| r.payload.is_some())
            .count(),
        1
    );
    assert_eq!(envelope.sources[0].provider_revision, "typed-selection-1");
    let (opened, context) = Ifccad.import_ifccad_preserving(&drawing).unwrap();
    assert_eq!(context.blocked_entities().count(), 0);
    assert_eq!(
        opened
            .document
            .entities()
            .filter(|e| matches!(
                e,
                EntityType::MLine(_)
                    | EntityType::Ray(_)
                    | EntityType::XLine(_)
                    | EntityType::Circle(_)
            ))
            .count(),
        4
    );
}

#[test]
fn unclaimed_unsupported_root_is_rejected() {
    use opencaddocument::entities::Circle;
    use opencaddocument::selection::*;
    let mut source = Document::new();
    let ray = source
        .add_entity(EntityType::Ray(Ray::new(Vector3::ZERO, Vector3::UNIT_X)))
        .unwrap();
    let circle = source
        .add_entity(EntityType::Circle(Circle::new()))
        .unwrap();
    let mut drawing = Ifccad.export_ifccad(&source).unwrap().drawing;
    let backing = drawing
        .preservation
        .as_mut()
        .unwrap()
        .records
        .iter_mut()
        .find(|r| r.payload.is_some())
        .unwrap();
    let mut request = CaptureRequest::new(&backing.source_key, vec![ray, circle]);
    request.external.insert(SelectionRecordKey {
        kind: SelectionRecordKind::Layer,
        handle: source.layers.get("0").unwrap().handle,
    });
    let selection = DocumentSelection::capture(&source, &request)
        .unwrap()
        .selection;
    backing.payload.as_mut().unwrap().bytes =
        opencaddocument::selection_storage::encode(&selection).unwrap();
    assert!(Ifccad.import_ifccad_preserving(&drawing).is_err());
}

#[test]
fn current_opaque_visibility_and_scale_override_snapshot() {
    for ray in [true, false] {
        let mut source = Document::new();
        source
            .add_entity(if ray {
                EntityType::Ray(Ray::new(Vector3::ZERO, Vector3::UNIT_X))
            } else {
                EntityType::XLine(XLine::new(Vector3::ZERO, Vector3::UNIT_Y))
            })
            .unwrap();
        let mut drawing = Ifccad.export_ifccad(&source).unwrap().drawing;
        let opaque = match &mut drawing.model.entities[0] {
            opencaddocument::ifccad::IfccadEntity::Opaque(e) => e,
            _ => panic!("not opaque"),
        };
        opaque.visible = false;
        opaque.appearance.as_mut().unwrap().line_pattern_scale = 3.25;
        let (opened, context) = Ifccad.import_ifccad_preserving(&drawing).unwrap();
        assert_eq!(context.blocked_entities().count(), 0);
        let entity = opened
            .document
            .get_entity(opened.entity_handles[&drawing.model.entities[0].id()])
            .unwrap();
        assert!(entity.common().invisible);
        assert_eq!(entity.common().linetype_scale, 3.25);
    }
}

#[test]
fn duplicate_live_root_claim_is_rejected() {
    let mut source = Document::new();
    for x in [2., 12.] {
        source
            .add_entity(EntityType::Ray(Ray::new(
                Vector3::new(x, 0., 0.),
                Vector3::UNIT_X,
            )))
            .unwrap();
    }
    let mut drawing = Ifccad.export_ifccad(&source).unwrap().drawing;
    let records = &mut drawing.preservation.as_mut().unwrap().records;
    let keys = records
        .iter()
        .filter(|r| r.subject.is_some())
        .map(|r| r.source_key.clone())
        .collect::<Vec<_>>();
    records
        .iter_mut()
        .filter(|r| r.subject.is_some())
        .nth(1)
        .unwrap()
        .source_key = keys[0].clone();
    let error = Ifccad.import_ifccad_preserving(&drawing).unwrap_err();
    assert!(
        error.to_string().contains("IFCCAD-PRESERVATION-002")
            || error.to_string().contains("duplicate"),
        "{error}"
    );
}

#[test]
fn cross_owner_backing_is_rejected() {
    let mut source = Document::new();
    source
        .add_entity(EntityType::Ray(Ray::new(Vector3::ZERO, Vector3::UNIT_X)))
        .unwrap();
    source
        .add_entity_to_layout(
            EntityType::XLine(XLine::new(Vector3::ZERO, Vector3::UNIT_Y)),
            "Layout1",
        )
        .unwrap();
    let mut drawing = Ifccad.export_ifccad(&source).unwrap().drawing;
    let model = drawing.model.entities[0]
        .as_opaque()
        .unwrap()
        .preservation_record_id;
    let paper = drawing.paper_layouts[0].entities[0]
        .as_opaque()
        .unwrap()
        .preservation_record_id;
    let records = &mut drawing.preservation.as_mut().unwrap().records;
    let model_record = records.iter().find(|r| r.id == model).unwrap().clone();
    let paper_record = records.iter_mut().find(|r| r.id == paper).unwrap();
    paper_record.storage_backing = model_record.storage_backing;
    paper_record.source_id = model_record.source_id.clone();
    let handle = paper_record
        .source_key
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned();
    paper_record.source_key = format!("{}/entity/{handle}", model_record.source_id);
    let error = Ifccad.import_ifccad_preserving(&drawing).unwrap_err();
    assert!(
        error.to_string().contains("shared across owners"),
        "{error}"
    );
}
