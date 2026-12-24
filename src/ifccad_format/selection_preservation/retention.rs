use super::{
    empty_preservation, error, Handle, IfccadDocument, IfccadEntity, IfccadLinePatternId, Owner,
};
use crate::ifccad_format::identity::Domain;
use crate::ifccad_format::{Names, Writer, DRAWING_ID, HEADER_ID};
use crate::{Document, Error};
use acadrust::tables::{BlockRecord, Layer, LineType};
use ifccad::{
    IfccadIdCounters, IfccadMode, IfccadOpaqueEntity, IfccadPreservationBinding,
    IfccadPreservationRecord, IfccadPreservationRecordId, IfccadPreservationSource,
    IfccadPreservationTarget,
};
use std::collections::{BTreeMap, HashMap};

/// IFCCAD state that belongs to the editing session of an imported document.
///
/// Keep this value with the document and pass it to the context-aware exporter.
/// CAD handles inside it refer to that session and are rebuilt on reopen.
#[derive(Clone, Debug)]
pub struct IfccadRoundtripContext {
    pub(in crate::ifccad_format) polyline_supplements:
        crate::ifccad_format::polyline_supplement::State,
    instance_clips: HashMap<Handle, crate::ifccad_format::instance_clip::Snapshot>,
    file_sources: crate::ifccad_format::file_sources::State,
    external_source_definition_names: HashMap<Handle, String>,
    external_source_history: HashMap<(Handle, String), ifccad::IfccadExternalSource>,
    external_sources: HashMap<Handle, ifccad::IfccadExternalSource>,
    ifc_identities: crate::ifccad_format::ifc_xref::NativeIdentities,
    header_id: String,
    drawing_id: u64,
    /// Whether the document had no fingerprint when this context was made.
    unnamed: bool,
    identities: crate::ifccad_format::identity::Identities,
    counters: IfccadIdCounters,
    blocked: Vec<BlockedRoot>,
    /// The packages that still hold a blocked root, as they were read.
    packages: BTreeMap<IfccadPreservationRecordId, IfccadPreservationRecord>,
    current_packages: Packages,
    entities: HashMap<Handle, u64>,
    layers: Kept<u64>,
    layouts: HashMap<Handle, u64>,
    blocks: Kept<u64>,
    patterns: Kept<IfccadLinePatternId>,
    model_id: u64,
    roots: HashMap<Handle, (IfccadPreservationRecordId, Vec<IfccadPreservationBinding>)>,
}

/// The ids of the entries of a table from one save to the next: by handle, or
/// by name for those the last save found without one.
#[derive(Clone, Debug)]
struct Kept<T> {
    by_handle: HashMap<Handle, T>,
    by_name: HashMap<String, T>,
}

impl<T> Default for Kept<T> {
    fn default() -> Self {
        Self {
            by_handle: HashMap::new(),
            by_name: HashMap::new(),
        }
    }
}

impl<T: Copy> Kept<T> {
    fn get(&self, handle: Handle, name: &str) -> Option<T> {
        (self.by_handle.get(&handle))
            .or_else(|| self.by_name.get(&name.to_ascii_lowercase()))
            .copied()
    }

    fn insert(&mut self, handle: Handle, name: &str, id: T) {
        if handle.is_null() {
            self.by_name.insert(name.to_ascii_lowercase(), id);
        } else {
            self.by_handle.insert(handle, id);
        }
    }

    fn remember(&mut self, saved: Self) {
        self.by_handle.extend(saved.by_handle);
        self.by_name = saved.by_name;
    }
}

impl<'n, T: Copy> FromIterator<(Handle, &'n str, T)> for Kept<T> {
    fn from_iter<I: IntoIterator<Item = (Handle, &'n str, T)>>(entries: I) -> Self {
        let mut kept = Self::default();
        for (handle, name, id) in entries {
            kept.insert(handle, name, id);
        }
        kept
    }
}

/// The package an owner keeps its roots in: its id and its name.
pub(in crate::ifccad_format) type Packages = HashMap<Owner, (IfccadPreservationRecordId, String)>;

#[derive(Clone, Debug)]
struct BlockedRoot {
    opaque: IfccadOpaqueEntity,
    record: IfccadPreservationRecord,
    source: IfccadPreservationSource,
    reason: String,
    resources: RetainedResources,
    placement: Placement,
}

