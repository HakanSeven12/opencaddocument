#![cfg(feature = "selection-storage")]

#[path = "support/selection_leaf.rs"]
mod support;

use opencaddocument::entities::{Polyline2D, Vertex2D};
use opencaddocument::selection::{storage, DocumentSelection, SelectionPayload};
use opencaddocument::{EntityType, Vector3};

fn simple_selection() -> opencaddocument::selection::DocumentSelection {
    let mut p = Polyline2D::new();
    p.vertices = vec![Vertex2D::new(Vector3::ZERO), Vertex2D::new(Vector3::UNIT_X)];
    let (source, request) =
        support::source_with_leaves(vec![("POLYLINE", EntityType::Polyline2D(Box::new(p)))]);
    DocumentSelection::capture(&source, &request)
        .unwrap()
        .selection
}

#[test]
fn mixed_leaves_and_classic_polyline_use_v5() {
    let mut cases = support::leaf_cases();
    let mut p = Polyline2D::new();
    p.vertices = vec![Vertex2D::new(Vector3::ZERO), Vertex2D::new(Vector3::UNIT_X)];
    cases.push(("POLYLINE", EntityType::Polyline2D(Box::new(p))));
    let (source, request) = support::source_with_leaves(cases);
    let selection = DocumentSelection::capture(&source, &request)
        .unwrap()
        .selection;
    let bytes = storage::encode(&selection).unwrap();
    assert_eq!(&bytes[8..10], &[0, 5]);
    assert_eq!(storage::decode(&bytes).unwrap(), selection);
}

#[test]
fn v4_cannot_accept_a_polyline2d_model() {
    let mut bytes = storage::encode(&simple_selection()).unwrap();
    let mut body: serde_json::Value = rmp_serde::from_slice(&bytes[15..]).unwrap();
    body["model_schema"] = "acadrust-leaf-1".into();
    let encoded = rmp_serde::to_vec_named(&body).unwrap();
    bytes.truncate(15);
    bytes[11..15].copy_from_slice(&(encoded.len() as u32).to_be_bytes());
    bytes.extend(encoded);
    bytes[9] = 4;
    assert!(storage::decode(&bytes).is_err());
}

#[test]
fn v5_rejects_unknown_model_fields() {
    let mut bytes = storage::encode(&simple_selection()).unwrap();
    let mut body: serde_json::Value = rmp_serde::from_slice(&bytes[15..]).unwrap();
    body.as_object_mut()
        .unwrap()
        .insert("unreviewed".into(), true.into());
    let encoded = rmp_serde::to_vec_named(&body).unwrap();
    bytes.truncate(15);
    bytes[11..15].copy_from_slice(&(encoded.len() as u32).to_be_bytes());
    bytes.extend(encoded);
    assert!(storage::decode(&bytes).is_err());
}

#[test]
fn classic_polyline_is_typed_and_durable() {
    let mut polyline = Polyline2D::new();
    polyline.elevation = 5.0;
    polyline.thickness = -2.0;
    polyline.start_width = 2.0;
    polyline.end_width = 3.0;
    for ((x, y), id) in [(0.0, 0.0), (12.0, 0.0), (12.0, 7.0), (0.0, 7.0)]
        .into_iter()
        .zip([17, 0, 23, 31])
    {
        let mut vertex = Vertex2D::new(Vector3::new(x, y, 0.0));
        vertex.id = id;
        polyline.vertices.push(vertex);
    }
    polyline.vertices[1].bulge = 0.5;
    let expected = polyline.clone();
    let (source, request) = support::source_with_leaves(vec![(
        "POLYLINE",
        EntityType::Polyline2D(Box::new(polyline)),
    )]);
    let selection = DocumentSelection::capture(&source, &request)
        .expect("ordinary classic POLYLINE must be selectable")
        .selection;
    let bytes = storage::encode(&selection).unwrap();
    assert_eq!(&bytes[8..10], &[0, 5]);
    drop(selection);
    drop(source);
    let reopened = storage::decode(&bytes).unwrap();
    let record = reopened
        .records()
        .iter()
        .find(|r| r.key == reopened.roots()[0])
        .unwrap();
    let SelectionPayload::Entity(entity) = &record.payload else {
        panic!("typed entity payload")
    };
    let EntityType::Polyline2D(actual) = entity.as_ref() else {
        panic!("classic kind retained")
    };
    assert_eq!(actual.vertices, expected.vertices);
    assert_eq!(actual.start_width.to_bits(), expected.start_width.to_bits());
    assert_eq!(actual.end_width.to_bits(), expected.end_width.to_bits());
    assert_eq!(actual.elevation.to_bits(), expected.elevation.to_bits());
    assert_eq!(actual.thickness.to_bits(), expected.thickness.to_bits());
    assert_eq!(actual.normal, expected.normal);
    assert_eq!(actual.flags, expected.flags);
    assert_eq!(actual.seqend_handle, expected.seqend_handle);
}

