#![cfg(feature = "ifccad")]
use opencaddocument::entities::{AttributeDefinition, Line};
use opencaddocument::fields::NewField;
use opencaddocument::ifccad::{self, IfccadAttributeFieldCodePart as Part, IfccadEntityKind};
use opencaddocument::objects::ObjectType;
use opencaddocument::{Document, EntityType, Handle, Ifccad, Vector3};

fn field_drawing(object: bool) -> (Document, Handle, Handle) {
    let mut d = Document::new();
    let host = d
        .add_entity(EntityType::AttributeDefinition(AttributeDefinition::new(
            "TITLE".into(),
            "Title".into(),
            "old".into(),
        )))
        .unwrap();
    let line = d
        .add_entity(EntityType::Line(Line::from_points(
            Vector3::ZERO,
            Vector3::new(12.5, 0., 0.),
        )))
        .unwrap();
    let mut field = if object {
        NewField::new(
            "\\AcObjProp Object(%<\\_ObjIdx 0>%).Length \\f \"%lu2%pr2\"",
            "12.50",
        )
    } else {
        NewField::new("\\AcVar Filename \\f \"%fn6\"", "doors.dwg")
    };
    if object {
        field.objects = vec![line];
    }
    d.set_text_field(host, "Value: %<\\_FldIdx 0>%", vec![field])
        .unwrap();
    (d, host, line)
}