#[derive(Clone, Debug)]
pub(super) struct Placement {
    pub(super) owner: Owner,
    pub(super) following: Vec<Handle>,
}

#[derive(Clone, Debug)]
pub(super) struct RetainedResources {
    layer: Option<Handle>,
    appearance_pattern: Option<Handle>,
    root_pattern: Option<(IfccadLinePatternId, Option<Handle>)>,
}

impl RetainedResources {
    pub(super) fn from_import(
        document: &Document,
        names: &Names,
        opaque: &IfccadOpaqueEntity,
        pattern: Option<IfccadLinePatternId>,
    ) -> Result<Self, Error> {
        let layer = opaque
            .layer_id
            .map(|id| {
                names
                    .layer_handles
                    .get(&id)
                    .copied()
                    .ok_or_else(|| error("missing retained layer"))
            })
            .transpose()?;
        let appearance_pattern = match opaque
            .appearance
            .as_ref()
            .map(|a| &a.appearance.line_pattern)
        {
            Some(IfccadMode::Explicit(id)) => Some(
                names
                    .line_patterns
                    .get(id)
                    .and_then(|name| document.line_types.get(name))
                    .ok_or_else(|| error("missing retained appearance pattern"))?
                    .handle,
            ),
            _ => None,
        };
        Ok(Self {
            layer,
            appearance_pattern,
            root_pattern: pattern.map(|id| {
                let handle = names
                    .line_patterns
                    .get(&id)
                    .and_then(|name| document.line_types.get(name))
                    .map(|pattern| pattern.handle);
                (id, handle)
            }),
        })
    }

    fn remap(
        &self,
        writer: &Writer<'_>,
        opaque: &mut IfccadOpaqueEntity,
        record: &mut IfccadPreservationRecord,
    ) -> Result<(), Error> {
        if let Some(handle) = self.layer {
            let id = writer
                .document
                .layers
                .iter()
                .find(|entry| entry.handle == handle)
                .and_then(|layer| writer.layers.get(&layer.name.to_ascii_lowercase()))
                .copied()
                .ok_or_else(|| error("retained root layer is unavailable for export"))?;
            opaque.layer_id = Some(id);
        }
        if let (Some(handle), Some(appearance)) = (self.appearance_pattern, &mut opaque.appearance)
        {
            let id = exported_pattern(writer, handle).ok_or_else(|| {
                error("retained root appearance pattern is unavailable for export")
            })?;
            appearance.appearance.line_pattern = IfccadMode::Explicit(id);
        }
        if let (Some((_, Some(handle))), [binding]) =
            (self.root_pattern, record.bindings.as_mut_slice())
        {
            // If the resource was deleted, the original reserved ID stays
            // unresolved. A new same-named pattern cannot take its place.
            if let Some(id) = exported_pattern(writer, handle) {
                binding.target = IfccadPreservationTarget::LinePattern(id);
            }
        }
        Ok(())
    }
}

fn is_unnamed(document: &Document) -> bool {
    document.header.fingerprint_guid.trim().is_empty()
}

fn exported_pattern(writer: &Writer<'_>, handle: Handle) -> Option<IfccadLinePatternId> {
    writer
        .document
        .line_types
        .iter()
        .find(|entry| entry.handle == handle)
        .and_then(|pattern| writer.line_patterns.get(&pattern.name.to_ascii_lowercase()))
        .copied()
}

impl IfccadRoundtripContext {
    /// The context of a document that has never been IFCCAD: exporting with it
    /// gives what [`Ifccad::export_ifccad`] gives, and keeps the ids for the
    /// next export.
    ///
    /// # Errors
    ///
    /// Returns an error if the starting drawing cannot be made.
    ///
    /// [`Ifccad::export_ifccad`]: crate::Ifccad::export_ifccad
    pub fn for_document(document: &Document) -> Result<Self, Error> {
        use crate::ifccad_format::{first_drawing, identity::Identities};
        let identities = Identities::default();
        let drawing = first_drawing(document, &identities.clone().unique_in(document))?;
        let mut context = Self::new(&drawing);
        context.identities = identities;
        context.unnamed = is_unnamed(document);
        let continuous = document
            .line_types
            .iter()
            .find(|pattern| pattern.name.eq_ignore_ascii_case("continuous"));
        if let Some(pattern) = continuous {
            (context.patterns).insert(pattern.handle, &pattern.name, IfccadLinePatternId(0));
        }
        Ok(context)
    }

