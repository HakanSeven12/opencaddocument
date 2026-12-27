//! Exhaustive retained-field guards, independent of geometry serialization.
//! Scalars and geometry use the existing typed model. Integer vertex IDs are
//! not handles; Polyline2D VERTEX/SEQEND identities use the owned-child policy.
//! Common references are classified by capture::common; Point display is context.
use crate::entities::{
    Arc, Circle, Ellipse, LwPolyline, LwVertex, Point, Ray, Spline, SplineFlags, XLine,
};
use crate::EntityType;

pub(super) fn check(entity: &EntityType) {
    match entity {
        EntityType::Point(value) => check_point(value),
        EntityType::Polyline2D(value) => check_polyline2d(value),
        EntityType::Circle(value) => check_circle(value),
        EntityType::Arc(value) => check_arc(value),
        EntityType::Ellipse(value) => check_ellipse(value),
        EntityType::LwPolyline(value) => check_lwpolyline(value),
        EntityType::Spline(value) => check_spline(value),
        EntityType::Ray(value) => check_ray(value),
        EntityType::XLine(value) => check_xline(value),
        _ => {}
    }
}

fn check_point(value: &Point) {
    let Point {
        common: _,
        location: _,
        thickness: _,
        normal: _,
        x_axis_angle: _,
    } = value;
}

fn check_circle(value: &Circle) {
    let Circle {
        common: _,
        center: _,
        radius: _,
        thickness: _,
        normal: _,
    } = value;
}

fn check_arc(value: &Arc) {
    let Arc {
        common: _,
        center: _,
        radius: _,
        start_angle: _,
        end_angle: _,
        thickness: _,
        normal: _,
    } = value;
}

fn check_ellipse(value: &Ellipse) {
    let Ellipse {
        common: _,
        center: _,
        major_axis: _,
        minor_axis_ratio: _,
        start_parameter: _,
        end_parameter: _,
        normal: _,
    } = value;
}

fn check_lwpolyline(value: &LwPolyline) {
    let LwPolyline {
        common: _,
        vertices: _,
        is_closed: _,
        plinegen: _,
        constant_width: _,
        elevation: _,
        thickness: _,
        normal: _,
    } = value;
    for vertex in &value.vertices {
        check_lwvertex(vertex);
    }
}

fn check_lwvertex(value: &LwVertex) {
    let LwVertex {
        location: _,
        bulge: _,
        start_width: _,
        end_width: _,
        vertex_id: _,
    } = value;
}

fn check_spline(value: &Spline) {
    let Spline {
        common: _,
        degree: _,
        flags: _,
        knots: _,
        control_points: _,
        weights: _,
        fit_points: _,
        normal: _,
        knot_tolerance: _,
        control_tolerance: _,
        fit_tolerance: _,
        begin_tangent: _,
        end_tangent: _,
        knot_parameterization: _,
        cv_frame_visible: _,
        dwg_flags1: _,
        dwg_scenario: _,
        dxf_flags: _,
    } = value;
    check_splineflags(&value.flags);
}

fn check_splineflags(value: &SplineFlags) {
    let SplineFlags {
        closed: _,
        periodic: _,
        rational: _,
        planar: _,
        linear: _,
    } = value;
}

fn check_ray(value: &Ray) {
    let Ray {
        common: _,
        base_point: _,
        direction: _,
    } = value;
}

fn check_xline(value: &XLine) {
    let XLine {
        common: _,
        base_point: _,
        direction: _,
    } = value;
}

// The remaining nested retained carriers contain only scalars; changes force
// the same dependency/model-schema review as a new entity field.
const _: fn(&crate::Vector3) = |v| {
    let crate::Vector3 { x: _, y: _, z: _ } = v;
};
const _: fn(&crate::Vector2) = |v| {
    let crate::Vector2 { x: _, y: _ } = v;
};
const _: fn(&crate::Color) = |v| match v {
    crate::Color::ByLayer | crate::Color::ByBlock | crate::Color::None | crate::Color::Index(_) => {
    }
    crate::Color::Rgb { r: _, g: _, b: _ } => {}
};
const _: fn(&crate::LineWeight) = |v| match v {
    crate::LineWeight::ByLayer
    | crate::LineWeight::ByBlock
    | crate::LineWeight::Default
    | crate::LineWeight::Value(_) => {}
};
const _: fn(&crate::Transparency) = |v| match v {
    crate::Transparency::ByLayer
    | crate::Transparency::ByBlock
    | crate::Transparency::Explicit(_) => {}
};

fn check_polyline2d(value: &crate::entities::Polyline2D) {
    let crate::entities::Polyline2D {
        common: _,
        flags: _,
        smooth_surface: _,
        start_width: _,
        end_width: _,
        thickness: _,
        elevation: _,
        normal: _,
        vertices: _,
        seqend_handle: _,
        seqend_data: _,
        seqend_line_weight: _,
    } = value;
    for vertex in &value.vertices {
        let crate::entities::Vertex2D {
            location: _,
            flags: _,
            start_width: _,
            end_width: _,
            bulge: _,
            curve_tangent: _,
            id: _,
            handle: _,
            subentity: _,
            line_weight: _,
        } = vertex;
    }
}
