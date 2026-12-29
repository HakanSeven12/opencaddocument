#![cfg(feature = "mline-pilot")]
use opencaddocument::entities::{Polyline2D, Vertex2D};
use opencaddocument::ifccad::*;
use opencaddocument::{Document, EntityType, Ifccad, Vector3};

fn drawing() -> IfccadDocument {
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
    Ifccad.export_ifccad(&source).unwrap().drawing
}

#[test]
fn emits_one_inline_supplement_beside_native_geometry() {
    let saved = drawing();
    assert_eq!(saved.model.entities.len(), 1);
    assert!(matches!(
        saved.model.entities[0].as_native().unwrap().kind,
        IfccadEntityKind::PlanarPolyline { .. }
    ));
    let envelope = saved
        .preservation
        .as_ref()
        .expect("classic source supplement");
    assert_eq!(envelope.sources.len(), 1);
    assert_eq!(envelope.sources[0].provider, "opencaddocument");
    assert_eq!(
        envelope.sources[0].provider_revision,
        "polyline2d-supplement-1"
    );
    assert_eq!(envelope.records.len(), 1);
    let record = &envelope.records[0];
    assert_eq!(record.role, IfccadPreservationRole::Supplement);
    assert_eq!(record.category, IfccadPreservationCategory::Entity);
    assert!(record.subject.is_none() && record.storage_backing.is_none());
    assert_eq!(record.bindings.len(), 1);
    assert_eq!(record.bindings[0].slot, "native-polyline");
    assert_eq!(
        record.bindings[0].target,
        IfccadPreservationTarget::Entity(saved.model.entities[0].id())
    );
    assert_eq!(
        record.conditions[0].predicate,
        "opencaddocument.polyline2d-correspondence"
    );
    assert_eq!(
        record.payload.as_ref().unwrap().schema,
        "opencaddocument.polyline2d-supplement"
    );
    let json = encode_ifccad_document(&saved).unwrap();
    let json = load_ifccad_bytes(json.bytes(), Default::default()).unwrap();
    let cbor = encode_ifccad_cbor_document(&saved).unwrap();
    let cbor = load_ifccad_cbor_bytes(cbor.bytes(), Default::default()).unwrap();
    for input in [json.document(), cbor.document()] {
        assert_eq!(input, &saved);
        assert!(Ifccad.import_ifccad_preserving(input).is_ok());
    }
}
