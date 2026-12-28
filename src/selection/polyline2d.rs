//! Classic POLYLINE has owned record identities, unlike the common-only roots.
use crate::entities::{Polyline2D, SmoothSurfaceType};
use crate::Handle;

pub(super) fn validate_source_shape(value: &Polyline2D) -> Result<(), &'static str> {
    if value.flags.bits() & !129 != 0
        || value.smooth_surface != SmoothSurfaceType::None
        || value
            .vertices
            .iter()
            .any(|v| v.flags.bits() != 0 || v.curve_tangent != 0.0 || v.location.z != 0.0)
    {
        return Err("fitted, mesh or nonplanar POLYLINE detail is outside selection coverage");
    }
    if has_child_attachments(value) {
        return Err("XDATA, reactors or an extension dictionary attached to a VERTEX or SEQEND is outside selection coverage");
    }
    Ok(())
}

/// Whether a VERTEX or the SEQEND carries XDATA, reactors or an extension
/// dictionary of its own.
pub(crate) fn has_child_attachments(value: &Polyline2D) -> bool {
    let children = value.vertices.iter().map(|v| &v.subentity);
    children
        .chain([&value.seqend_data])
        .flatten()
        .any(|data| !data.is_empty())
}

pub(super) fn owned_handles(value: &Polyline2D) -> impl Iterator<Item = Handle> + '_ {
    value
        .vertices
        .iter()
        .map(|v| v.handle)
        .chain(value.seqend_handle)
        .filter(|h| !h.is_null())
}

pub(crate) fn child_handle_count(value: &Polyline2D) -> Result<usize, &'static str> {
    value
        .vertices
        .len()
        .checked_add(1)
        .ok_or("POLYLINE child count overflow")
}

pub(crate) fn assign_child_handles(
    value: &mut Polyline2D,
    handles: &[Handle],
) -> Result<(), &'static str> {
    if handles.len() != child_handle_count(value)?
        || handles
            .iter()
            .any(|h| h.is_null() || *h == value.common.handle)
        || handles
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            != handles.len()
    {
        return Err("invalid reserved POLYLINE child identities");
    }
    for (vertex, handle) in value.vertices.iter_mut().zip(handles) {
        vertex.handle = *handle;
    }
    value.seqend_handle = handles.last().copied();
    Ok(())
}

fn valid(value: &Polyline2D) -> bool {
    let finite = |v: crate::Vector3| v.x.is_finite() && v.y.is_finite() && v.z.is_finite();
    validate_source_shape(value).is_ok()
        && value.vertices.len() >= 2
        && finite(value.normal)
        && value.normal != crate::Vector3::ZERO
        && [
            value.elevation,
            value.thickness,
            value.start_width,
            value.end_width,
        ]
        .iter()
        .all(|v| v.is_finite())
        && value.start_width >= 0.0
        && value.end_width >= 0.0
        && value.vertices.iter().all(|v| {
            finite(v.location)
                && [v.bulge, v.start_width, v.end_width]
                    .iter()
                    .all(|n| n.is_finite())
                && v.start_width >= 0.0
                && v.end_width >= 0.0
        })
}

pub(crate) fn prepare(
    value: &Polyline2D,
    placement: super::SelectionPlacement,
) -> Result<Polyline2D, &'static str> {
    if !valid(value) {
        return Err("invalid classic POLYLINE geometry");
    }
    let mut result = value.clone();
    if let super::SelectionPlacement::Translate(delta) = placement {
        let offset = acadrust::types::Matrix3::arbitrary_axis(value.normal).transpose() * delta;
        result.elevation += offset.z;
        for vertex in &mut result.vertices {
            vertex.location.x += offset.x;
            vertex.location.y += offset.y;
        }
    }
    if !valid(&result) {
        return Err("nonfinite translated POLYLINE geometry");
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::{SubentityData, Vertex2D};

    /// What a child record has attached is refused, not dropped.
    #[test]
    fn a_polyline_with_an_attached_child_is_not_captured() {
        let mut line = Polyline2D::new();
        line.vertices = vec![Vertex2D::new(crate::Vector3::ZERO)];
        line.seqend_data = Some(Box::default());
        assert!(validate_source_shape(&line).is_ok());
        let attached = SubentityData {
            reactors: vec![Handle::new(1)],
            ..Default::default()
        };
        line.vertices[0].subentity = Some(Box::new(attached.clone()));
        assert!(validate_source_shape(&line).is_err());
        line.vertices[0].subentity = None;
        line.seqend_data = Some(Box::new(attached));
        assert!(validate_source_shape(&line).is_err());
    }
}
