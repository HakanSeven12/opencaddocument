//! One number per object: the id an object has in IFCCAD is its CAD handle.
//!
//! Application data, draw order, clips and associations name objects by
//! handle, inside the drawing and in files next to it. Those references stay
//! true only when an object keeps its number through a save and a reopen.

use super::*;
use acadrust::objects::ObjectType;
use acadrust::tables::{AppId, BlockRecord};
use std::collections::HashSet;

/// Handles below this belong to the tables of a new document. A drawing that
/// says which handles its own tables have can use them for anything.
const FIRST_HANDLE: u64 = 0x10;
/// What [`named_records`] calls the tables and the dictionary of all objects.
const TABLE: &str = "TABLE/";
const ROOT: &str = "ROOT";
pub(super) const BLOCK: &str = "BLOCK_RECORD/";
/// Numbers from here on would leave the document no room to number new objects.
const HANDLE_LIMIT: u64 = 1 << 63;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Domain {
    Entity,
    Block,
    Layer,
    Layout,
    LinePattern,
    TextStyle,
    DimensionStyle,
    TableStyle,
    MultiLeaderStyle,
    AnnotationScale,
    AnnotationView,
    Ucs,
    ModelWindow,
    Record,
}

/// Which ids of a drawing its CAD document can use as handles.
#[derive(Clone, Debug)]
pub(super) struct Identities {
    /// Ids whose number another object has, or that cannot be a handle.
    displaced: HashSet<(Domain, u64)>,
    /// The first handle no id of the drawing uses or has used.
    first_free: u64,
    /// Handles of records IFCCAD has no id for, and of those every new
    /// document has, by [`named_records`]'s names in lower case.
    known: HashMap<String, Handle>,
    /// Whether the drawing says which of those records there were.
    names_records: bool,
}

impl Default for Identities {
    fn default() -> Self {
        Self {
            displaced: HashSet::new(),
            first_free: FIRST_HANDLE,
            known: HashMap::new(),
            names_records: false,
        }
    }
}

impl Identities {
    pub(super) fn plan(drawing: &IfccadDocument) -> Self {
        let mut plan = Self::default();
        let mut taken = HashSet::new();
        let named = records::named_handles(drawing);
        let first = match named.iter().any(|(name, _)| name.starts_with(TABLE)) {
            true => 1,
            false => FIRST_HANDLE,
        };
        for (domain, id) in ids(drawing) {
            if !(first..HANDLE_LIMIT).contains(&id) || !taken.insert(id) {
                plan.displaced.insert((domain, id));
            } else {
                plan.first_free = plan.first_free.max(id + 1);
            }
        }
        for next in counters(&drawing.id_counters) {
            if next < HANDLE_LIMIT {
                plan.first_free = plan.first_free.max(next);
            }
        }
        for (name, id) in named {
            plan.names_records = true;
            if (first..HANDLE_LIMIT).contains(&id) && taken.insert(id) {
                plan.first_free = plan.first_free.max(id + 1);
                plan.known.insert(name.to_lowercase(), Handle::new(id));
            }
        }
        for (domain, name, id) in named_ids(drawing) {
            let handle = plan.handle(domain, id);
            if !handle.is_null() {
                plan.known.insert(name.to_lowercase(), handle);
            }
        }
        // A new document has its tables under low numbers, which an object of
        // the drawing may have.
        for (name, handle) in named_records(&Document::new()) {
            let name = name.to_lowercase();
            if is_fixed(&name) && !plan.known.contains_key(&name) && taken.contains(&handle.value())
            {
                plan.known.insert(name, Handle::new(plan.first_free));
                plan.first_free += 1;
            }
        }
        plan
    }

    /// Whether an object of the drawing gets another number in the document.
    pub(super) fn renumbers(&self) -> bool {
        !self.displaced.is_empty()
    }

