//! Mapping of the OCS IFC INSERT records and their document-local definitions.
use super::*;
use acadrust::{
    tables::AppId,
    xdata::{ExtendedDataRecord, XDataValue},
};
use ifccad::{
    IfccadExternalSource, IfccadExternalSourceContent, IfccadIfcContinuity,
    IfccadIfcContinuityFormat, IfccadIfcView, IfccadIfcViewKind, IfccadIfcXrefDefinition,
    IfccadIfcXrefDefinitionId, IfccadIfcXrefMethod, IfccadIfcXrefReloadChoice,
    IfccadXrefReferenceType,
};

const VIEW_APP: &str = "OPENAEC_IFC_XREF";
const RELOAD_APP: &str = "OPENAEC_IFC_XREF_RELOAD";
const GENERATION_PREFIX: &str = "bim-drawing.downward-plan/";

#[derive(Clone, Debug, Default)]
pub(super) struct NativeIdentities {
    blocks: HashMap<Handle, IfccadIfcXrefDefinitionId>,
    recipes: BTreeMap<IfccadIfcXrefDefinitionId, ifccad::IfccadIfcViewId>,
    views: Vec<IfccadIfcView>,
    sources: Vec<IfccadExternalSource>,
    unplaced: Vec<IfccadIfcXrefDefinition>,
}

impl NativeIdentities {
    pub(super) fn external_source(&self, handle: Handle) -> Option<&IfccadExternalSource> {
        let definition = self.blocks.get(&handle)?;
        let view_id = self.recipes.get(definition)?;
        let view = self.views.iter().find(|view| view.id == *view_id)?;
        self.sources
            .iter()
            .find(|source| source.id == view.source_id)
    }

    pub(super) fn external_source_definitions(
        &self,
    ) -> impl Iterator<Item = (Handle, &IfccadExternalSource)> {
        self.blocks.keys().filter_map(|handle| {
            self.external_source(*handle)
                .map(|source| (*handle, source))
        })
    }

    #[cfg(feature = "mline-pilot")]
    pub(super) fn capture(
        drawing: &IfccadDocument,
        blocks: HashMap<Handle, IfccadIfcXrefDefinitionId>,
    ) -> Self {
        let placed: std::collections::BTreeSet<_> = blocks.values().copied().collect();
        Self {
            blocks,
            recipes: drawing
                .ifc_xref_definitions
                .iter()
                .map(|def| (def.id, def.view_id))
                .collect(),
            views: drawing.ifc_views.clone(),
            sources: drawing
                .external_sources
                .iter()
                .filter(|s| matches!(s.source, IfccadExternalSourceContent::Ifc { .. }))
                .cloned()
                .collect(),
            unplaced: drawing
                .ifc_xref_definitions
                .iter()
                .filter(|def| !placed.contains(&def.id))
                .cloned()
                .collect(),
        }
    }

    #[cfg(feature = "mline-pilot")]
    pub(super) fn remember_saved(&mut self, saved: Self) {
        self.blocks.extend(saved.blocks);
        self.recipes.extend(saved.recipes);
        self.views = saved.views;
        self.sources = saved.sources;
        self.unplaced = saved.unplaced;
    }
}

pub(super) fn marked(insert: &Insert) -> bool {
    insert.common.extended_data.get_record(VIEW_APP).is_some()
        || insert.common.extended_data.get_record(RELOAD_APP).is_some()
}

