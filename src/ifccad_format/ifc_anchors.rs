//! Preserve the source line and the owning IFC insertion of a dimension point.
use super::*;
use acadrust::{
    entities::Dimension,
    objects::{AssocDimensionReference, AssociativeData, ObjectType},
    xdata::XDataValue,
};
use ifccad::{
    dimension::DimensionRole, IfccadDimension, IfccadIfcLineAnchorPoint as Point,
    IfccadIfcXrefAnchor, IfccadIfcXrefDefinitionId, IfccadXrefTarget,
};
use std::collections::BTreeSet;

pub(super) fn placement(
    document: &Document,
    reference: &AssocDimensionReference,
) -> Option<Handle> {
    let handle = *reference.xrefs.first()?;
    let EntityType::Insert(insert) = document.get_entity(handle)? else {
        return None;
    };
    let block = document.block_records.get(&insert.block_name)?;
    (super::ifc_xref::is_ifc_path(&block.xref_path)
        && (block.flags.is_xref || block.flags.is_xref_overlay))
        .then_some(handle)
}

fn point(reference: &AssocDimensionReference) -> Option<Point> {
    if reference.class_name != "AcDbOsnapPointRef"
        || reference.has_last_point_reference
        || !reference.intersection_objects.is_empty()
        || !reference.intersection_xref_paths.is_empty()
        || !reference.osnap_distance.is_finite()
    {
        return None;
    }
    let distance = reference.osnap_distance;
    match (
        reference.osnap_type,
        reference.main_subent_type,
        reference.main_gs_marker,
    ) {
        (1, 1, 0) if distance == 0.0 => Some(Point::Start),
        (1, 1, 1) if distance == 0.0 => Some(Point::End),
        (1, 2, 1) if distance.abs() < 1e-9 => Some(Point::Start),
        (1, 2, 1) if (distance - 1.0).abs() < 1e-9 => Some(Point::End),
        (2, 1, 0) if distance == 0.5 => Some(Point::Midpoint),
        _ => None,
    }
}

fn source_line(document: &Document, reference: &AssocDimensionReference) -> Option<u64> {
    let key = match (reference.xrefs.as_slice(), reference.xref_paths.as_slice()) {
        ([_], [path]) => path.trim(),
        ([placement, copy], []) => {
            let EntityType::Insert(insert) = document.get_entity(*placement)? else {
                return None;
            };
            let block = document.block_records.get(&insert.block_name)?;
            let EntityType::Line(line) = document.get_entity(*copy)? else {
                return None;
            };
            if line.common.owner_handle != block.handle {
                return None;
            }
            let data = line.common.extended_data.get_record("OPENAEC_IFC_SOURCE")?;
            let mut keys = data.values.iter().filter_map(|value| match value {
                XDataValue::String(value) => value.strip_prefix("xref-key="),
                _ => None,
            });
            let key = keys.next()?;
            if keys.next().is_some() {
                return None;
            }
            key
        }
        _ => return None,
    };
    u64::from_str_radix(key, 16)
        .ok()
        .filter(|value| *value != 0)
}

#[derive(Default)]
pub(super) struct IssuedLines(HashMap<IfccadIfcXrefDefinitionId, BTreeSet<u64>>);

impl IssuedLines {
    pub(super) fn check(
        &mut self,
        drawing: &IfccadDocument,
        anchor: &IfccadIfcXrefAnchor,
    ) -> Result<(), Error> {
        let occurrence = drawing
            .model
            .entities
            .iter()
            .find(|entity| entity.id() == anchor.placement_entity_id)
            .and_then(IfccadEntity::as_native);
        let id = match occurrence.map(|entity| &entity.kind) {
            Some(IfccadEntityKind::Xref(xref)) => match xref.target {
                IfccadXrefTarget::IfcView(id) => id,
                _ => {
                    return Err(annotation::invalid(
                        "IFC XREF dimension point requires an IFC view",
                    ))
                }
            },
            _ => {
                return Err(annotation::invalid(
                    "IFC XREF dimension point requires a direct Model placement",
                ))
            }
        };
        let issued = match self.0.entry(id) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let packet = drawing
                    .ifc_xref_definitions
                    .iter()
                    .find(|definition| definition.id == id)
                    .and_then(|definition| definition.continuity.as_ref())
                    .ok_or_else(|| {
                        annotation::invalid("IFC XREF dimension point requires a tracked baseline")
                    })?;
                entry.insert(super::ifc_xref::issued_handles(&packet.bytes)?)
            }
        };
        if !issued.contains(&anchor.source_line_handle) {
            return Err(annotation::invalid(
                "IFC XREF dimension line handle is outside its definition scope",
            ));
        }
        Ok(())
    }
}

