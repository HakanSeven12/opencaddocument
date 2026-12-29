//! Guarded source-form metadata beside native editable planar geometry.
use super::*;
use crate::entities::Polyline2D;
use crate::selection::{
    CaptureRequest, DocumentSelection, SelectionErrorKind, SelectionPayload, SelectionRecordKey,
    SelectionRecordKind,
};
use ifccad::*;
use std::collections::BTreeMap;
mod guard;
mod wire;
use guard::{correspondence, Eligibility};
use wire::PolylineBaseline;

const REVISION: &str = "polyline2d-supplement-1";
const SCHEMA: &str = "opencaddocument.polyline2d-supplement";
const PREDICATE: &str = "opencaddocument.polyline2d-correspondence";
fn error(message: impl std::fmt::Display) -> Error {
    annotation::invalid(&format!("polyline supplement: {message}"))
}
pub(super) fn is_source(source: &IfccadPreservationSource) -> bool {
    source.provider == "opencaddocument"
        && source
            .provider_revision
            .strip_prefix("polyline2d-supplement-")
            .is_some_and(|s| {
                s.parse::<u32>()
                    .ok()
                    .is_some_and(|n| n != 0 && n.to_string() == s)
            })
}
#[derive(Clone, Debug)]
struct Snapshot {
    original: Polyline2D,
    baseline: PolylineBaseline,
}