    pub(in crate::ifccad_format) fn new(drawing: &IfccadDocument) -> Self {
        Self {
            polyline_supplements: Default::default(),
            instance_clips: HashMap::new(),
            file_sources: crate::ifccad_format::file_sources::State::new(drawing),
            external_source_definition_names: HashMap::new(),
            external_source_history: HashMap::new(),
            external_sources: HashMap::new(),
            ifc_identities: Default::default(),
            header_id: drawing.header.id.clone(),
            drawing_id: drawing.drawing_id,
            unnamed: false,
            identities: crate::ifccad_format::identity::Identities::plan(drawing),
            counters: drawing.id_counters,
            blocked: Vec::new(),
            packages: BTreeMap::new(),
            current_packages: HashMap::new(),
            entities: HashMap::new(),
            roots: HashMap::new(),
            layers: Kept::default(),
            layouts: HashMap::new(),
            blocks: Kept::default(),
            patterns: Kept::default(),
            model_id: drawing.model.id,
        }
    }

    pub(in crate::ifccad_format) fn remember_instance_clips(
        &mut self,
        drawing: &IfccadDocument,
        document: &Document,
        handles: &HashMap<u64, Handle>,
    ) -> Result<(), Error> {
        for entity in drawing
            .model
            .entities
            .iter()
            .chain(drawing.paper_layouts.iter().flat_map(|p| &p.entities))
            .chain(drawing.blocks.iter().flat_map(|b| &b.entities))
            .filter_map(IfccadEntity::as_native)
        {
            let clip = match &entity.kind {
                ifccad::IfccadEntityKind::Xref(x) => x.clip.as_ref(),
                ifccad::IfccadEntityKind::BlockInstance { clip, .. } => clip.as_ref(),
                _ => None,
            };
            let (Some(clip), Some(handle)) = (clip, handles.get(&entity.id)) else {
                continue;
            };
            if let Some(snapshot) = crate::ifccad_format::instance_clip::Snapshot::capture(
                document,
                *handle,
                clip.clone(),
            )? {
                self.instance_clips.insert(*handle, snapshot);
            }
        }
        Ok(())
    }

    pub(in crate::ifccad_format) fn retained_instance_clip(
        &self,
        document: &Document,
        insert: &acadrust::entities::Insert,
    ) -> Result<Option<Box<ifccad::IfccadInstanceClip>>, Error> {
        match self.instance_clips.get(&insert.common.handle) {
            Some(snapshot) => snapshot.current_native(document, insert),
            None => Ok(None),
        }
    }

    /// Owner-local drawing and placed IFC sources, including unused drawing entries.
    pub fn external_source_definitions(
        &self,
    ) -> impl Iterator<Item = (Handle, &ifccad::IfccadExternalSource)> {
        self.external_sources
            .iter()
            .map(|(handle, source)| (*handle, source))
            .chain(self.ifc_identities.external_source_definitions())
    }

    /// Native source metadata for this CAD block, independent of resolved bytes.
    pub fn external_source(&self, handle: Handle) -> Option<&ifccad::IfccadExternalSource> {
        self.external_sources
            .get(&handle)
            .or_else(|| self.ifc_identities.external_source(handle))
    }

    /// Recover the authored source for a live CAD locator, including earlier
    /// locator spellings retained for undo after a native save.
    pub fn external_source_for_path(
        &self,
        handle: Handle,
        path: &str,
    ) -> Result<Option<ifccad::IfccadExternalSource>, Error> {
        if let Some(source) = self.external_source_history.get(&(handle, path.to_owned())) {
            return Ok(Some(source.clone()));
        }
        let Some(mut source) = self.external_source(handle).cloned() else {
            return Ok(None);
        };
        source.location = crate::external_source_location_from_cad_path(path)?;
        source.cad_path_spelling = Some(path.to_owned());
        Ok(Some(source))
    }

    pub(in crate::ifccad_format) fn external_source_name_changed(
        &self,
        record: &crate::BlockRecord,
    ) -> bool {
        self.external_source_definition_names
            .get(&record.handle)
            .is_none_or(|name| name != &record.name)
    }