    /// The handle of the record `name` stands for, new when the drawing does
    /// not say.
    pub(super) fn own(&self, document: &mut Document, name: &str) -> Handle {
        match self.known.get(&name.to_lowercase()) {
            Some(handle) => *handle,
            None => document.allocate_handle(),
        }
    }

    /// Give a block IFCCAD holds as a reference to a file the handles it had.
    pub(super) fn own_block(&self, document: &mut Document, record: &mut BlockRecord) {
        let name = format!("{BLOCK}{}", record.name);
        record.handle = self.own(document, &name);
        record.block_entity_handle = self.own(document, &format!("{name}/BLOCK"));
        record.block_end_handle = self.own(document, &format!("{name}/ENDBLK"));
    }

    /// A new document, with the records it starts with under the handles they
    /// have in `drawing`.
    pub(super) fn new_document(&self, drawing: &IfccadDocument) -> Document {
        let mut document = Document::new();
        document.header.handle_seed = self.first_free;
        let applications: Vec<String> = (document.app_ids.iter())
            .map(|application| application.name.clone())
            .filter(|name| self.lacks(&format!("APPID/{name}")))
            .collect();
        for name in applications {
            document.app_ids.remove(&name);
        }
        let sheet = layout::layout_handle(&document, document.header.paper_space_block_handle);
        let first = drawing
            .paper_layouts
            .iter()
            .min_by_key(|paper| paper.tab_index);
        if let (Some(sheet), Some(first)) = (sheet, first) {
            layout::rename_layout(&mut document, sheet, &first.name);
        }
        let moves = named_records(&document)
            .into_iter()
            .filter(|(name, _)| {
                let name = name.to_lowercase();
                !is_fixed(&name) || self.known.contains_key(&name)
            })
            .map(|(name, handle)| (handle, self.own(&mut document, &name)))
            .collect();
        renumber(&mut document, &moves);
        for name in records::applications(drawing) {
            if !document.app_ids.contains(name) {
                let mut application = AppId::new(name);
                application.handle = self.own(&mut document, &format!("APPID/{name}"));
                document.app_ids.add_or_replace(application);
            }
        }
        document
    }

    /// Give the objects the conversion made again the handles they had.
    pub(super) fn settle_objects(&self, document: &mut Document) {
        let moves = named_records(document)
            .into_iter()
            .filter(|(name, _)| is_made_again(name))
            .filter_map(|(name, handle)| Some((handle, *self.known.get(&name.to_lowercase())?)))
            .collect();
        renumber(document, &moves);
    }

    /// Give the records of a layout just added the handles the drawing has
    /// for them.
    pub(super) fn settle_layout(&self, document: &mut Document, name: &str) {
        let name = format!("layout/{name}").to_lowercase();
        let moves = named_records(document)
            .into_iter()
            .filter_map(|(record, handle)| {
                let record = record.to_lowercase();
                let rest = record.strip_prefix(&name)?;
                let known = self.known.get(&record)?;
                (rest.is_empty() || rest.starts_with('/')).then_some((handle, *known))
            })
            .collect();
        renumber(document, &moves);
    }

    /// Whether the document the drawing was saved from had no record `name`.
    pub(super) fn lacks(&self, name: &str) -> bool {
        self.names_records && !self.known.contains_key(&name.to_lowercase())
    }

    pub(super) fn layout(&self, name: &str) -> Option<Handle> {
        self.known
            .get(&format!("layout/{name}").to_lowercase())
            .copied()
    }

    /// These, without the handles more than one object of a kind has in a
    /// damaged document.
    pub(super) fn unique_in(mut self, document: &Document) -> Self {
        let mut seen = HashSet::new();
        for found in handles(document) {
            if !seen.insert(found) {
                self.displaced.insert((found.0, found.1.value()));
            }
        }
        self
    }

    /// Take `id` for an object without the handle that it reads as.
    pub(super) fn displace(&mut self, domain: Domain, id: u64) {
        self.displaced.insert((domain, id));
    }

