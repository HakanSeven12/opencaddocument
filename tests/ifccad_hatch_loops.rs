#![cfg(feature = "ifccad")]
//! Edge loops stored out of order or direction, and loops far from the
//! origin whose ends miss by floating noise, still convert.
use opencaddocument::entities::hatch::{BoundaryEdge, BoundaryPath, Hatch, LineEdge};
use opencaddocument::{Document, EntityType, Ifccad, Vector2};

type Edge = ((f64, f64), (f64, f64));

fn solid(edges: &[Edge]) -> Document {
    let mut hatch = Hatch::new();
    hatch.is_solid = true;
    let mut path = BoundaryPath::new();
    for &((sx, sy), (ex, ey)) in edges {
        path.edges.push(BoundaryEdge::Line(LineEdge {
            start: Vector2::new(sx, sy),
            end: Vector2::new(ex, ey),
        }));
    }
    hatch.paths.push(path);
    let mut document = Document::new();
    document
        .add_entity(EntityType::Hatch(Box::new(hatch)))
        .unwrap();
    document
}

fn hatch_losses(document: &Document) -> Vec<String> {
    let out = Ifccad.export_ifccad(document).unwrap();
    out.losses
        .into_iter()
        .map(|l| l.message)
        .filter(|m| m.contains("HATCH"))
        .collect()
}

#[test]
fn unordered_and_reversed_edges_are_chained() {
    let square = solid(&[
        ((0.0, 0.0), (10.0, 0.0)),
        ((0.0, 10.0), (10.0, 10.0)), // reversed, out of order
        ((10.0, 0.0), (10.0, 10.0)),
        ((0.0, 10.0), (0.0, 0.0)),
    ]);
    assert!(
        hatch_losses(&square).is_empty(),
        "{:?}",
        hatch_losses(&square)
    );
}

#[test]
fn noise_at_large_coordinates_is_within_the_join() {
    let (x, y) = (2_500_000.0, 6_700_000.0);
    let far = solid(&[
        ((x, y), (x + 10.0, y)),
        ((x + 10.0, y), (x + 10.0, y + 10.0)),
        ((x + 10.0, y + 10.0 + 3.7e-9), (x, y + 10.0)),
        ((x, y + 10.0), (x, y)),
    ]);
    assert!(hatch_losses(&far).is_empty(), "{:?}", hatch_losses(&far));
}

#[test]
fn a_hatch_with_a_real_gap_returns_as_it_was() {
    let open = solid(&[
        ((0.0, 0.0), (10.0, 0.0)),
        ((10.0, 0.0), (10.0, 10.0)),
        ((10.0, 10.0), (5.0, 10.0)),
    ]);
    assert!(hatch_losses(&open).is_empty(), "{:?}", hatch_losses(&open));
    let saved = Ifccad.export_ifccad(&open).unwrap().drawing;
    let returned = Ifccad.import_ifccad(&saved).unwrap().document;
    let paths = |document: &Document| {
        let hatch = document.entities().find_map(|entity| match entity {
            EntityType::Hatch(hatch) => Some(format!("{:?}", hatch.paths[0].edges)),
            _ => None,
        });
        hatch.expect("the hatch")
    };
    assert_eq!(paths(&returned), paths(&open));
}
