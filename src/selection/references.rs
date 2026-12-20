use super::*;
use crate::tables::TableEntry;
use crate::EntityType;
use crate::{
    SemanticEntityV1, SemanticNodeV1, SemanticPartV1, SemanticReferenceV1,
    SemanticRelationshipKindV1, SemanticTableRecordV1,
};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn table_handle(record: SemanticTableRecordV1<'_>) -> Handle {
    match record {
        SemanticTableRecordV1::Layer(v) => v.handle(),
        SemanticTableRecordV1::LineType(v) => v.handle(),
        SemanticTableRecordV1::TextStyle(v) => v.handle(),
        SemanticTableRecordV1::BlockRecord(v) => v.handle(),
        SemanticTableRecordV1::DimStyle(v) => v.handle(),
        SemanticTableRecordV1::AppId(v) => v.handle(),
        SemanticTableRecordV1::View(v) => v.handle(),
        SemanticTableRecordV1::VPort(v) => v.handle(),
        SemanticTableRecordV1::Ucs(v) => v.handle(),
        SemanticTableRecordV1::Vx(v) => v.handle(),
    }
}
fn reference_handle(reference: SemanticReferenceV1<'_>) -> Option<Handle> {
    match reference {
        SemanticReferenceV1::Resolved(SemanticNodeV1::Entity(e)) => Some(e.common().handle),
        SemanticReferenceV1::Resolved(SemanticNodeV1::Object(o)) => Some(o.intrinsic_handle()),
        SemanticReferenceV1::Resolved(SemanticNodeV1::TableRecord(t)) => Some(table_handle(t)),
        _ => None,
    }
}

/// Scan once, but reject only identities/attachments actually used by capture.
pub(super) struct SourceIndex {
    pub counts: BTreeMap<Handle, usize>,
    pub attached: BTreeSet<Handle>,
    pub inconsistent: BTreeSet<Handle>,
    pub memberships: BTreeMap<Handle, Vec<Handle>>,
}
impl SourceIndex {
    pub fn new(doc: &Document) -> Self {
        let mut index = Self {
            counts: BTreeMap::new(),
            attached: BTreeSet::new(),
            inconsistent: BTreeSet::new(),
            memberships: BTreeMap::new(),
        };
        doc.semantic_inventory_v1().visit(|part| match part {
            SemanticPartV1::Entity(entity) => {
                let h = match entity {
                    SemanticEntityV1::Typed(e) => e.common().handle,
                    SemanticEntityV1::Unsupported { common, .. } => common.handle,
                };
                *index.counts.entry(h).or_default() += 1;
                if let SemanticEntityV1::Typed(EntityType::Polyline2D(value)) = entity {
                    for child in super::polyline2d::owned_handles(value) {
                        *index.counts.entry(child).or_default() += 1;
                    }
                }
            }
            SemanticPartV1::TableRecord(t) => {
                *index.counts.entry(table_handle(t)).or_default() += 1;
            }
            SemanticPartV1::Relationship {
                kind:
                    SemanticRelationshipKindV1::ExtensionDictionary
                    | SemanticRelationshipKindV1::Reactor,
                source,
                ..
            }
            | SemanticPartV1::NonEntityExtendedData { owner: source, .. } => {
                if let Some(h) = reference_handle(source) {
                    index.attached.insert(h);
                }
            }
            _ => {}
        });
        for (h, object) in &doc.objects {
            *index.counts.entry(*h).or_default() += 1;
            if object.intrinsic_handle() != *h {
                index.inconsistent.insert(*h);
                index.inconsistent.insert(object.intrinsic_handle());
            }
        }
        for block in doc.block_records.iter() {
            for h in &block.entity_handles {
                index.memberships.entry(*h).or_default().push(block.handle);
            }
        }
        // Table-control objects also occupy the global CAD handle namespace.
        for h in [
            doc.layers.handle(),
            doc.line_types.handle(),
            doc.text_styles.handle(),
            doc.block_records.handle(),
            doc.dim_styles.handle(),
            doc.app_ids.handle(),
            doc.views.handle(),
            doc.vports.handle(),
            doc.ucss.handle(),
            doc.vx_table.handle(),
        ] {
            if !h.is_null() {
                *index.counts.entry(h).or_default() += 1;
            }
        }
        index
    }
    pub fn unique(
        &self,
        key: SelectionRecordKey,
        slot: Option<SelectionSlot>,
    ) -> Result<(), SelectionError> {
        if key.handle.is_null()
            || self.counts.get(&key.handle) != Some(&1)
            || self.inconsistent.contains(&key.handle)
        {
            return Err(SelectionError {
                kind: SelectionErrorKind::AmbiguousIdentity,
                source: Some(key),
                slot,
                message: "source handle is null, duplicated, or disagrees with its storage key"
                    .into(),
            });
        }
        Ok(())
    }
    pub fn audit(&self, doc: &Document, key: SelectionRecordKey) -> Result<(), SelectionError> {
        self.unique(key, None)?;
        // An entity keeps its attachments in its common data as well as
        // beside the document.
        let entity = (key.kind == SelectionRecordKind::Entity)
            .then(|| doc.get_entity(key.handle))
            .flatten()
            .map(|e| e.common());
        let own_xdata = entity
            .map(|c| &c.extended_data)
            .filter(|x| !x.records().is_empty() || !x.raw_dwg_eed.is_empty());
        let mut reasons = attachment_reasons(
            own_xdata.or(doc.object_xdata.get(&key.handle)),
            entity.map_or(0, |c| c.reactors.len()) + doc.object_reactors(key.handle).len(),
            entity.is_some_and(|c| c.xdictionary_handle.is_some())
                || doc.extension_dictionary_handle(key.handle).is_some(),
        );
        if reasons.is_empty() && self.attached.contains(&key.handle) {
            reasons.push("an extension dictionary, reactor or XDATA relationship".into());
        }
        if !reasons.is_empty() {
            return Err(SelectionError {
                kind: SelectionErrorKind::UnsupportedContent,
                source: Some(key),
                slot: None,
                message: format!(
                    "attached {} is outside capture coverage",
                    reasons.join("; ")
                ),
            });
        }
        Ok(())
    }
}

