use super::{error, frame, Result, SelectionStorageError, SelectionStorageErrorKind as Kind};
use crate::selection::*;
use std::collections::{BTreeMap, BTreeSet};

type LocatedSlot = (SelectionRecordKey, (u8, usize));

fn slot_key(slot: &SelectionSlot) -> (u8, usize) {
    match slot {
        SelectionSlot::Owner => (0, 0),
        SelectionSlot::Layer => (1, 0),
        SelectionSlot::LineType => (2, 0),
        SelectionSlot::MLineStyle => (3, 0),
        SelectionSlot::StyleElementLineType(i) => (4, *i),
        SelectionSlot::StyleRegistration => (5, 0),
    }
}

fn at(path: String, message: impl Into<String>) -> SelectionStorageError {
    let mut err = error(Kind::InvalidSelection, message);
    err.path = Some(path);
    err
}

fn record_identity(payload: &SelectionPayload) -> SelectionRecordKey {
    use SelectionRecordKind::*;
    let (kind, handle) = match payload {
        SelectionPayload::Entity(v) => (Entity, v.common().handle),
        SelectionPayload::Line(v) => (Entity, v.common.handle),
        SelectionPayload::MLine(v) => (Entity, v.common.handle),
        SelectionPayload::MLineStyle(v) => (Object, v.handle),
        SelectionPayload::Layer(v) => (Layer, v.handle),
        SelectionPayload::LineType(v) => (LineType, v.handle),
    };
    SelectionRecordKey { kind, handle }
}

fn record_name(payload: &SelectionPayload) -> Option<&str> {
    match payload {
        SelectionPayload::Layer(v) => Some(&v.name),
        SelectionPayload::LineType(v) => Some(&v.name),
        SelectionPayload::MLineStyle(v) => Some(&v.name),
        _ => None,
    }
}

fn source_default(payload: &SelectionPayload) -> bool {
    matches!(payload, SelectionPayload::MLine(v) if v.style_handle.is_none_or(|h| h.is_null()))
}

fn matches_source(req: &SelectionRequirement, handle: Option<Handle>, name: &str) -> bool {
    req.source_handle == handle && req.source_name.as_deref() == Some(name)
}

fn resource_kind(
    payload: &SelectionPayload,
    req: &SelectionRequirement,
) -> std::result::Result<Option<SelectionRecordKind>, &'static str> {
    use crate::selection::references::{describe_payload, EndpointSpec};
    use RequirementDisposition::*;
    let spec = describe_payload(req.source, payload)
        .map_err(|_| "unsupported source payload")?
        .into_iter()
        .find(|s| s.slot == req.slot)
        .ok_or("slot is incompatible with source payload")?;
    let kind = spec.target_kind;
    let (handle, name, inherited) = match spec.endpoint {
        EndpointSpec::Owner { handle: _ } => {
            let c =
                super::super::entity_policy::common(payload).ok_or("owner without root common")?;
            let valid_role = match (&req.disposition, req.source_name.as_deref()) {
                (Context(ContextRole::ModelSpace), Some(name)) => {
                    name.eq_ignore_ascii_case("*Model_Space")
                        && matches!(c.entity_mode, None | Some(0 | 2))
                }
                (Context(ContextRole::PaperSpace), Some(name)) => {
                    super::super::layout::paper_block_name(name) && c.entity_mode == Some(0)
                }
                (Context(ContextRole::BlockDefinition), Some(name)) => {
                    super::super::block_definition::is_definition_name(name)
                        && c.entity_mode == Some(0)
                }
                _ => false,
            };
            return if !c.owner_handle.is_null()
                && req.source_handle == Some(c.owner_handle)
                && valid_role
            {
                Ok(None)
            } else {
                Err("inconsistent block owner requirement")
            };
        }
        EndpointSpec::StyleRegistration { handle, name } => {
            return if matches_source(req, Some(handle), &name)
                && (req.disposition == Missing
                    || (!handle.is_null()
                        && req.disposition == Context(ContextRole::MLineStyleDictionary)))
            {
                Ok(None)
            } else {
                Err("inconsistent MLINESTYLE registration requirement")
            };
        }
        EndpointSpec::Stored { handle, name } => (handle, name, None),
        EndpointSpec::Inheritance { handle, name, role } => (handle, name, Some(role)),
        EndpointSpec::SourceDefault { name } => {
            let handle = req
                .source_handle
                .ok_or("effective MLINESTYLE handle is missing from requirement")?;
            if handle.is_null() && req.disposition != Missing {
                return Err("a null effective style handle requires a missing disposition");
            }
            (Some(handle), name, None)
        }
    };
    if !matches_source(req, handle, &name) {
        return Err("requirement disagrees with the stored source handle or name");
    }
    if let Some(role) = inherited {
        return if req.disposition == Context(role)
            || (req.disposition == Missing && handle.is_some_and(|h| !h.is_null()))
        {
            Ok(None)
        } else {
            Err("inconsistent inherited linetype requirement")
        };
    }
    if matches!(req.disposition, Context(_)) {
        return Err("ordinary resource slot cannot be a contextual role");
    }
    Ok(Some(kind))
}

