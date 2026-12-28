//! A drawing saved as IFCCAD and opened again is the same drawing: what
//! IFCCAD has no field for travels beside it, under the same handles.
#![cfg(feature = "ifccad")]

use ifccad::dimension::DimensionDefinition;
use ifccad::text::MTextInline;
use ifccad::{
    encode_ifccad_document, load_ifccad_bytes, IfccadDocument, IfccadEntity, IfccadEntityKind,
    IfccadMesh, IfcxNode,
};
use opencaddocument::acadrust::fields::NewField;
#[cfg(any(feature = "civil", feature = "toolsets"))]
use opencaddocument::classes::aec::civil::{add_cogo_point, cogo_points};
use opencaddocument::entities::{
    AttributeDefinition, AttributeEntity, BoundaryEdge, BoundaryPath, Circle, ClipBoundary,
    ClipMode, Dimension, DimensionAligned, EntityType, Face3D, Hatch, Helix, Insert,
    InvisibleEdgeFlags, Leader, Line, MText, MTextFlag, Mesh, MeshEdge, MeshFace, MultiLeader,
    Polyline3D, PolylineEdge, PolylineFlags, RasterImage, Ray, Text, TextHorizontalAlignment,
};
use opencaddocument::objects::{
    AssocDimensionAssociation, AssocDimensionReference, AssociativeData, AssociativeObject,
    ClassObject, ClassObjectData, Dictionary, Group, NamedTableCellStyle, ObjectType, Scale, Sun,
    XRecord, XRecordEntry, XRecordValue,
};
use opencaddocument::tables::{AppId, BlockRecord, Layer, LineType, TextStyle, Ucs, VPort, View};
use opencaddocument::xdata::{ExtendedData, ExtendedDataRecord, XDataValue};
use opencaddocument::{
    CheckedProxyGraphicRecord, CheckedProxyGraphics, Color, Document, Dwg, Format, Handle, Ifccad,
    LineWeight, ProxyGraphicCommand, Vector2, Vector3,
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

fn save(document: &Document) -> IfccadDocument {
    let saved = Ifccad.export_ifccad(document).unwrap();
    assert!(saved.losses.is_empty(), "{:?}", saved.losses);
    let bytes = encode_ifccad_document(&saved.drawing).unwrap();
    let drawing = load_ifccad_bytes(bytes.bytes(), Default::default()).unwrap();
    drawing.into_document()
}

fn open(drawing: &IfccadDocument) -> Document {
    let opened = Ifccad.import_ifccad(drawing).unwrap();
    assert!(opened.losses.is_empty(), "{:?}", opened.losses);
    opened.document
}

fn line(x: f64) -> EntityType {
    let end = Vector3::new(x, 1.0, 0.0);
    EntityType::Line(Line::from_points(Vector3::new(x, 0.0, 0.0), end))
}

fn data(application: &str) -> ExtendedDataRecord {
    let mut record = ExtendedDataRecord::new(application);
    for value in [
        XDataValue::String("naam met é, \"aanhaling\" en  spaties ".into()),
        XDataValue::ControlString("{".into()),
        XDataValue::Handle(Handle::new(0x1F)),
        XDataValue::Point3D(Vector3::new(155_000.123, 463_000.5, -1.0 / 3.0)),
        XDataValue::Real(0.1),
        XDataValue::Integer16(-7),
        XDataValue::Integer32(70_000),
        XDataValue::BinaryData(vec![0, 255, 16]),
        XDataValue::ControlString("}".into()),
    ] {
        record.add_value(value);
    }
    record
}

fn record(text: &str) -> XRecord {
    let mut record = XRecord::new();
    record.entries = vec![
        XRecordEntry::new(1, XRecordValue::String(text.into())),
        XRecordEntry::new(40, XRecordValue::Double(1.0 / 3.0)),
        XRecordEntry::new(90, XRecordValue::Int32(-1)),
        XRecordEntry::new(330, XRecordValue::Handle(Handle::new(0x1F))),
    ];
    record
}

fn add_record(document: &mut Document, dictionary: Handle, name: &str, text: &str) -> Handle {
    let mut record = record(text);
    record.handle = document.allocate_handle();
    record.owner = dictionary;
    record.name = name.to_owned();
    let handle = record.handle;
    document.objects.insert(handle, ObjectType::XRecord(record));
    let Some(ObjectType::Dictionary(entries)) = document.objects.get_mut(&dictionary) else {
        panic!("a dictionary");
    };
    entries.insert(name, handle);
    handle
}

fn entries(document: &Document, dictionary: Handle) -> &Dictionary {
    match document.objects.get(&dictionary) {
        Some(ObjectType::Dictionary(dictionary)) => dictionary,
        other => panic!("no dictionary at {dictionary:?}: {other:?}"),
    }
}

#[test]
fn objects_keep_their_handles_and_a_deleted_one_is_not_given_away() {
    let mut document = Document::new();
    let mut handles: Vec<_> = (0..4)
        .map(|x| document.add_entity(line(f64::from(x))).unwrap())
        .collect();
    let mut layer = Layer::new("Riolering");
    layer.handle = document.allocate_handle();
    let layer_handle = layer.handle;
    document.layers.add(layer).unwrap();
    let last = document.add_entity(line(9.0)).unwrap();
    document.remove_entity(last);
    document.remove_entity(handles.remove(1));

    let mut opened = open(&save(&open(&save(&document))));

    let found: Vec<_> = (opened.model_space_entities())
        .map(|entity| entity.common().handle)
        .collect();
    assert_eq!(found, handles);
    assert_eq!(opened.layers.get("Riolering").unwrap().handle, layer_handle);
    assert!(opened.add_entity(line(5.0)).unwrap().value() > last.value());
}

/// The conversion makes these again from the scale that is in use.
#[test]
fn drawing_variables_and_the_scale_list_keep_their_handles() {
    let mut document = Document::new();
    let scales = document.ensure_subdictionary("ACAD_SCALELIST");
    let mut scale = Scale::new("1:1", 1.0, 1.0);
    scale.handle = document.allocate_handle();
    scale.owner_handle = scales;
    let first = scale.handle;
    document.objects.insert(first, ObjectType::Scale(scale));
    if let Some(ObjectType::Dictionary(list)) = document.objects.get_mut(&scales) {
        list.add_entry("1:1", first);
    }
    assert!(document.set_drawing_variable("CANNOSCALE", "1:1"));
    assert!(document.set_drawing_variable("MSLTSCALE", "1"));
    document.set_object_xdata_record(scales, data("OPENINFRA"));
    let on_scales = document.ensure_extension_dictionary(scales);
    let rule = add_record(&mut document, on_scales, "RULE", "0.25");
    let handles = |document: &Document| {
        let root = document.named_objects_dictionary().unwrap();
        let variables = root.get("AcDbVariableDictionary").unwrap();
        let scales = root.get("ACAD_SCALELIST").unwrap();
        let held = [variables, scales].map(|list| {
            let held = entries(document, list).entries.iter().cloned();
            held.collect::<BTreeMap<_, _>>()
        });
        (variables, scales, held)
    };
    let before = handles(&document);

    let once = open(&save(&document));
    let twice = open(&save(&once));

    assert_eq!(handles(&once), before);
    assert_eq!(handles(&twice), before);
    let Some(ObjectType::Scale(scale)) = twice.objects.get(&first) else {
        panic!("no scale");
    };
    assert_eq!(scale.owner_handle, scales);
    let kept = twice.object_xdata(scales).unwrap();
    assert_eq!(kept.records(), [data("OPENINFRA")]);
    assert_eq!(twice.extension_dictionary_handle(scales), Some(on_scales));
    assert_eq!(entries(&twice, on_scales).get("RULE"), Some(rule));
}

/// An application lists what it wrote in the order it wrote it.
#[test]
fn a_dictionary_keeps_the_order_of_its_entries() {
    let mut document = Document::new();
    let own = document.ensure_subdictionary("OPENINFRA");
    let written = ["VIEW", "SITE", "a/b", "INDEX"];
    for name in written {
        add_record(&mut document, own, name, name);
    }

    let opened = open(&save(&open(&save(&document))));

    let root = opened.named_objects_dictionary().unwrap();
    let own = entries(&opened, root.get("OPENINFRA").unwrap());
    let names: Vec<_> = own.entries.iter().map(|(name, _)| name).collect();
    assert_eq!(names, written);
}

#[test]
fn drawings_with_different_fingerprints_do_not_share_paths() {
    let drawing = |fingerprint: &str| {
        let mut document = Document::new();
        document.header.fingerprint_guid = fingerprint.into();
        document.add_entity(line(0.0)).unwrap();
        save(&document)
    };
    let first = drawing("{6D2F9B5E-3C41-4A7E-9E0B-1F2A3B4C5D6E}");
    let second = drawing("{0A1B2C3D-3C41-4A7E-9E0B-1F2A3B4C5D6E}");
    assert_ne!(first.drawing_id, second.drawing_id);
    assert_eq!(save(&open(&first)).drawing_id, first.drawing_id);
}

#[test]
fn application_data_stays_on_entities_layers_blocks_and_attributes() {
    let mut document = Document::new();
    let mut entity = line(0.0);
    entity
        .common_mut()
        .extended_data
        .add_record(data("OPENINFRA_ID"));
    let entity = document.add_entity(entity).unwrap();
    let layer = document.layers.get("0").unwrap().handle;
    document.set_object_xdata_record(layer, data("OPENINFRA_LAYER"));
    let mut block = BlockRecord::new("Put");
    block.handle = document.allocate_handle();
    let block_handle = block.handle;
    document.block_records.add(block).unwrap();
    document.set_object_xdata_record(block_handle, data("OPENINFRA_BLOCK"));
    let mut insert = Insert::new("Put", Vector3::ZERO);
    let mut attribute = AttributeEntity::simple("NR", "P-12");
    attribute.common.handle = document.allocate_handle();
    attribute
        .common
        .extended_data
        .add_record(data("OPENINFRA_NR"));
    let attribute_handle = attribute.common.handle;
    insert.attributes.push(attribute);
    let insert = document.add_entity(EntityType::Insert(insert)).unwrap();

    let opened = open(&save(&document));

    let found = &opened.get_entity(entity).unwrap().common().extended_data;
    assert_eq!(found.records(), [data("OPENINFRA_ID")]);
    let of = |handle: Handle| opened.object_xdata(handle).unwrap().records().to_vec();
    assert_eq!(of(layer), [data("OPENINFRA_LAYER")]);
    assert_eq!(of(block_handle), [data("OPENINFRA_BLOCK")]);
    let Some(EntityType::Insert(insert)) = opened.get_entity(insert) else {
        panic!("the insert");
    };
    assert_eq!(insert.attributes[0].common.handle, attribute_handle);
    assert_eq!(
        insert.attributes[0].common.extended_data.records(),
        [data("OPENINFRA_NR")]
    );
    assert!(opened.app_ids.contains("OPENINFRA_NR"));
}

#[test]
fn dictionaries_and_records_stay_in_the_drawing_and_on_objects() {
    let mut document = Document::new();
    let own = document.ensure_subdictionary("OPENINFRA");
    let site = add_record(&mut document, own, "SITE", "EPSG:28992");
    let slashed = add_record(&mut document, own, "a/b%2Fc", "schuine streep");
    let entity = document.add_entity(line(0.0)).unwrap();
    let on_entity = document.ensure_extension_dictionary(entity);
    let journal = add_record(&mut document, on_entity, "JOURNAL", "regel 1");
    let layer = document.layers.get("0").unwrap().handle;
    let on_layer = document.ensure_extension_dictionary(layer);
    let rule = add_record(&mut document, on_layer, "RULE", "0.25");
    let layouts = document.get_subdictionary("ACAD_LAYOUT").unwrap();
    for dictionary in [own, on_entity, on_layer, layouts] {
        document.set_object_xdata_record(dictionary, data("OPENINFRA"));
    }

    let opened = open(&save(&open(&save(&document))));

    for dictionary in [own, on_entity, on_layer, layouts] {
        let kept = opened.object_xdata(dictionary).unwrap();
        assert_eq!(kept.records(), [data("OPENINFRA")]);
    }
    assert_eq!(opened.get_subdictionary("ACAD_LAYOUT"), Some(layouts));

    assert_eq!(opened.get_subdictionary("OPENINFRA"), Some(own));
    assert_eq!(entries(&opened, own).get("SITE"), Some(site));
    assert_eq!(entries(&opened, own).get("a/b%2Fc"), Some(slashed));
    assert_eq!(opened.extension_dictionary_handle(entity), Some(on_entity));
    assert_eq!(opened.extension_dictionary_handle(layer), Some(on_layer));
    for (owner, name, handle, text) in [
        (own, "SITE", site, "EPSG:28992"),
        (own, "a/b%2Fc", slashed, "schuine streep"),
        (on_entity, "JOURNAL", journal, "regel 1"),
        (on_layer, "RULE", rule, "0.25"),
    ] {
        assert_eq!(entries(&opened, owner).get(name), Some(handle));
        let Some(ObjectType::XRecord(found)) = opened.objects.get(&handle) else {
            panic!("record {name}");
        };
        assert_eq!(found.entries, record(text).entries, "{name}");
    }
}

#[test]
fn entities_without_an_ifccad_kind_keep_their_place_and_data() {
    let mut document = Document::new();
    let first = document.add_entity(line(0.0)).unwrap();
    let mut ray = Ray::new(Vector3::new(1.0, 2.0, 3.0), Vector3::new(0.6, 0.8, 0.0));
    ray.common.extended_data.add_record(data("OPENINFRA_ID"));
    ray.common.layer = "Hulplijnen".into();
    let mut layer = Layer::new("Hulplijnen");
    layer.handle = document.allocate_handle();
    document.layers.add(layer).unwrap();
    let ray = document.add_entity(EntityType::Ray(ray)).unwrap();
    let last = document.add_entity(line(2.0)).unwrap();
    let groups = document.header.acad_group_dict_handle;
    let mut group = Group::new("Streng");
    group.handle = document.allocate_handle();
    group.owner = groups;
    group.entities = vec![first, ray];
    let group_handle = group.handle;
    document
        .objects
        .insert(group_handle, ObjectType::Group(group));
    let Some(ObjectType::Dictionary(names)) = document.objects.get_mut(&groups) else {
        panic!("the group dictionary");
    };
    names.insert("Streng", group_handle);

    let opened = open(&save(&open(&save(&document))));

    let order: Vec<_> = (opened.model_space_entities())
        .map(|entity| entity.common().handle)
        .collect();
    assert_eq!(order, [first, ray, last]);
    let Some(EntityType::Ray(found)) = opened.get_entity(ray) else {
        panic!("the ray");
    };
    assert_eq!(found.base_point, Vector3::new(1.0, 2.0, 3.0));
    assert_eq!(found.common.layer, "Hulplijnen");
    assert_eq!(found.common.extended_data.records(), [data("OPENINFRA_ID")]);
    let Some(ObjectType::Group(found)) = opened.objects.get(&group_handle) else {
        panic!("the group");
    };
    assert_eq!(
        (found.name.as_str(), &found.entities),
        ("Streng", &vec![first, ray])
    );
}

#[test]
fn meshes_keep_vertices_faces_and_creases() {
    let mut mesh = Mesh::new();
    mesh.vertices = [[0.0, 0.0], [4.0, 0.0], [4.0, 3.0], [0.0, 3.0]]
        .map(|[x, y]| Vector3::new(155_000.0 + x, 463_000.0 + y, x / 3.0))
        .to_vec();
    mesh.faces = vec![MeshFace::triangle(0, 1, 2), MeshFace::triangle(0, 2, 3)];
    mesh.edges = vec![
        MeshEdge::with_crease(0, 1, -1.0),
        MeshEdge::with_crease(1, 2, 2.5),
    ];
    mesh.subdivision_level = 2;
    let mut document = Document::new();
    let handle = document.add_entity(EntityType::Mesh(mesh.clone())).unwrap();

    let saved = save(&document);
    let is_entity = |path: &String| path.starts_with(&format!("/cad/d{}/e", saved.drawing_id));
    assert!(
        !saved.ifcx.nodes.keys().any(is_entity),
        "a mesh is IFCCAD itself"
    );
    let opened = open(&saved);

    let Some(EntityType::Mesh(found)) = opened.get_entity(handle) else {
        panic!("the mesh");
    };
    assert_eq!(found.vertices, mesh.vertices);
    assert_eq!(found.faces, mesh.faces);
    assert_eq!(found.edges, mesh.edges);
    assert_eq!(found.subdivision_level, 2);
}

fn corners(face: &Face3D) -> [Vector3; 4] {
    [
        face.first_corner,
        face.second_corner,
        face.third_corner,
        face.fourth_corner,
    ]
}

/// Four corners that are in no plane.
fn uneven() -> [Vector3; 4] {
    [
        [0.0, 0.0, 1.5],
        [4.0, 0.0, 0.1],
        [4.0, 3.0, -2.0],
        [0.0, 3.0, 7.25],
    ]
    .map(|[x, y, z]| Vector3::new(155_000.123 + x, 463_000.5 + y, z / 3.0))
}

fn entity_path(drawing: &IfccadDocument, handle: Handle) -> String {
    format!("/cad/d{}/e{}", drawing.drawing_id, handle.value())
}

/// The mesh `handle` in the drawing, and what stands beside it.
fn mesh_node(drawing: &IfccadDocument, handle: Handle) -> Option<(&IfccadMesh, Option<&IfcxNode>)> {
    let entity = (drawing.model.entities.iter())
        .filter_map(IfccadEntity::as_native)
        .find(|entity| entity.id == handle.value())?;
    let IfccadEntityKind::Mesh(mesh) = &entity.kind else {
        return None;
    };
    let node = drawing.ifcx.nodes.get(&entity_path(drawing, handle));
    Some((mesh, node))
}

#[test]
fn a_face_is_a_mesh_of_one_face_and_comes_back_as_it_was() {
    let mut document = Document::new();
    for name in ["Maaiveld", "Talud"] {
        let mut layer = Layer::new(name);
        layer.handle = document.allocate_handle();
        document.layers.add(layer).unwrap();
    }
    let [a, b, c, d] = uneven();
    let odd = [a, b, b, c];
    let mut faces = Vec::new();
    for (index, [a, b, c, d]) in [[a, b, c, c], [c, d, a, a], [a, b, c, d], odd]
        .into_iter()
        .enumerate()
    {
        // The last has a flag that means nothing in CAD.
        for hidden in 0..=16 {
            let hidden = InvisibleEdgeFlags::from_bits(hidden);
            let mut face = Face3D::new(a, b, c, d).with_invisible_edges(hidden);
            face.common.layer = ["Maaiveld", "Talud"][index % 2].into();
            face.common.color = Color::from_index(index as i16 + 1);
            let handle = document.add_entity(EntityType::Face3D(face.clone()));
            faces.push((handle.unwrap(), face));
        }
    }

    let saved = save(&document);
    let opened = open(&save(&open(&saved)));

    for (handle, face) in &faces {
        assert!(mesh_node(&saved, *handle).is_some(), "{face:?}");
        let Some(EntityType::Face3D(found)) = opened.get_entity(*handle) else {
            panic!("the face {face:?}");
        };
        assert_eq!(corners(found), corners(face));
        let edges = InvisibleEdgeFlags::from_bits(face.invisible_edges.bits() & 0b1111);
        assert_eq!(found.invisible_edges, edges, "{face:?}");
        assert_eq!(found.common.layer, face.common.layer);
        assert_eq!(found.common.color, face.common.color);
    }
    let order = |document: &Document| -> Vec<Handle> {
        (document.model_space_entities())
            .map(|entity| entity.common().handle)
            .collect()
    };
    assert_eq!(order(&opened), order(&document));
}

#[test]
fn an_edited_face_leaves_nothing_of_the_old_one() {
    let mut document = Document::new();
    let [a, b, c, d] = uneven();
    let hidden = InvisibleEdgeFlags::from_bits(0b1010);
    let face = Face3D::new(a, b, c, d).with_invisible_edges(hidden);
    let handle = document.add_entity(EntityType::Face3D(face)).unwrap();
    let mut opened = open(&save(&document));
    for (fourth, bits, corners, hidden) in [
        (c, 0b1000, 3, Some(json!([2]))),
        (c, 0, 3, None),
        (d, 0b0100, 4, Some(json!([2]))),
    ] {
        let Some(EntityType::Face3D(face)) = opened.get_entity_mut(handle) else {
            panic!("the face");
        };
        face.first_corner.z += 9.0;
        face.fourth_corner = fourth;
        face.invisible_edges = InvisibleEdgeFlags::from_bits(bits);
        let height = face.first_corner.z;

        let saved = save(&opened);

        let (mesh, node) = mesh_node(&saved, handle).unwrap();
        assert_eq!(
            (mesh.vertices[0][2], mesh.vertices.len()),
            (height, corners)
        );
        let said = node.and_then(|node| node.attributes.get("dwg::hiddenEdges"));
        assert_eq!(said, hidden.as_ref());
        opened = open(&saved);
    }
}

#[test]
fn a_mesh_of_one_face_stays_what_it_was() {
    let mut mesh = Mesh::new();
    mesh.vertices = uneven().to_vec();
    mesh.faces = vec![MeshFace::new(vec![0, 1, 2, 3])];
    let mut document = Document::new();
    let handle = document.add_entity(EntityType::Mesh(mesh.clone())).unwrap();
    let saved = save(&document);
    let Some(EntityType::Mesh(found)) = open(&saved).get_entity(handle).cloned() else {
        panic!("a mesh of CAD stays a mesh");
    };
    assert_eq!((found.vertices, found.faces), (mesh.vertices, mesh.faces));

    for (shape, is_face) in [
        (vec![0, 1, 2, 3], true),
        (vec![0, 1, 2], true),
        (vec![1, 2, 3, 0], false),
    ] {
        let mut others = saved.clone();
        let attributes = json!({
            "openaec::infra::kind": "terrain",
            "usd::usdgeom::visibility": { "visibility": "inherited" },
        });
        let node = IfcxNode {
            attributes: serde_json::from_value(attributes).unwrap(),
            ..Default::default()
        };
        let path = entity_path(&others, handle);
        others.ifcx.nodes.insert(path, node);
        for kind in natives(&mut others) {
            if let IfccadEntityKind::Mesh(mesh) = kind {
                mesh.vertices.truncate(shape.len());
                mesh.faces = vec![shape.clone()];
            }
        }

        let opened = open(&others);

        let found = opened.get_entity(handle);
        assert_eq!(matches!(found, Some(EntityType::Face3D(_))), is_face);
        assert_eq!(
            mesh_node(&save(&opened), handle),
            mesh_node(&others, handle)
        );
    }
}

#[test]
fn hidden_edges_a_mesh_does_not_have_are_reported() {
    let mut document = Document::new();
    let handle = face(&mut document, 0b0101, true);
    let mut saved = save(&document);
    let path = entity_path(&saved, handle);
    for edges in [json!([7]), json!("all")] {
        let node = saved.ifcx.nodes.get_mut(&path).unwrap();
        node.attributes.insert("dwg::hiddenEdges".into(), edges);
        let opened = Ifccad.import_ifccad(&saved).unwrap();
        assert!(!opened.losses.is_empty());
        let found = opened.document.get_entity(handle);
        assert!(matches!(found, Some(EntityType::Mesh(_))));
    }
}

#[test]
fn an_image_keeps_its_file_place_and_clip() {
    let path = "C:\\Tekeningen\\luchtfoto 2026.tif";
    let mut image = RasterImage::new(path, Vector3::new(155_000.0, 463_000.0, 0.0), 800.0, 600.0);
    image.u_vector = Vector3::new(0.25, 0.0, 0.0);
    image.v_vector = Vector3::new(0.0, 0.25, 0.0);
    image.fade = 40;
    image.clipping_enabled = true;
    image.clip_boundary = ClipBoundary::polygonal(vec![
        Vector2::new(0.0, 0.0),
        Vector2::new(100.0, 0.0),
        Vector2::new(50.0, 80.0),
    ]);
    image.clip_boundary.clip_mode = ClipMode::Inside;
    let mut document = Document::new();
    let handle = document
        .add_entity(EntityType::RasterImage(image.clone()))
        .unwrap();

    let opened = open(&save(&open(&save(&document))));

    let Some(EntityType::RasterImage(found)) = opened.get_entity(handle) else {
        panic!("the image");
    };
    assert_eq!(found.file_path, path);
    assert_eq!(
        (
            found.insertion_point,
            found.u_vector,
            found.v_vector,
            found.size
        ),
        (
            image.insertion_point,
            image.u_vector,
            image.v_vector,
            image.size
        )
    );
    assert_eq!((found.fade, found.clipping_enabled), (40, true));
    assert_eq!(found.clip_boundary, image.clip_boundary);
    let definitions = opened.objects.values().filter(|object| {
        matches!(object, ObjectType::ImageDefinition(definition) if definition.file_name == path)
    });
    assert_eq!(definitions.count(), 1);
}

#[test]
fn content_of_other_ifcx_schemas_survives_editing() {
    let node = |value: serde_json::Value| IfcxNode {
        attributes: serde_json::from_value(value).unwrap(),
        ..Default::default()
    };
    let mut document = Document::new();
    let circle = document
        .add_entity(EntityType::Circle(Circle::new()))
        .unwrap();
    let mut drawing = save(&document);
    let entity = format!("/cad/d{}/e{}", drawing.drawing_id, circle.value());
    let long = "putdeksel é ".repeat(2_000);
    let thing = "/8f14e45f-ceea-467f-a8e9-0c5b2a1d3e4f";
    drawing
        .ifcx
        .header
        .insert("project".into(), "Harbour".into());
    drawing.ifcx.nodes.insert(
        entity.clone(),
        node(serde_json::json!({ "openaec::infra::long": long, "openaec::infra::depth": 1.25 })),
    );
    let mut beside = node(serde_json::json!({ "openaec::infra::kind": "manhole" }));
    beside.children.insert("shape".into(), Some(entity.clone()));
    drawing.ifcx.nodes.insert(thing.into(), beside.clone());
    drawing
        .ifcx
        .nodes
        .insert(thing.to_uppercase(), beside.clone());

    let mut opened = open(&drawing);
    opened.add_entity(line(1.0)).unwrap();
    let once = open(&save(&opened));
    let saved = save(&once);

    let kept = |document: &Document| {
        let own = document.get_subdictionary("IFCX").unwrap();
        let held = entries(document, own).entries.clone();
        let file = entries(document, own).get("FILE").unwrap();
        let Some(ObjectType::XRecord(record)) = document.objects.get(&file) else {
            panic!("no record of the file");
        };
        assert_eq!((record.handle, record.owner), (file, own));
        (own, held)
    };
    assert_eq!(kept(&once), kept(&opened));
    assert_eq!(kept(&open(&saved)), kept(&opened));
    assert_eq!(saved.ifcx.header, drawing.ifcx.header);
    assert_eq!(saved.ifcx.nodes[&entity], drawing.ifcx.nodes[&entity]);
    assert_eq!(saved.ifcx.nodes[thing], beside);
    assert_eq!(saved.ifcx.nodes[&thing.to_uppercase()], beside);

    opened.remove_entity(circle);
    let saved = save(&opened);
    assert!(!saved.ifcx.nodes.contains_key(&entity));
    assert_eq!(saved.ifcx.nodes[thing], beside);
}

/// The ids of the example are too low to be handles, so its objects get other
/// numbers in the document.
#[cfg(feature = "mline-pilot")]
#[test]
fn links_follow_an_object_that_gets_another_number() {
    let example = include_bytes!("fixtures/hello-cad.ifcx");
    let mut drawing = load_ifccad_bytes(example, Default::default())
        .unwrap()
        .into_document();
    let reference = serde_json::json!({ "dataType": "Reference" });
    let schemas = serde_json::json!({
        "org::link": { "value": reference },
        "org::text": { "value": { "dataType": "String" } },
        "org::parts": { "value": { "dataType": "Array", "arrayRestrictions": { "value": {
            "dataType": "Object",
            "objectRestrictions": { "values": { "of": reference, "says": { "dataType": "String" } } },
        } } } },
    });
    let view = |object: &str| -> IfcxNode {
        serde_json::from_value(serde_json::json!({
            "children": { "shape": object, "wall": "wall" },
            "inherits": { "type": object },
            "attributes": {
                "org::link": object,
                "org::text": "/cad/d1/e1",
                "org::parts": [{ "of": object, "says": "/cad/d1/e1" }],
            },
        }))
        .unwrap()
    };
    let nodes = &mut drawing.ifcx.nodes;
    nodes.insert("view".into(), view("/cad/d1/e1"));
    nodes.insert("/cad/d1/e2".into(), view("/cad/d1/e1"));
    nodes.insert("wall".into(), IfcxNode::default());
    drawing.ifcx.schemas = serde_json::from_value(schemas).unwrap();
    let shape = |drawing: &IfccadDocument, id: u64| {
        let entity = (drawing.model.entities.iter()).find(|entity| entity.id() == id);
        entity.unwrap().as_native().unwrap().kind.clone()
    };
    let first = shape(&drawing, 1);

    let imported = Ifccad.import_ifccad(&drawing).unwrap();
    assert!(imported.losses.is_empty(), "{:?}", imported.losses);
    let saved = Ifccad.export_ifccad(&imported.document).unwrap();
    assert!(saved.losses.is_empty(), "{:?}", saved.losses);
    let nodes = &saved.drawing.ifcx.nodes;
    let target = nodes["view"].children["shape"].clone().unwrap();
    let id: u64 = target["/cad/d1/e".len()..].parse().unwrap();
    assert_ne!(id, 1);
    assert_eq!(shape(&saved.drawing, id), first);
    assert_eq!(nodes["view"], view(&target));
    assert_eq!(nodes["wall"], IfcxNode::default());
    assert_eq!(
        nodes
            .values()
            .filter(|node| **node == view(&target))
            .count(),
        2
    );

    let (imported, mut context) = Ifccad.import_ifccad_preserving(&drawing).unwrap();
    let saved = (Ifccad.export_ifccad_preserving(&imported.document, &mut context)).unwrap();
    assert!(saved.losses.is_empty(), "{:?}", saved.losses);
    for path in ["view", "wall", "/cad/d1/e2"] {
        assert_eq!(saved.drawing.ifcx.nodes[path], drawing.ifcx.nodes[path]);
    }

    drawing.ifcx.schemas.remove("org::link");
    let unclear = Ifccad.import_ifccad(&drawing).unwrap().losses;
    assert_eq!(unclear.len(), 1, "{unclear:?}");
}

#[test]
fn objects_carry_the_thing_they_draw_and_the_file_says_it_once() {
    let thing = "8f14e45f-ceea-467f-a8e9-0c5b2a1d3e4f";
    let carried = |height: f64| {
        let content = serde_json::json!({
            "attributes": { "openaec::drawing::subject": thing },
            "subject": { "attributes": { "openaec::infra::tree::height": height } },
        });
        let mut record = ExtendedDataRecord::new("IFCX");
        record.add_value(XDataValue::String(content.to_string()));
        record
    };
    let tree = |height: f64| {
        let mut circle = Circle::new();
        circle.common.extended_data.add_record(carried(height));
        EntityType::Circle(circle)
    };
    let mut document = Document::new();
    document
        .app_ids
        .add_or_replace(opencaddocument::tables::AppId::new("IFCX"));
    let parts = [tree(8.5), tree(8.5)].map(|tree| document.add_entity(tree).unwrap());

    let saved = save(&document);
    assert_eq!(
        saved.ifcx.nodes[thing].attributes["openaec::infra::tree::height"],
        8.5
    );
    for part in parts {
        let node = &saved.ifcx.nodes[&format!("/cad/d{}/e{}", saved.drawing_id, part.value())];
        assert_eq!(node.attributes["openaec::drawing::subject"], thing);
        assert_eq!(node.attributes.len(), 1);
        assert!(node.inherits.is_empty());
    }

    let mut opened = open(&saved);
    for part in parts {
        let data = &opened.get_entity(part).unwrap().common().extended_data;
        assert_eq!(data.get_record("IFCX"), Some(&carried(8.5)));
    }
    opened.remove_entity(parts[0]);
    assert!(save(&opened).ifcx.nodes.contains_key(thing));
    let other = opened.add_entity(tree(9.0)).unwrap();
    assert_eq!(Ifccad.export_ifccad(&opened).unwrap().losses.len(), 1);
    opened.remove_entity(other);
    opened.remove_entity(parts[1]);
    assert!(!save(&opened).ifcx.nodes.contains_key(thing));
}

/// Every record of a toolset's class as DWG holds it, by handle.
#[cfg(any(feature = "civil", feature = "toolsets"))]
fn toolset_records(document: &Document) -> std::collections::BTreeMap<u64, (String, Vec<u8>)> {
    let entities = document.entities().filter_map(|entity| {
        let EntityType::Extended(extended) = entity else {
            return None;
        };
        let (_, data) = extended.data.toolset_record()?;
        let record = (data.dxf_name.clone(), data.raw_dwg_data.clone()?);
        Some((entity.common().handle.value(), record))
    });
    let objects = document.objects.iter().filter_map(|(handle, object)| {
        let (_, data) = object.toolset_record()?;
        let record = (data.dxf_name.clone(), data.raw_dwg_data.clone()?);
        Some((handle.value(), record))
    });
    entities.chain(objects).collect()
}

#[cfg(any(feature = "civil", feature = "toolsets"))]
#[test]
fn civil_objects_keep_their_records_and_what_they_refer_to() {
    let dwg = |document: &Document| Dwg.read(&Dwg.write(document).unwrap().0).unwrap().0;
    let mut document = Document::new();
    document.layers.add(Layer::new("Survey")).unwrap();
    for number in 1..=3 {
        let at = Vector3::new(155_000.0 + f64::from(number), 463_000.5, 1.25);
        add_cogo_point(&mut document, Some(number), at, Some("PAAL"), None, None).unwrap();
    }
    let document = dwg(&document);
    let records = toolset_records(&document);
    assert!(records.values().any(|(name, _)| name == "AECC_COGO_POINT"));

    let mut opened = open(&save(&document));
    assert_eq!(toolset_records(&opened), records);
    assert_eq!(cogo_points(&opened).len(), 3);
    assert_eq!(toolset_records(&dwg(&opened)), records);

    let point = (opened.entities())
        .find(|entity| matches!(entity, EntityType::Extended(_)))
        .map(|entity| entity.common().handle)
        .unwrap();
    opened.get_entity_mut(point).unwrap().common_mut().layer = "Survey".into();
    let edited = dwg(&open(&save(&opened)));
    assert_eq!(edited.get_entity(point).unwrap().common().layer, "Survey");
    assert_eq!(cogo_points(&edited).len(), 3);
}

#[cfg(any(feature = "raster", feature = "toolsets"))]
#[test]
fn an_image_of_a_class_of_its_own_keeps_that_class_and_what_it_adds() {
    use opencaddocument::acadrust::classes::raster::EMBEDDED_IMAGE;
    use opencaddocument::classes::DxfClass;
    use opencaddocument::entities::ImageStoredClass;
    use opencaddocument::objects::ImageDefinition;
    let mut document = Document::new();
    let class = DxfClass::new(EMBEDDED_IMAGE, "AeciDbEmbeddedRasterImage");
    document.classes.add_or_update(DxfClass {
        is_an_entity: true,
        item_class_id: 498,
        ..class
    });
    let mut definition = ImageDefinition::new("plan.tif");
    definition.handle = Handle::new(document.next_handle());
    let mut image = RasterImage::new("plan.tif", Vector3::new(10.0, 20.0, 0.0), 64.0, 32.0);
    image.definition_handle = Some(definition.handle);
    (document.objects).insert(definition.handle, ObjectType::ImageDefinition(definition));
    image.stored_class = Some(Box::new(ImageStoredClass {
        dxf_name: EMBEDDED_IMAGE.into(),
        cpp_class_name: "AeciDbEmbeddedRasterImage".into(),
        type_code: 0,
        reference_forms: [None, None],
        tail: vec![true, false, true, true],
        online_map: None,
    }));
    let handle = document.add_entity(EntityType::RasterImage(image)).unwrap();
    let document = Dwg.read(&Dwg.write(&document).unwrap().0).unwrap().0;
    let of = |document: &Document| match document.get_entity(handle) {
        Some(EntityType::RasterImage(image)) => image.clone(),
        other => panic!("{other:?}"),
    };
    assert!(of(&document).stored_class.is_some());
    assert_eq!(of(&open(&save(&document))), of(&document));
}

#[test]
fn records_keep_who_watches_them_and_points_of_a_line_their_layer() {
    let mut document = Document::new();
    document.layers.add(Layer::new("Kerb")).unwrap();
    let points = vec![Vector3::new(0.0, 0.0, 1.0), Vector3::new(5.0, 0.0, 2.0)];
    let mut kerb = Polyline3D::from_points(points);
    kerb.common.layer = "Kerb".into();
    kerb.vertices
        .iter_mut()
        .for_each(|vertex| vertex.layer = "Kerb".into());
    let kerb = document.add_entity(EntityType::Polyline3D(kerb)).unwrap();
    let root = document.ensure_named_objects_dictionary();
    let watched = add_record(&mut document, root, "WATCHED", "brick");
    let watcher = add_record(&mut document, root, "WATCHER", "clay");
    let Some(ObjectType::XRecord(record)) = document.objects.get_mut(&watched) else {
        panic!("the record is there")
    };
    record.reactors = vec![root, watcher];

    let opened = open(&save(&document));

    let Some(ObjectType::XRecord(record)) = opened.objects.get(&watched) else {
        panic!("the record is there")
    };
    let root = opened.header.named_objects_dict_handle;
    assert_eq!(record.reactors, [root, watcher]);
    let Some(EntityType::Polyline3D(kerb)) = opened.get_entity(kerb) else {
        panic!("the line is there")
    };
    assert!(kerb.vertices.iter().all(|vertex| vertex.layer == "Kerb"));
}

/// A dimension with slanted extension lines, a smoothed 3D polyline and an
/// insert with an attribute of several lines: IFCCAD has a form for each, but
/// not for all of it.
fn partly_known() -> (Document, [Handle; 3]) {
    let mut document = Document::new();
    let end = Vector3::new(4.0, 0.0, 0.0);
    let mut slanted = DimensionAligned::new(Vector3::ZERO, end);
    slanted.definition_point = Vector3::new(4.0, 1.0, 0.0);
    slanted.ext_line_rotation = 0.35;
    let slanted = EntityType::Dimension(Box::new(Dimension::Aligned(slanted)));
    let slanted = document.add_entity(slanted).unwrap();
    let points = [(0.0, 0.0), (1.0, 2.0), (3.0, 1.0), (4.0, 0.0)];
    let points = points.map(|(x, y)| Vector3::new(x, y, 0.5));
    let mut curve = Polyline3D::from_points(points.to_vec());
    curve.flags.spline_fit = true;
    curve.vertices[1].flags |= 16;
    let curve = document.add_entity(EntityType::Polyline3D(curve)).unwrap();
    let mut block = BlockRecord::new("Tag");
    block.handle = document.allocate_handle();
    document.block_records.add(block).unwrap();
    let mut tag = Insert::new("Tag", Vector3::new(1.0, 2.0, 0.0));
    let mut lines = AttributeEntity::simple("LINES", "several");
    lines.is_multiline = true;
    tag.attributes = vec![AttributeEntity::simple("NR", "P-12"), lines];
    let tag = document.add_entity(EntityType::Insert(tag)).unwrap();
    (document, [slanted, curve, tag])
}

fn slant(document: &Document, handle: Handle) -> (Vector3, f64) {
    let Some(EntityType::Dimension(dimension)) = document.get_entity(handle) else {
        panic!("the dimension is there")
    };
    let Dimension::Aligned(slanted) = &**dimension else {
        panic!("an aligned dimension")
    };
    (slanted.second_point, slanted.ext_line_rotation)
}

fn tags(document: &Document, handle: Handle) -> Vec<(&str, &str)> {
    let Some(EntityType::Insert(tag)) = document.get_entity(handle) else {
        panic!("the insert is there")
    };
    let attributes = tag.attributes.iter();
    attributes
        .map(|a| (a.tag.as_str(), a.value.as_str()))
        .collect()
}

#[test]
fn what_ifccad_cannot_say_of_an_object_it_knows_comes_back() {
    let (document, [slanted, curve, tag]) = partly_known();

    let saved = Ifccad.export_ifccad(&document).unwrap();
    let noted: Vec<Handle> = saved
        .cad_records
        .iter()
        .map(|record| record.handle)
        .collect();
    let mut opened = open(&save(&document));
    for _ in 0..2 {
        assert_eq!(noted, [slanted, curve, tag]);
        let (end, angle) = slant(&opened, slanted);
        assert_eq!((end.x, angle), (4.0, 0.35));
        let Some(EntityType::Polyline3D(read)) = opened.get_entity(curve) else {
            panic!("the curve is there")
        };
        assert!(read.flags.spline_fit);
        let flags: Vec<i32> = read
            .vertices
            .iter()
            .map(|vertex| vertex.flags & 16)
            .collect();
        assert_eq!(flags, [0, 16, 0, 0]);
        assert_eq!(tags(&opened, tag), [("NR", "P-12"), ("LINES", "several")]);
        opened = open(&save(&opened));
    }
}

#[test]
fn an_object_edited_in_ifccad_keeps_the_edit_and_what_only_cad_knew() {
    let (document, [slanted, ..]) = partly_known();
    let mut drawing = save(&document);
    for entity in &mut drawing.model.entities {
        let IfccadEntity::Native(entity) = entity else {
            continue;
        };
        if let IfccadEntityKind::Dimension(dimension) = &mut entity.kind {
            let DimensionDefinition::Aligned { second_point, .. } = &mut dimension.definition
            else {
                panic!("an aligned dimension")
            };
            second_point[0] += 1.0;
        }
    }

    let opened = Ifccad.import_ifccad(&drawing).unwrap();

    let (end, angle) = slant(&opened.document, slanted);
    assert_eq!((end.x, angle), (5.0, 0.35));
}

#[test]
fn a_drawing_with_very_high_numbers_keeps_them() {
    let mut document = Document::new();
    document.header.handle_seed = 0x1234_5678_90AB_CE40;
    let kerb = document.add_entity(line(1.0)).unwrap();
    let mut layer = Layer::new("Walls");
    layer.handle = document.allocate_handle();
    let walls = layer.handle;
    document.layers.add(layer).unwrap();

    let opened = open(&save(&document));

    assert!(kerb.value() > 1 << 60);
    assert!(opened.get_entity(kerb).is_some());
    assert_eq!(opened.layers.get("Walls").unwrap().handle, walls);
}

#[test]
fn looks_filters_and_settings_ifccad_has_no_word_for_come_back() {
    let mut document = Document::new();
    let root = document.ensure_named_objects_dictionary();
    let material = add_record(&mut document, root, "OPENINFRA_MATERIAL", "brick");
    let handle = document.add_entity(line(1.0)).unwrap();
    let common = document.get_entity_mut(handle).unwrap().common_mut();
    common.material_flags = 3;
    common.material_handle = Some(material);
    common.shadow_flags = 2;
    common.color_name = Some("RAL CLASSIC$RAL 3020".into());
    common.line_weight = LineWeight::Default;
    common.reactors = vec![material];
    let mut layer = Layer::new("Walls");
    layer.handle = document.allocate_handle();
    layer.material = material;
    document.layers.add(layer).unwrap();
    let table = document.layers.handle();
    let filters = document.ensure_extension_dictionary(table);
    let filter = add_record(&mut document, filters, "ACLYDICTIONARY", "Walls*");
    document.header.dim_ext_line_extension = 0.18;
    let mut style = TextStyle::new("Notes");
    style.handle = document.allocate_handle();
    document.header.dim_text_style_name = "Notes".into();
    document.header.dim_text_style_handle = style.handle;
    document.text_styles.add(style).unwrap();
    let mut arrow = BlockRecord::new("_ArchTick");
    arrow.handle = document.allocate_handle();
    document.header.dim_arrow_block = "ArchTick".into();
    document.header.dim_arrow_block_handle = arrow.handle;
    document.block_records.add(arrow).unwrap();
    document.header.isolines = 8;
    document.header.attribute_dialog = !document.header.attribute_dialog;
    document.header.template_description = "Riolering".into();
    let drafting = document.header.legacy.get_or_insert_default();
    drafting.view_center = Vector3::new(155_000.25, 463_000.5, 0.0);
    drafting.snap_angle = 0.25;
    drafting.user_unit_names[2] = "rod".into();

    let opened = open(&save(&document));

    let (before, after) = (
        document.get_entity(handle).unwrap().common(),
        opened.get_entity(handle).unwrap().common(),
    );
    assert_eq!(opened.header.isolines, 8);
    assert_eq!(
        opened.header.attribute_dialog,
        document.header.attribute_dialog
    );
    assert_eq!(opened.header.template_description, "Riolering");
    let style = opened.text_styles.get("Notes").unwrap().handle;
    assert_eq!(opened.header.dim_text_style_handle, style);
    let arrow = opened.block_records.get("_ArchTick").unwrap().handle;
    assert_eq!(opened.header.dim_arrow_block_handle, arrow);
    let drafting = opened.header.legacy.as_ref().unwrap();
    let own = document.header.legacy.as_ref().unwrap();
    assert_eq!(drafting.view_center, own.view_center);
    assert!((drafting.snap_angle - own.snap_angle).abs() < 1e-12);
    assert_eq!(drafting.user_unit_names, own.user_unit_names);
    assert_eq!(after.material_flags, 3);
    assert_eq!(after.material_handle, before.material_handle);
    assert_eq!(after.shadow_flags, before.shadow_flags);
    assert_eq!(after.color_name, before.color_name);
    assert_eq!(after.line_weight, before.line_weight);
    assert_eq!(after.reactors, before.reactors);
    assert_eq!(opened.layers.get("Walls").unwrap().material, material);
    let filters = opened.extension_dictionary_handle(opened.layers.handle());
    let filters = entries(&opened, filters.unwrap());
    assert_eq!(filters.get("ACLYDICTIONARY"), Some(filter));
    assert!(matches!(
        opened.objects.get(&filter),
        Some(ObjectType::XRecord(kept)) if kept.entries == record("Walls*").entries
    ));
    // Every dimension variable is the drawing's own, also one at its default.
    assert_eq!(opened.header.dxf_dim_variables, None);
}

/// A drawing with the reference "plan" attached, the way a program that keeps
/// what the user changed of its layers saves it.
fn with_reference() -> (Document, Handle) {
    let mut document = Document::new();
    let mut record = BlockRecord::new("plan");
    record.handle = document.allocate_handle();
    record.flags.is_xref = true;
    record.explodable = false;
    record.xref_path = r"C:Refs\plan.dwg".into();
    let reference = record.handle;
    document.block_records.add(record).unwrap();
    let insert = Insert::new("plan", Vector3::ZERO);
    document.add_entity(EntityType::Insert(insert)).unwrap();

    let mut style = TextStyle::new("plan|Letters");
    style.handle = document.allocate_handle();
    style.xref_dependent = true;
    style.xref_block_record_handle = reference;
    document.text_styles.add(style).unwrap();
    let mut shapes = TextStyle::new("");
    shapes.handle = document.allocate_handle();
    shapes.is_shape_file = true;
    shapes.font_file = "ltypeshp.shx".into();
    shapes.xref_dependent = true;
    shapes.xref_block_record_handle = reference;
    document.text_styles.add_allow_duplicate(shapes);
    (document.add_xref_linetype("plan", &LineType::dashed())).unwrap();
    let mut walls = Layer::new("Walls");
    walls.line_type = "Dashed".into();
    walls.color = Color::from_index(30);
    walls.flags.off = true;
    walls.flags.locked = true;
    document.add_xref_layer("plan", "Walls", &walls).unwrap();
    (document, reference)
}

#[test]
fn what_a_user_changed_of_the_layers_of_a_reference_comes_back() {
    let (mut document, reference) = with_reference();
    document.set_object_xdata_record(reference, data("OPENINFRA_ID"));
    let mut local = line(3.0);
    local.common_mut().layer = "plan|Walls".into();
    let local = document.add_entity(local).unwrap();
    let mut stray = line(4.0);
    stray.common_mut().layer = "Nowhere".into();
    let stray = document.add_entity(stray).unwrap();
    let mut earlier = document;
    for _ in 0..2 {
        let opened = open(&save(&earlier));
        let block = |document: &Document| document.block_records.get("plan").unwrap().clone();
        let expected = BlockRecord {
            block_entity_handle: block(&opened).block_entity_handle,
            block_end_handle: block(&opened).block_end_handle,
            insert_handles: block(&opened).insert_handles,
            ..block(&earlier)
        };
        assert_eq!(block(&opened), expected);
        let kept = opened.object_xdata(reference).unwrap();
        assert_eq!(kept.get_record("OPENINFRA_ID"), Some(&data("OPENINFRA_ID")));
        let name = "plan|Walls";
        assert_eq!(opened.layers.get(name), earlier.layers.get(name));
        let name = "plan|Dashed";
        assert_eq!(opened.line_types.get(name), earlier.line_types.get(name));
        let styles = |document: &Document| -> Vec<TextStyle> {
            let styles = document.text_styles.iter();
            styles.filter(|s| s.xref_dependent).cloned().collect()
        };
        assert_eq!(styles(&opened).len(), 2);
        for style in styles(&opened) {
            let kept = styles(&earlier)
                .into_iter()
                .find(|s| s.handle == style.handle);
            assert_eq!(Some(&style.font_file), kept.as_ref().map(|s| &s.font_file));
            assert_eq!(style.xref_block_record_handle, reference);
        }
        let layer = |handle| opened.get_entity(handle).unwrap().common().layer.clone();
        assert_eq!([layer(local), layer(stray)], ["plan|Walls", "Nowhere"]);
        assert!(opened.layers.contains("Nowhere"));
        earlier = opened;
    }
}

#[test]
fn window_layouts_saved_by_name_come_back() {
    let mut document = Document::new();
    for (left, twist) in [(0.0, 0.25), (0.5, 0.0)] {
        let mut window = VPort::new("Two sides");
        window.handle = document.allocate_handle();
        window.lower_left = Vector2::new(left, 0.0);
        window.upper_right = Vector2::new(left + 0.5, 1.0);
        window.view_center = Vector2::new(155_000.5, 463_000.25);
        window.view_height = 120.0;
        window.view_twist = twist;
        window.grid_on = true;
        document.vports.add_allow_duplicate(window);
    }
    let named = |document: &Document| -> Vec<VPort> {
        let windows = document.vports.iter();
        windows.filter(|w| w.name == "Two sides").cloned().collect()
    };
    let first = named(&document)[0].handle;
    document.set_object_xdata_record(first, data("OPENINFRA_VIEW"));
    let mut opened = open(&save(&document));
    opened = open(&save(&opened));
    assert_eq!(named(&opened), named(&document));
    assert_eq!(opened.vports.len(), document.vports.len());
    let kept = opened.object_xdata(first).unwrap();
    assert_eq!(
        kept.get_record("OPENINFRA_VIEW"),
        Some(&data("OPENINFRA_VIEW"))
    );
}

#[test]
fn a_dimension_keeps_a_picture_ifccad_cannot_draw() {
    let mut document = Document::new();
    let mut picture = BlockRecord::new("*D1");
    picture.flags.anonymous = true;
    picture.handle = document.allocate_handle();
    let owner = picture.handle;
    document.block_records.add(picture).unwrap();
    let mut drawn = line(2.0);
    drawn.common_mut().owner_handle = owner;
    (drawn.common_mut().extended_data).add_record(data("OPENINFRA_ID"));
    let drawn = document.add_entity(drawn).unwrap();
    let mut dimension = DimensionAligned::new(Vector3::ZERO, Vector3::new(4.0, 0.0, 0.0));
    dimension.definition_point = Vector3::new(4.0, 1.0, 0.0);
    dimension.base.block_name = "*D1".into();
    let dimension = EntityType::Dimension(Box::new(Dimension::Aligned(dimension)));
    let dimension = document.add_entity(dimension).unwrap();

    let saved = save(&document);
    let told = Ifccad.export_ifccad(&document).unwrap().cad_records;
    assert_eq!(told[0].handle, dimension);
    let opened = open(&save(&open(&saved)));

    let Some(EntityType::Dimension(found)) = opened.get_entity(dimension) else {
        panic!("the dimension")
    };
    let picture = opened.block_records.get(&found.base().block_name).unwrap();
    assert_eq!(picture.handle, owner);
    let drawn = opened.get_entity(drawn).unwrap().common();
    assert_eq!(drawn.owner_handle, owner);
    assert_eq!(drawn.extended_data.records(), [data("OPENINFRA_ID")]);
}

#[test]
fn a_rotated_ucs_and_a_view_saved_in_it_come_back() {
    let mut document = Document::new();
    // The sine and cosine of thirty degrees as a program with short numbers has them.
    let (cosine, sine) = (f64::from(0.866_025_4_f32), 0.5);
    let mut ucs = Ucs::new("Slanted");
    ucs.handle = document.allocate_handle();
    ucs.origin = Vector3::new(5.0, 5.0, 0.0);
    ucs.x_axis = Vector3::new(cosine, sine, 0.0);
    ucs.y_axis = Vector3::new(-sine, cosine, 0.0);
    let mut view = View::new("Front garden");
    view.handle = document.allocate_handle();
    view.height = 40.0;
    view.width = 60.0;
    view.ucs_associated = true;
    view.ucs_origin = ucs.origin;
    view.ucs_x_axis = ucs.x_axis;
    view.ucs_y_axis = ucs.y_axis;
    view.named_ucs_handle = ucs.handle;
    document.ucss.add(ucs.clone()).unwrap();
    document.views.add(view.clone()).unwrap();

    let opened = open(&save(&open(&save(&document))));

    assert_eq!(opened.ucss.get("Slanted"), Some(&ucs));
    assert_eq!(opened.views.get("Front garden"), Some(&view));
}

/// A window can bring a UCS of its own, and the drawing be in another one.
#[test]
fn a_ucs_in_use_that_the_window_does_not_bring_is_saved() {
    for name in ["Slanted", ""] {
        let mut document = Document::new();
        let mut ucs = Ucs::new("Slanted");
        ucs.handle = document.allocate_handle();
        ucs.origin = Vector3::new(4.0, 5.0, 6.0);
        ucs.x_axis = Vector3::UNIT_Y;
        ucs.y_axis = -Vector3::UNIT_X;
        let header = &mut document.header;
        header.model_space_ucs_name = name.into();
        header.model_space_ucs_origin = ucs.origin;
        header.model_space_ucs_x_axis = ucs.x_axis;
        header.model_space_ucs_y_axis = ucs.y_axis;
        document.ucss.add(ucs.clone()).unwrap();
        let window = |document: &Document| document.vports.iter().next().unwrap().clone();
        assert!(window(&document).ucs_per_viewport);

        let opened = open(&save(&open(&save(&document))));

        let header = &opened.header;
        assert_eq!(header.model_space_ucs_name, name);
        assert_eq!(header.model_space_ucs_origin, ucs.origin);
        assert_eq!(header.model_space_ucs_x_axis, ucs.x_axis);
        let (before, after) = (window(&document), window(&opened));
        assert_eq!(after.ucs_origin, before.ucs_origin);
        assert_eq!(after.ucs_x_axis, before.ucs_x_axis);
        assert!(after.ucs_per_viewport);
    }
}

/// A DXF of another program can leave the LAYOUT objects out.
#[test]
fn what_is_on_a_sheet_without_a_layout_object_stays() {
    let mut document = Document::new();
    document
        .objects
        .retain(|_, object| !matches!(object, ObjectType::Layout(_)));
    for record in document.block_records.iter_mut() {
        record.layout = Handle::NULL;
    }
    let drawn = document.add_paper_space_entity(line(3.0)).unwrap();

    let opened = open(&save(&open(&save(&document))));

    let sheet: Vec<_> = opened.entities_in_block("*Paper_Space").collect();
    assert!(sheet.iter().any(|entity| entity.common().handle == drawn));
    assert_eq!(opened.model_space_entities().count(), 0);
}

/// IFCCAD leaves the size of a text between two points to who draws it.
#[test]
fn a_text_between_two_points_keeps_its_size() {
    for (alignment, height, width_factor) in [
        (TextHorizontalAlignment::Aligned, 2.5, 0.7),
        (TextHorizontalAlignment::Fit, 2.5, 0.7),
        (TextHorizontalAlignment::Aligned, 1.0, 0.7),
        (TextHorizontalAlignment::Fit, 2.5, 1.0),
    ] {
        let mut document = Document::new();
        let mut text = Text::with_value("ABC", Vector3::ZERO);
        text.horizontal_alignment = alignment;
        text.alignment_point = Some(Vector3::new(8.0, 0.0, 0.0));
        text.height = height;
        text.width_factor = width_factor;
        let drawn = document.add_entity(EntityType::Text(text)).unwrap();

        let opened = open(&save(&open(&save(&document))));

        let (Some(EntityType::Text(before)), Some(EntityType::Text(after))) =
            (document.get_entity(drawn), opened.get_entity(drawn))
        else {
            panic!("no text");
        };
        assert_eq!(after.height, before.height);
        assert_eq!(after.width_factor, before.width_factor);
    }
}

/// A dimension on a sheet that measures the model through a viewport. Open CAD
/// Studio hangs its association from the dimension, another program may leave
/// it where nothing leads to it.
#[test]
fn a_dimension_through_a_viewport_keeps_its_association_and_measurement() {
    for is_led_to in [true, false] {
        let mut document = Document::new();
        let measured = document.add_entity(line(50.0)).unwrap();
        let viewport = EntityType::Viewport(Box::default());
        let viewport = document.add_paper_space_entity(viewport).unwrap();
        let mut dimension = DimensionAligned::new(Vector3::ZERO, Vector3::new(50.0, 0.0, 0.0));
        dimension.definition_point = Vector3::new(50.0, 10.0, 0.0);
        dimension.base.definition_point = dimension.definition_point;
        dimension.base.actual_measurement = 100.0;
        let dimension = EntityType::Dimension(Box::new(Dimension::Aligned(dimension)));
        let dimension = document.add_paper_space_entity(dimension).unwrap();
        let owner = match is_led_to {
            true => document.ensure_extension_dictionary(dimension),
            false => document.header.named_objects_dict_handle,
        };
        let association = document.allocate_handle();
        let mut object = AssociativeObject::new("DIMASSOC", "AcDbDimAssoc");
        object.handle = association;
        object.owner = owner;
        let reference = |marker| AssocDimensionReference {
            class_name: "AcDbOsnapPointRef".into(),
            osnap_type: 1,
            xrefs: vec![viewport, measured],
            main_subent_type: 1,
            main_gs_marker: marker,
            ..Default::default()
        };
        let known = AssocDimensionAssociation {
            associativity: 3,
            trans_space: true,
            dimension,
            references: [vec![reference(0)], vec![reference(1)], vec![], vec![]],
            ..Default::default()
        };
        object.data = AssociativeData::DimensionAssociation(known.clone());
        (document.objects).insert(association, ObjectType::Associative(object));
        if is_led_to {
            let Some(ObjectType::Dictionary(entries)) = document.objects.get_mut(&owner) else {
                panic!("no extension dictionary");
            };
            entries.add_entry("ACAD_DIMASSOC", association);
        }

        let opened = open(&save(&open(&save(&document))));

        let Some(ObjectType::Associative(object)) = opened.objects.get(&association) else {
            panic!("no association");
        };
        assert_eq!(object.owner, owner);
        assert_eq!(object.data, AssociativeData::DimensionAssociation(known));
        let Some(EntityType::Dimension(dimension)) = opened.get_entity(dimension) else {
            panic!("no dimension");
        };
        assert_eq!(dimension.base().actual_measurement, 100.0);
    }
}

/// A CAD file may name a layer in other letters than the layer has itself.
#[test]
fn an_entity_finds_its_layer_whatever_the_case_of_its_letters() {
    let mut document = Document::new();
    let mut layer = Layer::new("Survey_Ä");
    layer.handle = document.allocate_handle();
    layer.line_weight = LineWeight::Value(70);
    let handle = layer.handle;
    document.layers.add(layer).unwrap();
    let mut drawn = line(1.0);
    drawn.common_mut().layer = "Survey_ä".into();
    document.add_entity(drawn).unwrap();

    let opened = open(&save(&open(&save(&document))));

    let layers: Vec<_> = (opened.layers.iter())
        .filter(|layer| layer.name.starts_with("Survey"))
        .collect();
    assert_eq!(layers.len(), 1);
    assert_eq!(layers[0].handle, handle);
    assert_eq!(layers[0].line_weight, LineWeight::Value(70));
}

/// A CAD program asks for the attributes of a block that says it has them.
#[test]
fn a_block_says_that_it_has_attributes() {
    let mut document = Document::new();
    let mut record = BlockRecord::new("Tag");
    record.handle = document.allocate_handle();
    let mut definition = AttributeDefinition::new("NR".into(), "Number".into(), "1".into());
    definition.common.owner_handle = record.handle;
    document.block_records.add(record).unwrap();
    let definition = EntityType::AttributeDefinition(definition);
    document.add_entity(definition).unwrap();

    let opened = open(&save(&document));

    assert!(
        opened
            .block_records
            .get("Tag")
            .unwrap()
            .flags
            .has_attributes
    );
}

#[test]
fn a_field_in_a_text_stays_a_field() {
    let mut document = Document::new();
    let text = MText::with_value("", Vector3::ZERO);
    let text = document
        .add_entity(EntityType::MText(Box::new(text)))
        .unwrap();
    let author = NewField::new("\\AcVar Author", "Someone");
    let template = "Drawn by %<\\_FldIdx 0>%";
    let field = (document.set_text_field(text, template, vec![author])).unwrap();
    let field_list = |document: &Document| {
        let mut fields = document.objects.values().filter_map(|object| match object {
            ObjectType::FieldList(list) => Some(list.fields.clone()),
            _ => None,
        });
        fields.next().map(BTreeSet::from_iter)
    };

    let opened = open(&save(&open(&save(&document))));

    assert_eq!(opened.objects.get(&field), document.objects.get(&field));
    assert_eq!(field_list(&opened), field_list(&document));
    let (dwg, _) = Dwg.write(&opened).unwrap();
    let (dwg, _) = Dwg.read(&dwg).unwrap();
    assert!(matches!(
        dwg.objects.get(&field),
        Some(ObjectType::Field(_))
    ));
}

/// The drawing commands a program saves when it has none to save.
const EMPTY_PICTURE: [u8; 8] = [8, 0, 0, 0, 0, 0, 0, 0];

fn picture() -> Vec<u8> {
    let line = vec![Vector3::ZERO, Vector3::UNIT_X];
    let command = CheckedProxyGraphicRecord::Command(ProxyGraphicCommand::Polyline(line));
    let picture = CheckedProxyGraphics {
        records: vec![command],
    };
    picture.encode_checked().unwrap()
}

#[test]
fn drawing_commands_come_back_and_only_real_ones_make_a_record() {
    let mut document = Document::new();
    let mut block = BlockRecord::new("PUT");
    block.handle = document.allocate_handle();
    document.block_records.add(block).unwrap();
    let mut insert = Insert::new("PUT", Vector3::ZERO);
    let mut attribute = AttributeEntity::simple("NR", "P-12");
    attribute.common.handle = document.allocate_handle();
    attribute.common.graphic_data = Some(picture());
    insert.attributes.push(attribute);
    let mut kinds = [
        line(0.0),
        EntityType::Circle(Circle::new()),
        EntityType::Insert(insert),
        line(1.0),
    ];
    for entity in &mut kinds[..3] {
        entity.common_mut().graphic_data = Some(EMPTY_PICTURE.to_vec());
    }
    kinds[3].common_mut().graphic_data = Some(picture());
    let handles = kinds.map(|entity| document.add_entity(entity).unwrap());

    let exported = Ifccad.export_ifccad(&document).unwrap();
    let opened = open(&save(&open(&save(&document))));

    let records: Vec<_> = (exported.cad_records.iter())
        .map(|record| record.handle)
        .collect();
    assert_eq!(records, [handles[3]]);
    for handle in handles {
        let (before, after) = (document.get_entity(handle), opened.get_entity(handle));
        let (before, after) = (before.unwrap(), after.unwrap());
        assert_eq!(after.common().graphic_data, before.common().graphic_data);
        if let EntityType::Insert(insert) = after {
            let found = &insert.attributes[0].common.graphic_data;
            assert_eq!(*found, Some(picture()));
        }
    }
}

/// A face, or one that IFCCAD has no kind for: with drawing commands of its own.
fn face(document: &mut Document, hidden_edges: u8, is_native: bool) -> Handle {
    let corner = |x, y| Vector3::new(x, y, 0.0);
    let mut face = Face3D::new(
        corner(0.0, 0.0),
        corner(4.0, 0.0),
        corner(4.0, 4.0),
        corner(0.0, 4.0),
    )
    .with_invisible_edges(InvisibleEdgeFlags::from_bits(hidden_edges));
    face.common.graphic_data = (!is_native).then(picture);
    document.add_entity(EntityType::Face3D(face)).unwrap()
}

#[test]
fn a_hatch_keeps_the_object_it_was_drawn_from() {
    for is_native in [true, false] {
        let mut document = Document::new();
        let face = face(&mut document, 0b0101, is_native);
        let corners = [(0.0, 0.0), (4.0, 0.0), (4.0, 4.0), (0.0, 4.0)];
        let corners = corners.map(|(x, y)| Vector2::new(x, y));
        let mut path = BoundaryPath::external();
        path.add_edge(BoundaryEdge::Polyline(PolylineEdge::new(
            corners.to_vec(),
            true,
        )));
        path.boundary_handles = vec![face];
        let mut hatch = Hatch::new();
        hatch.is_associative = true;
        hatch.paths = vec![path];
        let hatch = document
            .add_entity(EntityType::Hatch(Box::new(hatch)))
            .unwrap();

        let opened = open(&save(&open(&save(&document))));

        let Some(EntityType::Hatch(found)) = opened.get_entity(hatch) else {
            panic!("the hatch")
        };
        assert!(found.is_associative);
        assert_eq!(found.paths[0].boundary_handles, [face]);
    }
}

#[test]
fn a_leader_at_something_that_is_no_annotation_does_not_stop_the_save() {
    let mut document = Document::new();
    let line = document.add_entity(line(0.0)).unwrap();
    let [native, record] = [true, false].map(|native| face(&mut document, 0, native));
    let mut placed = vec![line, native, record];
    let mut leaders = Vec::new();
    for target in placed.clone() {
        let mut leader = Leader::from_vertices(vec![Vector3::ZERO, Vector3::new(3.0, 3.0, 0.0)]);
        leader.annotation_handle = target;
        let leader = document.add_entity(EntityType::Leader(leader)).unwrap();
        leaders.push((leader, target));
        placed.push(leader);
    }

    let opened = open(&save(&open(&save(&document))));

    let order: Vec<_> = (opened.model_space_entities())
        .map(|entity| entity.common().handle)
        .collect();
    assert_eq!(order, placed);
    for (leader, target) in leaders {
        let Some(EntityType::Leader(found)) = opened.get_entity(leader) else {
            panic!("the leader")
        };
        assert_eq!(found.annotation_handle, target);
    }
}

fn natives(drawing: &mut IfccadDocument) -> impl Iterator<Item = &mut IfccadEntityKind> {
    (drawing.model.entities.iter_mut()).filter_map(|entity| match entity {
        IfccadEntity::Native(entity) => Some(&mut entity.kind),
        _ => None,
    })
}

#[test]
fn a_text_keeps_the_values_that_follow_from_it_until_it_is_edited() {
    let mut document = Document::new();
    let begin = Vector3::new(3.25, 4.5, 0.0);
    let mut text = Text::with_value("Centred", begin).with_height(2.5);
    text.horizontal_alignment = TextHorizontalAlignment::Center;
    text.alignment_point = Some(Vector3::new(10.0, 4.5, 0.0));
    let text = document.add_entity(EntityType::Text(text)).unwrap();
    let mut paragraph = MText::with_value("Paragraph", Vector3::ZERO);
    (paragraph.extents_width, paragraph.extents_height) = (21.5, 3.125);
    let paragraph = (document.add_entity(EntityType::MText(Box::new(paragraph)))).unwrap();
    let mut dimension = DimensionAligned::new(Vector3::ZERO, Vector3::new(10.0, 0.0, 0.0));
    let middle = Vector3::new(5.0, 1.5, 0.0);
    dimension.base.text_middle_point = middle;
    dimension.base.text = "<>".into();
    let dimension = EntityType::Dimension(Box::new(Dimension::Aligned(dimension)));
    let dimension = document.add_entity(dimension).unwrap();
    let values = |document: &Document| {
        let EntityType::Text(text) = document.get_entity(text).unwrap() else {
            panic!("a text");
        };
        let EntityType::MText(paragraph) = document.get_entity(paragraph).unwrap() else {
            panic!("a paragraph");
        };
        let EntityType::Dimension(dimension) = document.get_entity(dimension).unwrap() else {
            panic!("a dimension");
        };
        let size = [paragraph.extents_width, paragraph.extents_height];
        let middle = dimension.base().text_middle_point;
        let label = dimension.base().text.clone();
        (text.insertion_point, size, middle, label)
    };

    let saved = Ifccad.export_ifccad(&document).unwrap();
    assert!(saved.cad_records.is_empty(), "{:?}", saved.cad_records);
    assert!(saved.remarks.is_empty(), "{:?}", saved.remarks);
    let mut drawing = save(&open(&save(&document)));
    assert_eq!(
        values(&open(&drawing)),
        (begin, [21.5, 3.125], middle, "<>".into())
    );

    for kind in natives(&mut drawing) {
        match kind {
            IfccadEntityKind::Text(text) => text.placement.origin[0] += 100.0,
            IfccadEntityKind::MText(text) => text.height *= 2.0,
            IfccadEntityKind::Dimension(value) => value.placement.origin[0] += 100.0,
            _ => {}
        }
    }
    let edited = values(&open(&drawing));
    assert_eq!(edited.0, Vector3::new(110.0, 4.5, 0.0));
    assert_eq!(edited.1, [0.0; 2]);
    assert_ne!((edited.2, edited.3), (middle, "<>".into()));
}

#[test]
fn a_text_comes_back_with_the_codes_it_was_typed_with() {
    let mut document = Document::new();
    let markup = [
        "\\A1;distance 6.4 mm",
        "{\\A1;in braces}",
        "\\PHeader\\P\\PValue:\t\\S1/2;\\P",
        "\\C1;red \\H0.7x;small\\H1.4286x; 90%%d \\U+00D8 ^J end",
        "\\fArial|b1|i0|c0|p34;Bold \\Lunder\\l and\\~more",
        "\\pi-2,l2,t4;1.\ttab\\Pno column \\N to break",
    ];
    for text in markup {
        let paragraph = MText::with_value(text, Vector3::ZERO);
        (document.add_entity(EntityType::MText(Box::new(paragraph)))).unwrap();
        let leader = MultiLeader::with_text(text, Vector3::ZERO, vec![Vector3::ZERO]);
        (document.add_entity(EntityType::MultiLeader(Box::new(leader)))).unwrap();
    }
    for text in ["45%%d %%c160 %%p2", "%%uunder%%u %%UOnce more", "\\A1;"] {
        let line = Text::with_value(text, Vector3::ZERO);
        document.add_entity(EntityType::Text(line)).unwrap();
        let definition = AttributeDefinition::new("TAG".into(), "?".into(), text.into());
        (document.add_entity(EntityType::AttributeDefinition(definition))).unwrap();
    }
    let mut several = AttributeDefinition::new("LINES".into(), "?".into(), markup[0].into());
    several.is_multiline = true;
    several.mtext_flag = MTextFlag::MultiLine;
    several.embedded_mtext = Some(Box::new(MText::with_value(markup[0], Vector3::ZERO)));
    (document.add_entity(EntityType::AttributeDefinition(several))).unwrap();
    let typed = |document: &Document| -> Vec<String> {
        let texts = document.entities().flat_map(|entity| match entity {
            EntityType::Text(text) => vec![text.value.clone()],
            EntityType::MText(text) => vec![text.value.clone()],
            EntityType::MultiLeader(leader) => vec![leader.context.text_string.clone()],
            EntityType::AttributeDefinition(definition) => {
                let several = definition.embedded_mtext.as_ref();
                let several = several.map(|text| text.value.clone());
                Vec::from_iter(
                    [definition.default_value.clone()]
                        .into_iter()
                        .chain(several),
                )
            }
            _ => vec![],
        });
        texts.collect()
    };

    let mut drawing = save(&open(&save(&open(&save(&document)))));
    assert_eq!(typed(&open(&drawing)), typed(&document));

    let red = "\\C1;red";
    let mut document = Document::new();
    let paragraph = MText::with_value(red, Vector3::ZERO);
    (document.add_entity(EntityType::MText(Box::new(paragraph)))).unwrap();
    drawing = save(&document);
    for kind in natives(&mut drawing) {
        let IfccadEntityKind::MText(text) = kind else {
            continue;
        };
        for inline in &mut text.content[0].inlines {
            if let MTextInline::Run {
                character_format, ..
            } = inline
            {
                character_format.color = None;
            }
        }
    }
    assert_eq!(typed(&open(&drawing)), ["red"]);
}

#[test]
fn styles_materials_and_suns_come_back_as_the_drawing_had_them() {
    let mut document = open(&save(&Document::new()));
    let sun = Sun {
        color: Color::from_rgb(250, 240, 201),
        intensity: 0.75,
        ..Sun::default()
    };
    let handle = document.allocate_handle();
    let mut sun = ClassObject::new(ClassObjectData::Sun(sun));
    (sun.handle, sun.owner) = (handle, document.header.named_objects_dict_handle);
    (document.objects).insert(handle, ObjectType::ClassObject(sun));
    (document.named_objects_dictionary_mut().unwrap()).insert("MY_SUN", handle);
    let mut kept = vec![handle];
    for (handle, object) in &mut document.objects {
        match object {
            ObjectType::TableStyle(style) => {
                style.data_row_style.fill_enabled = true;
                style.data_row_style.fill_color = Color::None;
            }
            ObjectType::MultiLeaderStyle(style) => style.line_type_handle = None,
            ObjectType::Material(material) => material.diffuse_map.projection = 1,
            _ => continue,
        }
        kept.push(*handle);
    }
    // IFCCAD refuses a style with text of no height.
    let refused = (document.objects.values()).find_map(|object| match object {
        ObjectType::TableStyle(style) => Some(style.clone()),
        _ => None,
    });
    let mut refused = refused.unwrap();
    refused.handle = document.allocate_handle();
    refused.name = "NO HEIGHT".to_owned();
    refused.data_row_style.text_height = 0.0;
    let styles = document.ensure_subdictionary("ACAD_TABLESTYLE");
    if let Some(ObjectType::Dictionary(styles)) = document.objects.get_mut(&styles) {
        styles.insert(&refused.name, refused.handle);
    }
    kept.push(refused.handle);
    (document.objects).insert(refused.handle, ObjectType::TableStyle(refused));
    let style = document.dim_styles.iter_mut().next().unwrap();
    (style.dimmzf, style.dimaltmzf, style.dimtfillclr) = (12.0, 1.5, 256);
    let settings = |document: &Document| {
        let style = document.dim_styles.iter().next().unwrap();
        (style.dimmzf, style.dimaltmzf, style.dimtfillclr)
    };

    let layer = document.layers.get("0").unwrap().handle;
    let empty = document.ensure_extension_dictionary(layer);

    let mut drawing = save(&open(&save(&document)));
    let declared = |schema: &serde_json::Value| schema["value"]["dataType"].is_string();
    assert!(drawing.ifcx.schemas.values().all(declared));
    let opened = open(&drawing);
    assert_eq!(opened.extension_dictionary_handle(layer), Some(empty));
    for handle in &kept {
        assert_eq!(opened.objects.get(handle), document.objects.get(handle));
    }
    assert_eq!(settings(&opened), (12.0, 1.5, 256));

    let style = drawing.multi_leader_styles.first_mut().unwrap();
    style.landing_gap *= 3.0;
    let gap = style.landing_gap;
    let opened = open(&drawing);
    let mut styles = opened.objects.values().filter_map(|object| match object {
        ObjectType::MultiLeaderStyle(style) => Some(style.landing_gap),
        _ => None,
    });
    assert_eq!(styles.next(), Some(gap));
}

#[test]
fn styles_of_shape_files_have_no_name_and_all_stay() {
    let mut document = Document::new();
    let mut files = BTreeMap::new();
    for file in ["nlcs.shx", "verplaatsenvan.shx"] {
        let mut style = TextStyle::new("");
        style.handle = document.allocate_handle();
        (style.font_file, style.is_shape_file) = (file.into(), true);
        style.last_height = 0.1;
        files.insert(style.handle, file.to_owned());
        document.text_styles.add_allow_duplicate(style);
    }
    let mut legend = TextStyle::new("Legend");
    legend.handle = document.allocate_handle();
    let legend_style = legend.handle;
    document.text_styles.add_or_replace(legend);
    let table = document
        .objects
        .values_mut()
        .find_map(|object| match object {
            ObjectType::TableStyle(style) => Some(style),
            _ => None,
        });
    let table = table.unwrap();
    table.data_row_style.text_style_name = "Legend".into();
    table.data_row_style.text_style_handle = Some(legend_style);
    table.modern_style = Some(NamedTableCellStyle {
        name: "Table".into(),
        ..Default::default()
    });
    table.modern_unknown_byte = 1;
    let table = table.handle;

    let opened = open(&save(&open(&save(&document))));
    let styles = opened
        .text_styles
        .iter()
        .filter(|style| style.is_shape_file);
    let styles = styles.map(|style| (style.handle, style.font_file.clone()));
    assert_eq!(styles.collect::<BTreeMap<_, _>>(), files);
    let Some(ObjectType::TableStyle(table)) = opened.objects.get(&table) else {
        panic!("a table style");
    };
    assert_eq!(table.modern_unknown_byte, 1);
    assert_eq!(table.data_row_style.text_style_handle, Some(legend_style));
}

#[test]
fn a_text_with_the_word_info_is_no_number_that_is_missing() {
    let mut document = Document::new();
    let mut text = Text::with_value("Zie: info, NaN en (area, information)", Vector3::ZERO);
    text.height = 0.0;
    document.add_entity(EntityType::Text(text)).unwrap();
    let saved = Ifccad.export_ifccad(&document).unwrap();
    assert_eq!(saved.cad_records.len(), 1);
    assert!(saved.losses.is_empty(), "{:?}", saved.losses);

    let mut point = Text::with_value("A number", Vector3::new(f64::NAN, 0.0, 0.0));
    point.height = 0.0;
    document.add_entity(EntityType::Text(point)).unwrap();
    let saved = Ifccad.export_ifccad(&document).unwrap();
    assert_eq!(saved.losses.len(), 1, "{:?}", saved.losses);
}

/// A file saved on 24 December 2026. When this fails, the values in the files
/// people have by now are no longer found: change what is read, not the file.
#[test]
fn a_file_saved_before_still_gives_its_stored_values() {
    let bytes = include_bytes!("fixtures/stored-values.ifcx").as_slice();
    let drawing = load_ifccad_bytes(bytes, Default::default()).unwrap();
    let opened = open(&drawing.into_document());
    let (mut points, mut sizes, mut middles, mut labels) = (vec![], vec![], vec![], vec![]);
    for entity in opened.entities() {
        match entity {
            EntityType::Text(text) => points.push(text.insertion_point.x),
            EntityType::MText(text) => sizes.push([text.extents_width, text.extents_height]),
            EntityType::Dimension(dimension) => {
                middles.push(dimension.base().text_middle_point.x);
                labels.push(dimension.base().text.as_str());
            }
            EntityType::Spline(spline) => {
                assert_eq!((spline.knot_parameterization, spline.dwg_flags1), (15, 9));
            }
            EntityType::AttributeDefinition(definition) => {
                assert_eq!(definition.alignment_point, Vector3::new(2.0, 51.0, 0.0));
            }
            _ => panic!("another entity"),
        }
    }
    assert_eq!(points, [3.25, 4.25, 5.25, 6.25]);
    assert_eq!(sizes, [[38.75, 11.5], [65.0, 9.0]]);
    assert_eq!(middles, [5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0]);
    let label = ["<>", "ca. <> m"];
    assert!(labels.iter().eq(label.iter().cycle().take(7)), "{labels:?}");
    for object in opened.objects.values() {
        match object {
            ObjectType::MultiLeaderStyle(style) => assert_eq!(style.line_type_handle, None),
            ObjectType::TableStyle(style) => {
                assert!(style.data_row_style.fill_enabled);
                assert_eq!(style.data_row_style.fill_color, Color::None);
            }
            _ => {}
        }
    }
}

/// A 2D polyline, a fitted one that IFCCAD has no form for, a 3D polyline, two
/// meshes and an insert with an attribute, as a DWG file holds them. Each has
/// data, a watcher and a dictionary on its second point and on its end.
fn with_data_on_points() -> Document {
    use opencaddocument::entities::{
        PolyfaceFace, PolyfaceMesh, PolyfaceVertex, PolygonMeshEntity, PolygonMeshVertex,
        Polyline2D, SubentityData, Vertex2D,
    };
    let mut document = Document::new();
    document.app_ids.add(AppId::new("SURVEY")).unwrap();
    let root = document.ensure_named_objects_dictionary();
    let watcher = add_record(&mut document, root, "WATCHER", "clay");
    let mut attach = |name: &str| {
        let mut entries = Dictionary::new();
        entries.handle = document.allocate_handle();
        let dictionary = entries.handle;
        (document.objects).insert(dictionary, ObjectType::Dictionary(entries));
        add_record(&mut document, dictionary, "NOTE", name);
        let mut attached = SubentityData {
            reactors: vec![watcher],
            xdictionary_handle: Some(dictionary),
            ..Default::default()
        };
        attached.extended_data.add_record(data("SURVEY"));
        attached
    };
    let corners =
        [(0.0, 0.0), (4.0, 0.0), (4.0, 3.0), (0.0, 3.0)].map(|(x, y)| Vector3::new(x, y, 0.0));

    let mut flat = Polyline2D::new();
    flat.vertices = corners.map(Vertex2D::new).to_vec();
    flat.vertices[1].subentity = Some(Box::new(attach("corner of a flat line")));
    flat.vertices[2].line_weight = LineWeight::Value(50);
    flat.seqend_data = Some(Box::new(attach("end of a flat line")));
    let mut fitted = Polyline2D::new();
    fitted.flags = PolylineFlags::CURVE_FIT;
    fitted.vertices = corners.map(Vertex2D::new).to_vec();
    fitted.vertices[1].subentity = Some(Box::new(attach("corner of a fitted line")));
    let mut spatial = Polyline3D::from_points(corners.to_vec());
    spatial.vertices[1].subentity = Some(Box::new(attach("corner of a spatial line")));
    spatial.seqend_data = Some(Box::new(attach("end of a spatial line")));
    let mut net = PolygonMeshEntity::new();
    (net.m_vertex_count, net.n_vertex_count) = (2, 2);
    net.vertices = corners.map(PolygonMeshVertex::at).to_vec();
    let mut faces = PolyfaceMesh::from_data(
        corners.map(PolyfaceVertex::new).to_vec(),
        vec![PolyfaceFace::quad(1, 2, 3, 4)],
    );
    for (common, name) in [
        (&mut net.vertices[1].common, "corner of a net"),
        (&mut faces.vertices[1].common, "corner of a mesh"),
        (&mut faces.faces[0].common, "face of a mesh"),
    ] {
        let attached = attach(name);
        common.extended_data = attached.extended_data;
        common.reactors = attached.reactors;
        common.xdictionary_handle = attached.xdictionary_handle;
    }
    net.seqend_data = Some(Box::new(attach("end of a net")));
    faces.seqend_data = Some(Box::new(attach("end of a mesh")));
    let mut insert = Insert::new("MARK", Vector3::ZERO);
    let label = AttributeEntity::new("LABEL".into(), "A1".into());
    insert.attributes.push(label);
    insert.seqend_data = Some(Box::new(attach("end of an insert")));

    document
        .block_records
        .add(BlockRecord::new("MARK"))
        .unwrap();
    for entity in [
        EntityType::Polyline2D(flat),
        EntityType::Polyline2D(fitted),
        EntityType::Polyline3D(spatial),
        EntityType::PolygonMesh(net),
        EntityType::PolyfaceMesh(faces),
        EntityType::Insert(insert),
    ] {
        document.add_entity(entity).unwrap();
    }
    document
}

/// What is attached to each part of each entity: the handle of the part, the
/// application data, the watchers and the note in its dictionary.
fn data_on_points(document: &Document) -> Vec<(Handle, String)> {
    let mut all = Vec::new();
    let mut add = |handle: Handle, data: &ExtendedData, reactors: &[Handle], dictionary| {
        let Some(dictionary) = dictionary else {
            return;
        };
        let note = &document.objects[&entries(document, dictionary).get("NOTE").unwrap()];
        let ObjectType::XRecord(note) = note else {
            panic!("the note is a record");
        };
        let said = format!("{:?} {reactors:?} {:?}", data.records(), note.entries);
        all.push((handle, said));
    };
    for entity in document.entities() {
        let mut commons = Vec::new();
        let mut parts = Vec::new();
        let (end, attached) = match entity {
            EntityType::Polyline2D(line) => {
                parts.extend(line.vertices.iter().map(|v| (v.handle, &v.subentity)));
                (line.seqend_handle, &line.seqend_data)
            }
            EntityType::Polyline3D(line) => {
                parts.extend(line.vertices.iter().map(|v| (v.handle, &v.subentity)));
                (line.seqend_handle, &line.seqend_data)
            }
            EntityType::PolygonMesh(mesh) => {
                commons.extend(mesh.vertices.iter().map(|v| &v.common));
                (mesh.seqend_handle, &mesh.seqend_data)
            }
            EntityType::PolyfaceMesh(mesh) => {
                commons.extend(mesh.vertices.iter().map(|v| &v.common));
                commons.extend(mesh.faces.iter().map(|f| &f.common));
                (mesh.seqend_handle, &mesh.seqend_data)
            }
            EntityType::Insert(insert) => (insert.seqend_handle, &insert.seqend_data),
            _ => continue,
        };
        parts.push((end.unwrap_or_default(), attached));
        for (handle, data) in parts {
            if let Some(data) = data {
                add(
                    handle,
                    &data.extended_data,
                    &data.reactors,
                    data.xdictionary_handle,
                );
            }
        }
        for common in commons {
            add(
                common.handle,
                &common.extended_data,
                &common.reactors,
                common.xdictionary_handle,
            );
        }
    }
    all.sort();
    all
}

#[test]
fn data_on_the_points_and_ends_of_lines_meshes_and_inserts_comes_back() {
    let dwg = |document: &Document| Dwg.read(&Dwg.write(document).unwrap().0).unwrap().0;
    let made = with_data_on_points();
    assert_eq!(data_on_points(&open(&save(&made))).len(), 11);

    let document = dwg(&made);
    let attached = data_on_points(&document);
    assert_eq!(attached.len(), 11);
    let once = open(&save(&document));
    assert_eq!(data_on_points(&once), attached);
    let weights = |document: &Document| -> Vec<LineWeight> {
        let lines = document.entities().filter_map(|entity| match entity {
            EntityType::Polyline2D(line) => Some(line.vertices.iter().map(|v| v.line_weight)),
            _ => None,
        });
        lines.flatten().collect()
    };
    assert!(weights(&document).contains(&LineWeight::Value(50)));
    assert_eq!(weights(&once), weights(&document));
    let twice = dwg(&open(&save(&dwg(&once))));
    assert_eq!(data_on_points(&twice), attached);
}

#[test]
fn application_names_and_dimension_styles_keep_what_their_tables_say() {
    let mut document = Document::new();
    let mut block = BlockRecord::new("NEIGHBOUR");
    block.flags.is_xref = true;
    block.xref_path = "neighbour.dwg".into();
    block.handle = document.allocate_handle();
    let reference = block.handle;
    document.block_records.add(block).unwrap();
    let mut application = AppId::new("NEIGHBOUR|SURVEY");
    application.handle = document.allocate_handle();
    application.xref_dependent = true;
    application.xref_resolved = true;
    application.xref_block_record_handle = reference;
    document.app_ids.add(application.clone()).unwrap();
    let style = document.dim_styles.iter().next().unwrap().handle;
    document.header.dimstyle_control_pointers = vec![style, style];

    let opened = open(&save(&document));

    assert_eq!(opened.app_ids.get("NEIGHBOUR|SURVEY"), Some(&application));
    assert_eq!(opened.header.dimstyle_control_pointers, [style, style]);
}

#[cfg(any(feature = "aec", feature = "toolsets"))]
#[test]
fn property_sets_come_back_with_their_definition() {
    use opencaddocument::classes::aec::property_set::{
        add_property_set_definition, attach_property_sets, property_set_definitions, property_sets,
        NewProperty, PropertyKind, PropertyValue,
    };
    let mut document = Document::new();
    let pipe = document.add_entity(line(1.0)).unwrap();
    let property = NewProperty {
        name: "Material".into(),
        description: String::new(),
        kind: PropertyKind::Text,
        default: PropertyValue::Text("PVC".into()),
    };
    let definition =
        add_property_set_definition(&mut document, "Pipes", "", &["AcDbLine"], &[property])
            .unwrap();
    let concrete = vec![(0, PropertyValue::Text("beton é".into()))];
    attach_property_sets(&mut document, definition, &[(pipe, concrete)]).unwrap();
    let document = Dwg.read(&Dwg.write(&document).unwrap().0).unwrap().0;
    assert_eq!(property_sets(&document, pipe).len(), 1);

    let opened = open(&save(&document));

    assert_eq!(toolset_records(&opened), toolset_records(&document));
    let read = Dwg.read(&Dwg.write(&opened).unwrap().0).unwrap().0;
    assert_eq!(
        property_set_definitions(&read),
        property_set_definitions(&document)
    );
    assert_eq!(property_sets(&read, pipe), property_sets(&document, pipe));
}

/// The objects of a drawing the library has got fields for, one of each kind
/// with every field set.
#[test]
fn objects_of_lisp_solid_history_and_surfaces_keep_every_field() {
    use opencaddocument::objects::*;
    let mut document = Document::new();
    let root = document.ensure_named_objects_dictionary();
    let layer = document.layers.iter().next().unwrap().handle;
    let class = |value| ObjectType::ClassObject(ClassObject::new(value));
    let associative = |name: &str, class: &str, data| {
        let mut object = AssociativeObject::new(name, class);
        object.data = data;
        ObjectType::Associative(object)
    };
    let step = |operation: SolidHistoryOperation| {
        let (name, class) = operation.class_names().unwrap();
        let mut object = DynamicBlockObject::new(name, class);
        object.data = DynamicBlockData::SolidHistoryNode(operation);
        ObjectType::DynamicBlock(object)
    };
    let objects = [
        class(ClassObjectData::VisualLispData(VisualLispData {
            flags: -64512,
            values: vec![VisualLispValue::Real(2.5), VisualLispValue::Object(layer)],
            text: "((&VLO-R . 0) (&VLO-E . 1))".into(),
        })),
        associative(
            "ACDBASSOCPERSSUBENTMANAGER",
            "AcDbAssocPersSubentManager",
            AssociativeData::PersSubentManager(AssocPersSubentManager {
                class_version: 2,
                markers: [3, 0, 2],
                last_id: 5,
                steps: vec![AssocPersSubentStep {
                    kind: 8,
                    status: 1,
                    ids: vec![4, 5],
                    integers: vec![7],
                    reals: vec![0.25, 0.75],
                }],
                values: vec![1, 2],
                final_flag: true,
            }),
        ),
        associative(
            "ACDBASSOCTRIMMINGPATHACTIONPARAM",
            "AcDbAssocTrimmingPathActionParam",
            AssociativeData::TrimmingPathActionParam(AssocTrimmingPathActionParam {
                class_version: 1,
                direction: Vector3::new(0.0, 0.6, 0.8),
                option: 2,
                ..Default::default()
            }),
        ),
        associative(
            "ACDBASSOCTRIMMINGBODYACTIONPARAM",
            "AcDbAssocTrimmingBodyActionParam",
            AssociativeData::TrimmingBodyActionParam(Box::new(AssocTrimmingBodyActionParam {
                face_class_version: 1,
                index: 7,
                class_version: 1,
                option: 3,
                ..Default::default()
            })),
        ),
        step(SolidHistoryOperation::SubentColor(Box::new(
            SolidHistorySubentColor {
                operation_major: 33,
                operation_minor: 29,
                ordinal: 1,
                operand: 2,
                enabled: true,
                color: Color::Rgb {
                    r: 10,
                    g: 20,
                    b: 30,
                },
                ..Default::default()
            },
        ))),
        step(SolidHistoryOperation::SubentMaterial(Box::new(
            SolidHistorySubentMaterial {
                operation_major: 33,
                operation_minor: 29,
                ordinal: 1,
                operand: 2,
                material: layer,
                ..Default::default()
            },
        ))),
    ];
    let mut names = Vec::new();
    for (index, mut object) in objects.into_iter().enumerate() {
        let handle = document.allocate_handle();
        match &mut object {
            ObjectType::ClassObject(object) => object.handle = handle,
            ObjectType::Associative(object) => object.handle = handle,
            ObjectType::DynamicBlock(object) => object.handle = handle,
            _ => unreachable!(),
        }
        document.objects.insert(handle, object);
        let name = format!("KIND{index}");
        let Some(ObjectType::Dictionary(entries)) = document.objects.get_mut(&root) else {
            panic!("the first dictionary");
        };
        entries.insert(name.clone(), handle);
        names.push(name);
    }
    let document = Dwg.read(&Dwg.write(&document).unwrap().0).unwrap().0;
    let of = |document: &Document, name: &str| {
        let root = document.header.named_objects_dict_handle;
        let mut object = document.objects[&entries(document, root).get(name).unwrap()].clone();
        let owner = match &mut object {
            ObjectType::ClassObject(object) => &mut object.owner,
            ObjectType::DynamicBlock(object) => &mut object.owner,
            ObjectType::Associative(object) => {
                // The file it was read from, and nothing of the object.
                object.source_version = None;
                &mut object.owner
            }
            other => panic!("not {other:?}"),
        };
        (std::mem::take(owner), object)
    };

    let opened = open(&save(&document));

    for name in &names {
        let ((owner, found), (none, made)) = (of(&opened, name), of(&document, name));
        assert_eq!(found, made);
        // One without an owner belongs to the dictionary that names it.
        assert_eq!(none, Handle::NULL);
        assert_eq!(owner, opened.header.named_objects_dict_handle);
    }
}

#[test]
fn a_helix_keeps_the_points_it_was_fitted_through() {
    let mut document = Document::new();
    let turn = [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)];
    let points = |lift: f64| {
        let steps = turn.iter().zip([0.0, 1.0, 2.0, 3.0]);
        steps
            .map(|((x, y), step)| Vector3::new(*x, *y, step * lift))
            .collect()
    };
    let mut helix = Helix::new();
    helix.spline.degree = 3;
    helix.spline.control_points = points(0.3);
    helix.spline.knots = vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0];
    helix.spline.fit_points = points(1.0 / 3.0);
    helix.spline.knot_parameterization = 1;
    // Made by its fit points, with a parametrisation of its own.
    helix.spline.dwg_flags1 = 1 | 8;
    let handle = document
        .add_entity(EntityType::Helix(Box::new(helix)))
        .unwrap();
    let spline = |document: &Document| match document.get_entity(handle) {
        Some(EntityType::Helix(helix)) => helix.spline.clone(),
        other => panic!("a helix, not {other:?}"),
    };

    let opened = open(&save(&open(&save(&document))));

    let (found, made) = (spline(&opened), spline(&document));
    assert_eq!(found.fit_points, made.fit_points);
    assert_eq!(found.control_points, made.control_points);
    assert_eq!(found.knot_parameterization, 1);
}