pub(super) fn is_ifc_path(path: &str) -> bool {
    std::path::Path::new(path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ifc"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Recipe {
    project: String,
    storey: Option<String>,
    cut: u64,
    depth: u64,
    method: IfccadIfcXrefMethod,
    reload: Option<IfccadIfcXrefReloadChoice>,
    tracked: Option<(u32, String)>,
}

fn read_recipe(insert: &Insert) -> Result<Recipe, Error> {
    let values = |app| {
        insert
            .common
            .extended_data
            .get_record(app)
            .map(|record| {
                record
                    .values
                    .iter()
                    .map(|value| match value {
                        XDataValue::String(value) => Ok(value.as_str()),
                        _ => Err(annotation::invalid(
                            "IFC XREF metadata requires string values",
                        )),
                    })
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()
    };
    let view =
        values(VIEW_APP)?.ok_or_else(|| annotation::invalid("missing IFC XREF view metadata"))?;
    let [version, project, storey, cut, depth, extra @ ..] = view.as_slice() else {
        return Err(annotation::invalid("incomplete IFC XREF view metadata"));
    };
    let (method, tracked) = match (*version, extra) {
        ("v1", []) => (IfccadIfcXrefMethod::LegacyV1, None),
        ("v2", ["bim-drawing.downward-plan/2"]) => (IfccadIfcXrefMethod::LegacyV2, None),
        ("tracked-v1", [generation, token]) => {
            let generation = generation
                .strip_prefix(GENERATION_PREFIX)
                .and_then(|value| match value {
                    "2" => Some(2),
                    "3" => Some(3),
                    "4" => Some(4),
                    _ => None,
                })
                .ok_or_else(|| annotation::invalid("unsupported IFC XREF generation"))?;
            (
                IfccadIfcXrefMethod::Tracked,
                Some((generation, (*token).to_owned())),
            )
        }
        _ => return Err(annotation::invalid("unsupported IFC XREF view metadata")),
    };
    let reload = match values(RELOAD_APP)?.as_deref() {
        None => None,
        Some(["1", "legacy"]) => Some(IfccadIfcXrefReloadChoice::Legacy),
        Some(["1", "current"]) => Some(IfccadIfcXrefReloadChoice::Current),
        _ => return Err(annotation::invalid("unsupported IFC XREF reload choice")),
    };
    let cut = cut.parse::<f64>()?;
    let depth = depth.parse::<f64>()?;
    if project.is_empty() || !cut.is_finite() || !depth.is_finite() || depth <= 0.0 {
        return Err(annotation::invalid(
            "invalid IFC XREF project or view lengths",
        ));
    }
    Ok(Recipe {
        project: (*project).to_owned(),
        storey: (!storey.is_empty()).then(|| (*storey).to_owned()),
        cut: cut.to_bits(),
        depth: depth.to_bits(),
        method,
        reload,
        tracked,
    })
}

#[derive(serde::Deserialize)]
struct PacketHeader<'a> {
    token: &'a str,
    schema: u32,
    #[serde(borrow)]
    view: PacketView<'a>,
}

#[derive(serde::Deserialize)]
struct PacketView<'a> {
    snapshot_contract_version: u32,
    #[serde(borrow)]
    context: PacketContext<'a>,
}

#[derive(serde::Deserialize)]
struct PacketContext<'a> {
    #[serde(borrow)]
    generation: PacketGeneration<'a>,
}

#[derive(serde::Deserialize)]
struct PacketGeneration<'a> {
    output_contract_version: u32,
    #[serde(borrow)]
    semantics: PacketSemantics<'a>,
}

#[derive(serde::Deserialize)]
struct PacketSemantics<'a> {
    #[serde(borrow)]
    identity: PacketIdentity<'a>,
    revision: &'a str,
}

#[derive(serde::Deserialize)]
struct PacketIdentity<'a> {
    scheme: &'a str,
    value: &'a str,
}

fn packet_matches(bytes: &[u8], token: &str, generation: u32) -> Result<(), Error> {
    let header: PacketHeader<'_> = serde_json::from_slice(bytes)?;
    let saved = header.view.context.generation;
    if header.token != token
        || saved.semantics.identity.scheme != "bim-drawing"
        || saved.semantics.identity.value != "downward-plan"
        || saved.semantics.revision != generation.to_string()
        || !matches!(
            (
                header.schema,
                generation,
                header.view.snapshot_contract_version,
                saved.output_contract_version
            ),
            (1..=3, 2 | 3, 1, 1) | (4, 4, 2, 2)
        )
    {
        return Err(annotation::invalid(
            "IFC XREF comparison packet does not match the saved scope or generation",
        ));
    }
    Ok(())
}