    /// The handle for `id`, or a null handle when it needs a new one.
    pub(super) fn handle(&self, domain: Domain, id: u64) -> Handle {
        match self.displaced.contains(&(domain, id)) {
            true => Handle::NULL,
            false => Handle::new(id),
        }
    }

    /// The id for the object at `handle`, unless it needs a new one.
    pub(super) fn id(&self, domain: Domain, handle: Handle) -> Option<u64> {
        let id = handle.value();
        ((1..HANDLE_LIMIT).contains(&id) && !self.displaced.contains(&(domain, id))).then_some(id)
    }

    /// The handle for `id`, moving the document's own object at `existing`
    /// there when it stands for the same thing.
    pub(super) fn place(
        &self,
        document: &mut Document,
        domain: Domain,
        id: u64,
        existing: Option<Handle>,
    ) -> Handle {
        let claimed = self.handle(domain, id);
        match existing {
            Some(existing) if claimed.is_null() => existing,
            Some(existing) => {
                renumber(document, &HashMap::from([(existing, claimed)]));
                claimed
            }
            None if claimed.is_null() => document.allocate_handle(),
            None => claimed,
        }
    }
}

pub(super) fn ids(drawing: &IfccadDocument) -> impl Iterator<Item = (Domain, u64)> + '_ {
    let entities = drawing
        .model
        .entities
        .iter()
        .chain(drawing.paper_layouts.iter().flat_map(|p| &p.entities))
        .chain(drawing.blocks.iter().flat_map(|b| &b.entities));
    let entity_ids = entities.flat_map(|entity| {
        let attributes = match entity.as_native().map(|e| &e.kind) {
            Some(IfccadEntityKind::BlockInstance { attributes, .. }) => attributes.as_slice(),
            _ => &[],
        };
        std::iter::once(entity.id()).chain(attributes.iter().map(|a| a.id))
    });
    let of = |domain: Domain| move |id: u64| (domain, id);
    entity_ids
        .map(of(Domain::Entity))
        .chain(records::ids(drawing).map(of(Domain::Record)))
        .chain(drawing.blocks.iter().map(|v| v.id).map(of(Domain::Block)))
        .chain(drawing.layers.iter().map(|v| v.id).map(of(Domain::Layer)))
        .chain(
            std::iter::once(drawing.model.id)
                .chain(drawing.paper_layouts.iter().map(|v| v.id))
                .map(of(Domain::Layout)),
        )
        .chain(
            drawing
                .line_patterns
                .iter()
                .map(|v| v.id.0)
                .map(of(Domain::LinePattern)),
        )
        .chain(
            drawing
                .text_styles
                .iter()
                .map(|v| v.id.0)
                .map(of(Domain::TextStyle)),
        )
        .chain(
            drawing
                .dimension_styles
                .iter()
                .map(|v| v.id.0)
                .map(of(Domain::DimensionStyle)),
        )
        .chain(
            drawing
                .table_styles
                .iter()
                .map(|v| v.id.0)
                .map(of(Domain::TableStyle)),
        )
        .chain(
            drawing
                .multi_leader_styles
                .iter()
                .map(|v| v.id.0)
                .map(of(Domain::MultiLeaderStyle)),
        )
        .chain(
            drawing
                .annotation_scales
                .iter()
                .map(|v| v.id.0)
                .map(of(Domain::AnnotationScale)),
        )
        .chain(
            drawing
                .annotation_views
                .iter()
                .map(|v| v.id.0)
                .map(of(Domain::AnnotationView)),
        )
        .chain(
            drawing
                .ucs_definitions
                .iter()
                .map(|v| v.id.0)
                .map(of(Domain::Ucs)),
        )
        .chain(
            drawing
                .model_windows
                .iter()
                .map(|v| v.id.0)
                .map(of(Domain::ModelWindow)),
        )
}

