#![cfg(feature = "mline-pilot")]
//! A document that has never been IFCCAD gets a round-trip context of its own.

use opencaddocument::{
    entities::{Insert, Line, MLine, Ray},
    ifccad::{encode_ifccad_document, IfccadDocument, IfccadLinePatternId},
    tables::{BlockRecord, DimStyle, Layer, LineType},
    types::LineWeight,
    Document, EntityType, Handle, Ifccad, IfccadRoundtripContext, Vector3,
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

/// A command can make a layer, a line type or a block without a handle.
#[test]
fn table_entries_without_a_handle_keep_their_ids() {
    let mut document = Document::new();
    let mut context = IfccadRoundtripContext::for_document(&document).unwrap();
    let mut save = |document: &Document| {
        let saved = Ifccad.export_ifccad_preserving(document, &mut context);
        let saved = saved.unwrap();
        assert!(saved.losses.is_empty(), "{:?}", saved.losses);
        saved.drawing
    };
    let ids = |drawing: &IfccadDocument, name: &str| {
        let layer = drawing.layers.iter().find(|layer| layer.name == name);
        let block = drawing.blocks.iter().find(|block| block.name == name);
        let mut patterns = drawing.line_patterns.iter();
        let pattern = patterns.find(|pattern| pattern.name == name);
        (layer.unwrap().id, block.unwrap().id, pattern.unwrap().id.0)
    };
    let add = |document: &mut Document, name: &str| {
        document.line_types.add(LineType::new(name)).unwrap();
        let mut layer = Layer::new(name);
        layer.line_type = name.into();
        document.layers.add(layer).unwrap();
        document.block_records.add(BlockRecord::new(name)).unwrap();
        let insert = Insert::new(name, Vector3::ZERO);
        let ray = Ray::new(Vector3::ZERO, Vector3::UNIT_X);
        for mut entity in [line(1.0), EntityType::Insert(insert), EntityType::Ray(ray)] {
            entity.common_mut().layer = name.into();
            document.add_entity(entity).unwrap();
        }
    };

    add(&mut document, "First");
    let first = save(&document);
    assert!(text(save(&document)) == text(first.clone()));
    add(&mut document, "Second");
    let second = save(&document);
    assert_eq!(ids(&second, "First"), ids(&first, "First"));
    assert_ne!(ids(&second, "Second"), ids(&first, "First"));

    let mut own = Layer::new("Third");
    own.handle = document.allocate_handle();
    document.layers.add(own).unwrap();
    let handle = document.allocate_handle();
    let layer = document.layers.get_mut("First").unwrap();
    assert_eq!(layer.handle, Handle::NULL);
    layer.handle = handle;
    let third = save(&document);
    assert_eq!(ids(&third, "First"), ids(&first, "First"));
    assert_eq!(ids(&third, "Second"), ids(&second, "Second"));
}

/// What IFCCAD has no word for hangs on the handle of an entry.
#[test]
fn a_table_entry_without_a_handle_keeps_what_ifccad_has_no_word_for() {
    let mut document = Document::new();
    for (name, weight) in [("One", LineWeight::Default), ("Two", LineWeight::W0_25)] {
        let mut layer = Layer::new(name);
        layer.line_weight = weight;
        document.layers.add(layer).unwrap();
        let mut style = DimStyle::new(name);
        style.dimfit = if name == "One" { 3 } else { 4 };
        document.dim_styles.add(style).unwrap();
    }
    let saved = Ifccad.export_ifccad(&document).unwrap();
    assert!(saved.losses.is_empty(), "{:?}", saved.losses);
    let opened = Ifccad.import_ifccad(&saved.drawing).unwrap().document;
    for name in ["One", "Two"] {
        let (before, after) = (document.layers.get(name), opened.layers.get(name));
        let (before, after) = (before.unwrap(), after.unwrap());
        assert_eq!(after.line_weight, before.line_weight);
        let (before, after) = (document.dim_styles.get(name), opened.dim_styles.get(name));
        assert_eq!(after.unwrap().dimfit, before.unwrap().dimfit);
    }
}