#[test]
fn selected_fields_reopen_durably_and_rebind_object_targets() {
    for object in [false, true] {
        let (d, host, line) = field_drawing(object);
        let native = Ifccad.export_ifccad(&d).unwrap();
        let host_id = native.entity_ids[&host];
        let line_id = native.entity_ids[&line];
        let definition = native
            .drawing
            .model
            .entities
            .iter()
            .filter_map(|e| e.as_native())
            .find(|e| e.id == host_id)
            .unwrap();
        let IfccadEntityKind::AttributeDefinition(a) = &definition.kind else {
            panic!()
        };
        let fields = a.fields.clone().expect("stored field graph");
        assert_eq!(fields.records.len(), 2);
        assert!(!fields.records[0].auxiliary_values.is_empty());
        if object {
            assert!(fields.records[1]
                .code
                .iter()
                .any(|p| matches!(p,Part::Object(id) if *id==line_id)));
        }
        drop(d);
        let bytes = ifccad::encode_ifccad_cbor_document(&native.drawing).unwrap();
        let reopened = ifccad::load_ifccad_cbor_bytes(bytes.bytes(), Default::default()).unwrap();
        let returned = Ifccad.import_ifccad(reopened.document()).unwrap();
        let h = returned.entity_handles[&host_id];
        let root = returned
            .document
            .objects
            .values()
            .find_map(|o| {
                if let opencaddocument::objects::ObjectType::Dictionary(d) = o {
                    (d.owner == h).then(|| d.get("ACAD_FIELD")).flatten()
                } else {
                    None
                }
            })
            .unwrap();
        let opencaddocument::objects::ObjectType::Dictionary(fd) =
            &returned.document.objects[&root]
        else {
            panic!()
        };
        let root = fd.get("TEXT").unwrap();
        let opencaddocument::objects::ObjectType::Field(f) = &returned.document.objects[&root]
        else {
            panic!()
        };
        assert_eq!(f.child_fields.len(), 1);
        let opencaddocument::objects::ObjectType::Field(child) =
            &returned.document.objects[&f.child_fields[0]]
        else {
            panic!()
        };
        if object {
            assert_eq!(
                child.referenced_objects,
                vec![returned.entity_handles[&line_id]]
            );
        } else {
            assert!(child.referenced_objects.is_empty());
        }
        let again = Ifccad.export_ifccad(&returned.document).unwrap();
        let a = again
            .drawing
            .model
            .entities
            .iter()
            .filter_map(|e| e.as_native())
            .find_map(|e| {
                if let IfccadEntityKind::AttributeDefinition(a) = &e.kind {
                    Some(a)
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(a.fields.as_ref().unwrap(), &fields);
    }
}

fn field_codes(d: &Document) -> Vec<String> {
    let mut codes: Vec<_> = (d.objects.values())
        .filter_map(|object| match object {
            opencaddocument::objects::ObjectType::Field(field) => Some(field.code.clone()),
            _ => None,
        })
        .collect();
    codes.sort();
    codes
}

/// The only record the drawing holds as CAD has it says why, and its fields
/// are still there when the drawing is opened again.
fn assert_kept_as_cad(d: &Document, host: Handle, reason: &str) {
    let out = Ifccad.export_ifccad(d).unwrap();
    let [record] = out.cad_records.as_slice() else {
        panic!("{:?}", out.cad_records);
    };
    assert_eq!((record.handle, &*record.kind), (host, "ATTDEF"));
    let told = record.reason.as_deref().unwrap_or_default();
    assert!(told.contains(reason), "{told}");
    let opened = Ifccad.import_ifccad(&out.drawing).unwrap().document;
    assert!(matches!(
        opened.get_entity(host),
        Some(EntityType::AttributeDefinition(_))
    ));
    assert_eq!(field_codes(&opened), field_codes(d));
}

#[test]
fn unsupported_evaluator_keeps_a_field_backed_attribute_as_cad_has_it() {
    let (mut d, h, _) = field_drawing(false);
    d.set_text_field(
        h,
        "%<\\_FldIdx 0>%",
        vec![NewField::new("\\AcDiesel $(getvar,date)", "cached")],
    )
    .unwrap();
    assert_kept_as_cad(&d, h, "outside selected");
}

#[test]
fn field_objects_and_cached_code_survive_physical_cad() {
    for object in [false, true] {
        let (d, _, _) = field_drawing(object);
        let n = Ifccad.export_ifccad(&d).unwrap();
        let imported = Ifccad.import_ifccad(&n.drawing).unwrap();
        for format in ["dwg", "ascii", "binary"] {
            let bytes = match format {
                "dwg" => opencaddocument::DwgWriter::write_to_vec(&imported.document).unwrap(),
                "binary" => opencaddocument::DxfWriter::new_binary(&imported.document)
                    .write_to_vec()
                    .unwrap(),
                _ => opencaddocument::DxfWriter::new(&imported.document)
                    .write_to_vec()
                    .unwrap(),
            };
            let r = if format == "dwg" {
                opencaddocument::DwgReader::from_stream(std::io::Cursor::new(bytes))
                    .read_with_stats()
                    .unwrap()
            } else {
                opencaddocument::DxfReader::from_reader(std::io::Cursor::new(bytes))
                    .unwrap()
                    .read_with_stats()
                    .unwrap()
            };
            assert_eq!(r.stats.recovered_errors, 0);
            assert_eq!(r.stats.skipped_source_records, 0);
            assert!(r.stats.stream_completed);
            let after = Ifccad.export_ifccad(&r.document).unwrap();
            let a = after
                .drawing
                .model
                .entities
                .iter()
                .filter_map(|e| e.as_native())
                .find_map(|e| {
                    if let IfccadEntityKind::AttributeDefinition(a) = &e.kind {
                        Some(a)
                    } else {
                        None
                    }
                })
                .unwrap();
            let fields = a.fields.as_ref().unwrap();
            assert_eq!(fields.records.len(), 2);
            assert_eq!(
                fields.records[1].cache.display,
                if object { "12.50" } else { "doors.dwg" }
            );
            assert!(fields.records[1].code.iter().any(
                |p| matches!(p,Part::Literal(s) if s.contains(if object{"%lu2%pr2"}else{"%fn6"}))
            ));
            if object {
                let id = fields.records[1]
                    .code
                    .iter()
                    .find_map(|p| {
                        if let Part::Object(id) = p {
                            Some(*id)
                        } else {
                            None
                        }
                    })
                    .unwrap();
                let rebound = Ifccad.import_ifccad(&after.drawing).unwrap();
                assert!(matches!(
                    rebound.document.get_entity(rebound.entity_handles[&id]),
                    Some(EntityType::Line(_))
                ));
            }
            let b = ifccad::encode_ifccad_cbor_document(&after.drawing).unwrap();
            ifccad::load_ifccad_cbor_bytes(b.bytes(), Default::default()).unwrap();
        }
    }
}

#[test]
fn any_object_property_field_is_stored_with_its_target() {
    // A dynamic block lookup reads `lookupString`; the code starts at the bare `\`.
    let (mut d, host, line) = field_drawing(true);
    let mut field = NewField::new(
        "\\AcObjProp Object(%<\\_ObjIdx 0>%).Parameter(12).lookupString",
        "Door A",
    );
    field.objects = vec![line];
    d.set_text_field(host, "%<\\_FldIdx 0>%", vec![field])
        .unwrap();
    let native = Ifccad.export_ifccad(&d).unwrap();
    let returned = Ifccad.import_ifccad(&native.drawing).unwrap();
    let again = Ifccad.export_ifccad(&returned.document).unwrap();
    let fields = |n: &opencaddocument::IfccadExportOutcome| {
        n.drawing
            .model
            .entities
            .iter()
            .filter_map(|e| e.as_native())
            .find_map(|e| match &e.kind {
                IfccadEntityKind::AttributeDefinition(a) => a.fields.clone(),
                _ => None,
            })
            .unwrap()
    };
    let stored = fields(&native);
    assert_eq!(stored.records[1].cache.display, "Door A");
    assert!(stored.records[1]
        .code
        .iter()
        .any(|p| matches!(p, Part::Literal(s) if s.ends_with(".lookupString"))));
    assert_eq!(fields(&again), stored);
}

#[test]
fn refused_evaluator_names_its_property_with_or_without_the_wrapper() {
    for code in ["%<\\AcSm SheetSet.Name>%", "\\AcSm SheetSet.Name"] {
        let (mut d, h, _) = field_drawing(false);
        d.set_text_field(h, "%<\\_FldIdx 0>%", vec![NewField::new(code, "Set")])
            .unwrap();
        assert_kept_as_cad(&d, h, "AcSm (SheetSet.Name)");
    }
}

/// A lookup field whose auxiliary value names a null object exports: the null
/// object has nothing to point at and is kept as an empty value (#48).
#[test]
fn a_null_auxiliary_object_value_exports_as_empty() {
    use opencaddocument::entities::table::{CellValue, CellValueType};
    use opencaddocument::objects::{FieldChildValue, ObjectType};
    let (mut d, host, line) = field_drawing(true);
    let mut field = NewField::new(
        "\\AcObjProp Object(%<\\_ObjIdx 0>%).Parameter(12).lookupString",
        "Door A",
    );
    field.objects = vec![line];
    d.set_text_field(host, "%<\\_FldIdx 0>%", vec![field])
        .unwrap();
    let mut null = CellValue::new();
    null.value_type = CellValueType::Handle;
    null.raw_type_code = 64;
    null.handle_value = Some(Handle::NULL);
    let lookup = d
        .objects
        .values_mut()
        .find_map(|o| match o {
            ObjectType::Field(f) if f.code.ends_with(".lookupString") => Some(f),
            _ => None,
        })
        .expect("the lookup field");
    lookup.child_values.push(FieldChildValue {
        key: "ACFD_FIELD_VALUE".into(),
        value: null,
    });

    let native = Ifccad.export_ifccad(&d).unwrap();
    let returned = Ifccad.import_ifccad(&native.drawing).unwrap();
    let again = Ifccad.export_ifccad(&returned.document).unwrap();
    let fields = |n: &opencaddocument::IfccadExportOutcome| {
        n.drawing
            .model
            .entities
            .iter()
            .filter_map(|e| e.as_native())
            .find_map(|e| match &e.kind {
                IfccadEntityKind::AttributeDefinition(a) => a.fields.clone(),
                _ => None,
            })
            .unwrap()
    };
    let stored = fields(&native);
    let auxiliary = stored.records[1]
        .auxiliary_values
        .iter()
        .find(|a| a.key == "ACFD_FIELD_VALUE")
        .expect("the null auxiliary value");
    assert_eq!(
        auxiliary.cache.value,
        ifccad::IfccadAttributeFieldValue::Empty
    );
    assert_eq!(fields(&again), stored);
}

/// Any drawing variable is kept: the variable's name stays in the code (#45).
#[test]
fn a_ctab_drawing_variable_field_round_trips() {
    let (mut d, h, _) = field_drawing(false);
    d.set_text_field(
        h,
        "%<\\_FldIdx 0>%",
        vec![NewField::new("\\AcVar ctab \\f \"%tc1\"", "Model")],
    )
    .unwrap();
    let native = Ifccad.export_ifccad(&d).unwrap();
    let returned = Ifccad.import_ifccad(&native.drawing).unwrap();
    let again = Ifccad.export_ifccad(&returned.document).unwrap();
    let fields = |n: &opencaddocument::IfccadExportOutcome| {
        n.drawing
            .model
            .entities
            .iter()
            .filter_map(|e| e.as_native())
            .find_map(|e| match &e.kind {
                IfccadEntityKind::AttributeDefinition(a) => a.fields.clone(),
                _ => None,
            })
            .unwrap()
    };
    let stored = fields(&native);
    assert!(stored.records[1]
        .code
        .iter()
        .any(|p| matches!(p, Part::Literal(s) if s.contains("ctab"))));
    assert_eq!(fields(&again), stored);
}

/// A lookup field whose object slot holds a null entry (#48) has no form in
/// IFCCAD. It returns as CAD had it, on the attribute it belongs to.
#[test]
fn a_field_bound_to_a_null_object_returns_as_cad_had_it() {
    let (mut d, host, _) = field_drawing(true);
    let mut field = NewField::new(
        "\\AcObjProp Object(%<\\_ObjIdx 0>%).Parameter(12).lookupString",
        "Door A",
    );
    field.objects = vec![Handle::NULL];
    d.set_text_field(host, "%<\\_FldIdx 0>%", vec![field])
        .unwrap();
    let native = Ifccad.export_ifccad(&d).unwrap();
    assert!(native.losses.is_empty(), "{:?}", native.losses);
    assert!(native
        .drawing
        .model
        .entities
        .iter()
        .filter_map(|e| e.as_native())
        .all(
            |e| !matches!(&e.kind, IfccadEntityKind::AttributeDefinition(a) if a.fields.is_some())
        ));

    let opened = Ifccad.import_ifccad(&native.drawing).unwrap();
    let returned = opened.entity_handles[&native.entity_ids[&host]];
    let field = |d: &Document, host: Handle| {
        let common = d.get_entity(host).unwrap().common();
        let mut at = common.xdictionary_handle.unwrap();
        for name in ["ACAD_FIELD", "TEXT"] {
            let ObjectType::Dictionary(entries) = &d.objects[&at] else {
                panic!("{name} is not in a dictionary");
            };
            at = entries.get(name).unwrap();
        }
        let ObjectType::Field(text) = &d.objects[&at] else {
            panic!("the text of the attribute has no field");
        };
        let ObjectType::Field(lookup) = &d.objects[&text.child_fields[0]] else {
            panic!("the lookup is gone");
        };
        (
            text.code.clone(),
            lookup.evaluator_id.clone(),
            lookup.code.clone(),
            lookup.referenced_objects.clone(),
        )
    };
    assert_eq!(field(&opened.document, returned), field(&d, host));
}