/// Every handle of the document's objects that can become an id.
fn handles(document: &Document) -> impl Iterator<Item = (Domain, Handle)> + '_ {
    let entities = document.entities().flat_map(|entity| {
        let attributes = match entity {
            EntityType::Insert(insert) => insert.attributes.as_slice(),
            _ => &[],
        };
        std::iter::once(entity.common().handle).chain(attributes.iter().map(|a| a.common.handle))
    });
    let of = |domain: Domain| move |handle: Handle| (domain, handle);
    entities
        .map(of(Domain::Entity))
        .chain(document.objects.keys().copied().map(of(Domain::Record)))
        .chain(
            document
                .layers
                .iter()
                .map(|v| v.handle)
                .map(of(Domain::Layer)),
        )
        .chain(
            document
                .line_types
                .iter()
                .map(|v| v.handle)
                .map(of(Domain::LinePattern)),
        )
        .chain(
            document
                .text_styles
                .iter()
                .map(|v| v.handle)
                .map(of(Domain::TextStyle)),
        )
        .chain(
            document
                .dim_styles
                .iter()
                .map(|v| v.handle)
                .map(of(Domain::DimensionStyle)),
        )
        .chain(
            document
                .block_records
                .iter()
                .map(|v| v.handle)
                .map(of(Domain::Block)),
        )
        .chain(document.ucss.iter().map(|v| v.handle).map(of(Domain::Ucs)))
        .chain(
            document
                .views
                .iter()
                .map(|v| v.handle)
                .map(of(Domain::AnnotationView)),
        )
        .chain(
            document
                .vports
                .iter()
                .map(|v| v.handle)
                .map(of(Domain::ModelWindow)),
        )
}

/// The allocation counters of the ids that are handles.
fn counters(counters: &ifccad::IfccadIdCounters) -> [u64; 13] {
    [
        counters.next_entity_id,
        counters.next_block_id,
        counters.next_layer_id,
        counters.next_layout_id,
        counters.next_line_pattern_id,
        counters.next_text_style_id,
        counters.next_dimension_style_id,
        counters.next_table_style_id,
        counters.next_multi_leader_style_id,
        counters.next_annotation_scale_id,
        counters.next_annotation_view_id,
        counters.next_ucs_id,
        counters.next_model_window_id,
    ]
}

/// Whether the header says which drawing this is: a fingerprint or the moment
/// it was made.
pub(super) fn has_identity(document: &Document) -> bool {
    let header = &document.header;
    !header.fingerprint_guid.trim().is_empty() || header.universal_create_date_julian != 0.0
}

/// The number a drawing keeps for life, from the fingerprint it already has.
///
/// Files of one project are composed by path, and handles are only unique
/// within a drawing, so two drawings must not share the number above them.
pub(super) fn drawing_id(document: &Document) -> u64 {
    use sha2::{Digest, Sha256};
    /// The largest number every JSON reader keeps exact.
    const LIMIT: u64 = (1 << 53) - 1;
    let header = &document.header;
    let fingerprint = match header.fingerprint_guid.trim() {
        "" if !has_identity(document) => return 1,
        "" => header.universal_create_date_julian.to_string(),
        fingerprint => fingerprint.to_ascii_uppercase(),
    };
    let digest = Sha256::digest(fingerprint.as_bytes());
    let bytes = digest[..8].try_into().expect("eight bytes of the digest");
    (u64::from_be_bytes(bytes) & LIMIT).max(1)
}

/// Number new ids above every handle the document has used, so a deleted
/// object's number never returns as another object.
pub(super) fn raise_counters(document: &Document, counters: &mut ifccad::IfccadIdCounters) {
    let next = next_handle(document);
    for counter in [
        &mut counters.next_entity_id,
        &mut counters.next_block_id,
        &mut counters.next_layer_id,
        &mut counters.next_layout_id,
        &mut counters.next_line_pattern_id,
        &mut counters.next_text_style_id,
        &mut counters.next_dimension_style_id,
        &mut counters.next_table_style_id,
        &mut counters.next_multi_leader_style_id,
        &mut counters.next_annotation_scale_id,
        &mut counters.next_annotation_view_id,
        &mut counters.next_ucs_id,
        &mut counters.next_model_window_id,
    ] {
        *counter = (*counter).max(next);
    }
}

