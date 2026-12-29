#![cfg(feature = "selection-storage")]
#[path = "support/selection_leaf.rs"]
mod support;
use opencaddocument::selection::*;
use opencaddocument::{Document, EntityType, Vector3};
use std::collections::BTreeMap;
fn capture(cases: Vec<(&str, EntityType)>) -> DocumentSelection {
    let (source, request) = support::source_with_leaves(cases);
    let s = DocumentSelection::capture(&source, &request)
        .unwrap()
        .selection;
    opencaddocument::selection_storage::decode(
        &opencaddocument::selection_storage::encode(&s).unwrap(),
    )
    .unwrap()
}
fn request(
    s: &DocumentSelection,
    target: &Document,
    transform: SelectionPlacement,
) -> ReconstructionRequest {
    ReconstructionRequest {
        model_space: target.header.model_space_block_handle,
        coordinates: CoordinatePolicy::DrawingCoordinates,
        roots: s
            .roots()
            .iter()
            .map(|&root| RootReconstruction {
                root,
                transform,
                order: SelectionDrawOrder::Append,
                layer: Some(target.layers.get("0").unwrap().handle),
                linetype: None,
                appearance: RootAppearanceOverrides::default(),
            })
            .collect(),
        resources: BTreeMap::new(),
        external: vec![],
    }
}
fn applied(
    s: &DocumentSelection,
    target: &Document,
    transform: SelectionPlacement,
) -> Vec<EntityType> {
    let out = s
        .reconstruct_available(target, &request(s, target, transform))
        .unwrap();
    out.roots
        .iter()
        .map(|r| match r.status {
            RootReconstructionStatus::Applied { entity, .. } => {
                out.document.get_entity(entity).unwrap().clone()
            }
            _ => panic!("{:?}", r.status),
        })
        .collect()
}
#[test]
fn identity_keeps_leaf_fields() {
    let s = capture(support::leaf_cases());
    let values = applied(&s, &Document::new(), SelectionPlacement::Identity);
    for (original, restored) in support::leaf_cases().iter().map(|(_, e)| e).zip(values) {
        let mut expected = original.clone();
        *expected.common_mut() = restored.common().clone();
        assert_eq!(restored, expected);
    }
}
#[test]
fn wcs_translation_respects_ocs() {
    let mut cases = support::leaf_cases();
    for (_, e) in &mut cases {
        match e {
            EntityType::Circle(v) => {
                v.center = Vector3::new(2.0, 3.0, 4.0);
                v.normal = Vector3::UNIT_Y;
            }
            EntityType::Arc(v) => {
                v.center = Vector3::new(2.0, 3.0, 4.0);
                v.normal = Vector3::UNIT_Y;
            }
            EntityType::LwPolyline(v) => {
                v.normal = Vector3::UNIT_Y;
                v.elevation = 4.0;
            }
            EntityType::Ray(v) => v.base_point = Vector3::new(2.0, 3.0, 4.0),
            EntityType::XLine(v) => v.base_point = Vector3::new(2.0, 3.0, 4.0),
            _ => {}
        }
    }
    let s = capture(cases);
    for e in applied(
        &s,
        &Document::new(),
        SelectionPlacement::Translate(Vector3::new(8.0, 2.0, 0.0)),
    ) {
        match e {
            EntityType::Circle(v) => {
                assert_eq!(v.center, Vector3::new(-6.0, 3.0, 6.0));
                assert_eq!(v.normal, Vector3::UNIT_Y);
                assert_eq!(v.radius, 1.0);
            }
            EntityType::Arc(v) => {
                assert_eq!(v.center, Vector3::new(-6.0, 3.0, 6.0));
                assert_eq!(v.normal, Vector3::UNIT_Y);
            }
            EntityType::LwPolyline(v) => {
                assert_eq!(v.vertices[0].location.x, -6.0);
                assert_eq!(v.elevation, 6.0);
                assert_eq!(v.vertices[0].bulge, 0.5);
            }
            EntityType::Ray(v) => {
                assert_eq!(v.base_point, Vector3::new(10.0, 5.0, 4.0));
                assert_eq!(v.direction, Vector3::UNIT_X);
            }
            EntityType::XLine(v) => {
                assert_eq!(v.base_point, Vector3::new(10.0, 5.0, 4.0));
                assert_eq!(v.direction, Vector3::UNIT_Y);
            }
            _ => {}
        }
    }
}
#[test]
fn invalid_leaf_or_overflow_is_blocked() {
    let mut bad = opencaddocument::entities::Point::new();
    bad.location.x = f64::NAN;
    let s = capture(vec![("POINT", EntityType::Point(bad))]);
    let target = Document::new();
    let out = s
        .reconstruct_available(&target, &request(&s, &target, SelectionPlacement::Identity))
        .unwrap();
    assert!(
        matches!(&out.roots[0].status,RootReconstructionStatus::Blocked { reasons } if reasons[0].kind==ReconstructionBlockerKind::InvalidGeometry)
    );
    assert_eq!(out.document, target);
}

