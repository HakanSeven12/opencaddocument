//! XREF definitions remain external even when the CAD host has resolved bodies.
use super::*;
use ifccad::{
    IfccadExternalSource, IfccadExternalSourceContent, IfccadExternalSourceId, IfccadXref,
    IfccadXrefReferenceType, IfccadXrefTarget,
};

fn native_entities(drawing: &IfccadDocument) -> impl Iterator<Item = &IfccadEntity> {
    drawing
        .model
        .entities
        .iter()
        .chain(drawing.paper_layouts.iter().flat_map(|p| &p.entities))
        .chain(drawing.blocks.iter().flat_map(|b| &b.entities))
}

pub(super) fn diagnose_dependency_losses(writer: &mut Writer<'_>) {
    for dependency in &writer.document.file_dependencies {
        let bindings: Vec<_> = writer
            .document
            .block_records
            .iter()
            .filter(|record| {
                if !writer.external_sources.contains_key(&record.handle)
                    || !dependency.feature.eq_ignore_ascii_case("Acad:XRef")
                {
                    return false;
                }
                let matches = dependency
                    .file_name
                    .replace('\\', "/")
                    .eq_ignore_ascii_case(&record.xref_path.replace('\\', "/"));
                #[cfg(feature = "mline-pilot")]
                let matches = matches
                    || writer
                        .roundtrip
                        .and_then(|context| context.external_source(record.handle))
                        .is_some_and(|source| {
                            external_sources::external_source_location_to_cad_path(&source.location)
                                .is_ok_and(|path| {
                                    dependency
                                        .file_name
                                        .replace('\\', "/")
                                        .eq_ignore_ascii_case(&path.replace('\\', "/"))
                                })
                        });
                matches
            })
            .collect();
        let Some(binding) = bindings.first() else {
            writer.losses.note(format!(
                "unbound FileDepList record {}: {}",
                dependency.feature, dependency.file_name
            ));
            continue;
        };
        let source_id = writer.external_sources[&binding.handle];
        let expected = writer
            .drawing
            .external_sources
            .iter()
            .find(|source| source.id == source_id)
            .and_then(|source| source.source.fingerprint_guid());
        if dependency
            .fingerprint_guid
            .as_deref()
            .and_then(ifccad::normalize_ifccad_fingerprint_guid)
            .as_deref()
            != expected
        {
            writer.losses.note(format!(
                "FileDepList identity differs from retained native source {}",
                dependency.file_name
            ));
        }
        let references = native_entities(&writer.drawing)
            .filter_map(IfccadEntity::as_native)
            .filter(|e| matches!(&e.kind, IfccadEntityKind::Xref(x) if bindings.iter().any(|r| x.target == IfccadXrefTarget::Drawing(writer.external_sources[&r.handle]))))
            .count();
        if dependency
            .fingerprint_guid
            .as_deref()
            .is_some_and(|g| ifccad::normalize_ifccad_fingerprint_guid(g).is_none())
        {
            writer.losses.note(format!(
                "invalid FileDepList FingerprintGUID for {}",
                dependency.file_name
            ));
        }
        if !dependency.found_path.is_empty()
            || dependency.version_guid.is_some()
            || dependency.timestamp != 0
            || dependency.file_size != 0
            || !dependency.affects_graphics
            || dependency.reference_count as usize != references
        {
            writer.losses.note(format!(
                "FileDepList metadata beyond native source identity for {}",
                dependency.file_name
            ));
        }
    }
}