/// The first handle above every one in the document. The document's own
/// counter can lag behind the records of a damaged file.
pub(super) fn next_handle(document: &Document) -> u64 {
    handles(document)
        .map(|(_, handle)| handle.value())
        .filter(|handle| *handle < HANDLE_LIMIT)
        .max()
        .map_or(FIRST_HANDLE, |highest| highest + 1)
        .max(document.next_handle())
        .max(document.header.handle_seed)
}

/// Whether every document has the record of this lower-case name: a table or
/// the root dictionary.
fn is_fixed(name: &str) -> bool {
    [TABLE, ROOT]
        .iter()
        .any(|own| name.starts_with(&own.to_lowercase()))
}

/// Whether the conversion makes the object of this name again: the list of
/// annotation scales, the drawing variables, and what is kept of the file.
pub(super) fn is_made_again(name: &str) -> bool {
    let name = name.to_lowercase();
    let mut steps = name.split('/');
    steps.next() == Some("object")
        && match steps.next() {
            Some("acad_scalelist") => steps.next().is_none(),
            Some("acdbvariabledictionary" | "ifcx") => true,
            _ => false,
        }
}

/// What a CAD document holds besides the objects IFCCAD numbers, by names a
/// next conversion finds it back under.
pub(super) fn named_records(document: &Document) -> Vec<(String, Handle)> {
    let mut records = Vec::new();
    let mut add = |name: String, handle: Handle| {
        if !handle.is_null() {
            records.push((name, handle));
        }
    };
    add(ROOT.to_owned(), document.header.named_objects_dict_handle);
    for (name, handle) in records::table_handles(document) {
        add(format!("{TABLE}{name}"), handle);
    }
    for layer in document.layers.iter() {
        add(format!("LAYER/{}", layer.name), layer.handle);
    }
    for pattern in document.line_types.iter() {
        add(format!("LTYPE/{}", pattern.name), pattern.handle);
    }
    for style in document.text_styles.iter() {
        let name = match style.is_shape_file {
            true => shape_file(&style.font_file),
            false => format!("STYLE/{}", style.name),
        };
        add(name, style.handle);
    }
    for style in document.dim_styles.iter() {
        add(format!("DIMSTYLE/{}", style.name), style.handle);
    }
    for application in document.app_ids.iter() {
        add(format!("APPID/{}", application.name), application.handle);
    }
    for window in document.vports.iter() {
        add(format!("VPORT/{}", window.name), window.handle);
    }
    for block in document.block_records.iter() {
        let name = match document.objects.get(&block.layout) {
            Some(ObjectType::Layout(layout)) => {
                let name = format!("LAYOUT/{}", layout.name);
                add(name.clone(), layout.handle);
                add(format!("{name}/BLOCK_RECORD"), block.handle);
                let sheet = layout::overall_viewport(document, layout);
                add(format!("{name}/VIEWPORT"), sheet.unwrap_or_default());
                name
            }
            _ => {
                let name = format!("{BLOCK}{}", block.name);
                add(name.clone(), block.handle);
                name
            }
        };
        add(format!("{name}/BLOCK"), block.block_entity_handle);
        add(format!("{name}/ENDBLK"), block.block_end_handle);
    }
    let children = |handle: Handle| match document.objects.get(&handle) {
        Some(ObjectType::Dictionary(dictionary)) => dictionary.entries.as_slice(),
        Some(ObjectType::DictionaryWithDefault(dictionary)) => dictionary.entries.as_slice(),
        _ => &[],
    };
    for (name, handle) in children(document.header.named_objects_dict_handle) {
        add(format!("OBJECT/{name}"), *handle);
        if name != "ACAD_LAYOUT" {
            for (entry, handle) in children(*handle) {
                add(format!("OBJECT/{name}/{entry}"), *handle);
            }
        }
    }
    records
}