fn names_match(a: &str, b: &str) -> bool {
    a.chars()
        .flat_map(char::to_uppercase)
        .eq(b.chars().flat_map(char::to_uppercase))
}

pub(super) fn selection(s: &DocumentSelection, version: frame::Version) -> Result<()> {
    if [
        s.roots.len(),
        s.records.len(),
        s.requirements.len(),
        s.report.len(),
    ]
    .into_iter()
    .any(|n| n > frame::COUNT_LIMIT)
        || s.namespace.len() > frame::STRING_LIMIT
    {
        return Err(error(
            Kind::LimitExceeded,
            "selection exceeds top-level storage limits",
        ));
    }
    if s.namespace.trim().is_empty() {
        return Err(at("/namespace".into(), "selection namespace is empty"));
    }
    let has_point = s.records.iter().any(|r| matches!(&r.payload, SelectionPayload::Entity(e) if matches!(e.as_ref(),crate::EntityType::Point(_))));
    if has_point != s.context.point_display.is_some() {
        return Err(at(
            "/context/point_display".into(),
            "Point display context must be present exactly when Point is captured",
        ));
    }
    let mut records = BTreeMap::new();
    let mut identities = BTreeSet::new();
    let mut owned_identities = BTreeSet::new();
    let mut style_dictionary = None;
    for (i, r) in s.records.iter().enumerate() {
        if r.key.handle.is_null()
            || r.key != record_identity(&r.payload)
            || !identities.insert(r.key.handle)
        {
            return Err(at(
                format!("/records/{i}/key"),
                "invalid or duplicate record identity",
            ));
        }
        if let SelectionPayload::Entity(e) = &r.payload {
            if version < frame::Version::V4
                || (version == frame::Version::V4
                    && matches!(e.as_ref(), crate::EntityType::Polyline2D(_)))
                || !super::super::entity_policy::is_typed_root(e)
                || !super::super::entity_policy::retained_common(e.common())
            {
                return Err(at(
                    format!("/records/{i}/payload"),
                    "unsupported generic family or common attachment",
                ));
            }
            super::super::field_coverage::check(e);
            if let crate::EntityType::Polyline2D(value) = e.as_ref() {
                super::super::polyline2d::validate_source_shape(value)
                    .map_err(|m| at(format!("/records/{i}/payload"), m))?;
                for h in super::super::polyline2d::owned_handles(value) {
                    owned_identities.insert(h);
                    if !identities.insert(h) {
                        return Err(at(
                            format!("/records/{i}/payload"),
                            "duplicate owned POLYLINE identity",
                        ));
                    }
                }
            }
        }
        records.insert(r.key, &r.payload);
        if let SelectionPayload::MLineStyle(v) = &r.payload {
            if !v.owner.is_null() && *style_dictionary.get_or_insert(v.owner) != v.owner {
                return Err(at(
                    format!("/records/{i}/payload"),
                    "conflicting contextual owner",
                ));
            }
        }
    }
    let owners = contextual_owners(s, version, &identities, style_dictionary)?;
    let mut roots = BTreeSet::new();
    for (i, &key) in s.roots.iter().enumerate() {
        if key.kind != SelectionRecordKind::Entity
            || !records.contains_key(&key)
            || !roots.insert(key)
        {
            return Err(at(
                format!("/roots/{i}"),
                "root must identify one unique entity record",
            ));
        }
    }
    if records
        .keys()
        .any(|k| k.kind == SelectionRecordKind::Entity && !roots.contains(k))
    {
        return Err(at("/records".into(), "entity record is absent from roots"));
    }

    let mut slots = BTreeMap::new();
    let mut slot_counts = BTreeMap::new();
    let mut outgoing = BTreeMap::<_, Vec<_>>::new();
    let mut external = BTreeMap::new();
    let mut missing = Vec::new();
    for (i, req) in s.requirements.iter().enumerate() {
        let fail = |message: &str| {
            at(
                format!("/requirements/{i}"),
                format!("{:?}/{:?}: {message}", req.source, req.slot),
            )
        };
        let payload = records
            .get(&req.source)
            .ok_or_else(|| fail("missing source record"))?;
        if slots
            .insert((req.source, slot_key(&req.slot)), &req.disposition)
            .is_some()
        {
            return Err(fail("duplicate source slot"));
        }
        *slot_counts.entry(req.source).or_insert(0) += 1;
        if req
            .source_handle
            .is_some_and(|h| owned_identities.contains(&h))
        {
            return Err(fail("resource endpoint aliases an owned POLYLINE record"));
        }
        let kind = resource_kind(payload, req).map_err(fail)?;
        if let RequirementDisposition::Included(k) | RequirementDisposition::External(k) =
            req.disposition
        {
            if Some(k.kind) != kind
                || k.handle.is_null()
                || owners.contains(&k.handle)
                || req
                    .source_handle
                    .is_some_and(|h| !h.is_null() && h != k.handle)
            {
                return Err(fail("invalid resource endpoint identity"));
            }
            if matches!(req.disposition, RequirementDisposition::Included(_)) {
                let target = records
                    .get(&k)
                    .ok_or_else(|| fail("included endpoint has no record"))?;
                if let Some(name) = req.source_name.as_deref().filter(|name| !name.is_empty()) {
                    if !record_name(target).is_some_and(|actual| names_match(name, actual)) {
                        return Err(fail("included endpoint name disagrees with source name"));
                    }
                }
                outgoing.entry(req.source).or_default().push(k);
            } else if identities.contains(&k.handle)
                || external
                    .insert(k.handle, k.kind)
                    .is_some_and(|kind| kind != k.kind)
            {
                return Err(fail("external endpoint conflicts with a known identity"));
            }
        }
        if req.disposition == RequirementDisposition::Missing {
            if let Some(h) = req.source_handle.filter(|h| !h.is_null()) {
                missing.push((i, h));
            }
        }
    }
    for (i, handle) in missing {
        if identities.contains(&handle)
            || external.contains_key(&handle)
            || (version >= frame::Version::V2 && owners.contains(&handle))
        {
            return Err(at(
                format!("/requirements/{i}"),
                "missing endpoint is a known record",
            ));
        }
    }
    for (i, r) in s.records.iter().enumerate() {
        let expected = super::super::references::describe(r)
            .map_err(|e| at(format!("/records/{i}"), e.message))?
            .len();
        if slot_counts.get(&r.key).copied().unwrap_or(0) != expected {
            return Err(at(
                format!("/records/{i}"),
                "record does not have exactly its required slots",
            ));
        }
    }

    let mut reached = BTreeSet::new();
    let mut pending = s.roots.clone();
    while let Some(key) = pending.pop() {
        if reached.insert(key) {
            if let Some(targets) = outgoing.get(&key) {
                pending.extend_from_slice(targets);
            }
        }
    }
    if reached.len() != records.len() {
        return Err(at(
            "/records".into(),
            "record is not reachable from the roots",
        ));
    }
    evidence(s, &records, &slots)
}