#[test]
fn point_display_context_blocks_only_point() {
    let (mut source, req) =
        support::source_with_leaves(support::leaf_cases().into_iter().take(2).collect());
    source.header.point_display_mode = 3;
    source.header.point_display_size = -5.0;
    let s = DocumentSelection::capture(&source, &req).unwrap().selection;
    let mut target = Document::new();
    let out = s
        .reconstruct_available(&target, &request(&s, &target, SelectionPlacement::Identity))
        .unwrap();
    assert!(
        matches!(&out.roots[0].status,RootReconstructionStatus::Blocked { reasons } if reasons[0].kind==ReconstructionBlockerKind::ContextMismatch)
    );
    assert!(matches!(
        out.roots[1].status,
        RootReconstructionStatus::Applied { .. }
    ));
    assert_eq!(out.document.header.point_display_mode, 0);
    assert_eq!(out.document.header.point_display_size, 0.0);
    target.header.point_display_mode = 3;
    target.header.point_display_size = -5.0;
    assert_eq!(applied(&s, &target, SelectionPlacement::Identity).len(), 2);
    target.header.point_display_size = f64::NAN;
    let out = s
        .reconstruct_available(&target, &request(&s, &target, SelectionPlacement::Identity))
        .unwrap();
    assert!(
        matches!(&out.roots[0].status,RootReconstructionStatus::Blocked { reasons } if reasons[0].kind==ReconstructionBlockerKind::ContextMismatch)
    );
}
#[test]
fn geometry_structure_boundaries_and_large_finite_direction() {
    use opencaddocument::entities::*;
    let mut cases = Vec::new();
    let mut p = Point::new();
    p.normal = Vector3::ZERO;
    cases.push(("POINT", EntityType::Point(p)));
    let mut c = Circle::new();
    c.radius = 0.0;
    cases.push(("CIRCLE", EntityType::Circle(c)));
    let mut a = Arc::new();
    a.radius = -1.0;
    cases.push(("ARC", EntityType::Arc(a)));
    let mut e = Ellipse::new();
    e.minor_axis_ratio = 2.0;
    cases.push(("ELLIPSE", EntityType::Ellipse(Box::new(e))));
    let mut l = LwPolyline::from_points(vec![
        opencaddocument::Vector2::ZERO,
        opencaddocument::Vector2::UNIT_X,
    ]);
    l.vertices[0].start_width = -1.0;
    cases.push(("LWPOLYLINE", EntityType::LwPolyline(l)));
    cases.push(("SPLINE", EntityType::Spline(Box::new(Spline::new()))));
    cases.push((
        "RAY",
        EntityType::Ray(Ray::new(Vector3::ZERO, Vector3::ZERO)),
    ));
    cases.push((
        "XLINE",
        EntityType::XLine(XLine::new(Vector3::ZERO, Vector3::ZERO)),
    ));
    let s = capture(cases);
    let target = Document::new();
    let out = s
        .reconstruct_available(&target, &request(&s, &target, SelectionPlacement::Identity))
        .unwrap();
    assert!(out.roots.iter().all(|r| matches!(&r.status,RootReconstructionStatus::Blocked { reasons } if reasons[0].kind==ReconstructionBlockerKind::InvalidGeometry)));
    assert_eq!(out.document, target);
    for field in [0, 1, 2, 3] {
        let (_, mut entity) = support::leaf_cases().remove(5);
        let EntityType::Spline(v) = &mut entity else {
            unreachable!()
        };
        match field {
            0 => v.knots.pop().map(|_| ()).unwrap(),
            1 => v.knots = vec![0.0, 1.0, 0.0, 1.0],
            2 => v.weights = vec![1.0],
            _ => v.weights = vec![1.0, -1.0],
        }
        let s = capture(vec![("SPLINE", entity)]);
        let out = s
            .reconstruct_available(&target, &request(&s, &target, SelectionPlacement::Identity))
            .unwrap();
        assert!(matches!(
            out.roots[0].status,
            RootReconstructionStatus::Blocked { .. }
        ));
    }
    let mut ray = Ray::new(Vector3::new(f64::MAX, 0.0, 0.0), Vector3::UNIT_X);
    ray.direction = Vector3::new(f64::MAX, f64::MAX, 0.0);
    let s = capture(vec![("RAY", EntityType::Ray(ray))]);
    assert_eq!(applied(&s, &target, SelectionPlacement::Identity).len(), 1);
    let out = s
        .reconstruct_available(
            &target,
            &request(
                &s,
                &target,
                SelectionPlacement::Translate(Vector3::new(f64::MAX, 0.0, 0.0)),
            ),
        )
        .unwrap();
    assert!(
        matches!(&out.roots[0].status,RootReconstructionStatus::Blocked { reasons } if reasons[0].kind==ReconstructionBlockerKind::InvalidGeometry)
    );
    assert_eq!(out.document, target);
}