pub(super) fn shape_file(path: &str) -> String {
    format!("SHAPE/{path}")
}

/// The ids of `drawing` whose object [`named_records`] names as well.
fn named_ids(drawing: &IfccadDocument) -> impl Iterator<Item = (Domain, String, u64)> + '_ {
    let of =
        |domain: Domain, kind: &str, name: &str, id: u64| (domain, format!("{kind}/{name}"), id);
    let layers = drawing.layers.iter();
    let patterns = drawing.line_patterns.iter();
    let texts = drawing.text_styles.iter();
    let dimensions = drawing.dimension_styles.iter();
    let tables = drawing.table_styles.iter();
    let leaders = drawing.multi_leader_styles.iter();
    let papers = drawing.paper_layouts.iter();
    let windows = drawing.model_windows.iter();
    layers
        .map(move |v| of(Domain::Layer, "LAYER", &v.name, v.id))
        .chain(patterns.map(move |v| of(Domain::LinePattern, "LTYPE", &v.name, v.id.0)))
        .chain(texts.map(move |v| of(Domain::TextStyle, "STYLE", &v.name, v.id.0)))
        .chain(dimensions.map(move |v| of(Domain::DimensionStyle, "DIMSTYLE", &v.name, v.id.0)))
        .chain(tables.map(move |v| {
            of(
                Domain::TableStyle,
                "OBJECT/ACAD_TABLESTYLE",
                &v.settings.name,
                v.id.0,
            )
        }))
        .chain(leaders.map(move |v| {
            of(
                Domain::MultiLeaderStyle,
                "OBJECT/ACAD_MLEADERSTYLE",
                &v.name,
                v.id.0,
            )
        }))
        .chain(windows.map(move |v| of(Domain::ModelWindow, "VPORT", "*Active", v.id.0)))
        .chain([of(Domain::Layout, "LAYOUT", "Model", drawing.model.id)])
        .chain(papers.map(move |v| of(Domain::Layout, "LAYOUT", &v.name, v.id)))
        .chain(
            records::named_objects(drawing)
                .into_iter()
                .map(move |(name, id)| of(Domain::Record, "OBJECT", &name, id)),
        )
}