/// Names each attachment that keeps a record out of capture: the XDATA
/// application names (never their values), the reactor count and the
/// extension dictionary.
pub(super) fn attachment_reasons(
    xdata: Option<&acadrust::xdata::ExtendedData>,
    reactors: usize,
    xdictionary: bool,
) -> Vec<String> {
    let mut out = vec![];
    if let Some(x) = xdata {
        let apps: BTreeSet<&str> = x
            .records()
            .iter()
            .map(|r| r.application_name.as_str())
            .collect();
        if !apps.is_empty() {
            out.push(format!(
                "XDATA of {}",
                apps.into_iter().collect::<Vec<_>>().join(", ")
            ));
        }
        if !x.raw_dwg_eed.is_empty() {
            out.push(format!(
                "{} undecoded DWG XDATA block(s)",
                x.raw_dwg_eed.len()
            ));
        }
    }
    if reactors > 0 {
        out.push(format!("{reactors} reactor(s)"));
    }
    if xdictionary {
        out.push("an extension dictionary".into());
    }
    out
}

/// One descriptor supplies both requirement evidence and closure traversal.
pub(super) struct Reference {
    pub source: SelectionRecordKey,
    pub slot: SelectionSlot,
    pub handle: Option<Handle>,
    pub name: Option<String>,
    pub kind: SelectionRecordKind,
}

#[derive(Debug, Clone)]
pub(super) struct ReferenceSpec {
    pub slot: SelectionSlot,
    pub target_kind: SelectionRecordKind,
    pub endpoint: EndpointSpec,
}

#[derive(Debug, Clone)]
pub(super) enum EndpointSpec {
    Stored {
        handle: Option<Handle>,
        name: String,
    },
    Owner {
        handle: Handle,
    },
    Inheritance {
        role: ContextRole,
        handle: Option<Handle>,
        name: String,
    },
    SourceDefault {
        name: String,
    },
    StyleRegistration {
        handle: Handle,
        name: String,
    },
}

pub(super) fn linetype_role(name: &str) -> Option<ContextRole> {
    if name.is_empty() || name.eq_ignore_ascii_case("BYLAYER") {
        Some(ContextRole::ByLayer)
    } else if name.eq_ignore_ascii_case("BYBLOCK") {
        Some(ContextRole::ByBlock)
    } else {
        None
    }
}