    /// Register an explicitly attached source. Deleting/undoing its CAD block
    /// does not lower allocation history; redo reuses the same source identity.
    pub fn register_external_source(
        &mut self,
        handle: Handle,
        name: String,
        cad_path: String,
        content: ifccad::IfccadExternalSourceContent,
    ) -> Result<ifccad::IfccadExternalSourceId, Error> {
        let existing = self.external_sources.get(&handle).map(|s| s.id);
        let id = existing.unwrap_or(ifccad::IfccadExternalSourceId(
            self.counters.next_external_source_id,
        ));
        let source = ifccad::IfccadExternalSource {
            id,
            name,
            location: crate::external_source_location_from_cad_path(&cad_path)?,
            cad_path_spelling: Some(cad_path.clone()),
            source: content,
        };
        source.validate()?;
        if existing.is_none() {
            self.counters.allocate_external_source_id()?;
        }
        self.external_source_history
            .insert((handle, cad_path), source.clone());
        self.external_sources.insert(handle, source);
        Ok(id)
    }

    pub(in crate::ifccad_format) fn remember_external_sources(
        &mut self,
        drawing: &IfccadDocument,
        document: &Document,
        names: &Names,
    ) {
        let ifc_blocks = names
            .ifc_xrefs
            .iter()
            .filter_map(|(id, (name, _))| {
                document
                    .block_records
                    .get(name)
                    .map(|record| (record.handle, *id))
            })
            .collect();
        self.ifc_identities =
            crate::ifccad_format::ifc_xref::NativeIdentities::capture(drawing, ifc_blocks);
        for source in &drawing.external_sources {
            for ((id, _), name) in &names.external_sources {
                if *id != source.id {
                    continue;
                }
                if let Some(record) = document.block_records.get(name) {
                    self.external_source_definition_names
                        .insert(record.handle, record.name.clone());
                    self.external_source_history
                        .insert((record.handle, record.xref_path.clone()), source.clone());
                    self.external_sources.insert(record.handle, source.clone());
                }
            }
        }
    }

    pub(in crate::ifccad_format) fn ifc_identities(
        &self,
    ) -> &crate::ifccad_format::ifc_xref::NativeIdentities {
        &self.ifc_identities
    }

    pub(in crate::ifccad_format) fn file_source_state(
        &self,
    ) -> &crate::ifccad_format::file_sources::State {
        &self.file_sources
    }

    /// Bind selected CTB/STB metadata to one imported CAD layout.
    ///
    /// The descriptor's ID is not an allocation request. This context retains a
    /// known consumer identity where possible and allocates from its own shared
    /// source watermark otherwise. Replacing one use of a shared source forks
    /// that binding, leaving the other layouts and unused descriptors intact.
    /// File resolution and changing the CAD layout's requested path remain the
    /// caller's responsibilities. No file is opened or hashed here.
    pub fn bind_plot_style_source(
        &mut self,
        layout: Handle,
        source: &ifccad::IfccadExternalSource,
    ) -> Result<ifccad::IfccadExternalSourceId, Error> {
        self.file_sources
            .select_plot_source(layout, source, &mut self.counters)
    }

    pub(in crate::ifccad_format) fn remember_file_sources(
        &mut self,
        drawing: &IfccadDocument,
        document: &Document,
        names: &Names,
        handles: &HashMap<u64, Handle>,
    ) -> Result<(), Error> {
        self.file_sources
            .remember(drawing, names, document, handles)
    }

    /// Whether ordinary CAD save would omit source data held by this session.
    /// Call with the current document so deletion and kind changes are visible.
    pub fn requires_ifccad_preservation(&self, document: &Document) -> bool {
        !self.blocked.is_empty() || self.polyline_supplements.requires_preserving_save(document)
    }

    /// IFCCAD identities and diagnostic reasons for live roots without CAD geometry.
    pub fn blocked_entities(&self) -> impl Iterator<Item = (u64, &str)> {
        self.blocked
            .iter()
            .map(|item| (item.opaque.id, item.reason.as_str()))
    }