fn gallery_cases() -> Vec<(&'static str, EntityType)> {
    use opencaddocument::entities::{Line, MLine, Polyline2D, Spline, Vertex2D};
    let mut cases = support::leaf_cases();
    cases.push((
        "LINE",
        EntityType::Line(Line::from_points(
            Vector3::new(2.0, 3.0, 0.0),
            Vector3::new(7.0, 5.0, 0.0),
        )),
    ));
    cases.push((
        "MLINE",
        EntityType::MLine(Box::new(MLine::from_points(&[
            Vector3::new(2.0, 3.0, 0.0),
            Vector3::new(7.0, 5.0, 0.0),
        ]))),
    ));
    cases.push((
        "FIT_SPLINE",
        EntityType::Spline(Box::new(Spline::from_fit_points(vec![
            Vector3::new(10.0, 0.0, 0.0),
            Vector3::new(12.0, 3.0, 0.0),
            Vector3::new(15.0, 0.0, 0.0),
        ]))),
    ));
    let mut classic = Polyline2D::new();
    classic.elevation = 5.0;
    classic.start_width = 2.0;
    classic.end_width = 3.0;
    classic.thickness = -2.0;
    classic.vertices = vec![
        Vertex2D::new(Vector3::new(0.0, 0.0, 0.0)),
        Vertex2D::new(Vector3::new(12.0, 0.0, 0.0)),
        Vertex2D::new(Vector3::new(12.0, 7.0, 0.0)),
    ];
    classic.vertices[0].id = 17;
    classic.vertices[1].id = 23;
    classic.vertices[1].bulge = 0.5;
    classic.vertices[1].start_width = 1.0;
    classic.vertices[1].end_width = 2.0;
    cases.push((
        "CLASSIC_POLYLINE",
        EntityType::Polyline2D(Box::new(classic)),
    ));
    cases
}
fn add_definition(doc: &mut Document, name: &str) -> opencaddocument::Handle {
    let mut block = opencaddocument::tables::BlockRecord::new(name);
    block.handle = doc.allocate_handle();
    block.block_entity_handle = doc.allocate_handle();
    block.block_end_handle = doc.allocate_handle();
    let handle = block.handle;
    doc.block_records.add(block).unwrap();
    handle
}
fn add_member(
    doc: &mut Document,
    mut entity: EntityType,
    owner: opencaddocument::Handle,
) -> opencaddocument::Handle {
    entity.common_mut().owner_handle = owner;
    doc.add_entity(entity).unwrap()
}
fn layout(doc: &Document, name: &str) -> (opencaddocument::Handle, opencaddocument::Handle) {
    doc.objects
        .iter()
        .find_map(|(&h, o)| match o {
            opencaddocument::objects::ObjectType::Layout(l) if l.name == name => {
                Some((h, l.block_record))
            }
            _ => None,
        })
        .unwrap()
}
fn numeric(v: f64, w: f64) {
    assert!((v - w).abs() < 1e-9, "{v} != {w}");
}
fn point(v: Vector3, w: Vector3) {
    numeric(v.x, w.x);
    numeric(v.y, w.y);
    numeric(v.z, w.z);
}
fn geometry_oracle(expected: &EntityType, actual: &EntityType) {
    match (expected, actual) {
        (EntityType::Point(a), EntityType::Point(b)) => {
            point(a.location, b.location);
            point(a.normal, b.normal);
            numeric(a.thickness, b.thickness);
        }
        (EntityType::Circle(a), EntityType::Circle(b)) => {
            point(a.center, b.center);
            point(a.normal, b.normal);
            numeric(a.radius, b.radius);
        }
        (EntityType::Arc(a), EntityType::Arc(b)) => {
            point(a.center, b.center);
            point(a.normal, b.normal);
            numeric(a.radius, b.radius);
            numeric(a.start_angle, b.start_angle);
            numeric(a.end_angle, b.end_angle);
        }
        (EntityType::Ellipse(a), EntityType::Ellipse(b)) => {
            point(a.center, b.center);
            point(a.major_axis, b.major_axis);
            point(a.normal, b.normal);
            numeric(a.minor_axis_ratio, b.minor_axis_ratio);
            numeric(a.start_parameter, b.start_parameter);
            numeric(a.end_parameter, b.end_parameter);
        }
        (EntityType::Polyline2D(a), EntityType::Polyline2D(b)) => {
            assert_eq!(a.vertices.len(), b.vertices.len());
            assert_eq!(a.flags, b.flags);
            point(a.normal, b.normal);
            numeric(a.elevation, b.elevation);
            numeric(a.thickness, b.thickness);
            // The defaults give way once a vertex has a width of its own.
            let own = |v: &opencaddocument::entities::Vertex2D| {
                v.start_width != 0.0 || v.end_width != 0.0
            };
            let kept = if a.vertices.iter().any(own) { 0.0 } else { 1.0 };
            numeric(a.start_width * kept, b.start_width);
            numeric(a.end_width * kept, b.end_width);
            for (v, w) in a.vertices.iter().zip(&b.vertices) {
                point(v.location, w.location);
                numeric(v.bulge, w.bulge);
                // A vertex's own width of 0 stays 0 in both formats, also in a
                // polyline with a default width.
                numeric(v.start_width, w.start_width);
                numeric(v.end_width, w.end_width);
                assert_eq!(v.id, w.id);
            }
        }
        // Newly authored ordinary geometry can down-save to LWPOLYLINE;
        // file-read/reconstructed classic geometry retains POLYLINE form.
        (EntityType::Polyline2D(a), EntityType::LwPolyline(b)) => {
            assert_eq!(a.vertices.len(), b.vertices.len());
            assert_eq!(a.flags.is_closed(), b.is_closed);
            assert_eq!(a.flags.bits() & 128 != 0, b.plinegen);
            numeric(a.elevation, b.elevation);
            numeric(a.thickness, b.thickness);
            point(a.normal, b.normal);
            for (v, w) in a.vertices.iter().zip(&b.vertices) {
                numeric(v.location.x, w.location.x);
                numeric(v.location.y, w.location.y);
                numeric(v.bulge, w.bulge);
                numeric(
                    if v.start_width == 0.0 {
                        a.start_width
                    } else {
                        v.start_width
                    },
                    w.start_width,
                );
                numeric(
                    if v.end_width == 0.0 {
                        a.end_width
                    } else {
                        v.end_width
                    },
                    w.end_width,
                );
                assert_eq!(v.id, w.vertex_id);
            }
        }
        (EntityType::LwPolyline(a), EntityType::LwPolyline(b)) => {
            assert_eq!(a.vertices.len(), b.vertices.len());
            point(a.normal, b.normal);
            numeric(a.elevation, b.elevation);
            for (a, b) in a.vertices.iter().zip(&b.vertices) {
                numeric(a.location.x, b.location.x);
                numeric(a.location.y, b.location.y);
                numeric(a.bulge, b.bulge);
                numeric(a.start_width, b.start_width);
                numeric(a.end_width, b.end_width);
                assert_eq!(a.vertex_id, b.vertex_id);
            }
        }
        (EntityType::Spline(a), EntityType::Spline(b)) => {
            assert_eq!(a.degree, b.degree);
            if !a.control_points.is_empty() {
                assert_eq!(a.control_points.len(), b.control_points.len());
            }
            assert_eq!(a.fit_points.len(), b.fit_points.len());
            for (a, b) in a.control_points.iter().zip(&b.control_points) {
                point(*a, *b);
            }
            for (a, b) in a.fit_points.iter().zip(&b.fit_points) {
                point(*a, *b);
            }
            if !a.control_points.is_empty() {
                assert_eq!(a.knots, b.knots);
                assert_eq!(a.weights, b.weights);
            }
        }
        (EntityType::Ray(a), EntityType::Ray(b)) => {
            point(a.base_point, b.base_point);
            point(a.direction, b.direction);
        }
        (EntityType::XLine(a), EntityType::XLine(b)) => {
            point(a.base_point, b.base_point);
            point(a.direction, b.direction);
        }
        (EntityType::Line(a), EntityType::Line(b)) => {
            point(a.start, b.start);
            point(a.end, b.end);
        }
        (EntityType::MLine(a), EntityType::MLine(b)) => {
            assert_eq!(a.vertices.len(), b.vertices.len());
            for (a, b) in a.vertices.iter().zip(&b.vertices) {
                point(a.position, b.position);
                point(a.direction, b.direction);
                point(a.miter, b.miter);
            }
            numeric(a.scale_factor, b.scale_factor);
        }
        _ => panic!("family mismatch: {expected:?} versus {actual:?}"),
    }
}
fn mixed_gallery(format: &dyn opencaddocument::Format, extension: &str) {
    use opencaddocument::{entities::Insert, Handle};
    let mut target = Document::new();
    target.add_layout("Sheet B").unwrap();
    let inner = add_definition(&mut target, "Inner");
    let outer = add_definition(&mut target, "Outer");
    add_member(
        &mut target,
        EntityType::Insert(Box::new(Insert::new("Inner", Vector3::new(4.0, 5.0, 0.0)))),
        outer,
    );
    let placements = [50.0, 60.0].map(|x| {
        target
            .add_entity(EntityType::Insert(Box::new(Insert::new(
                "Outer",
                Vector3::new(x, 10.0, 0.0),
            ))))
            .unwrap()
    });
    let owners = [
        target.header.model_space_block_handle,
        layout(&target, "Layout1").1,
        layout(&target, "Sheet B").1,
        inner,
    ];
    let anchors = owners.map(|owner| {
        add_member(
            &mut target,
            EntityType::Line(opencaddocument::Line::from_points(
                Vector3::new(-100.0, 0.0, 0.0),
                Vector3::new(-100.0, 1.0, 0.0),
            )),
            owner,
        )
    });
    // Explicit sparse SortEnts rank on each existing anchor.
    for (owner, anchor) in owners.into_iter().zip(anchors) {
        let ext = target.ensure_extension_dictionary(owner);
        let h = target.allocate_handle();
        let mut sort = opencaddocument::objects::SortEntitiesTable::for_block(owner);
        sort.owner_handle = ext;
        sort.handle = h;
        sort.add_entry(anchor, opencaddocument::Handle::new(1));
        target.objects.insert(
            h,
            opencaddocument::objects::ObjectType::SortEntitiesTable(sort),
        );
        let Some(opencaddocument::objects::ObjectType::Dictionary(d)) =
            target.objects.get_mut(&ext)
        else {
            panic!()
        };
        d.add_entry(
            opencaddocument::objects::SortEntitiesTable::DICTIONARY_KEY,
            h,
        );
    }
    let mut source = target.clone();
    let model = source.header.model_space_block_handle;
    let sheet_a = layout(&source, "Layout1").1;
    let sheet_b = layout(&source, "Sheet B").1;
    let mut groups = Vec::new();
    let mut all = Vec::new();
    for owner in [model, sheet_a, sheet_b, inner] {
        let roots = gallery_cases()
            .into_iter()
            .map(|(_, e)| add_member(&mut source, e, owner))
            .collect::<Vec<_>>();
        all.extend_from_slice(&roots);
        groups.push(roots);
    }
    let mut capture_request = CaptureRequest::new("mixed-gallery", all);
    capture_request.external.insert(SelectionRecordKey {
        kind: SelectionRecordKind::Layer,
        handle: source.layers.get("0").unwrap().handle,
    });
    let selection = DocumentSelection::capture(&source, &capture_request)
        .unwrap()
        .selection;
    let bytes = opencaddocument::selection_storage::encode(&selection).unwrap();
    let (direct_bytes, losses) = format.write(&source).unwrap();
    assert!(losses.is_empty(), "{losses:?}");
    let (direct, losses) = format.read(&direct_bytes).unwrap();
    assert!(losses.is_empty(), "{losses:?}");
    drop(source);
    let selection = opencaddocument::selection_storage::decode(&bytes).unwrap();
    let EntityType::Insert(moving) = target.get_entity_mut(placements[0]).unwrap() else {
        panic!()
    };
    moving.insert_point = Vector3::new(58.0, 10.0, 0.0);
    moving.rotation = std::f64::consts::FRAC_PI_6;
    let baseline = target.clone();
    let style = selection
        .records()
        .iter()
        .find(|r| matches!(r.payload, SelectionPayload::MLineStyle(_)))
        .unwrap()
        .key;
    let mut results = Vec::new();
    for (index, handles) in groups.iter().enumerate() {
        let mut req = request(&selection, &target, SelectionPlacement::Identity);
        req.roots.retain(|r| handles.contains(&r.root.handle));
        for root in &mut req.roots {
            root.order = SelectionDrawOrder::Before(anchors[index]);
        }
        // One shared native style reused for each owner; bindings stay centralized.
        req.resources.insert(
            style,
            ResourceAction::Reuse(target.header.current_multiline_style_handle),
        );
        let outcome = match index {
            0 => selection.reconstruct_available(&target, &req),
            1 | 2 => selection.reconstruct_paperspace(
                &target,
                &PaperSpaceReconstructionRequest {
                    layout: layout(&target, if index == 1 { "Layout1" } else { "Sheet B" }).0,
                    coordinates: req.coordinates,
                    roots: req.roots,
                    resources: req.resources,
                    external: req.external,
                },
            ),
            _ => selection.reconstruct_in_block_definition(
                &target,
                &BlockDefinitionReconstructionRequest {
                    block_record: inner,
                    coordinates: req.coordinates,
                    roots: req.roots,
                    resources: req.resources,
                    external: req.external,
                },
            ),
        }
        .unwrap();
        let restored = outcome
            .roots
            .iter()
            .map(|r| match r.status {
                RootReconstructionStatus::Applied { entity, .. } => entity,
                _ => panic!("{:?}", r.status),
            })
            .collect::<Vec<Handle>>();
        assert_eq!(restored.len(), gallery_cases().len());
        results.push(restored);
        target = outcome.document;
    }
    for h in placements {
        assert_eq!(target.get_entity(h), baseline.get_entity(h));
    }
    let (cad, losses) = format.write(&target).unwrap();
    assert!(losses.is_empty(), "{losses:?}");
    let (reopened, losses) = format.read(&cad).unwrap();
    assert!(losses.is_empty(), "{losses:?}");
    for (index, handles) in results.iter().enumerate() {
        let owner = match index {
            0 => reopened.header.model_space_block_handle,
            1 => layout(&reopened, "Layout1").1,
            2 => layout(&reopened, "Sheet B").1,
            _ => reopened.block_records.get("Inner").unwrap().handle,
        };
        let ext = reopened.extension_dictionary_handle(owner).unwrap();
        let opencaddocument::objects::ObjectType::Dictionary(d) = &reopened.objects[&ext] else {
            panic!()
        };
        let sort = d
            .get(opencaddocument::objects::SortEntitiesTable::DICTIONARY_KEY)
            .unwrap();
        let opencaddocument::objects::ObjectType::SortEntitiesTable(sort) =
            &reopened.objects[&sort]
        else {
            panic!()
        };
        let mut ordered = reopened
            .block_records
            .iter()
            .find(|b| b.handle == owner)
            .unwrap()
            .entity_handles
            .clone();
        ordered.sort_by_key(|h| sort.effective_sort_handle(*h));
        let actual = ordered
            .into_iter()
            .filter(|h| handles.contains(h) || *h == anchors[index])
            .collect::<Vec<_>>();
        let mut expected_order = handles.clone();
        expected_order.push(anchors[index]);
        assert_eq!(actual, expected_order);
        for (case_index, ((_, expected), handle)) in gallery_cases().iter().zip(handles).enumerate()
        {
            let actual = reopened.get_entity(*handle).unwrap();
            assert_eq!(actual.common().owner_handle, owner);
            assert_eq!(actual.common().layer, "0");
            geometry_oracle(expected, actual);
            if matches!(expected, EntityType::Polyline2D(_)) {
                let direct_value = direct.get_entity(groups[index][case_index]).unwrap();
                // Direct authored vertices have null child handles and can
                // down-save to LWPOLYLINE. Reconstruction assigns owned child
                // identities, so the codec retains its classic form. Compare
                // both to the same independent expected geometry and IDs.
                geometry_oracle(expected, direct_value);
                assert!(matches!(actual, EntityType::Polyline2D(_)));
            }
            if let EntityType::Polyline2D(value) = actual {
                let children: Vec<_> = value
                    .vertices
                    .iter()
                    .map(|v| v.handle)
                    .chain(value.seqend_handle)
                    .collect();
                assert_eq!(children.len(), value.vertices.len() + 1);
                assert_eq!(
                    children
                        .iter()
                        .copied()
                        .collect::<std::collections::BTreeSet<_>>()
                        .len(),
                    children.len()
                );
                assert!(children.iter().all(|h| !h.is_null() && h != handle));
                let members = &reopened
                    .block_records
                    .iter()
                    .find(|b| b.handle == owner)
                    .unwrap()
                    .entity_handles;
                assert!(children.iter().all(|h| !members.contains(h)));
            }
        }
    }
    let current = reopened
        .entities()
        .filter_map(|e| match e {
            EntityType::Insert(i) if i.block_name == "Outer" => Some((i.insert_point, i.rotation)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(current.len(), 2);
    assert!(current
        .iter()
        .any(|(p, r)| *p == Vector3::new(58.0, 10.0, 0.0)
            && (*r - std::f64::consts::FRAC_PI_6).abs() < 1e-12));
    assert!(current
        .iter()
        .any(|(p, r)| *p == Vector3::new(60.0, 10.0, 0.0) && *r == 0.0));
    if let Some(dir) = std::env::var_os("SELECTION_REVIEW_DIR") {
        std::fs::write(
            std::path::PathBuf::from(dir).join(format!("selection-gallery.{extension}")),
            cad,
        )
        .unwrap();
    }
}
#[test]
fn mixed_gallery_dwg_preserves_current_nested_placements() {
    mixed_gallery(&opencaddocument::Dwg, "dwg");
}
#[test]
fn mixed_gallery_dxf_preserves_current_nested_placements() {
    mixed_gallery(&opencaddocument::Dxf, "dxf");
}

#[test]
fn malformed_unselected_leaf_in_another_owner_is_an_error_not_a_panic() {
    use opencaddocument::entities::{Ray, XLine};
    let s = capture(
        support::leaf_cases()
            .into_iter()
            .filter(|(name, _)| *name == "CIRCLE")
            .collect(),
    );
    for duplicate in [false, true] {
        let mut target = Document::new();
        let a = target
            .add_entity_to_layout(
                EntityType::Ray(Ray::new(Vector3::ZERO, Vector3::UNIT_X)),
                "Layout1",
            )
            .unwrap();
        if duplicate {
            let b = target
                .add_entity_to_layout(
                    EntityType::XLine(XLine::new(Vector3::ZERO, Vector3::UNIT_Y)),
                    "Layout1",
                )
                .unwrap();
            target.get_entity_mut(b).unwrap().common_mut().handle = a;
        } else {
            target.get_entity_mut(a).unwrap().common_mut().handle =
                opencaddocument::Handle::new(999);
        }
        let before = target.clone();
        let floor = target.next_handle();
        let seed = target.header.handle_seed;
        assert!(s
            .reconstruct_available(&target, &request(&s, &target, SelectionPlacement::Identity))
            .is_err());
        assert_eq!(target, before);
        assert_eq!(target.next_handle(), floor);
        assert_eq!(target.header.handle_seed, seed);
    }
}