pub(super) fn export(writer: &mut Writer<'_>) -> Result<(), Error> {
    let mut scoped_handles = IssuedLines::default();
    let mut seen = BTreeSet::new();
    for object in writer.document.objects.values() {
        let ObjectType::Associative(object) = object else {
            continue;
        };
        let AssociativeData::DimensionAssociation(association) = &object.data else {
            continue;
        };
        if !association
            .references
            .iter()
            .flatten()
            .any(|reference| placement(writer.document, reference).is_some())
        {
            continue;
        }
        let err = |reason| annotation::invalid(reason);
        let Some(EntityType::Dimension(cad_dim)) =
            writer.document.get_entity(association.dimension)
        else {
            return Err(err("IFC XREF anchor requires a CAD dimension"));
        };
        let dim_id = writer
            .entity_ids
            .get(&association.dimension)
            .ok_or_else(|| err("IFC XREF dimension was omitted during conversion"))?;
        if !matches!(
            cad_dim.as_ref(),
            Dimension::Linear(_) | Dimension::Aligned(_)
        ) || association.trans_space
            || association.rotated_type != 0
            || !seen.insert(*dim_id)
        {
            return Err(err(
                "unsupported IFC XREF dimension owner, kind or association",
            ));
        }
        let mut anchors = Vec::new();
        for (slot, references) in association.references.iter().enumerate() {
            for reference in references {
                let Some(occurrence) = placement(writer.document, reference) else {
                    continue;
                };
                let role = match slot {
                    0 => DimensionRole::FirstPoint,
                    1 => DimensionRole::SecondPoint,
                    _ => return Err(err("unsupported IFC XREF dimension point role")),
                };
                if references.len() != 1 || association.associativity & (1 << slot) == 0 {
                    return Err(err("IFC XREF dimension point must have one active source"));
                }
                let placement_entity_id =
                    writer.entity_ids.get(&occurrence).copied().ok_or_else(|| {
                        err("IFC XREF dimension placement was omitted during conversion")
                    })?;
                let source_line_handle =
                    source_line(writer.document, reference).ok_or_else(|| {
                        err("IFC XREF dimension point has no direct source line handle")
                    })?;
                let point = point(reference)
                    .ok_or_else(|| err("unsupported IFC XREF dimension line selector"))?;
                let anchor = IfccadIfcXrefAnchor {
                    role,
                    placement_entity_id,
                    source_line_handle,
                    point,
                };
                scoped_handles.check(&writer.drawing, &anchor)?;
                anchors.push(anchor);
            }
        }
        let dim = writer
            .drawing
            .model
            .entities
            .iter_mut()
            .find(|entity| entity.id() == *dim_id)
            .and_then(IfccadEntity::as_native_mut);
        let Some(IfccadNativeEntity {
            kind: IfccadEntityKind::Dimension(dim),
            ..
        }) = dim
        else {
            return Err(err("IFC XREF dimension must be owned directly by Model"));
        };
        dim.ifc_xref_anchors = anchors;
    }
    Ok(())
}

pub(super) fn to_cad(
    dimension: &IfccadDimension,
    anchor: &IfccadIfcXrefAnchor,
    handles: &HashMap<u64, Handle>,
) -> Result<(usize, AssocDimensionReference), Error> {
    let slot = usize::from(anchor.role == DimensionRole::SecondPoint);
    let placement = handles
        .get(&anchor.placement_entity_id)
        .copied()
        .ok_or_else(|| {
            annotation::invalid("IFC XREF dimension placement was omitted during conversion")
        })?;
    let anchor_point = dimension
        .definition
        .measurement_anchors()
        .into_iter()
        .find_map(|(role, point)| (role == anchor.role).then_some(point))
        .ok_or_else(|| annotation::invalid("missing stored IFC XREF dimension point"))?;
    let (origin, normal, rotation) = placement_in(&dimension.placement);
    let (sin, cos) = rotation.sin_cos();
    let [x, y, z] = anchor_point;
    let osnap_point = Matrix3::arbitrary_axis(normal)
        .transform_point(origin + Vector3::new(x * cos - y * sin, x * sin + y * cos, z));
    let (osnap_type, main_gs_marker, osnap_distance) = match anchor.point {
        Point::Start => (1, 0, 0.0),
        Point::End => (1, 1, 0.0),
        Point::Midpoint => (2, 0, 0.5),
    };
    Ok((
        slot,
        AssocDimensionReference {
            class_name: "AcDbOsnapPointRef".into(),
            osnap_type,
            xrefs: vec![placement],
            xref_paths: vec![format!("{:X}", anchor.source_line_handle)],
            osnap_point,
            osnap_distance,
            main_subent_type: 1,
            main_gs_marker,
            ..Default::default()
        },
    ))
}