pub(super) fn issued_handles(bytes: &[u8]) -> Result<std::collections::BTreeSet<u64>, Error> {
    #[derive(serde::Deserialize)]
    struct Issued<'a> {
        #[serde(borrow)]
        issued_handles: Vec<&'a str>,
    }
    let packet: Issued<'_> = serde_json::from_slice(bytes)?;
    let mut handles = std::collections::BTreeSet::new();
    for value in packet.issued_handles {
        let handle = u64::from_str_radix(value, 16)?;
        if handle == 0 || !handles.insert(handle) {
            return Err(annotation::invalid(
                "invalid or duplicate IFC comparison line handle",
            ));
        }
    }
    Ok(handles)
}

pub(super) fn read_definitions(
    document: &Document,
    drawing: &mut IfccadDocument,
    native: Option<&NativeIdentities>,
) -> Result<HashMap<Handle, IfccadIfcXrefDefinitionId>, Error> {
    let mut ids = HashMap::new();
    let mut recipes = HashMap::new();
    let mut packets = super::ifc_continuity::read(document)?;
    if let Some(native) = native {
        drawing
            .external_sources
            .extend(native.sources.iter().cloned());
        drawing.ifc_views.clone_from(&native.views);
        drawing.ifc_xref_definitions.clone_from(&native.unplaced);
    }
    let model = document
        .block_records
        .iter()
        .find(|block| block.is_model_space())
        .map(|block| block.handle);
    for entity in document.entities() {
        let EntityType::Insert(insert) = entity else {
            continue;
        };
        let Some(block) = document.block_records.get(&insert.block_name) else {
            if marked(insert) {
                return Err(annotation::invalid("IFC metadata on an unresolved INSERT"));
            }
            continue;
        };
        let external = block.flags.is_xref || block.flags.is_xref_overlay;
        if !(external && is_ifc_path(&block.xref_path)) {
            if marked(insert) {
                return Err(annotation::invalid(
                    "IFC XREF metadata requires an IFC external block",
                ));
            }
            continue;
        }
        if Some(insert.common.owner_handle) != model {
            return Err(annotation::invalid(
                "IFC XREF must be owned directly by Model",
            ));
        }
        if block.base_point != Vector3::ZERO || block.units != 0 && block.units != unit_code("mm") {
            return Err(annotation::invalid(
                "unsupported IFC XREF CAD base point or unit",
            ));
        }
        let recipe = read_recipe(insert)?;
        if let Some(previous) = recipes.get(&block.handle) {
            if previous != &recipe {
                return Err(annotation::invalid(
                    "conflicting IFC XREF recipes or reload choices on one block",
                ));
            }
            continue;
        }
        let packet = packets.remove(&block.handle);
        let continuity = match (&recipe.tracked, packet) {
            (None, None) => None,
            (Some((generation, token)), Some(packet)) if token == &packet.token => {
                packet_matches(&packet.bytes, token, *generation)?;
                Some(IfccadIfcContinuity {
                    format: IfccadIfcContinuityFormat::Ocs,
                    generation: *generation,
                    token: packet.token,
                    bytes: packet.bytes,
                })
            }
            _ => {
                return Err(annotation::invalid(
                    "IFC XREF INSERT and comparison packet bindings disagree",
                ))
            }
        };
        let location = external_sources::external_source_location_from_cad_path(&block.xref_path)?;
        let content = IfccadExternalSourceContent::Ifc {
            project_global_id: recipe.project.clone(),
        };
        let saved_definition = native
            .and_then(|state| state.blocks.get(&block.handle))
            .copied();
        let saved_view = saved_definition
            .and_then(|id| native.and_then(|state| state.recipes.get(&id)))
            .and_then(|id| drawing.ifc_views.iter().find(|view| view.id == *id));
        let saved_source_id = saved_view.map(|view| view.source_id);
        let mut sources = drawing.external_sources.iter().filter(|source| {
            source.source == content
                && (source.location == location
                    || (Some(source.id) == saved_source_id
                        && file_sources::cad_path(source)
                            .is_ok_and(|path| path == block.xref_path)))
        });
        let same_source = sources.next().filter(|_| sources.next().is_none());
        let existing_source = drawing
            .external_sources
            .iter()
            .find(|source| {
                Some(source.id) == saved_source_id
                    && source.source == content
                    && (source.location == location
                        || file_sources::cad_path(source).is_ok_and(|path| path == block.xref_path))
            })
            .or(same_source);
        let source_id = match existing_source {
            Some(source) => source.id,
            None => {
                let id = drawing.id_counters.allocate_external_source_id()?;
                drawing.external_sources.push(IfccadExternalSource {
                    id,
                    name: block.name.clone(),
                    location,
                    cad_path_spelling: Some(block.xref_path.clone()),
                    source: content,
                });
                id
            }
        };
        let view_id = match saved_view.filter(|view| {
            view.source_id == source_id
                && view.storey_global_id == recipe.storey
                && view.cut_offset_m.to_bits() == recipe.cut
                && view.depth_m.to_bits() == recipe.depth
        }) {
            Some(view) => view.id,
            None => {
                let id = drawing.id_counters.allocate_ifc_view_id()?;
                drawing.ifc_views.push(IfccadIfcView {
                    id,
                    source_id,
                    kind: IfccadIfcViewKind::DownwardPlan,
                    storey_global_id: recipe.storey.clone(),
                    cut_offset_m: f64::from_bits(recipe.cut),
                    depth_m: f64::from_bits(recipe.depth),
                });
                id
            }
        };
        let id = match saved_definition {
            Some(id) => id,
            None => drawing.id_counters.allocate_ifc_xref_definition_id()?,
        };
        drawing.ifc_xref_definitions.push(IfccadIfcXrefDefinition {
            id,
            view_id,
            method: recipe.method,
            reload_choice: recipe.reload,
            continuity,
        });
        recipes.insert(block.handle, recipe);
        ids.insert(block.handle, id);
    }
    if !packets.is_empty() {
        return Err(annotation::invalid(
            "IFC comparison packet has no placed owner",
        ));
    }
    Ok(ids)
}