fn contextual_owners(
    s: &DocumentSelection,
    version: frame::Version,
    identities: &BTreeSet<Handle>,
    style_dictionary: Option<Handle>,
) -> Result<BTreeSet<Handle>> {
    let mut handles = BTreeMap::new();
    let mut names = BTreeMap::new();
    for (i, req) in s
        .requirements
        .iter()
        .enumerate()
        .filter(|(_, r)| r.slot == SelectionSlot::Owner)
    {
        let fail = |message| at(format!("/requirements/{i}"), message);
        let Some(handle) = req.source_handle.filter(|h| !h.is_null()) else {
            return Err(fail("block owner must have an identity"));
        };
        if let RequirementDisposition::Context(role) = req.disposition {
            if version < frame::Version::for_role(role) {
                return Err(fail("owner role requires a later storage version"));
            }
        }
        let name = req
            .source_name
            .as_deref()
            .unwrap_or_default()
            .to_uppercase();
        if handles
            .insert(handle, name.clone())
            .is_some_and(|previous| previous != name)
            || names
                .insert(name, handle)
                .is_some_and(|previous| previous != handle)
        {
            return Err(fail("conflicting contextual owner identity"));
        }
    }
    if style_dictionary.is_some_and(|h| handles.contains_key(&h) || identities.contains(&h))
        || handles.keys().any(|h| identities.contains(h))
    {
        return Err(at(
            "/records".into(),
            "contextual owner collides with a record identity",
        ));
    }
    Ok(handles.into_keys().chain(style_dictionary).collect())
}

