//! Compact source-form preservation review; generated files are local artifacts.
use opencaddocument::ifccad::*;
use opencaddocument::{
    entities::{Insert, Line, Polyline2D, Vertex2D},
    tables::BlockRecord,
    Document, EntityType, Format, Handle, Ifccad, Vector3,
};
use std::path::Path;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Curve {
    vertices: Vec<[u64; 5]>,
    plane: [u64; 5],
    closed: bool,
    plinegen: bool,
}
fn curve(entity: &EntityType) -> Curve {
    let (vertices, normal, elevation, thickness, closed, plinegen) = match entity {
        EntityType::Polyline2D(p) => (
            p.vertices
                .iter()
                .map(|v| {
                    [
                        v.location.x,
                        v.location.y,
                        v.bulge,
                        if v.start_width == 0.0 {
                            p.start_width
                        } else {
                            v.start_width
                        },
                        if v.end_width == 0.0 {
                            p.end_width
                        } else {
                            v.end_width
                        },
                    ]
                })
                .collect::<Vec<_>>(),
            p.normal,
            p.elevation,
            p.thickness,
            p.is_closed(),
            p.flags.bits() & 128 != 0,
        ),
        EntityType::LwPolyline(p) => (
            p.vertices
                .iter()
                .map(|v| {
                    [
                        v.location.x,
                        v.location.y,
                        v.bulge,
                        if p.constant_width != 0.0 {
                            p.constant_width
                        } else {
                            v.start_width
                        },
                        if p.constant_width != 0.0 {
                            p.constant_width
                        } else {
                            v.end_width
                        },
                    ]
                })
                .collect(),
            p.normal,
            p.elevation,
            p.thickness,
            p.is_closed,
            p.plinegen,
        ),
        _ => panic!("expected polyline"),
    };
    Curve {
        vertices: vertices.into_iter().map(|v| v.map(f64::to_bits)).collect(),
        plane: [normal.x, normal.y, normal.z, elevation, thickness].map(f64::to_bits),
        closed,
        plinegen,
    }
}

