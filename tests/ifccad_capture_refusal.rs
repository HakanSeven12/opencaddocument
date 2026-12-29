#![cfg(feature = "mline-pilot")]
//! Content capture cannot carry keeps the IFCCAD export going: the entity
//! converts without its preserved source form and the loss names why.
use opencaddocument::entities::{MLine, Polyline2D, Vertex2D};
use opencaddocument::ifccad::IfccadEntityKind;
use opencaddocument::xdata::ExtendedDataRecord;
use opencaddocument::{Document, EntityType, Ifccad, Vector3};

fn loss_for(out: &opencaddocument::IfccadExportOutcome, what: &str) -> String {
    out.losses
        .iter()
        .map(|l| l.message.clone())
        .find(|m| m.contains(what))
        .unwrap_or_else(|| panic!("no loss naming {what}: {:?}", out.losses))
}

#[test]
fn polyline_with_xdata_converts_natively_and_names_the_application() {
    let mut source = Document::new();
    let mut p = Polyline2D::new();
    p.vertices = [(0.0, 0.0), (5.0, 0.0), (5.0, 3.0)]
        .into_iter()
        .map(|(x, y)| Vertex2D::new(Vector3::new(x, y, 0.0)))
        .collect();
    p.common
        .extended_data
        .add_record(ExtendedDataRecord::new("SURVEY_FEAT"));
    source
        .add_entity(EntityType::Polyline2D(Box::new(p)))
        .unwrap();

    let out = Ifccad.export_ifccad(&source).unwrap();
    assert!(matches!(
        out.drawing.model.entities[0].as_native().unwrap().kind,
        IfccadEntityKind::PlanarPolyline { .. }
    ));
    assert!(out.drawing.preservation.is_none());
    assert!(loss_for(&out, "source form not preserved").contains("XDATA of SURVEY_FEAT"));
}

#[test]
fn mline_with_a_reactor_is_named_and_the_others_stay_preserved() {
    let mut source = Document::new();
    let kept = source
        .add_entity(EntityType::MLine(Box::new(MLine::from_points(&[
            Vector3::ZERO,
            Vector3::new(4.0, 0.0, 0.0),
        ]))))
        .unwrap();
    let mut refused =
        MLine::from_points(&[Vector3::new(0.0, 2.0, 0.0), Vector3::new(4.0, 2.0, 0.0)]);
    refused.common.reactors.push(kept);
    source
        .add_entity(EntityType::MLine(Box::new(refused)))
        .unwrap();

    let out = Ifccad.export_ifccad(&source).unwrap();
    assert!(out.entity_ids.contains_key(&kept));
    assert!(loss_for(&out, "MLINE not preserved").contains("1 reactor(s)"));
}

/// A refused record the root only depends on (its MLINE style, with a reactor
/// to a dictionary) keeps that root out and names the dependency; the export
/// goes on and the MLINE on the standard style stays preserved (#47).
#[test]
fn mline_whose_style_has_a_reactor_is_named_and_the_others_stay_preserved() {
    use opencaddocument::objects::{MLineStyle, ObjectType};
    let mut source = Document::new();
    let kept = source
        .add_entity(EntityType::MLine(Box::new(MLine::from_points(&[
            Vector3::ZERO,
            Vector3::new(4.0, 0.0, 0.0),
        ]))))
        .unwrap();
    let dictionary = source.header.acad_mlinestyle_dict_handle;
    let style = source.allocate_handle();
    let mut record = MLineStyle::standard();
    record.handle = style;
    record.owner = dictionary;
    record.name = "REACTED".into();
    source.objects.insert(style, ObjectType::MLineStyle(record));
    if let Some(ObjectType::Dictionary(entries)) = source.objects.get_mut(&dictionary) {
        entries.add_entry("REACTED", style);
    }
    source.add_object_reactor(style, dictionary);
    let mut refused =
        MLine::from_points(&[Vector3::new(0.0, 2.0, 0.0), Vector3::new(4.0, 2.0, 0.0)]);
    refused.style_handle = Some(style);
    refused.style_name = "REACTED".into();
    source
        .add_entity(EntityType::MLine(Box::new(refused)))
        .unwrap();

    let out = Ifccad.export_ifccad(&source).unwrap();
    assert!(out.entity_ids.contains_key(&kept));
    let loss = loss_for(&out, "MLINE not preserved");
    assert!(
        loss.contains("dependency Object") && loss.contains("1 reactor(s)"),
        "{loss}"
    );
    assert!(out.drawing.preservation.is_some());
}