pub(super) fn check(
    record: &IfccadPreservationRecord,
    source: &IfccadPreservationSource,
) -> Result<Option<u64>, Error> {
    Ok(if snapshot(record, source)?.is_some() {
        match record.bindings[0].target {
            IfccadPreservationTarget::Entity(id) => Some(id),
            _ => unreachable!("known snapshot checks its binding"),
        }
    } else {
        None
    })
}
fn snapshot(
    record: &IfccadPreservationRecord,
    source: &IfccadPreservationSource,
) -> Result<Option<Snapshot>, Error> {
    let payload = record
        .payload
        .as_ref()
        .ok_or_else(|| error("missing inline payload"))?;
    if !is_source(source)
        || record.source_id != source.id
        || record.role != IfccadPreservationRole::Supplement
        || record.category != IfccadPreservationCategory::Entity
        || record.representation != IfccadPreservationRepresentation::CodecTyped
        || record.subject.is_some()
        || record.storage_backing.is_some()
        || payload.schema != SCHEMA
        || payload.kind != IfccadPreservationPayloadKind::AdapterSnapshot
    {
        return Err(error(format!("unsupported record {}", record.id.0)));
    }
    // Future family revisions/payloads are opaque transport. No future bytes are parsed.
    if source.provider_revision != REVISION || payload.version != 1 {
        return Ok(None);
    }
    let ([binding], [condition]) = (record.bindings.as_slice(), record.conditions.as_slice())
    else {
        return Err(error("expected one binding and condition"));
    };
    if binding.slot != "native-polyline"
        || binding.source_key != record.source_key
        || !matches!(binding.target,IfccadPreservationTarget::Entity(id) if id!=0)
        || condition.target != binding.target
        || condition.predicate != PREDICATE
    {
        return Err(error("binding/condition disagrees with source root"));
    }
    if condition.version == 1 {
        crate::selection_storage::supplement_budget(&payload.bytes, &condition.baseline)
            .map_err(error)?;
    }
    let (version, selection) =
        crate::selection_storage::decode_versioned(&payload.bytes).map_err(error)?;
    if version != 5 || selection.roots().len() != 1 || selection.namespace() != source.id {
        return Err(error("expected one V5 source root"));
    }
    let root = selection.roots()[0];
    if record.source_key != format!("{}/entity/{}", source.id, root.handle.value()) {
        return Err(error("source root key mismatch"));
    }
    let original = selection
        .records()
        .iter()
        .find_map(|r| match &r.payload {
            SelectionPayload::Entity(e) if r.key == root => match e.as_ref() {
                EntityType::Polyline2D(p) => Some(p.clone()),
                _ => None,
            },
            _ => None,
        })
        .ok_or_else(|| error("snapshot root must be classic Polyline2D"))?;
    if condition.version != 1 {
        return Ok(None);
    }
    let baseline = PolylineBaseline::decode(&payload.bytes, &condition.baseline)?;
    if baseline.vertices.len() != original.vertices.len()
        || baseline
            != PolylineBaseline::from_projected(&project(&super::classic_polyline_kind(
                &original,
            )?)?)?
    {
        return Err(error(
            "baseline disagrees with original production projection",
        ));
    }
    Ok(Some(Snapshot {
        original: *original,
        baseline,
    }))
}
fn project(kind: &IfccadEntityKind) -> Result<LwPolyline, Error> {
    match super::entity_in(kind, &Names::default(), &mut Losses::default()) {
        Some(EntityType::LwPolyline(p)) => Ok(p),
        _ => Err(error("expected projected planar polyline")),
    }
}
fn append(
    writer: &mut Writer<'_>,
    source: IfccadPreservationSource,
    record: IfccadPreservationRecord,
) -> Result<(), Error> {
    let envelope = writer
        .drawing
        .preservation
        .get_or_insert_with(selection_preservation::empty_preservation);
    if envelope.records.iter().any(|r| r.id == record.id) {
        return Err(error("record identity collision"));
    }
    match envelope.sources.iter().find(|s| s.id == source.id) {
        Some(s) if s != &source => return Err(error("source identity collision")),
        Some(_) => {}
        None => envelope.sources.push(source),
    }
    envelope.records.push(record);
    Ok(())
}
pub(super) fn capture(
    writer: &mut Writer<'_>,
    entity: &EntityType,
    id: u64,
    kind: &IfccadEntityKind,
) -> Result<(), Error> {
    let old = writer
        .roundtrip
        .and_then(|c| c.polyline_supplements.by_handle(entity.common().handle));
    let (record_id, source) = if let Some(old) = old {
        (old.record.id, old.source.clone())
    } else {
        let record_id = writer
            .drawing
            .id_counters
            .allocate_preservation_record_id()?;
        (
            record_id,
            IfccadPreservationSource {
                id: format!(
                    "polyline-supplement-{}-{}",
                    writer.drawing.drawing_id, record_id.0
                ),
                provider: "opencaddocument".into(),
                provider_revision: REVISION.into(),
                origin: IfccadPreservationOrigin::CadDocument,
                source_version: None,
            },
        )
    };
    let mut request = CaptureRequest::new(&source.id, vec![entity.common().handle]);
    let layer = writer
        .document
        .layers
        .get(&entity.common().layer)
        .ok_or_else(|| error("missing source layer"))?;
    request.external.insert(SelectionRecordKey {
        kind: SelectionRecordKind::Layer,
        handle: layer.handle,
    });
    let selection = match DocumentSelection::capture(writer.document, &request) {
        Ok(captured) => captured.selection,
        // Content capture cannot carry (XDATA, a reactor, a resource) leaves
        // the native polyline without its source form, named as a loss.
        Err(e) if e.kind == SelectionErrorKind::UnsupportedContent => {
            writer.losses.located_loss(
                entity.common().handle,
                format!(
                    "classic POLYLINE source form not preserved, direct CAD return uses LWPOLYLINE: {}",
                    e.message
                ),
            );
            return Ok(());
        }
        Err(e) => return Err(error(e)),
    };
    let bytes = crate::selection_storage::encode(&selection).map_err(error)?;
    let baseline = PolylineBaseline::from_projected(&project(kind)?)?.encode()?;
    crate::selection_storage::supplement_budget(&bytes, &baseline).map_err(error)?;
    let source_key = format!("{}/entity/{}", source.id, entity.common().handle.value());
    let target = IfccadPreservationTarget::Entity(id);
    let record = IfccadPreservationRecord {
        id: record_id,
        source_id: source.id.clone(),
        source_key: source_key.clone(),
        category: IfccadPreservationCategory::Entity,
        role: IfccadPreservationRole::Supplement,
        representation: IfccadPreservationRepresentation::CodecTyped,
        subject: None,
        storage_backing: None,
        dependency_coverage: IfccadPreservationDependencyCoverage::Qualified,
        bindings: vec![IfccadPreservationBinding {
            slot: "native-polyline".into(),
            source_key,
            target,
        }],
        conditions: vec![IfccadPreservationCondition {
            target,
            predicate: PREDICATE.into(),
            version: 1,
            baseline,
        }],
        payload: Some(IfccadPreservationPayload {
            schema: SCHEMA.into(),
            version: 1,
            kind: IfccadPreservationPayloadKind::AdapterSnapshot,
            bytes,
        }),
    };
    check(&record, &source)?;
    append(writer, source, record)
}