fn stored(
    slot: SelectionSlot,
    kind: SelectionRecordKind,
    handle: Option<Handle>,
    name: &str,
) -> ReferenceSpec {
    let endpoint = if kind == SelectionRecordKind::LineType {
        linetype_role(name).map(|role| EndpointSpec::Inheritance {
            role,
            handle,
            name: name.into(),
        })
    } else {
        None
    }
    .unwrap_or_else(|| EndpointSpec::Stored {
        handle,
        name: name.into(),
    });
    ReferenceSpec {
        slot,
        target_kind: kind,
        endpoint,
    }
}

/// Sole slot inventory for capture, validation and reconstruction.
pub(super) fn describe(record: &SelectionRecord) -> Result<Vec<ReferenceSpec>, SelectionError> {
    describe_payload(record.key, &record.payload)
}

pub(super) fn describe_payload(
    key: SelectionRecordKey,
    payload: &SelectionPayload,
) -> Result<Vec<ReferenceSpec>, SelectionError> {
    if let SelectionPayload::Entity(entity) = payload {
        if !super::entity_policy::is_typed_root(entity) {
            return Err(SelectionError {
                kind: SelectionErrorKind::UnsupportedContent,
                source: Some(key),
                slot: None,
                message: "unsupported generic entity family".into(),
            });
        }
    }
    let mut refs = Vec::new();
    if let Some(c) = super::entity_policy::common(payload) {
        refs.push(ReferenceSpec {
            slot: SelectionSlot::Owner,
            target_kind: SelectionRecordKind::Object,
            endpoint: EndpointSpec::Owner {
                handle: c.owner_handle,
            },
        });
        refs.push(stored(
            SelectionSlot::Layer,
            SelectionRecordKind::Layer,
            c.layer_handle,
            &c.layer,
        ));
        refs.push(stored(
            SelectionSlot::LineType,
            SelectionRecordKind::LineType,
            c.linetype_handle,
            &c.linetype,
        ));
    }
    match payload {
        SelectionPayload::MLine(v) => refs.push(ReferenceSpec {
            slot: SelectionSlot::MLineStyle,
            target_kind: SelectionRecordKind::Object,
            endpoint: if v.style_handle.is_none_or(|h| h.is_null()) {
                EndpointSpec::SourceDefault {
                    name: v.style_name.clone(),
                }
            } else {
                EndpointSpec::Stored {
                    handle: v.style_handle,
                    name: v.style_name.clone(),
                }
            },
        }),
        SelectionPayload::Layer(v) => refs.push(stored(
            SelectionSlot::LineType,
            SelectionRecordKind::LineType,
            None,
            &v.line_type,
        )),
        SelectionPayload::MLineStyle(v) => {
            refs.push(ReferenceSpec {
                slot: SelectionSlot::StyleRegistration,
                target_kind: SelectionRecordKind::Object,
                endpoint: EndpointSpec::StyleRegistration {
                    handle: v.owner,
                    name: v.name.clone(),
                },
            });
            refs.extend(v.elements.iter().enumerate().map(|(i, e)| {
                stored(
                    SelectionSlot::StyleElementLineType(i),
                    SelectionRecordKind::LineType,
                    None,
                    &e.linetype,
                )
            }));
        }
        _ => {}
    }
    Ok(refs)
}

#[cfg(test)]
mod description_tests {
    use super::*;

    #[test]
    fn dependency_slots_are_shared_for_common_roots() {
        let entity = crate::entities::Ray::new(crate::Vector3::ZERO, crate::Vector3::UNIT_X);
        let record = SelectionRecord {
            key: SelectionRecordKey {
                kind: SelectionRecordKind::Entity,
                handle: Handle::new(50),
            },
            payload: SelectionPayload::Entity(Box::new(crate::EntityType::Ray(entity))),
        };
        let refs = describe(&record).unwrap();
        assert_eq!(
            refs.iter().map(|r| r.slot.clone()).collect::<Vec<_>>(),
            vec![
                SelectionSlot::Owner,
                SelectionSlot::Layer,
                SelectionSlot::LineType
            ]
        );
        assert_eq!(refs[1].target_kind, SelectionRecordKind::Layer);
        assert_eq!(refs[2].target_kind, SelectionRecordKind::LineType);
    }
}