fn evidence(
    s: &DocumentSelection,
    records: &BTreeMap<SelectionRecordKey, &SelectionPayload>,
    slots: &BTreeMap<LocatedSlot, &RequirementDisposition>,
) -> Result<()> {
    let mut seen = BTreeSet::new();
    let mut missing = 0;
    let mut defaulted = 0;
    let mut unknown_units = 0;
    let needs_units_evidence =
        !s.roots.is_empty() && !(1..=24).contains(&s.context.insertion_units);
    for (i, e) in s.report.iter().enumerate() {
        use CaptureEvidenceCode::*;
        let slot = e.slot.as_ref().map(slot_key);
        let located = e.source.zip(slot);
        let payload = e.source.and_then(|k| records.get(&k).copied());
        let (tag, valid) = match e.code {
            MissingDependency => {
                missing += 1;
                (
                    0,
                    located.and_then(|k| slots.get(&k).copied())
                        == Some(&RequirementDisposition::Missing),
                )
            }
            ExcludedRawRecord | ExcludedGraphics | ExcludedDerivedData => {
                let tag = match e.code {
                    ExcludedRawRecord => 1,
                    ExcludedGraphics => 2,
                    _ => 3,
                };
                (
                    tag,
                    slot.is_none()
                        && matches!(
                            payload,
                            Some(
                                SelectionPayload::Line(_)
                                    | SelectionPayload::MLine(_)
                                    | SelectionPayload::Entity(_)
                            )
                        ),
                )
            }
            ResolvedSourceDefault => {
                defaulted += 1;
                (
                    4,
                    e.slot == Some(SelectionSlot::MLineStyle)
                        && payload.is_some_and(source_default),
                )
            }
            UnknownUnits => {
                unknown_units += 1;
                (
                    5,
                    e.source.is_none() && e.slot.is_none() && needs_units_evidence,
                )
            }
        };
        if !valid || !seen.insert((e.source, slot, tag)) {
            return Err(at(format!("/report/{i}"), "invalid or duplicate evidence"));
        }
    }
    if missing
        != slots
            .values()
            .filter(|d| ***d == RequirementDisposition::Missing)
            .count()
        || defaulted != records.values().filter(|p| source_default(p)).count()
        || unknown_units != usize::from(needs_units_evidence)
    {
        return Err(at("/report".into(), "required evidence is missing"));
    }
    Ok(())
}

#[cfg(test)]
mod model_owner_tests {
    use super::*;
    #[test]
    fn generic_model_owner_rejects_unreviewed_entity_modes() {
        let mut source = crate::Document::new();
        let root = source
            .add_entity(crate::EntityType::Ray(crate::entities::Ray::new(
                crate::Vector3::ZERO,
                crate::Vector3::UNIT_X,
            )))
            .unwrap();
        let mut request = CaptureRequest::new("mode boundary", vec![root]);
        request.external.insert(SelectionRecordKey {
            kind: SelectionRecordKind::Layer,
            handle: source.layers.get("0").unwrap().handle,
        });
        let mut s = DocumentSelection::capture(&source, &request)
            .unwrap()
            .selection;
        assert!(selection(&s, frame::Version::V4).is_ok());
        for mode in [1, 3, 255] {
            let SelectionPayload::Entity(e) = &mut s.records[0].payload else {
                panic!()
            };
            e.common_mut().entity_mode = Some(mode);
            assert!(
                selection(&s, frame::Version::V4).is_err(),
                "unsupported model owner mode {mode}"
            );
        }
    }
}