pub(super) fn sources_in(
    drawing: &IfccadDocument,
    document: &mut Document,
    names: &mut Names,
    losses: &mut Losses,
) -> Result<(), Error> {
    for source in &drawing.external_sources {
        if source.source.base_point().is_none() {
            continue;
        }
        if document.block_records.get(&source.name).is_some()
            || drawing
                .blocks
                .iter()
                .any(|b| b.name.eq_ignore_ascii_case(&source.name))
        {
            losses.note(format!(
                "XREF source {} conflicts with a CAD block name",
                source.name
            ));
            continue;
        }
        let path = match super::file_sources::cad_path(source) {
            Ok(path) => path,
            Err(error) => {
                // Keep an unresolved editing representation. CAD file export
                // separately diagnoses this unqualified locator.
                losses.retained.push(Loss {
                    handle: None,
                    message: format!(
                        "XREF location retained unresolved; CAD export unavailable: {error}"
                    ),
                });
                match &source.location {
                    ifccad::IfccadExternalSourceLocation::UriReference { uri } => uri.clone(),
                    _ => return Err(error),
                }
            }
        };
        let mut types: Vec<_> = native_entities(drawing)
            .filter_map(IfccadEntity::as_native)
            .filter_map(|e| match &e.kind {
                IfccadEntityKind::Xref(x) if x.target == IfccadXrefTarget::Drawing(source.id) => {
                    Some(x.reference_type)
                }
                _ => None,
            })
            .collect();
        types.sort_by_key(|t| matches!(t, IfccadXrefReferenceType::Overlay));
        types.dedup();
        if types.is_empty() {
            types.push(IfccadXrefReferenceType::Attach);
        }
        for (index, reference_type) in types.into_iter().enumerate() {
            let mut name = source.name.clone();
            if index != 0 {
                let base = format!("{}$XREF_OVERLAY", source.name);
                name = base.clone();
                let mut suffix = 1;
                while document.block_records.get(&name).is_some()
                    || drawing
                        .blocks
                        .iter()
                        .any(|b| b.name.eq_ignore_ascii_case(&name))
                    || drawing
                        .external_sources
                        .iter()
                        .any(|s| s.id != source.id && s.name.eq_ignore_ascii_case(&name))
                {
                    name = format!("{base}_{suffix}");
                    suffix += 1;
                }
            }
            let mut record = BlockRecord::new(name.clone());
            record.handle = document.allocate_handle();
            record.block_entity_handle = document.allocate_handle();
            record.block_end_handle = document.allocate_handle();
            record.flags.is_xref = true;
            record.flags.is_xref_overlay = reference_type == IfccadXrefReferenceType::Overlay;
            record.xref_path = path.clone();
            record.base_point = vector(source.source.base_point().expect("drawing source checked"));
            record.units = source.source.insertion_unit().map(unit_code).unwrap_or(0);
            let mut block = Block::new(record.name.clone(), record.base_point);
            block.common.handle = record.block_entity_handle;
            block.common.owner_handle = record.handle;
            let mut end = BlockEnd::new();
            end.common.handle = record.block_end_handle;
            end.common.owner_handle = record.handle;
            names
                .external_sources
                .insert((source.id, reference_type), name);
            document.block_records.add(record)?;
            document.add_entity(EntityType::Block(Box::new(block)))?;
            document.add_entity(EntityType::BlockEnd(end))?;
        }
        if let Some(guid) = source.source.fingerprint_guid() {
            document
                .file_dependencies
                .push(acadrust::document::FileDependency {
                feature: "Acad:XRef".into(),
                file_name: path.clone(),
                found_path: String::new(),
                fingerprint_guid: Some(format!("{{{}}}", guid.to_ascii_uppercase())),
                version_guid: None,
                timestamp: 0,
                file_size: 0,
                affects_graphics: true,
                reference_count: native_entities(drawing)
                    .filter_map(IfccadEntity::as_native)
                    .filter(
                        |e| matches!(&e.kind,IfccadEntityKind::Xref(x) if x.target==IfccadXrefTarget::Drawing(source.id)),
                    )
                    .count()
                    .try_into()?,
            });
        }
    }
    Ok(())
}

pub(super) fn insert_in(
    xref: &IfccadXref,
    names: &Names,
    losses: &mut Losses,
) -> Option<EntityType> {
    let (name, records) = match xref.target {
        IfccadXrefTarget::Drawing(id) => (
            names.external_sources.get(&(id, xref.reference_type))?,
            None,
        ),
        IfccadXrefTarget::IfcView(id) => {
            let (name, records) = names.ifc_xrefs.get(&id)?;
            (name, Some(records))
        }
    };
    let (origin, normal, frame) = placement_in(&xref.transform.placement);
    let mut insert = Insert::new(name.clone(), origin);
    if let Some(records) = records {
        for record in records {
            insert.common.extended_data.upsert_record(record.clone());
        }
    }
    insert.normal = normal;
    insert.rotation = frame + xref.transform.rotation;
    let [x, y, z] = xref.transform.scale;
    insert.set_x_scale(x);
    insert.set_y_scale(y);
    insert.set_z_scale(z);
    if [insert.x_scale(), insert.y_scale(), insert.z_scale()].map(f64::to_bits)
        != xref.transform.scale.map(f64::to_bits)
    {
        losses.note("XREF scale cannot be represented by CAD INSERT setters");
        return None;
    }
    Some(EntityType::Insert(Box::new(insert)))
}

