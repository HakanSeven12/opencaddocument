#![cfg(feature = "selection-storage")]
use opencaddocument::entities::{Polyline2D, Vertex2D};
use opencaddocument::selection::*;
use opencaddocument::{Document, EntityType, Handle, Vector3};
use std::collections::{BTreeMap, BTreeSet};

fn selection(normal: Vector3) -> DocumentSelection {
    let mut source = Document::new();
    let mut value = Polyline2D::new();
    value.normal = normal;
    value.elevation = 5.0;
    value.vertices = vec![
        Vertex2D::new(Vector3::ZERO),
        Vertex2D::new(Vector3::new(12.0, 7.0, 0.0)),
    ];
    value.vertices[0].id = 17;
    value.vertices[1].id = 23;
    let h = source
        .add_entity(EntityType::Polyline2D(Box::new(value)))
        .unwrap();
    let mut request = CaptureRequest::new("classic", vec![h]);
    request.external.insert(SelectionRecordKey {
        kind: SelectionRecordKind::Layer,
        handle: source.layers.get("0").unwrap().handle,
    });
    let captured = DocumentSelection::capture(&source, &request)
        .unwrap()
        .selection;
    let bytes = opencaddocument::selection_storage::encode(&captured).unwrap();
    drop(source);
    opencaddocument::selection_storage::decode(&bytes).unwrap()
}
fn request(
    s: &DocumentSelection,
    target: &Document,
    transform: SelectionPlacement,
) -> ReconstructionRequest {
    ReconstructionRequest {
        model_space: target.header.model_space_block_handle,
        coordinates: CoordinatePolicy::DrawingCoordinates,
        roots: vec![RootReconstruction {
            root: s.roots()[0],
            transform,
            order: SelectionDrawOrder::Append,
            layer: Some(target.layers.get("0").unwrap().handle),
            linetype: None,
            appearance: RootAppearanceOverrides::default(),
        }],
        resources: BTreeMap::new(),
        external: vec![],
    }
}

#[test]
fn classic_reconstruction_allocates_owned_records() {
    let s = selection(Vector3::UNIT_Z);
    let target = Document::new();
    let outcome = s
        .reconstruct_available(&target, &request(&s, &target, SelectionPlacement::Identity))
        .unwrap();
    let RootReconstructionStatus::Applied { entity, .. } = outcome.roots[0].status else {
        panic!("{:?}", outcome.roots[0].status)
    };
    let EntityType::Polyline2D(p) = outcome.document.get_entity(entity).unwrap() else {
        panic!("classic kind")
    };
    let ids = [
        entity,
        p.vertices[0].handle,
        p.vertices[1].handle,
        p.seqend_handle.unwrap(),
    ];
    assert!(ids.iter().all(|h| !h.is_null()));
    assert_eq!(ids.into_iter().collect::<BTreeSet<_>>().len(), 4);
    assert_eq!(
        p.vertices.iter().map(|v| v.id).collect::<Vec<_>>(),
        [17, 23]
    );
    assert_eq!(target.entity_count(), 0);
    let members = &outcome
        .document
        .block_records
        .iter()
        .find(|b| b.handle == target.header.model_space_block_handle)
        .unwrap()
        .entity_handles;
    assert_eq!(members.iter().filter(|h| **h == entity).count(), 1);
    assert!(!members.contains(&p.vertices[0].handle));
}

#[test]
fn translation_uses_parent_elevation() {
    let s = selection(Vector3::UNIT_Z);
    let target = Document::new();
    let out = s
        .reconstruct_available(
            &target,
            &request(
                &s,
                &target,
                SelectionPlacement::Translate(Vector3::new(8.0, 0.0, 3.0)),
            ),
        )
        .unwrap();
    let RootReconstructionStatus::Applied { entity, .. } = out.roots[0].status else {
        panic!("{:?}", out.roots[0].status)
    };
    let EntityType::Polyline2D(p) = out.document.get_entity(entity).unwrap() else {
        panic!("classic kind")
    };
    assert_eq!(p.elevation, 8.0);
    assert_eq!(p.vertices[0].location, Vector3::new(8.0, 0.0, 0.0));
    assert_eq!(p.vertices[1].location, Vector3::new(20.0, 7.0, 0.0));
}