#[derive(Clone, Debug)]
struct Entry {
    parent: Option<Handle>,
    source: IfccadPreservationSource,
    record: IfccadPreservationRecord,
}
impl Entry {
    fn known_versions(&self) -> bool {
        self.source.provider_revision == REVISION
            && self.record.payload.as_ref().is_some_and(|p| p.version == 1)
            && matches!(self.record.conditions.as_slice(), [c] if c.version == 1)
    }
}
#[derive(Clone, Debug, Default)]
pub(super) struct State {
    entries: BTreeMap<IfccadPreservationRecordId, Entry>,
}
impl State {
    pub fn from_import(drawing: &IfccadDocument, handles: &HashMap<u64, Handle>) -> Self {
        let mut state = Self::default();
        if let Some(p) = &drawing.preservation {
            for record in &p.records {
                let Some(source) = p
                    .sources
                    .iter()
                    .find(|s| s.id == record.source_id && is_source(s))
                else {
                    continue;
                };
                let parent = match record.bindings.as_slice() {
                    [b] if b.slot == "native-polyline" => match b.target {
                        IfccadPreservationTarget::Entity(id) => handles.get(&id).copied(),
                        _ => None,
                    },
                    _ => None,
                };
                state.entries.insert(
                    record.id,
                    Entry {
                        parent,
                        source: source.clone(),
                        record: record.clone(),
                    },
                );
            }
        }
        state
    }
    pub fn from_writer(writer: &Writer<'_>) -> Self {
        let handles = writer.entity_ids.iter().map(|(&h, &id)| (id, h)).collect();
        Self::from_import(&writer.drawing, &handles)
    }
    pub fn remember(&mut self, saved: Self) {
        for (id, mut entry) in saved.entries {
            if entry.parent.is_none() {
                entry.parent = self.entries.get(&id).and_then(|old| old.parent);
            }
            self.entries.insert(id, entry);
        }
    }
    fn by_handle(&self, handle: Handle) -> Option<&Entry> {
        self.entries
            .values()
            .find(|e| e.parent == Some(handle) && e.known_versions())
    }
    pub fn requires_preserving_save(&self, document: &Document) -> bool {
        self.entries.values().any(|entry| {
            !entry.known_versions()
                || !matches!(
                    entry.parent.and_then(|h| document.get_entity(h)),
                    Some(EntityType::Polyline2D(_))
                )
        })
    }
    pub fn emit(&self, writer: &mut Writer<'_>) -> Result<(), Error> {
        for entry in self.entries.values() {
            if writer
                .drawing
                .preservation
                .as_ref()
                .is_some_and(|p| p.records.iter().any(|r| r.id == entry.record.id))
            {
                continue;
            }
            let mut record = entry.record.clone();
            if let Some(id) = entry
                .parent
                .and_then(|h| writer.entity_ids.get(&h).copied())
            {
                if let [b] = record.bindings.as_mut_slice() {
                    let old_target = b.target;
                    b.target = IfccadPreservationTarget::Entity(id);
                    for condition in &mut record.conditions {
                        if condition.target == old_target {
                            condition.target = b.target;
                        }
                    }
                }
            }
            append(writer, entry.source.clone(), record)?;
        }
        Ok(())
    }
}

/// Reserved only while creating this native import's fresh CAD document.
/// The importer maps all subsequent native IDs through the same monotonic
/// allocator; no caller or arbitrary existing CAD data can enter this interval.
pub(super) struct ImportChildren(BTreeMap<IfccadPreservationRecordId, Vec<Handle>>);

pub(super) fn new_import_document(
    drawing: &IfccadDocument,
) -> Result<(Document, ImportChildren), Error> {
    let mut document = Document::new();
    let state = State::from_import(drawing, &HashMap::new());
    let mut counts = Vec::new();
    let mut total = 0usize;
    for entry in state.entries.values() {
        if let Some(data) = snapshot(&entry.record, &entry.source)? {
            let count =
                crate::selection::polyline2d::child_handle_count(&data.original).map_err(error)?;
            total = total
                .checked_add(count)
                .ok_or_else(|| error("child count overflow"))?;
            counts.push((entry.record.id, count));
        }
    }
    // Use the ordinary checked census on the constructor-owned document,
    // before native tables/leaders/attributes and their mapped handles exist.
    let mut reserved = document
        .try_reserve_handles(total)
        .map_err(error)?
        .into_iter();
    let mut children = BTreeMap::new();
    for (record, count) in counts {
        let handles: Vec<_> = reserved.by_ref().take(count).collect();
        if handles.len() != count {
            return Err(error("incomplete child reservation"));
        }
        children.insert(record, handles);
    }
    Ok((document, ImportChildren(children)))
}