/// Give records of a document without entities other handles, all at once.
pub(super) fn renumber(document: &mut Document, moves: &HashMap<Handle, Handle>) {
    if moves.iter().all(|(old, new)| old == new) {
        return;
    }
    let at = |handle: &mut Handle| {
        if let Some(new) = moves.get(handle) {
            *handle = *new;
        }
    };
    let header = &mut document.header;
    for handle in [
        &mut header.current_layer_handle,
        &mut header.current_linetype_handle,
        &mut header.current_text_style_handle,
        &mut header.current_dimstyle_handle,
        &mut header.current_multiline_style_handle,
        &mut header.dim_text_style_handle,
        &mut header.dim_linetype_handle,
        &mut header.dim_linetype1_handle,
        &mut header.dim_linetype2_handle,
        &mut header.continuous_linetype_handle,
        &mut header.bylayer_linetype_handle,
        &mut header.byblock_linetype_handle,
        &mut header.model_space_block_handle,
        &mut header.paper_space_block_handle,
        &mut header.named_objects_dict_handle,
        &mut header.acad_group_dict_handle,
        &mut header.acad_mlinestyle_dict_handle,
        &mut header.acad_layout_dict_handle,
        &mut header.acad_plotsettings_dict_handle,
        &mut header.acad_plotstylename_dict_handle,
        &mut header.acad_material_dict_handle,
        &mut header.acad_color_dict_handle,
        &mut header.acad_visualstyle_dict_handle,
    ] {
        at(handle);
    }
    (document.layers.iter_mut()).for_each(|v| at(&mut v.handle));
    let tables: Vec<_> = records::table_handles(document).collect();
    for (name, handle) in tables {
        if let Some(new) = moves.get(&handle) {
            records::set_table_handle(document, name, *new);
        }
    }
    (document.line_types.iter_mut()).for_each(|v| at(&mut v.handle));
    (document.text_styles.iter_mut()).for_each(|v| at(&mut v.handle));
    (document.app_ids.iter_mut()).for_each(|v| at(&mut v.handle));
    (document.vports.iter_mut()).for_each(|v| at(&mut v.handle));
    for style in document.dim_styles.iter_mut() {
        at(&mut style.handle);
        at(&mut style.dimtxsty_handle);
    }
    for block in document.block_records.iter_mut() {
        at(&mut block.handle);
        at(&mut block.block_entity_handle);
        at(&mut block.block_end_handle);
        at(&mut block.layout);
    }
    let objects = std::mem::take(&mut document.objects);
    document.objects = objects
        .into_iter()
        .map(|(mut key, mut object)| {
            at(&mut key);
            match &mut object {
                ObjectType::Dictionary(dictionary) => {
                    at(&mut dictionary.handle);
                    at(&mut dictionary.owner);
                    dictionary
                        .entries
                        .iter_mut()
                        .for_each(|(_, entry)| at(entry));
                }
                ObjectType::DictionaryWithDefault(dictionary) => {
                    at(&mut dictionary.handle);
                    at(&mut dictionary.owner);
                    at(&mut dictionary.default_handle);
                    dictionary
                        .entries
                        .iter_mut()
                        .for_each(|(_, entry)| at(entry));
                }
                ObjectType::DictionaryVariable(variable) => {
                    at(&mut variable.handle);
                    at(&mut variable.owner_handle);
                }
                ObjectType::Scale(scale) => at(&mut scale.owner_handle),
                ObjectType::XRecord(record) => {
                    at(&mut record.handle);
                    at(&mut record.owner);
                }
                ObjectType::PlaceHolder(holder) => {
                    at(&mut holder.handle);
                    at(&mut holder.owner);
                }
                ObjectType::Layout(layout) => {
                    at(&mut layout.handle);
                    at(&mut layout.owner);
                    at(&mut layout.block_record);
                    layout.reactors.iter_mut().for_each(at);
                }
                ObjectType::MLineStyle(style) => {
                    at(&mut style.handle);
                    at(&mut style.owner);
                }
                ObjectType::MultiLeaderStyle(style) => {
                    at(&mut style.handle);
                    at(&mut style.owner_handle);
                    style.text_style_handle.iter_mut().for_each(at);
                }
                ObjectType::TableStyle(style) => {
                    at(&mut style.handle);
                    at(&mut style.owner_handle);
                    for row in [
                        &mut style.data_row_style,
                        &mut style.header_row_style,
                        &mut style.title_row_style,
                    ] {
                        row.text_style_handle.iter_mut().for_each(at);
                    }
                }
                _ => {}
            }
            (key, object)
        })
        .collect();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_document_keeps_no_reference_to_the_handles_it_started_with() {
        let mut document = Document::new();
        let own = named_records(&document);
        let highest = own.iter().map(|(_, handle)| handle.value()).max().unwrap();
        let moves = own
            .iter()
            .map(|(_, handle)| (*handle, Handle::new(handle.value() + 0x1000)))
            .collect();
        renumber(&mut document, &moves);
        let text = format!("{document:?}");
        for old in 1..=highest {
            let old = format!("Handle({old})");
            let at = text.find(&old).unwrap_or(text.len());
            let context = &text[at.saturating_sub(120)..(at + 20).min(text.len())];
            assert!(at == text.len(), "{old} is still in use: {context}");
        }
    }
}
