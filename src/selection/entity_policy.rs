use crate::EntityType;

pub(super) fn common(payload: &super::SelectionPayload) -> Option<&crate::entities::EntityCommon> {
    match payload {
        super::SelectionPayload::Line(v) => Some(&v.common),
        super::SelectionPayload::MLine(v) => Some(&v.common),
        super::SelectionPayload::Entity(v) => Some(v.common()),
        _ => None,
    }
}

/// Explicit family boundary. New codec variants are never implicitly captured.
pub(super) fn is_typed_root(entity: &EntityType) -> bool {
    model_tag(entity).is_some()
}

/// Provider Serde tags; wire versions select their own closed family boundary.
pub(super) fn model_tag(entity: &EntityType) -> Option<&'static str> {
    Some(match entity {
        EntityType::Point(_) => "Point",
        EntityType::Polyline2D(_) => "Polyline2D",
        EntityType::Circle(_) => "Circle",
        EntityType::Arc(_) => "Arc",
        EntityType::Ellipse(_) => "Ellipse",
        EntityType::LwPolyline(_) => "LwPolyline",
        EntityType::Spline(_) => "Spline",
        EntityType::Ray(_) => "Ray",
        EntityType::XLine(_) => "XLine",
        _ => return None,
    })
}

/// Durable retained state may not smuggle excluded attachments through model Serde.
pub(super) fn retained_common(c: &crate::entities::EntityCommon) -> bool {
    c.extended_data.records().is_empty()
        && c.extended_data.raw_dwg_eed.is_empty()
        && c.reactors.is_empty()
        && c.xdictionary_handle.is_none()
        && [
            c.color_book_handle,
            c.full_visual_style_handle,
            c.face_visual_style_handle,
            c.edge_visual_style_handle,
            c.material_handle,
            c.plotstyle_handle,
        ]
        .iter()
        .all(Option::is_none)
        && c.material_flags <= 1
        && c.plotstyle_flags <= 1
        && c.r12_metadata.is_none()
        && c.graphic_data.is_none()
        && c.raw_record.is_none()
        && !c.has_ds_data
}

fn vector(v: crate::Vector3) -> bool {
    v.x.is_finite() && v.y.is_finite() && v.z.is_finite()
}
fn nonzero(v: crate::Vector3) -> bool {
    vector(v) && v != crate::Vector3::ZERO
}
fn numbers(values: &[f64]) -> bool {
    values.iter().all(|v| v.is_finite())
}
fn valid_leaf(e: &EntityType) -> bool {
    match e {
        EntityType::Point(v) => {
            vector(v.location) && nonzero(v.normal) && numbers(&[v.thickness, v.x_axis_angle])
        }
        EntityType::Circle(v) => {
            vector(v.center)
                && nonzero(v.normal)
                && numbers(&[v.radius, v.thickness])
                && v.radius > 0.0
        }
        EntityType::Arc(v) => {
            vector(v.center)
                && nonzero(v.normal)
                && numbers(&[v.radius, v.thickness, v.start_angle, v.end_angle])
                && v.radius > 0.0
        }
        EntityType::Ellipse(v) => {
            vector(v.center)
                && nonzero(v.major_axis)
                && nonzero(v.normal)
                && numbers(&[v.minor_axis_ratio, v.start_parameter, v.end_parameter])
                && v.minor_axis_ratio > 0.0
                && v.minor_axis_ratio <= 1.0
        }
        EntityType::LwPolyline(v) => {
            nonzero(v.normal)
                && numbers(&[v.elevation, v.thickness, v.constant_width])
                && v.constant_width >= 0.0
                && v.vertices.len() >= 2
                && v.vertices.iter().all(|p| {
                    numbers(&[
                        p.location.x,
                        p.location.y,
                        p.bulge,
                        p.start_width,
                        p.end_width,
                    ]) && p.start_width >= 0.0
                        && p.end_width >= 0.0
                })
        }
        EntityType::Spline(v) => {
            let n = v.control_points.len();
            let control = if n == 0 {
                v.knots.is_empty() && v.weights.is_empty() && v.fit_points.len() >= 2
            } else {
                usize::try_from(v.degree).ok().is_some_and(|d| {
                    d >= 1
                        && d < n
                        && n.checked_add(d).and_then(|x| x.checked_add(1)) == Some(v.knots.len())
                        && v.knots.windows(2).all(|p| p[0] <= p[1])
                        && v.knots[d] < v.knots[n]
                }) && (v.weights.is_empty()
                    || (v.weights.len() == n
                        && v.weights.iter().all(|w| w.is_finite() && *w > 0.0)))
            };
            control
                && (v.fit_points.is_empty() || v.fit_points.len() >= 2)
                && v.control_points
                    .iter()
                    .chain(&v.fit_points)
                    .all(|p| vector(*p))
                && vector(v.normal)
                && vector(v.begin_tangent)
                && vector(v.end_tangent)
                && numbers(&[v.knot_tolerance, v.control_tolerance, v.fit_tolerance])
                && numbers(&v.knots)
        }
        EntityType::Ray(v) => vector(v.base_point) && nonzero(v.direction),
        EntityType::XLine(v) => vector(v.base_point) && nonzero(v.direction),
        _ => false,
    }
}
/// Preserve identity values; composite roots have an explicit OCS translation policy.
pub(super) fn prepare_leaf(
    source: &EntityType,
    placement: super::SelectionPlacement,
) -> Result<EntityType, &'static str> {
    if let EntityType::Polyline2D(value) = source {
        if !retained_common(&value.common) {
            return Err("invalid POLYLINE attachment");
        }
        return super::polyline2d::prepare(value, placement)
            .map(|v| EntityType::Polyline2D(Box::new(v)));
    }
    if !valid_leaf(source) || !retained_common(source.common()) {
        return Err("invalid leaf geometry or attachment");
    }
    let mut entity = source.clone();
    if let super::SelectionPlacement::Translate(delta) = placement {
        entity.as_entity_mut().translate(delta);
    }
    if !valid_leaf(&entity) {
        return Err("nonfinite translated leaf geometry");
    }
    Ok(entity)
}
