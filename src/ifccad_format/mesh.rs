//! Subdivision meshes and 3D faces: a 3D face is a mesh of that one face.

use super::*;
use acadrust::entities::{Face3D, InvisibleEdgeFlags, Mesh, MeshEdge, MeshFace};
use ifccad::{IfccadMesh, IfccadMeshCrease};

/// The mesh as IFCCAD describes it, or nothing when that would change it.
pub(super) fn mesh_out(mesh: &Mesh) -> Option<IfccadEntityKind> {
    let standard = Mesh::new();
    if (mesh.version, mesh.blend_crease, mesh.override_option)
        != (
            standard.version,
            standard.blend_crease,
            standard.override_option,
        )
    {
        return None;
    }
    let count = mesh.vertices.len();
    let index = |index: usize| u32::try_from(index).ok().filter(|_| index < count);
    let faces = mesh
        .faces
        .iter()
        .map(|face| match face.vertices.len() {
            0..=2 => None,
            _ => face.vertices.iter().map(|i| index(*i)).collect(),
        })
        .collect::<Option<Vec<Vec<u32>>>>()?;
    let creases = mesh
        .edges
        .iter()
        .filter(|edge| edge.crease_value() != 0.0)
        .map(|edge| {
            Some(IfccadMeshCrease {
                edge: [index(edge.start)?, index(edge.end)?],
                sharpness: Some(edge.crease_value()).filter(|crease| *crease > 0.0),
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let finite = mesh
        .vertices
        .iter()
        .all(|v| v.x.is_finite() && v.y.is_finite() && v.z.is_finite())
        && creases.iter().all(|crease| {
            crease.edge[0] != crease.edge[1] && crease.sharpness.is_none_or(f64::is_finite)
        });
    finite.then_some(())?;
    Some(IfccadEntityKind::Mesh(Box::new(IfccadMesh {
        vertices: mesh.vertices.iter().map(|v| array(*v)).collect(),
        faces,
        subdivision_level: u32::try_from(mesh.subdivision_level).ok()?,
        creases,
    })))
}

pub(super) fn mesh_in(source: &IfccadMesh) -> Mesh {
    /// The value CAD gives an edge that stays sharp at every level.
    const ALWAYS: f64 = -1.0;
    let mut mesh = Mesh::new();
    mesh.subdivision_level = i32::try_from(source.subdivision_level).unwrap_or(i32::MAX);
    mesh.vertices = source.vertices.iter().map(|v| vector(*v)).collect();
    mesh.faces = source
        .faces
        .iter()
        .map(|face| MeshFace::new(face.iter().map(|index| *index as usize).collect()))
        .collect();
    mesh.edges = source
        .creases
        .iter()
        .map(|crease| {
            let [start, end] = crease.edge.map(|index| index as usize);
            MeshEdge::with_crease(start, end, crease.sharpness.unwrap_or(ALWAYS))
        })
        .collect();
    mesh
}

/// The edges of a mesh of one face that CAD does not draw, each by the number
/// of the vertex it starts at.
type HiddenEdges = Vec<usize>;

/// The edge from the third corner to the fourth, which has no length in a
/// triangle: there the fourth corner repeats the third.
const THIRD_EDGE: usize = 2;

/// The 3D face as a mesh, or nothing when that would change it.
pub(super) fn face_out(face: &Face3D) -> Option<(IfccadMesh, HiddenEdges)> {
    let corners = [
        face.first_corner,
        face.second_corner,
        face.third_corner,
        face.fourth_corner,
    ]
    .map(array);
    let bits = face.invisible_edges.bits();
    if !corners.iter().flatten().all(|value| value.is_finite()) {
        return None;
    }
    let mut hidden: HiddenEdges = (0..4).filter(|edge| bits & (1 << edge) != 0).collect();
    let mut vertices = corners.to_vec();
    if closes_early(&vertices) && !hidden.contains(&THIRD_EDGE) {
        vertices.pop();
        for edge in &mut hidden {
            *edge = (*edge).min(vertices.len() - 1);
        }
    }
    let mesh = IfccadMesh {
        faces: vec![(0..).take(vertices.len()).collect()],
        vertices,
        subdivision_level: 0,
        creases: Vec::new(),
    };
    Some((mesh, hidden))
}

/// The 3D face a mesh stands for: only what [`face_out`] writes, so that any
/// other mesh stays the mesh it is.
pub(super) fn face_in(mesh: &IfccadMesh, hidden: &[usize]) -> Option<Face3D> {
    let corners: Vec<Vector3> = match mesh.vertices.len() {
        3 | 4 => mesh.vertices.iter().map(|v| vector(*v)).collect(),
        _ => return None,
    };
    let [face] = mesh.faces.as_slice() else {
        return None;
    };
    let is_plain = mesh.subdivision_level == 0
        && mesh.creases.is_empty()
        && (0..).take(corners.len()).eq(face.iter().copied())
        && hidden.iter().all(|edge| *edge < corners.len());
    let is_triangle = closes_early(&mesh.vertices) && !hidden.contains(&THIRD_EDGE);
    if !is_plain || is_triangle {
        return None;
    }
    let bits = hidden.iter().fold(0, |bits, edge| {
        let closes_triangle = corners.len() == 3 && *edge == THIRD_EDGE;
        bits | 1 << if closes_triangle { 3 } else { *edge }
    });
    let fourth = corners.get(3).unwrap_or(&corners[2]);
    Some(
        Face3D::new(corners[0], corners[1], corners[2], *fourth)
            .with_invisible_edges(InvisibleEdgeFlags::from_bits(bits)),
    )
}

fn closes_early(vertices: &[[f64; 3]]) -> bool {
    matches!(vertices, [_, _, third, fourth] if third.map(f64::to_bits) == fourth.map(f64::to_bits))
}

/// Whether the face has flags CAD gives no meaning.
pub(super) fn has_unknown_flags(face: &Face3D) -> bool {
    face.invisible_edges.bits() >> 4 != 0
}

/// Whether the mesh would open as a 3D face if nothing said it is a mesh.
pub(super) fn reads_as_face(mesh: &Mesh) -> bool {
    mesh.faces.len() == 1
        && matches!(mesh_out(mesh), Some(IfccadEntityKind::Mesh(mesh)) if face_in(&mesh, &[]).is_some())
}