    pub(super) fn retain(
        &mut self,
        drawing: &IfccadDocument,
        opaque: &IfccadOpaqueEntity,
        record: &IfccadPreservationRecord,
        reason: String,
        resources: RetainedResources,
        placement: Placement,
    ) -> Result<(), Error> {
        let source = drawing
            .preservation
            .iter()
            .flat_map(|envelope| &envelope.sources)
            .find(|source| source.id == record.source_id)
            .ok_or_else(|| error("missing preservation source"))?;
        let backing = drawing
            .preservation
            .iter()
            .flat_map(|envelope| &envelope.records)
            .find(|backing| Some(backing.id) == record.storage_backing)
            .ok_or_else(|| error("missing preservation backing"))?;
        self.packages
            .entry(backing.id)
            .or_insert_with(|| backing.clone());
        self.blocked.push(BlockedRoot {
            opaque: opaque.clone(),
            record: record.clone(),
            source: source.clone(),
            reason,
            resources,
            placement,
        });
        Ok(())
    }

    pub(in crate::ifccad_format) fn remember_entities(&mut self, handles: &HashMap<u64, Handle>) {
        self.entities
            .extend(handles.iter().map(|(&id, &handle)| (handle, id)));
    }

    pub(super) fn remember_preserved(&mut self, handle: Handle, record: &IfccadPreservationRecord) {
        self.roots
            .insert(handle, (record.id, record.bindings.clone()));
    }

    pub(in crate::ifccad_format) fn identities(
        &self,
    ) -> &crate::ifccad_format::identity::Identities {
        &self.identities
    }

    pub(in crate::ifccad_format) fn entity_id(&self, handle: Handle) -> Option<u64> {
        self.entities.get(&handle).copied()
    }

    pub(in crate::ifccad_format) fn layer_id(&self, layer: &Layer) -> Option<u64> {
        self.layers.get(layer.handle, &layer.name)
    }

    pub(super) fn remember_layout(&mut self, handle: Handle, id: u64) {
        self.layouts.insert(handle, id);
    }

    pub(in crate::ifccad_format) fn layout_id(&self, handle: Handle) -> Option<u64> {
        self.layouts.get(&handle).copied()
    }

    pub(super) fn remember_block(&mut self, record: &BlockRecord, id: u64) {
        self.blocks.insert(record.handle, &record.name, id);
    }

    pub(in crate::ifccad_format) fn block_id(&self, record: &BlockRecord) -> Option<u64> {
        self.blocks.get(record.handle, &record.name)
    }

    pub(in crate::ifccad_format) fn pattern_id(
        &self,
        pattern: &LineType,
    ) -> Option<IfccadLinePatternId> {
        self.patterns.get(pattern.handle, &pattern.name)
    }

    pub(super) fn remember_package(
        &mut self,
        owner: Owner,
        id: IfccadPreservationRecordId,
        namespace: &str,
    ) {
        self.current_packages
            .insert(owner, (id, namespace.to_owned()));
    }

    /// The package of an earlier save, unless it stays as it is for a root
    /// that could not be drawn.
    pub(super) fn package(&self, owner: Owner) -> Option<(IfccadPreservationRecordId, String)> {
        let package = self.current_packages.get(&owner)?;
        (!self.packages.contains_key(&package.0)).then(|| package.clone())
    }

    pub(super) fn package_namespace(&self, id: IfccadPreservationRecordId) -> String {
        let base = format!("selection-{}", id.0);
        let used = |name: &str| {
            self.packages.values().any(|r| r.source_key == name)
                || self.blocked.iter().any(|root| root.source.id == name)
        };
        if !used(&base) {
            return base;
        }
        (1..)
            .map(|suffix| format!("{base}-{suffix}"))
            .find(|name| !used(name))
            .expect("finite set of package names")
    }

    pub(in crate::ifccad_format) fn remember_resources(
        &mut self,
        document: &Document,
        names: &Names,
    ) {
        for (&id, &handle) in &names.layer_handles {
            self.layers.by_handle.insert(handle, id);
        }
        for (&id, name) in &names.line_patterns {
            if let Some(pattern) = document.line_types.get(name) {
                self.patterns.insert(pattern.handle, name, id);
            }
        }
    }

    pub(in crate::ifccad_format) fn remember_name(&mut self, document: &Document) {
        self.unnamed = is_unnamed(document);
    }

    pub(in crate::ifccad_format) fn preserved_identity(
        &self,
        handle: Handle,
    ) -> Option<(IfccadPreservationRecordId, Vec<IfccadPreservationBinding>)> {
        self.roots.get(&handle).cloned()
    }