fn xdata(application: &str, values: impl IntoIterator<Item = String>) -> ExtendedDataRecord {
    let mut record = ExtendedDataRecord::new(application);
    for value in values {
        record.add_value(XDataValue::String(value));
    }
    record
}

fn insert_records(
    definition: &IfccadIfcXrefDefinition,
    view: &IfccadIfcView,
    project: &str,
) -> Vec<ExtendedDataRecord> {
    let mut view_values = vec![
        match definition.method {
            IfccadIfcXrefMethod::LegacyV1 => "v1",
            IfccadIfcXrefMethod::LegacyV2 => "v2",
            IfccadIfcXrefMethod::Tracked => "tracked-v1",
        }
        .into(),
        project.into(),
        view.storey_global_id.clone().unwrap_or_default(),
        view.cut_offset_m.to_string(),
        view.depth_m.to_string(),
    ];
    if definition.method == IfccadIfcXrefMethod::LegacyV2 {
        view_values.push(format!("{GENERATION_PREFIX}2"));
    }
    if let Some(packet) = &definition.continuity {
        view_values.extend([
            format!("{GENERATION_PREFIX}{}", packet.generation),
            packet.token.clone(),
        ]);
    }
    let mut records = vec![xdata(VIEW_APP, view_values)];
    if let Some(choice) = definition.reload_choice {
        let value = match choice {
            IfccadIfcXrefReloadChoice::Legacy => "legacy",
            IfccadIfcXrefReloadChoice::Current => "current",
        };
        records.push(xdata(RELOAD_APP, ["1".into(), value.into()]));
    }
    records
}