#[test]
fn fitted_polyline_and_child_aliases_are_rejected() {
    use opencaddocument::entities::PolylineFlags;
    use opencaddocument::Handle;
    for fitted in [true, false] {
        let mut p = Polyline2D::new();
        p.vertices = vec![Vertex2D::new(Vector3::ZERO), Vertex2D::new(Vector3::UNIT_X)];
        if fitted {
            p.flags = PolylineFlags::CURVE_FIT;
        } else {
            p.vertices[0].handle = Handle::new(900);
            p.seqend_handle = Some(Handle::new(900));
        }
        let (source, request) =
            support::source_with_leaves(vec![("POLYLINE", EntityType::Polyline2D(Box::new(p)))]);
        assert!(DocumentSelection::capture(&source, &request).is_err());
    }
}

#[test]
fn child_dictionary_attachment_is_not_silently_discarded() {
    use opencaddocument::Handle;
    let child = Handle::new(900);
    let mut p = Polyline2D::new();
    p.vertices = vec![Vertex2D::new(Vector3::ZERO), Vertex2D::new(Vector3::UNIT_X)];
    p.vertices[0].handle = child;
    let (mut source, request) =
        support::source_with_leaves(vec![("POLYLINE", EntityType::Polyline2D(Box::new(p)))]);
    source.ensure_extension_dictionary(child);
    let error = DocumentSelection::capture(&source, &request).unwrap_err();
    assert_eq!(
        error.kind,
        opencaddocument::selection::SelectionErrorKind::UnsupportedContent
    );
}

#[test]
fn owned_child_cannot_impersonate_a_contextual_linetype() {
    let mut bytes = storage::encode(&simple_selection()).unwrap();
    let mut body: serde_json::Value = rmp_serde::from_slice(&bytes[15..]).unwrap();
    body["records"][0]["payload"][1]["Polyline2D"]["vertices"][0]["handle"] = 900.into();
    body["records"][0]["payload"][1]["Polyline2D"]["common"]["linetype_handle"] = 900.into();
    let requirement = body["requirements"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|r| r["slot"][0] == "linetype")
        .unwrap();
    requirement["source_handle"] = 900.into();
    let encoded = rmp_serde::to_vec_named(&body).unwrap();
    bytes.truncate(15);
    bytes[11..15].copy_from_slice(&(encoded.len() as u32).to_be_bytes());
    bytes.extend(encoded);
    assert!(storage::decode(&bytes).is_err());
}

#[test]
fn high_owned_handles_are_data_but_not_selectable_roots() {
    use opencaddocument::{selection::CaptureRequest, Handle};
    let mut p = Polyline2D::new();
    p.vertices = vec![Vertex2D::new(Vector3::ZERO), Vertex2D::new(Vector3::UNIT_X)];
    p.vertices[0].handle = Handle::new(u64::MAX - 2);
    p.vertices[1].handle = Handle::new(u64::MAX - 1);
    p.seqend_handle = Some(Handle::new(u64::MAX));
    let (source, req) =
        support::source_with_leaves(vec![("POLYLINE", EntityType::Polyline2D(Box::new(p)))]);
    let s = DocumentSelection::capture(&source, &req).unwrap().selection;
    assert_eq!(storage::decode(&storage::encode(&s).unwrap()).unwrap(), s);
    assert!(DocumentSelection::capture(
        &source,
        &CaptureRequest::new("child", vec![opencaddocument::Handle::new(u64::MAX - 2)])
    )
    .is_err());
}

#[test]
fn v5_rejects_bad_schema_lengths_trailing_and_child_fields() {
    let bytes = storage::encode(&simple_selection()).unwrap();
    let body: serde_json::Value = rmp_serde::from_slice(&bytes[15..]).unwrap();
    for child in [false, true] {
        let mut b = body.clone();
        if child {
            b["records"][0]["payload"][1]["Polyline2D"]["vertices"][0]["unreviewed"] = true.into();
        } else {
            b["model_schema"] = "acadrust-leaf-1".into();
        }
        let encoded = rmp_serde::to_vec_named(&b).unwrap();
        let mut frame = bytes[..15].to_vec();
        frame[11..15].copy_from_slice(&(encoded.len() as u32).to_be_bytes());
        frame.extend(encoded);
        assert!(storage::decode(&frame).is_err());
    }
    let mut trailing = bytes.clone();
    trailing.push(0xc0);
    assert!(storage::decode(&trailing).is_err());
    assert!(storage::decode(&bytes[..bytes.len() - 1]).is_err());
}