    pub(in crate::ifccad_format) fn reserve_ids(
        &self,
        document: &Document,
        drawing: &mut IfccadDocument,
    ) -> Result<(), Error> {
        // A drawing without a fingerprint can get one while it is edited, and
        // lose it again on undo. It stays the drawing it was saved as.
        if self.unnamed || is_unnamed(document) {
            let states = |name| {
                let properties = &document.summary_info.custom_properties;
                properties.iter().any(|(key, _)| key == name)
            };
            if !states(HEADER_ID) {
                drawing.header.id.clone_from(&self.header_id);
            }
            if !states(DRAWING_ID) {
                drawing.drawing_id = self.drawing_id;
            }
        }
        if drawing.drawing_id != self.drawing_id || drawing.header.id != self.header_id {
            return Err(error(
                "roundtrip context belongs to a different IFCCAD drawing",
            ));
        }
        drawing.id_counters = self.counters;
        drawing
            .external_sources
            .extend(self.file_sources.sources.values().cloned());
        drawing.model.id = self.model_id;
        if !document
            .line_types
            .iter()
            .any(|pattern| self.pattern_id(pattern) == Some(IfccadLinePatternId(0)))
        {
            drawing.line_patterns.retain(|pattern| pattern.id.0 != 0);
        }
        Ok(())
    }

    pub(in crate::ifccad_format) fn remember_export(&mut self, saved: SavedIdentities) {
        self.ifc_identities.remember_saved(saved.ifc_identities);
        self.polyline_supplements
            .remember(saved.polyline_supplements);
        self.file_sources = saved.file_sources;
        self.counters = saved.counters;
        self.external_sources.extend(saved.external_sources);
        self.external_source_history
            .extend(saved.external_source_history);
        self.entities.extend(saved.entities);
        self.layers.remember(saved.layers);
        self.layouts.extend(saved.layouts);
        self.blocks.remember(saved.blocks);
        self.patterns.remember(saved.patterns);
        self.roots.extend(saved.roots);
        self.current_packages.extend(saved.packages);
        // The next entry can get the handle that such an id reads as.
        let layers = (self.layers.by_name.values()).map(|id| (Domain::Layer, *id));
        let blocks = (self.blocks.by_name.values()).map(|id| (Domain::Block, *id));
        let patterns = (self.patterns.by_name.values()).map(|id| (Domain::LinePattern, id.0));
        for (domain, id) in layers.chain(blocks).chain(patterns) {
            self.identities.displace(domain, id);
        }
    }

    pub(in crate::ifccad_format) fn emit(&self, writer: &mut Writer<'_>) -> Result<(), Error> {
        self.polyline_supplements.emit(writer)?;
        for item in &self.blocked {
            let mut opaque = item.opaque.clone();
            let mut record = item.record.clone();
            item.resources.remap(writer, &mut opaque, &mut record)?;
            let entities = match item.placement.owner {
                Owner::Model => &mut writer.drawing.model.entities,
                Owner::Paper(layout) => {
                    let id = writer.layout_ids.get(&layout).ok_or_else(|| {
                        error("retained root paper layout is unavailable for export")
                    })?;
                    &mut writer
                        .drawing
                        .paper_layouts
                        .iter_mut()
                        .find(|paper| paper.id == *id)
                        .ok_or_else(|| {
                            error("retained root paper layout is unavailable for export")
                        })?
                        .entities
                }
                Owner::Block(handle) => {
                    let valid = writer.document.block_records.iter().any(|block| {
                        block.handle == handle
                            && crate::selection::block_definition::is_local(writer.document, block)
                    });
                    let id = writer
                        .block_ids
                        .get(&handle)
                        .filter(|_| valid)
                        .ok_or_else(|| error("retained root block is unavailable for export"))?;
                    &mut writer
                        .drawing
                        .blocks
                        .iter_mut()
                        .find(|block| block.id == *id)
                        .ok_or_else(|| error("retained root block is unavailable for export"))?
                        .entities
                }
            };
            let position = item
                .placement
                .following
                .iter()
                .find_map(|handle| {
                    let id = writer.entity_ids.get(handle)?;
                    entities.iter().position(|entity| entity.id() == *id)
                })
                .unwrap_or(entities.len());
            entities.insert(position, IfccadEntity::Opaque(opaque));
            let envelope = writer
                .drawing
                .preservation
                .get_or_insert_with(empty_preservation);
            match envelope
                .sources
                .iter()
                .find(|source| source.id == item.source.id)
            {
                Some(source) if source != &item.source => {
                    return Err(error("preservation source identity collision"));
                }
                Some(_) => {}
                None => envelope.sources.push(item.source.clone()),
            }
            let backing = record.storage_backing.expect("retained backing");
            if !envelope.records.iter().any(|r| r.id == backing) {
                envelope.records.push(self.packages[&backing].clone());
            }
            envelope.records.push(record);
        }
        if let Some(envelope) = &mut writer.drawing.preservation {
            envelope.records.sort_by_key(|r| r.id);
        }
        Ok(())
    }
}