pub(super) fn add_blocks(
    drawing: &IfccadDocument,
    document: &mut Document,
    names: &mut Names,
    retains_native: bool,
) -> Result<(), Error> {
    let placements = drawing
        .model
        .entities
        .iter()
        .filter_map(IfccadEntity::as_native);
    let mut types = HashMap::new();
    for entity in placements {
        if let IfccadEntityKind::Xref(xref) = &entity.kind {
            if let ifccad::IfccadXrefTarget::IfcView(id) = xref.target {
                if types
                    .insert(id, xref.reference_type)
                    .is_some_and(|kind| kind != xref.reference_type)
                {
                    return Err(annotation::invalid(
                        "one IFC definition cannot share its CAD block across Attach and Overlay",
                    ));
                }
            }
        }
    }
    let mut packets = Vec::new();
    for definition in &drawing.ifc_xref_definitions {
        let Some(reference_type) = types.get(&definition.id) else {
            if retains_native {
                continue;
            }
            return Err(annotation::invalid(
                "unplaced IFC XREF definition has no CAD representation",
            ));
        };
        let view = drawing
            .ifc_views
            .iter()
            .find(|view| view.id == definition.view_id)
            .unwrap();
        let source = drawing
            .external_sources
            .iter()
            .find(|source| source.id == view.source_id)
            .unwrap();
        let IfccadExternalSourceContent::Ifc { project_global_id } = &source.source else {
            unreachable!("validated IFC view source");
        };
        let path = file_sources::cad_path(source)?;
        if !is_ifc_path(&path) {
            return Err(annotation::invalid(
                "IFC XREF CAD location requires an .ifc path",
            ));
        }
        let mut name = source.name.clone();
        let mut suffix = 1;
        while document.block_records.get(&name).is_some()
            || drawing
                .blocks
                .iter()
                .any(|block| block.name.eq_ignore_ascii_case(&name))
        {
            name = format!("{}$IFC_{suffix}", source.name);
            suffix += 1;
        }
        let mut record = BlockRecord::new(name.clone());
        record.handle = document.allocate_handle();
        record.block_entity_handle = document.allocate_handle();
        record.block_end_handle = document.allocate_handle();
        record.flags.is_xref = true;
        record.flags.is_xref_overlay = *reference_type == IfccadXrefReferenceType::Overlay;
        // The OCS materializer delivers its projected CAD line coordinates in millimetres.
        record.units = unit_code("mm");
        record.xref_path = path;
        let mut block = Block::new(name.clone(), record.base_point);
        block.common.handle = record.block_entity_handle;
        block.common.owner_handle = record.handle;
        let mut end = BlockEnd::new();
        end.common.handle = record.block_end_handle;
        end.common.owner_handle = record.handle;
        if let Some(packet) = &definition.continuity {
            packet_matches(&packet.bytes, &packet.token, packet.generation)?;
            packets.push((
                record.handle,
                packet.token.as_str(),
                packet.bytes.as_slice(),
            ));
        }
        names.ifc_xrefs.insert(
            definition.id,
            (name, insert_records(definition, view, project_global_id)),
        );
        document.block_records.add(record)?;
        document.add_entity(EntityType::Block(Box::new(block)))?;
        document.add_entity(EntityType::BlockEnd(end))?;
    }
    if !names.ifc_xrefs.is_empty() {
        for application in [VIEW_APP, RELOAD_APP] {
            if document.app_ids.get(application).is_none() {
                let mut app = AppId::new(application);
                app.handle = document.allocate_handle();
                document.app_ids.add(app)?;
            }
        }
    }
    super::ifc_continuity::write(document, packets)?;
    Ok(())
}
