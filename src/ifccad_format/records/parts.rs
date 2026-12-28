//! What is attached to the parts of an entity: the vertices of a polyline or
//! mesh, the faces of a mesh, and the record that ends one of these or the
//! attributes of an insert. IFCCAD has no word for it, and the DXF the library
//! writes leaves it out. So each part with something attached is a node under
//! that of its entity.

use super::*;
use acadrust::types::LineWeight;

const VERTEX: &str = "vertex";
const FACE: &str = "face";
const END: &str = "sequenceEnd";

/// Whether a child of an entity's node is a part of it.
pub(super) fn is_part(child: &str) -> bool {
    child == END
        || [VERTEX, FACE]
            .iter()
            .any(|kind| index(child, kind).is_some())
}

fn index(child: &str, kind: &str) -> Option<usize> {
    child.strip_prefix(kind)?.parse().ok()
}

/// A part with something attached.
pub(super) struct Attached {
    pub(super) name: String,
    pub(super) handle: Handle,
    pub(super) data: SubentityData,
}

/// The parts of `entity` with something attached.
pub(super) fn attached(entity: &EntityType) -> Vec<Attached> {
    let mut attached = Vec::new();
    let mut add = |kind: &str, index: Option<usize>, handle, data: Option<SubentityData>| {
        if let Some(data) = data.filter(|data| !data.is_empty()) {
            let index = index.map(|index| index.to_string()).unwrap_or_default();
            let name = format!("{kind}{index}");
            attached.push(Attached { name, handle, data });
        }
    };
    let of_record = |common: &EntityCommon| {
        let has_dictionary = common.xdictionary_handle.is_some_and(|at| !at.is_null());
        let is_bare = common.extended_data.is_empty() && common.reactors.is_empty();
        (has_dictionary || !is_bare).then(|| SubentityData {
            extended_data: common.extended_data.clone(),
            reactors: common.reactors.clone(),
            xdictionary_handle: common.xdictionary_handle,
        })
    };
    let (end, data) = match entity {
        EntityType::Polyline2D(line) => {
            for (index, vertex) in line.vertices.iter().enumerate() {
                let data = vertex.subentity.as_deref().cloned();
                add(VERTEX, Some(index), vertex.handle, data);
            }
            (line.seqend_handle, &line.seqend_data)
        }
        EntityType::Polyline3D(line) => {
            for (index, vertex) in line.vertices.iter().enumerate() {
                let data = vertex.subentity.as_deref().cloned();
                add(VERTEX, Some(index), vertex.handle, data);
            }
            (line.seqend_handle, &line.seqend_data)
        }
        EntityType::PolygonMesh(mesh) => {
            for (index, vertex) in mesh.vertices.iter().enumerate() {
                let common = &vertex.common;
                add(VERTEX, Some(index), common.handle, of_record(common));
            }
            (mesh.seqend_handle, &mesh.seqend_data)
        }
        EntityType::PolyfaceMesh(mesh) => {
            for (index, vertex) in mesh.vertices.iter().enumerate() {
                let common = &vertex.common;
                add(VERTEX, Some(index), common.handle, of_record(common));
            }
            for (index, face) in mesh.faces.iter().enumerate() {
                let common = &face.common;
                add(FACE, Some(index), common.handle, of_record(common));
            }
            (mesh.seqend_handle, &mesh.seqend_data)
        }
        EntityType::Insert(insert) => (insert.seqend_handle, &insert.seqend_data),
        _ => return attached,
    };
    add(END, None, end.unwrap_or_default(), data.as_deref().cloned());
    attached
}

/// Whether the points of a classic polyline say more than where they are.
pub(in crate::ifccad_format) fn has_own_points(entity: &EntityType) -> bool {
    let EntityType::Polyline2D(line) = entity else {
        return false;
    };
    let weights = line.vertices.iter().map(|vertex| vertex.line_weight);
    (weights.chain([line.seqend_line_weight])).any(|weight| weight != LineWeight::ByLayer)
        || !attached(entity).is_empty()
}

/// Give a part of `entity` its handle and what is attached to it. `None` when
/// the entity has no such part.
pub(super) fn attach(entity: &mut EntityType, part: Attached) -> Option<()> {
    let Attached { name, handle, data } = part;
    let vertex = index(&name, VERTEX);
    let common = match entity {
        EntityType::Polyline2D(line) if vertex.is_some() => {
            let vertex = line.vertices.get_mut(vertex?)?;
            vertex.handle = handle;
            vertex.subentity = Some(Box::new(data));
            return Some(());
        }
        EntityType::Polyline3D(line) if vertex.is_some() => {
            let vertex = line.vertices.get_mut(vertex?)?;
            vertex.handle = handle;
            vertex.subentity = Some(Box::new(data));
            return Some(());
        }
        EntityType::PolygonMesh(mesh) if name != END => &mut mesh.vertices.get_mut(vertex?)?.common,
        EntityType::PolyfaceMesh(mesh) if name != END => match vertex {
            Some(vertex) => &mut mesh.vertices.get_mut(vertex)?.common,
            None => &mut mesh.faces.get_mut(index(&name, FACE)?)?.common,
        },
        entity => {
            let (end, attached) = match entity {
                EntityType::Polyline2D(line) => (&mut line.seqend_handle, &mut line.seqend_data),
                EntityType::Polyline3D(line) => (&mut line.seqend_handle, &mut line.seqend_data),
                EntityType::PolygonMesh(mesh) => (&mut mesh.seqend_handle, &mut mesh.seqend_data),
                EntityType::PolyfaceMesh(mesh) => (&mut mesh.seqend_handle, &mut mesh.seqend_data),
                EntityType::Insert(insert) => (&mut insert.seqend_handle, &mut insert.seqend_data),
                _ => return None,
            };
            *end = Some(handle);
            *attached = Some(Box::new(data));
            return Some(());
        }
    };
    common.handle = handle;
    common.extended_data = data.extended_data;
    common.reactors = data.reactors;
    common.xdictionary_handle = data.xdictionary_handle;
    Some(())
}

/// Give every part with something attached a handle of its own. One made or
/// copied in memory has none until a CAD file is written.
pub(in crate::ifccad_format) fn number(document: &mut Cow<Document>) {
    let mut seen = HashSet::new();
    let mut unnumbered = Vec::new();
    for entity in document.entities() {
        for part in attached(entity) {
            let is_own = !part.handle.is_null()
                && document.get_entity(part.handle).is_none()
                && !document.objects.contains_key(&part.handle)
                && seen.insert(part.handle);
            if !is_own {
                unnumbered.push((entity.common().handle, part));
            }
        }
    }
    for (entity, mut part) in unnumbered {
        let document = document.to_mut();
        part.handle = document.allocate_handle();
        if let Some(entity) = document.get_entity_mut(entity) {
            attach(entity, part);
        }
    }
}