pub(super) fn restore(
    drawing: &IfccadDocument,
    document: &mut Document,
    handles: &HashMap<u64, Handle>,
    losses: &mut Losses,
    context: Option<&mut selection_preservation::IfccadRoundtripContext>,
    children: ImportChildren,
) -> Result<(), Error> {
    let state = State::from_import(drawing, handles);
    for entry in state.entries.values() {
        let data = snapshot(&entry.record, &entry.source)?;
        let result = match (entry.parent, data.as_ref()) {
            (_, None) => Err(error("unknown provider/payload/condition version")),
            (None, _) => Err(error("native target is missing; orphan retained")),
            (Some(parent), Some(data)) => match document.get_entity(parent) {
                Some(EntityType::LwPolyline(current)) => {
                    match correspondence(&data.baseline, current) {
                        Eligibility::Blocked(reason) => Err(error(reason)),
                        _ => children
                            .0
                            .get(&entry.record.id)
                            .ok_or_else(|| error("missing constructor-owned child reservation"))
                            .and_then(|reserved| apply(document, parent, data, reserved)),
                    }
                }
                _ => Err(error("current target is not a native planar polyline")),
            },
        };
        match result {
            Ok(candidate) => *document = candidate,
            Err(reason) => {
                if context.is_none() {
                    return Err(error(format!(
                        "record {} requires an IFCCAD roundtrip context: {reason}",
                        entry.record.id.0
                    )));
                }
                losses.retained.push(Loss {
                    handle: entry.parent,
                    message: format!(
                        "Polyline supplement {} retained without application: {reason}",
                        entry.record.id.0
                    ),
                });
            }
        }
    }
    if let Some(context) = context {
        context.polyline_supplements = state;
    }
    Ok(())
}

fn apply(
    document: &Document,
    parent: Handle,
    snapshot: &Snapshot,
    children: &[Handle],
) -> Result<Document, Error> {
    let Some(EntityType::LwPolyline(current)) = document.get_entity(parent) else {
        return Err(error("missing current planar polyline"));
    };
    let mut value = snapshot.original.clone();
    value.common = current.common.clone();
    value.elevation = current.elevation;
    value.thickness = current.thickness;
    value.normal = current.normal;
    if value.vertices.len() != current.vertices.len() {
        return Err(error("current vertex count changed"));
    }
    for (vertex, live) in value.vertices.iter_mut().zip(&current.vertices) {
        vertex.location.x = live.location.x;
        vertex.location.y = live.location.y;
        vertex.bulge = live.bulge;
    }
    // Source numeric defaults/overrides are retained only when both the native
    // projection and the codec's physical effective-width interpretation agree.
    let current_baseline = PolylineBaseline::from_projected(current)?;
    let projected =
        PolylineBaseline::from_projected(&project(&super::classic_polyline_kind(&value)?)?)?;
    // Compare both CAD kinds through the SAME production projection depth.
    // Comparing a reprojected candidate to an unprojected current value would
    // mistake ordinary oblique frame rounding for a restoration change.
    let expected = PolylineBaseline::from_projected(&project(&super::lw_polyline_kind(current)?)?)?;
    if projected != expected {
        return Err(error("restored projection cannot prove unchanged geometry"));
    }
    if value
        .vertices
        .iter()
        .zip(&current_baseline.widths)
        .any(|(v, width)| {
            let start = if v.start_width == 0.0 {
                value.start_width
            } else {
                v.start_width
            };
            let end = if v.end_width == 0.0 {
                value.end_width
            } else {
                v.end_width
            };
            [start.to_bits(), end.to_bits()] != *width
        })
    {
        return Err(error(
            "source width metadata cannot prove unchanged effective geometry",
        ));
    }
    let mut value = crate::selection::polyline2d::prepare(
        &value,
        crate::selection::SelectionPlacement::Identity,
    )
    .map_err(error)?;
    crate::selection::polyline2d::assign_child_handles(&mut value, children).map_err(error)?;
    let mut candidate = document.clone();
    *candidate
        .get_entity_mut(parent)
        .ok_or_else(|| error("parent disappeared"))? = EntityType::Polyline2D(Box::new(value));
    Ok(candidate)
}