pub(in crate::ifccad_format) struct SavedIdentities {
    polyline_supplements: crate::ifccad_format::polyline_supplement::State,
    file_sources: crate::ifccad_format::file_sources::State,
    external_source_history: HashMap<(Handle, String), ifccad::IfccadExternalSource>,
    external_sources: HashMap<Handle, ifccad::IfccadExternalSource>,
    ifc_identities: crate::ifccad_format::ifc_xref::NativeIdentities,
    counters: IfccadIdCounters,
    entities: HashMap<Handle, u64>,
    layers: Kept<u64>,
    layouts: HashMap<Handle, u64>,
    blocks: Kept<u64>,
    patterns: Kept<IfccadLinePatternId>,
    roots: HashMap<Handle, (IfccadPreservationRecordId, Vec<IfccadPreservationBinding>)>,
    packages: Packages,
}

impl SavedIdentities {
    /// `document` is the one the writer has with a handle for every entry.
    pub(in crate::ifccad_format) fn from_writer(writer: &Writer<'_>, document: &Document) -> Self {
        let entities = writer.entity_ids.clone();
        let layers = (document.layers.iter())
            .filter_map(|layer| {
                let id = writer.layers.get(&layer.name.to_ascii_lowercase())?;
                Some((layer.handle, layer.name.as_str(), *id))
            })
            .collect();
        let blocks = (document.block_records.iter())
            .filter_map(|record| {
                let id = (*writer.blocks.get(&record.name.to_ascii_lowercase())?)?;
                Some((record.handle, record.name.as_str(), id))
            })
            .collect();
        let patterns = (document.line_types.iter())
            .filter_map(|pattern| {
                let id = writer
                    .line_patterns
                    .get(&pattern.name.to_ascii_lowercase())?;
                Some((pattern.handle, pattern.name.as_str(), *id))
            })
            .collect();
        let handles: HashMap<_, _> = entities.iter().map(|(&h, &id)| (id, h)).collect();
        let roots = writer
            .drawing
            .preservation
            .iter()
            .flat_map(|p| &p.records)
            .filter_map(|record| {
                let Some(IfccadPreservationTarget::Entity(id)) = record.subject else {
                    return None;
                };
                handles
                    .get(&id)
                    .map(|&handle| (handle, (record.id, record.bindings.clone())))
            })
            .collect();
        Self {
            ifc_identities: crate::ifccad_format::ifc_xref::NativeIdentities::capture(
                &writer.drawing,
                writer.ifc_xrefs.clone(),
            ),
            polyline_supplements: crate::ifccad_format::polyline_supplement::State::from_writer(
                writer,
            ),
            file_sources: writer.file_sources.clone(),
            external_source_history: writer
                .external_sources
                .iter()
                .filter_map(|(&h, id)| {
                    let source = writer
                        .drawing
                        .external_sources
                        .iter()
                        .find(|s| s.id == *id)?;
                    let record = writer
                        .document
                        .block_records
                        .iter()
                        .find(|b| b.handle == h)?;
                    Some(((h, record.xref_path.clone()), source.clone()))
                })
                .collect(),
            external_sources: writer
                .external_sources
                .iter()
                .filter_map(|(&h, id)| {
                    writer
                        .drawing
                        .external_sources
                        .iter()
                        .find(|s| s.id == *id)
                        .map(|s| (h, s.clone()))
                })
                .collect(),
            counters: writer.drawing.id_counters,
            entities,
            layers,
            layouts: writer.layout_ids.clone(),
            blocks,
            patterns,
            roots,
            packages: writer.packages.clone(),
        }
    }
}
