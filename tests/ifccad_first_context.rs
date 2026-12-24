#![cfg(feature = "mline-pilot")]
//! A document that has never been IFCCAD gets a round-trip context of its own.

use opencaddocument::{
    entities::{Line, MLine},
    ifccad::{encode_ifccad_document, IfccadDocument, IfccadLinePatternId},
    Document, EntityType, Ifccad, IfccadRoundtripContext, Vector3,
};

fn text(mut drawing: IfccadDocument) -> String {
    drawing.header.timestamp = "2026-01-01T00:00:00Z".into();
    String::from_utf8(encode_ifccad_document(&drawing).unwrap().into_bytes()).unwrap()
}

fn line(x: f64) -> EntityType {
    EntityType::Line(Line::from_points(Vector3::ZERO, Vector3::new(x, 1.0, 0.0)))
}

/// The first export is the same with and without a context, and the export
/// after it keeps what the first one numbered.
fn first_and_second(document: &mut Document) {
    let plain = Ifccad.export_ifccad(document).unwrap();
    let mut context = IfccadRoundtripContext::for_document(document).unwrap();
    let first = Ifccad
        .export_ifccad_preserving(document, &mut context)
        .unwrap();
    assert!(
        text(first.drawing.clone()) == text(plain.drawing),
        "the first export differs"
    );
    assert_eq!(first.losses.len(), plain.losses.len());
    let again = Ifccad
        .export_ifccad_preserving(document, &mut context)
        .unwrap();
    assert_eq!(again.entity_ids, first.entity_ids);

    // It gets a fingerprint while it is edited, and loses it again on undo.
    let fingerprint = std::mem::take(&mut document.header.fingerprint_guid);
    for name in [
        "{6E1A7B5C-0F0D-4C53-9E0B-3E0F6B0C2A11}",
        "",
        fingerprint.as_str(),
    ] {
        if !fingerprint.is_empty() && !name.is_empty() && name != fingerprint {
            continue;
        }
        document.header.fingerprint_guid = name.into();
        let added = document.add_entity(line(9.0)).unwrap();
        let next = Ifccad
            .export_ifccad_preserving(document, &mut context)
            .unwrap();
        assert_eq!(next.drawing.header.id, first.drawing.header.id);
        assert_eq!(next.drawing.drawing_id, first.drawing.drawing_id);
        assert_eq!(next.drawing.model.id, first.drawing.model.id);
        assert!(next.entity_ids.contains_key(&added));
        assert!(first
            .entity_ids
            .iter()
            .all(|(handle, id)| next.entity_ids[handle] == *id));
    }
}

#[test]
fn a_new_document_keeps_its_ids_from_the_first_export_on() {
    for fingerprint in ["", "{0D9B5C0E-6E54-4B0B-8A56-6B0F8E7E1C22}"] {
        let mut document = Document::new();
        document.header.fingerprint_guid = fingerprint.into();
        document.add_entity(line(1.0)).unwrap();
        let points = [Vector3::new(0.0, 3.0, 0.0), Vector3::new(5.0, 3.0, 0.0)];
        document
            .add_entity(EntityType::MLine(MLine::from_points(&points)))
            .unwrap();
        document.add_entity_to_layout(line(2.0), "Layout1").unwrap();
        first_and_second(&mut document);
        let drawing = Ifccad.export_ifccad(&document).unwrap().drawing;
        assert!(drawing
            .line_patterns
            .iter()
            .any(|pattern| pattern.id == IfccadLinePatternId(0)));
    }
}

#[test]
fn a_context_is_refused_for_another_drawing() {
    let document = |fingerprint: &str| {
        let mut document = Document::new();
        document.header.fingerprint_guid = fingerprint.into();
        document
    };
    let one = document("{0D9B5C0E-6E54-4B0B-8A56-6B0F8E7E1C22}");
    let other = document("{6E1A7B5C-0F0D-4C53-9E0B-3E0F6B0C2A11}");
    let mut context = IfccadRoundtripContext::for_document(&one).unwrap();
    assert!(Ifccad
        .export_ifccad_preserving(&other, &mut context)
        .is_err());
}

/// An imported drawing that has no fingerprint gets one.
#[test]
fn an_imported_drawing_can_get_a_fingerprint() {
    let mut document = Document::new();
    document.header.fingerprint_guid.clear();
    document.add_entity(line(1.0)).unwrap();
    let drawing = Ifccad.export_ifccad(&document).unwrap().drawing;
    let (imported, mut context) = Ifccad.import_ifccad_preserving(&drawing).unwrap();
    let mut document = imported.document;
    document.header.fingerprint_guid = "{6E1A7B5C-0F0D-4C53-9E0B-3E0F6B0C2A11}".into();
    let saved = Ifccad
        .export_ifccad_preserving(&document, &mut context)
        .unwrap()
        .drawing;
    assert_eq!(saved.header.id, drawing.header.id);
    assert_eq!(saved.drawing_id, drawing.drawing_id);
}

/// Saving again what nobody changed takes no new numbers.
#[test]
fn an_unchanged_drawing_gives_the_same_file() {
    let mut document = Document::new();
    let points = |y: f64| [Vector3::new(0.0, y, 0.0), Vector3::new(5.0, y, 0.0)];
    let mline = |y| EntityType::MLine(MLine::from_points(&points(y)));
    document.add_entity(mline(3.0)).unwrap();
    document
        .add_entity_to_layout(mline(4.0), "Layout1")
        .unwrap();
    let mut context = IfccadRoundtripContext::for_document(&document).unwrap();
    let save = |document: &Document, context: &mut IfccadRoundtripContext| {
        let saved = Ifccad.export_ifccad_preserving(document, context);
        saved.unwrap().drawing
    };
    let first = save(&document, &mut context);
    assert!(text(save(&document, &mut context)) == text(first.clone()));

    let (opened, mut context) = Ifccad.import_ifccad_preserving(&first).unwrap();
    let again = save(&opened.document, &mut context);
    assert_eq!(again.id_counters, first.id_counters);
    assert!(text(save(&opened.document, &mut context)) == text(again));
}

/// `OCD_DRAWINGS=a.dwg:b.dwg cargo test … -- --ignored`
#[test]
#[ignore = "reads drawings of your own"]
fn drawings_of_your_own_keep_their_ids_from_the_first_export_on() {
    for path in std::env::split_paths(&std::env::var_os("OCD_DRAWINGS").expect("OCD_DRAWINGS")) {
        println!("{}", path.display());
        let bytes = std::fs::read(&path).unwrap();
        let mut reader = opencaddocument::DwgReader::from_stream(std::io::Cursor::new(bytes));
        first_and_second(&mut reader.read().unwrap());
    }
}