#[test]
fn overflowing_translation_blocks_without_insertion() {
    let s = selection(Vector3::UNIT_Z);
    let target = Document::new();
    let out = s
        .reconstruct_available(
            &target,
            &request(
                &s,
                &target,
                SelectionPlacement::Translate(Vector3::new(f64::INFINITY, 0.0, 0.0)),
            ),
        )
        .unwrap();
    assert!(matches!(
        out.roots[0].status,
        RootReconstructionStatus::Blocked { .. }
    ));
    assert_eq!(out.document.entity_count(), target.entity_count());
}

#[test]
fn destination_child_identity_collisions_are_protected() {
    let s = selection(Vector3::UNIT_Z);
    let mut target = Document::new();
    let mut existing = Polyline2D::new();
    let mut v = Vertex2D::new(Vector3::ZERO);
    v.handle = Handle::new(1_000_000);
    existing.vertices = vec![v, Vertex2D::new(Vector3::UNIT_X)];
    target
        .add_entity(EntityType::Polyline2D(Box::new(existing)))
        .unwrap();
    let out = s
        .reconstruct_available(&target, &request(&s, &target, SelectionPlacement::Identity))
        .unwrap();
    let RootReconstructionStatus::Applied { entity, .. } = out.roots[0].status else {
        panic!("{:?}", out.roots[0].status)
    };
    assert!(entity.value() > 1_000_000);
}

#[test]
fn negative_and_oblique_normals_translate_in_owner_coordinates() {
    let delta = Vector3::new(8.0, 2.0, 3.0);
    for normal in [Vector3::new(0.0, 0.0, -1.0), Vector3::new(0.0, 0.6, 0.8)] {
        let s = selection(normal);
        let target = Document::new();
        let out = s
            .reconstruct_available(
                &target,
                &request(&s, &target, SelectionPlacement::Translate(delta)),
            )
            .unwrap();
        let RootReconstructionStatus::Applied { entity, .. } = out.roots[0].status else {
            panic!("{:?}", out.roots[0].status)
        };
        let EntityType::Polyline2D(p) = out.document.get_entity(entity).unwrap() else {
            panic!("classic kind")
        };
        let (before_origin, before_x, before_y) =
            opencaddocument::Placement::from_ocs(Vector3::new(0.0, 0.0, 5.0), normal, 0.0)
                .to_axes();
        let (after_origin, after_x, after_y) = opencaddocument::Placement::from_ocs(
            Vector3::new(0.0, 0.0, p.elevation),
            p.normal,
            0.0,
        )
        .to_axes();
        for (v, (x, y)) in p.vertices.iter().zip([(0.0, 0.0), (12.0, 7.0)]) {
            let expected = before_origin + before_x * x + before_y * y + delta;
            let actual = after_origin + after_x * v.location.x + after_y * v.location.y;
            assert!(
                (actual - expected).length() < 1e-12,
                "{actual:?} != {expected:?}"
            );
            assert_eq!(v.location.z, 0.0);
        }
    }
}

#[test]
fn exhausted_child_reservation_is_atomic() {
    let s = selection(Vector3::UNIT_Z);
    let mut target = Document::new();
    let mut existing = Polyline2D::new();
    existing.vertices = vec![Vertex2D::new(Vector3::ZERO), Vertex2D::new(Vector3::UNIT_X)];
    existing.vertices[0].handle = Handle::new(u64::MAX - 2);
    target
        .add_entity(EntityType::Polyline2D(Box::new(existing)))
        .unwrap();
    let before = target.clone();
    assert!(s
        .reconstruct_available(&target, &request(&s, &target, SelectionPlacement::Identity))
        .is_err());
    assert_eq!(target, before);
}