impl Writer<'_> {
    pub(super) fn external_source(
        &mut self,
        record: &BlockRecord,
    ) -> Result<Option<IfccadExternalSourceId>, Error> {
        if let Some(id) = self.external_sources.get(&record.handle) {
            return Ok(Some(*id));
        }
        #[cfg(feature = "mline-pilot")]
        let retained = self
            .roundtrip
            .map(|c| c.external_source_for_path(record.handle, &record.xref_path))
            .transpose()?
            .flatten();
        #[cfg(not(feature = "mline-pilot"))]
        let retained: Option<IfccadExternalSource> = None;
        let source = if let Some(source) = retained {
            #[cfg(feature = "mline-pilot")]
            let source = {
                let mut source = source;
                if self
                    .roundtrip
                    .as_ref()
                    .is_some_and(|c| c.external_source_name_changed(record))
                {
                    source.name = record.name.clone();
                }
                source
            };
            source
        } else {
            let location =
                match external_sources::external_source_location_from_cad_path(&record.xref_path) {
                    Ok(v) => v,
                    Err(e) => {
                        self.losses
                            .note(format!("XREF {} location: {e}", record.name));
                        return Ok(None);
                    }
                };
            let fingerprint_guid =
                external_sources::dwg_xref_fingerprint_guid(self.document, record)?;
            IfccadExternalSource {
                id: self.drawing.id_counters.allocate_external_source_id()?,
                name: record.name.clone(),
                location,
                cad_path_spelling: Some(record.xref_path.clone()),
                source: if record.xref_path.to_ascii_lowercase().ends_with(".dxf") {
                    IfccadExternalSourceContent::Dxf {
                        base_point: array(record.base_point),
                        insertion_unit: (record.units != 0).then(|| unit_name(record.units)),
                        fingerprint_guid,
                    }
                } else {
                    IfccadExternalSourceContent::Dwg {
                        base_point: array(record.base_point),
                        insertion_unit: (record.units != 0).then(|| unit_name(record.units)),
                        fingerprint_guid,
                    }
                },
            }
        };
        let id = source.id;
        if let Some(existing) = self.drawing.external_sources.iter().find(|s| s.id == id) {
            if existing != &source {
                return Err(annotation::invalid(
                    "conflicting edits to shared XREF source",
                ));
            }
        } else {
            self.drawing.external_sources.push(source);
        }
        self.external_sources.insert(record.handle, id);
        Ok(Some(id))
    }

    pub(super) fn xref_kind(
        &mut self,
        insert: &Insert,
        record: &BlockRecord,
    ) -> Result<Option<IfccadEntityKind>, Error> {
        let scales = [insert.x_scale(), insert.y_scale(), insert.z_scale()];
        let normal = [insert.normal.x, insert.normal.y, insert.normal.z];
        if insert.row_count != 1
            || insert.column_count != 1
            || !insert.attributes.is_empty()
            || scales.iter().any(|v| !v.is_finite() || *v == 0.)
            || normal.iter().any(|v| !v.is_finite())
            || normal.iter().all(|v| *v == 0.)
            || !insert.rotation.is_finite()
        {
            self.losses.note(format!("XREF {} requires one INSERT without attributes, finite rotation/normal and finite nonzero XYZ scale",record.name));
            return Ok(None);
        }
        let placement = placement_out(insert.insert_point, insert.normal, 0.);
        let target = if let Some(definition) = self.ifc_xrefs.get(&record.handle) {
            IfccadXrefTarget::IfcView(*definition)
        } else {
            let Some(source_id) = self.external_source(record)? else {
                return Ok(None);
            };
            IfccadXrefTarget::Drawing(source_id)
        };
        Ok(Some(IfccadEntityKind::Xref(IfccadXref {
            clip: None,
            target,
            transform: IfccadBlockTransform {
                placement,
                rotation: insert.rotation,
                scale: scales,
            },
            reference_type: if record.flags.is_xref_overlay {
                IfccadXrefReferenceType::Overlay
            } else {
                IfccadXrefReferenceType::Attach
            },
        })))
    }
}
