//! Subdivision meshes.

use super::*;
use acadrust::entities::{Mesh, MeshEdge, MeshFace};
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