#[test]
fn blocked_geometry_reserves_nothing_and_identity_keeps_signed_zero() {
    for invalid in [false, true] {
        let mut source = Document::new();
        let mut value = Polyline2D::new();
        value.elevation = -0.0;
        value.vertices = vec![
            Vertex2D::new(Vector3::new(-0.0, 0.0, -0.0)),
            Vertex2D::new(Vector3::UNIT_X),
        ];
        value.vertices[0].bulge = -0.0;
        if invalid {
            value.vertices[0].start_width = -1.0;
        }
        let h = source
            .add_entity(EntityType::Polyline2D(Box::new(value)))
            .unwrap();
        let mut req = CaptureRequest::new("bits", vec![h]);
        req.external.insert(SelectionRecordKey {
            kind: SelectionRecordKind::Layer,
            handle: source.layers.get("0").unwrap().handle,
        });
        let s = DocumentSelection::capture(&source, &req).unwrap().selection;
        let s = opencaddocument::selection_storage::decode(
            &opencaddocument::selection_storage::encode(&s).unwrap(),
        )
        .unwrap();
        let target = Document::new();
        let out = s
            .reconstruct_available(&target, &request(&s, &target, SelectionPlacement::Identity))
            .unwrap();
        if invalid {
            assert!(matches!(
                out.roots[0].status,
                RootReconstructionStatus::Blocked { .. }
            ));
            assert_eq!(out.document.next_handle(), target.next_handle());
            assert_eq!(out.document.entity_count(), 0);
        } else {
            let RootReconstructionStatus::Applied { entity, .. } = out.roots[0].status else {
                panic!()
            };
            let EntityType::Polyline2D(p) = out.document.get_entity(entity).unwrap() else {
                panic!()
            };
            for v in [
                p.elevation,
                p.vertices[0].location.x,
                p.vertices[0].location.z,
                p.vertices[0].bulge,
            ] {
                assert_eq!(v.to_bits(), (-0.0f64).to_bits());
            }
        }
    }
}

#[test]
fn mixed_applied_and_blocked_composites_have_disjoint_children() {
    let mut source = Document::new();
    let mut roots = Vec::new();
    for invalid in [false, true, false] {
        let mut p = Polyline2D::new();
        p.vertices = vec![Vertex2D::new(Vector3::ZERO), Vertex2D::new(Vector3::UNIT_X)];
        p.vertices[0].id = 17;
        if invalid {
            p.thickness = f64::NAN;
        }
        roots.push(
            source
                .add_entity(EntityType::Polyline2D(Box::new(p)))
                .unwrap(),
        );
    }
    let mut req = CaptureRequest::new("mixed", roots);
    req.external.insert(SelectionRecordKey {
        kind: SelectionRecordKind::Layer,
        handle: source.layers.get("0").unwrap().handle,
    });
    let s = DocumentSelection::capture(&source, &req).unwrap().selection;
    let target = Document::new();
    let mut req = request(&s, &target, SelectionPlacement::Identity);
    req.roots = s
        .roots()
        .iter()
        .map(|root| RootReconstruction {
            root: *root,
            ..req.roots[0].clone()
        })
        .collect();
    let out = s.reconstruct_available(&target, &req).unwrap();
    assert_eq!(out.document.entity_count(), 2);
    assert!(matches!(
        out.roots[1].status,
        RootReconstructionStatus::Blocked { .. }
    ));
    let mut ids = BTreeSet::new();
    for root in &out.roots {
        if let RootReconstructionStatus::Applied { entity, .. } = root.status {
            assert!(ids.insert(entity));
            let EntityType::Polyline2D(p) = out.document.get_entity(entity).unwrap() else {
                panic!()
            };
            assert_eq!(p.vertices[0].id, 17);
            for handle in p.vertices.iter().map(|v| v.handle).chain(p.seqend_handle) {
                assert!(!handle.is_null() && ids.insert(handle));
            }
        }
    }
    assert_eq!(ids.len(), 8);
}
