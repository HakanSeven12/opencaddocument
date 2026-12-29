use opencaddocument::entities::{
    Arc, Circle, Ellipse, LwPolyline, LwVertex, Point, Ray, Spline, XLine,
};
use opencaddocument::selection::{CaptureRequest, SelectionRecordKey, SelectionRecordKind};
use opencaddocument::{Document, EntityType, Handle, Vector2, Vector3};

pub fn leaf_cases() -> Vec<(&'static str, EntityType)> {
    let mut polyline = LwPolyline::new();
    polyline.vertices = vec![
        LwVertex::new(Vector2::new(2.0, 3.0)),
        LwVertex::new(Vector2::new(7.0, 5.0)),
    ];
    polyline.vertices[0].vertex_id = 17;
    polyline.vertices[0].bulge = 0.5;
    let mut spline = Spline::new();
    spline.degree = 1;
    spline.control_points = vec![Vector3::new(2.0, 3.0, 0.0), Vector3::new(7.0, 5.0, 0.0)];
    spline.knots = vec![0.0, 0.0, 1.0, 1.0];
    vec![
        ("POINT", EntityType::Point(Point::new())),
        ("CIRCLE", EntityType::Circle(Circle::new())),
        ("ARC", EntityType::Arc(Arc::new())),
        ("ELLIPSE", EntityType::Ellipse(Box::new(Ellipse::new()))),
        ("LWPOLYLINE", EntityType::LwPolyline(polyline)),
        ("SPLINE", EntityType::Spline(Box::new(spline))),
        (
            "RAY",
            EntityType::Ray(Ray::new(Vector3::new(2.0, 3.0, 0.0), Vector3::UNIT_X)),
        ),
        (
            "XLINE",
            EntityType::XLine(XLine::new(Vector3::new(2.0, 3.0, 0.0), Vector3::UNIT_Y)),
        ),
    ]
}

pub fn source_with_leaves(cases: Vec<(&str, EntityType)>) -> (Document, CaptureRequest) {
    let mut source = Document::new();
    let roots: Vec<Handle> = cases
        .into_iter()
        .map(|(_, e)| source.add_entity(e).unwrap())
        .collect();
    let mut request = CaptureRequest::new("leaf-source", roots);
    // CAD layer 0 may carry a native Normal plot-style reference. Its content
    // is deliberately external, as it is on the preserving IFCCAD route.
    request.external.insert(SelectionRecordKey {
        kind: SelectionRecordKind::Layer,
        handle: source.layers.get("0").unwrap().handle,
    });
    (source, request)
}