fn classic(y: f64) -> EntityType {
    let mut p = Polyline2D::new();
    p.vertices = [(0., y), (12., y), (12., y + 7.), (0., y + 7.)]
        .into_iter()
        .enumerate()
        .map(|(i, (x, y))| {
            let mut v = Vertex2D::new(Vector3::new(x, y, 0.));
            v.id = [17, 0, 23, 31][i];
            v
        })
        .collect();
    EntityType::Polyline2D(Box::new(p))
}
fn block(doc: &mut Document, name: &str) -> Result<Handle> {
    let mut b = BlockRecord::new(name);
    b.handle = doc.allocate_handle();
    b.block_entity_handle = doc.allocate_handle();
    b.block_end_handle = doc.allocate_handle();
    let handle = b.handle;
    doc.block_records.add(b)?;
    Ok(handle)
}
fn scopes(d: &IfccadDocument) -> impl Iterator<Item = (String, &[IfccadEntity])> {
    std::iter::once(("Model".into(), d.model.entities.as_slice()))
        .chain(
            d.paper_layouts
                .iter()
                .map(|l| (format!("Paper:{}", l.id), l.entities.as_slice())),
        )
        .chain(
            d.blocks
                .iter()
                .map(|b| (format!("Block:{}", b.id), b.entities.as_slice())),
        )
}
fn find(d: &IfccadDocument, id: u64) -> Option<(String, &IfccadEntity)> {
    scopes(d)
        .find_map(|(owner, entities)| entities.iter().find(|e| e.id() == id).map(|e| (owner, e)))
}
fn load(path: &Path) -> Result<IfccadDocument> {
    let bytes = std::fs::read(path)?;
    Ok(
        if bytes.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{') {
            load_ifccad_bytes(&bytes, Default::default())?.into_document()
        } else {
            load_ifccad_cbor_bytes(&bytes, Default::default())?.into_document()
        },
    )
}
fn verify(input: &IfccadDocument, saved: &IfccadDocument) -> Result<()> {
    validate_ifccad_document(saved)?;
    let (before, _) = Ifccad.import_ifccad_preserving(input)?;
    let (opened, context) = Ifccad.import_ifccad_preserving(saved)?;
    let original = input
        .preservation
        .as_ref()
        .ok_or("missing input supplements")?;
    let after = saved
        .preservation
        .as_ref()
        .ok_or("missing saved supplements")?;
    assert_eq!(original.records.len(), 8);
    assert_eq!(after.records.len(), 8);
    let mut counts = [0; 2];
    for record in &original.records {
        let IfccadPreservationTarget::Entity(id) = record.bindings[0].target else {
            panic!()
        };
        let expected = before
            .document
            .get_entity(before.entity_handles[&id])
            .unwrap();
        let actual = opened
            .document
            .get_entity(opened.entity_handles[&id])
            .unwrap();
        assert_eq!(
            find(input, id).unwrap().0,
            find(saved, id).unwrap().0,
            "owner changed"
        );
        assert_eq!(curve(expected), curve(actual), "current geometry changed");
        let a = expected.common();
        let b = actual.common();
        assert_eq!(
            (&a.layer, a.color, a.invisible, a.linetype_scale),
            (&b.layer, b.color, b.invisible, b.linetype_scale)
        );
        match (expected, actual) {
            (EntityType::Polyline2D(_), EntityType::Polyline2D(p)) => {
                assert_eq!(
                    p.vertices.iter().map(|v| v.id).collect::<Vec<_>>(),
                    [17, 0, 23, 31]
                );
                counts[0] += 1;
            }
            (EntityType::LwPolyline(_), EntityType::LwPolyline(_)) => {
                assert!(
                    after.records.contains(record),
                    "B payload/condition rebased"
                );
                let source = original
                    .sources
                    .iter()
                    .find(|s| s.id == record.source_id)
                    .unwrap();
                assert!(after.sources.contains(source), "B source identity changed");
                counts[1] += 1;
            }
            _ => panic!("source form changed unexpectedly"),
        }
    }
    assert_eq!(counts, [4, 4]);
    assert!(context.requires_ifccad_preservation(&opened.document));
    for (owner, entities) in scopes(input) {
        for e in entities.iter().filter(|e| {
            matches!(
                e.as_native().map(|e| &e.kind),
                Some(IfccadEntityKind::BlockInstance { .. } | IfccadEntityKind::LineSegment { .. })
            )
        }) {
            assert_eq!(
                find(saved, e.id()),
                Some((owner.clone(), e)),
                "placement/control changed"
            );
        }
    }
    Ok(())
}
fn verify_cad(native: &IfccadDocument, path: &Path) -> Result<()> {
    let (opened, _) = Ifccad.import_ifccad_preserving(native)?;
    let format: &dyn Format = match path.extension().and_then(|s| s.to_str()) {
        Some("dwg") => &opencaddocument::Dwg,
        Some("dxf") => &opencaddocument::Dxf,
        _ => return Err("expected DWG or DXF preview".into()),
    };
    let (cad, _) = format.read(&std::fs::read(path)?)?;
    // CAD previews cannot carry blocked supplements. Compare source form/IDs
    // against this writer's own production readback, not native byte layouts.
    let (expected, _) = format.read(&format.write(&opened.document)?.0)?;
    let roots = |d: &Document| {
        let mut roots = d
            .entities()
            .filter_map(|e| {
                let ids = match e {
                    EntityType::Polyline2D(p) => {
                        p.vertices.iter().map(|v| v.id).collect::<Vec<_>>()
                    }
                    EntityType::LwPolyline(p) => {
                        p.vertices.iter().map(|v| v.vertex_id).collect::<Vec<_>>()
                    }
                    _ => return None,
                };
                let owner = d
                    .block_records
                    .iter()
                    .find(|r| r.handle == e.common().owner_handle)
                    .unwrap()
                    .name
                    .clone();
                Some((owner, matches!(e, EntityType::Polyline2D(_)), ids, curve(e)))
            })
            .collect::<Vec<_>>();
        roots.sort();
        roots
    };
    assert_eq!(roots(&cad), roots(&expected));
    assert_eq!(roots(&cad).len(), 8);
    Ok(())
}
fn generate(directory: &Path) -> Result<()> {
    if directory.exists() && directory.read_dir()?.next().is_some() {
        return Err("output directory must be empty".into());
    }
    std::fs::create_dir_all(directory)?;
    let mut source = Document::new();
    source.add_layout("Sheet B")?;
    let inner = block(&mut source, "Inner")?;
    let outer = block(&mut source, "Outer")?;
    let mut nested = Insert::new("Inner", Vector3::new(4., 5., 0.));
    nested.common.owner_handle = outer;
    source.add_entity(EntityType::Insert(Box::new(nested)))?;
    for x in [50., 60.] {
        source.add_entity(EntityType::Insert(Box::new(Insert::new(
            "Outer",
            Vector3::new(x, 10., 0.),
        ))))?;
    }
    let mut pairs = Vec::new();
    for scope in ["Model", "Layout1", "Sheet B", "Inner"] {
        let mut handles = Vec::new();
        for mut root in [
            classic(0.),
            classic(16.),
            EntityType::Line(Line::from_points(
                Vector3::new(0., -5., 0.),
                Vector3::new(20., -5., 0.),
            )),
        ] {
            let handle = match scope {
                "Model" => source.add_entity(root)?,
                "Inner" => {
                    root.common_mut().owner_handle = inner;
                    source.add_entity(root)?
                }
                name => source.add_entity_to_layout(root, name)?,
            };
            handles.push(handle);
        }
        pairs.push((handles[0], handles[1]));
    }
    let exported = Ifccad.export_ifccad(&source)?;
    let mut input = exported.drawing;
    for (a, b) in pairs {
        let a = exported.entity_ids[&a];
        let b = exported.entity_ids[&b];
        for entities in std::iter::once(&mut input.model.entities)
            .chain(input.paper_layouts.iter_mut().map(|l| &mut l.entities))
            .chain(input.blocks.iter_mut().map(|l| &mut l.entities))
        {
            for native in entities.iter_mut().filter_map(|e| e.as_native_mut()) {
                if let IfccadEntityKind::PlanarPolyline { vertices, .. } = &mut native.kind {
                    if native.id == a {
                        for p in vertices {
                            p[0] += 8.;
                        }
                    } else if native.id == b {
                        vertices.swap(0, 1);
                    }
                }
            }
        }
    }
    for native in input
        .model
        .entities
        .iter_mut()
        .filter_map(|e| e.as_native_mut())
    {
        if let IfccadEntityKind::BlockInstance { transform, .. } = &mut native.kind {
            if transform.placement.origin[0] == 50. {
                transform.placement.origin[0] += 8.;
                transform.rotation += std::f64::consts::FRAC_PI_6;
            }
        }
    }
    let json = encode_ifccad_document(&input)?;
    let cbor = encode_ifccad_cbor_document(&input)?;
    std::fs::write(directory.join("gallery.ifccad"), json.bytes())?;
    std::fs::write(directory.join("gallery.ifccad.cbor"), cbor.bytes())?;
    // Discard the source and build every review output from strict fresh input.
    drop(source);
    let input = load(&directory.join("gallery.ifccad"))?;
    let (opened, mut context) = Ifccad.import_ifccad_preserving(&input)?;
    let saved = Ifccad
        .export_ifccad_preserving(&opened.document, &mut context)?
        .drawing;
    std::fs::write(
        directory.join("saved.ifccad"),
        encode_ifccad_document(&saved)?.bytes(),
    )?;
    verify(&input, &load(&directory.join("saved.ifccad"))?)?;
    verify(&input, &load(&directory.join("gallery.ifccad.cbor"))?)?;
    for (format, name) in [
        (&opencaddocument::Dwg as &dyn Format, "preview.dwg"),
        (&opencaddocument::Dxf, "preview.dxf"),
    ] {
        std::fs::write(directory.join(name), format.write(&opened.document)?.0)?;
        verify_cad(&input, &directory.join(name))?;
    }
    std::fs::write(directory.join("README.txt"), "Candidate review gallery: Model, Layout1, Sheet B and Inner nested in Outer. Each owner has translated A (classic IDs 17,0,23,31), reordered B (usable native LWPOLYLINE plus exact retained supplement) and native LINE. Outer placements: (58,10)/30 degrees and (60,10)/0 degrees. IFCCAD files retain B; DWG/DXF files are geometry previews and cannot retain its supplement. The current codec retains restored A as classic POLYLINE in both DWG and modern DXF.\n")?;
    println!("gallery verified: four restored A, four retained B, current owners/placements and CAD previews");
    Ok(())
}
fn main() -> Result<()> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    match args.as_slice() {
        [directory] => generate(Path::new(directory)),
        [mode, input, saved] if mode == "--verify" => verify(&load(Path::new(input))?, &load(Path::new(saved))?),
        [mode, input, saved] if mode == "--verify-cad" => verify_cad(&load(Path::new(input))?, Path::new(saved)),
        _ => Err("usage: polyline_preservation_gallery DIRECTORY | --verify INPUT SAVED | --verify-cad INPUT PREVIEW.dwg/dxf".into()),
    }
}
