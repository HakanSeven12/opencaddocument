use opencaddocument::ifccad::*;
use opencaddocument::{
    entities::{Insert, Line, MLine, Ray, XLine},
    tables::BlockRecord,
    Document, EntityType, Format, Ifccad, Vector3,
};

fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let arguments = std::env::args_os().skip(1).collect::<Vec<_>>();
    if arguments.first().is_some_and(|s| s == "--verify") {
        return verify_saved(
            &std::path::PathBuf::from(&arguments[1]),
            &std::path::PathBuf::from(&arguments[2]),
        );
    }
    let directory = std::path::PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or("output directory required")?,
    );
    if directory.exists() && directory.read_dir()?.next().is_some() {
        return Err("output directory must be empty".into());
    }
    std::fs::create_dir_all(&directory)?;
    let mut source = Document::new();
    source.header.insertion_units = 4;
    source.add_layout("Sheet B")?;
    let mut owners = Vec::new();
    for name in ["Inner", "Outer"] {
        let mut block = BlockRecord::new(name);
        block.handle = source.allocate_handle();
        block.block_entity_handle = source.allocate_handle();
        block.block_end_handle = source.allocate_handle();
        owners.push(block.handle);
        source.block_records.add(block)?;
    }
    for scope in ["Model", "Layout1", "Sheet B", "Inner"] {
        let mut roots = Vec::new();
        for x in [2., 12.] {
            roots.push(EntityType::Ray(Ray::new(
                Vector3::new(x, 3., 0.),
                Vector3::UNIT_X,
            )));
        }
        for x in [2., 12.] {
            roots.push(EntityType::XLine(XLine::new(
                Vector3::new(x, 8., 0.),
                Vector3::UNIT_Y,
            )));
        }
        roots.push(EntityType::MLine(Box::new(MLine::from_points(&[
            Vector3::ZERO,
            Vector3::new(5., 0., 0.),
        ]))));
        roots.push(EntityType::Line(Line::from_points(
            Vector3::ZERO,
            Vector3::new(10., 10., 0.),
        )));
        for mut root in roots {
            match scope {
                "Model" => {
                    source.add_entity(root)?;
                }
                "Inner" => {
                    root.common_mut().owner_handle = owners[0];
                    source.add_entity(root)?;
                }
                layout => {
                    source.add_entity_to_layout(root, layout)?;
                }
            }
        }
    }
    let mut nested = Insert::new("Inner", Vector3::new(4., 5., 0.));
    nested.common.owner_handle = owners[1];
    source.add_entity(EntityType::Insert(Box::new(nested)))?;
    for x in [50., 60.] {
        source.add_entity(EntityType::Insert(Box::new(Insert::new(
            "Outer",
            Vector3::new(x, 10., 0.),
        ))))?;
    }
    for (format, name) in [
        (&opencaddocument::Dwg as &dyn Format, "source.dwg"),
        (&opencaddocument::Dxf as &dyn Format, "source.dxf"),
    ] {
        let (bytes, losses) = format.write(&source)?;
        assert!(losses.is_empty(), "{losses:?}");
        let (_, losses) = format.read(&bytes)?;
        assert!(losses.is_empty(), "{losses:?}");
        std::fs::write(directory.join(name), bytes)?;
    }
    let mut drawing = Ifccad.export_ifccad(&source)?.drawing;
    drop(source);
    let mut blocked = Vec::new();
    for roots in std::iter::once(&drawing.model.entities)
        .chain(drawing.paper_layouts.iter().map(|p| &p.entities))
        .chain(
            drawing
                .blocks
                .iter()
                .filter(|b| b.name == "Inner")
                .map(|b| &b.entities),
        )
    {
        let roots = roots
            .iter()
            .filter_map(|e| e.as_opaque())
            .collect::<Vec<_>>();
        for index in [1, 3] {
            blocked.push(roots[index].preservation_record_id);
        }
    }
    drawing.id_counters.next_line_pattern_id = 251;
    for id in blocked {
        let record = drawing
            .preservation
            .as_mut()
            .unwrap()
            .records
            .iter_mut()
            .find(|r| r.id == id)
            .unwrap();
        record.bindings.push(IfccadPreservationBinding {
            slot: "root-linetype".into(),
            source_key: "missing-pattern".into(),
            target: IfccadPreservationTarget::LinePattern(IfccadLinePatternId(250)),
        });
    }
    let json = encode_ifccad_document(&drawing)?;
    let loaded = load_ifccad_bytes(json.bytes(), Default::default())?;
    let (_, context) = Ifccad.import_ifccad_preserving(loaded.document())?;
    assert_eq!(context.blocked_entities().count(), 8);
    std::fs::write(directory.join("gallery.ifccad"), json.bytes())?;
    let cbor = encode_ifccad_cbor_document(&drawing)?;
    let loaded = load_ifccad_cbor_bytes(cbor.bytes(), Default::default())?;
    let (_, context) = Ifccad.import_ifccad_preserving(loaded.document())?;
    assert_eq!(context.blocked_entities().count(), 8);
    std::fs::write(directory.join("gallery.ifccad.cbor"), cbor.bytes())?;
    Ok(())
}

fn verify_saved(
    input: &std::path::Path,
    output: &std::path::Path,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let original = load_ifccad_bytes(&std::fs::read(input)?, Default::default())?;
    let saved = load_ifccad_bytes(&std::fs::read(output)?, Default::default())?;
    let original = original.document();
    let saved = saved.document();
    let before = original
        .preservation
        .as_ref()
        .ok_or("missing original preservation")?;
    let after = saved
        .preservation
        .as_ref()
        .ok_or("missing saved preservation")?;
    let mut count = 0;
    for record in before.records.iter().filter(|r| {
        r.bindings
            .iter()
            .any(|b| b.target == IfccadPreservationTarget::LinePattern(IfccadLinePatternId(250)))
    }) {
        assert!(after.records.contains(record), "blocked record changed");
        let backing = before
            .records
            .iter()
            .find(|r| Some(r.id) == record.storage_backing)
            .unwrap();
        assert!(after.records.contains(backing), "blocked backing changed");
        let locate = |d: &IfccadDocument| {
            let mut values = Vec::new();
            for (owner, entities) in std::iter::once((String::from("Model"), &d.model.entities))
                .chain(
                    d.paper_layouts
                        .iter()
                        .map(|p| (format!("Paper:{}", p.id), &p.entities)),
                )
                .chain(
                    d.blocks
                        .iter()
                        .map(|b| (format!("Block:{}", b.id), &b.entities)),
                )
            {
                for entity in entities {
                    if let Some(e) = entity.as_opaque() {
                        if e.preservation_record_id == record.id {
                            values.push((owner.clone(), e.clone()));
                        }
                    }
                }
            }
            values
        };
        let expected = locate(original);
        assert_eq!(expected.len(), 1);
        assert_eq!(
            locate(saved),
            expected,
            "blocked owner or opaque node changed"
        );
        count += 1;
    }
    assert_eq!(count, 8);
    let (opened, context) = Ifccad.import_ifccad_preserving(saved)?;
    assert_eq!(context.blocked_entities().count(), 8);
    assert_eq!(
        opened
            .document
            .entities()
            .filter(|e| matches!(e, EntityType::Ray(_)))
            .count(),
        4
    );
    assert_eq!(
        opened
            .document
            .entities()
            .filter(|e| matches!(e, EntityType::XLine(_)))
            .count(),
        4
    );
    println!("saved gallery: A restored and 8 blocked B roots retained with exact owners/records/backings");
    Ok(())
}
