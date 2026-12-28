//! What a CAD file holds beyond IFCCAD: application data, dictionaries and
//! the records IFCCAD has no kind for, kept as ordinary IFCX content.
//!
//! Every record is one IFCX node named after its handle. Its values are DXF
//! group codes and values in turn, spelled as in a DXF file, so the file
//! explains itself in a vocabulary that is documented and widely read. A
//! record only its own program can read is kept as the bytes of a DWG file. A
//! dictionary's entries are the node's children. The content sits under
//! `dwg::` next to the drawing; a reader of IFCCAD needs none of it.

use super::*;
use acadrust::document::FileDependency;
use acadrust::entities::SubentityData;
use acadrust::objects::{
    Dictionary, DictionaryCloningFlags, MLineStyle, ObjectType, XRecord, XRecordEntry,
    XRecordValue, XRecordValueType,
};
use acadrust::tables::AppId;
use acadrust::xdata::{ExtendedDataRecord, XDataValue};
use ifccad::IfcxNode;
use serde_json::{json, Map, Value};
use std::borrow::Cow;
use std::collections::{btree_map::Entry, BTreeSet, HashSet};

mod dwg;
mod dxf;
mod exact;
mod parts;
mod properties;
mod settings;
mod source;
mod stored;

use parts::Attached;

pub(super) use dwg::references;
pub(super) use parts::{has_own_points, number as number_parts};
pub(super) use stored::export as export_stored;

const NAMESPACE: &str = "dwg::";
/// The record's DXF name, such as `XRECORD` or `GROUP`.
const TYPE: &str = "dwg::type";
/// The record's own groups; its handle, owner and extension dictionary follow
/// from where the node stands.
const VALUES: &str = "dwg::values";
/// The record of a program's own class, as a DWG file of that version holds it.
const RECORD: &str = "dwg::record";
/// On an object of which a DWG file says more: its record, beside the form
/// everyone can read and with what that form gave instead (see [`exact`]).
const EXACT: &str = "dwg::exact";
/// The body of a solid in the modeler's binary form, which DXF keeps apart
/// from the entity.
const BODY: &str = "dwg::body";
/// The number of a shape in its file and the style that names the file: DXF
/// only has the name, which a reader needs the file for.
const SHAPE: &str = "dwg::shape";
/// On a mesh that is a 3D face in CAD: the edges that are not drawn, each by
/// the number of the vertex it starts at.
const HIDDEN_EDGES: &str = "dwg::hiddenEdges";
/// On a mesh of one face: that it is a mesh in CAD as well, not a 3D face.
const MESH: &str = "MESH";
/// On the drawing: the class table the records' type codes count in.
const CLASSES: &str = "dwg::classes";
/// Application data, each application's values after its name (group 1001).
const XDATA: &str = "dwg::xdata";
/// How many entities of the same owner are drawn before this one.
const POSITION: &str = "dwg::position";
/// The id of the block a dimension or table is drawn by, where IFCCAD cannot
/// draw it, after the annotation scale it is for or `none`.
const PICTURE_BLOCKS: &str = "dwg::pictureBlocks";
/// The drawing commands an entity is shown by, where IFCCAD has no place for
/// them.
const PICTURE: &str = "dwg::picture";
/// On a hatch: the number of a loop and the handle of an object it was drawn
/// from, in turn, for the objects IFCCAD has no kind for.
const SOURCES: &str = "dwg::boundarySources";
/// The variables of the DXF header section that IFCCAD has no field for and
/// that differ from a new document's.
const HEADER: &str = "dwg::header";

/// Names and handles in turn of the records IFCCAD has no id for.
const HANDLES: &str = "dwg::handles";
/// The name an annotation scale stands under in the scale list.
const ENTRY: &str = "dwg::entry";
/// Handles of the objects that watch a record, where its values do not say.
const REACTORS: &str = "dwg::reactors";
const PROPERTIES: &str = "dwg::properties";
/// The names in a dictionary, where they do not stand in the order of the
/// alphabet: IFCX keeps no order of children.
const ORDER: &str = "dwg::order";
const DIMENSION_VARIABLES: &str = "dwg::dimensionVariables";
/// The files a drawing says it needs, nine values each.
const FILES: &str = "dwg::fileDependencies";
/// On a node of IFCCAD itself: how its record reads by IFCCAD alone, for the
/// groups that `dwg::values` gives as the CAD record has them.
const INSTEAD_OF: &str = "dwg::insteadOf";
/// On an entity: values its CAD record keeps that follow from the rest of it,
/// four texts each (see [`stored`]).
const STORED: &str = "dwg::stored";

const EXTENSION: &str = "extensionDictionary";
/// The block record of a layout, for the data attached to it.
const LAYOUT_BLOCK: &str = "blockRecord";
/// The viewport that is a layout's own sheet, for what IFCCAD does not say of it.
const LAYOUT_SHEET: &str = "sheetViewport";
const ROOT: &str = "namedObjects";
const MALFORMED: &str = "malformed IFCX content of an object";
const DISAGREEING: &str =
    "IFCX content of an object that differs from another object of the same thing";
const DICTIONARY: &str = "DICTIONARY";
const XRECORD: &str = "XRECORD";
/// What the children are called that a record owns outside any dictionary.
const OWNED: &str = "owned";

/// Dictionaries whose content the conversion turns into IFCCAD.
const CONVERTED_DICTIONARIES: [&str; 9] = [
    "ACAD_LAYOUT",
    "ACAD_SCALELIST",
    "ACAD_DATALINK",
    "ACAD_PLOTSTYLENAME",
    "ACAD_FIELDLIST",
    "ACAD_FILTER",
    "AcDbContextDataManager",
    ifc_continuity::DICTIONARY,
    ifcx_content::DICTIONARY,
];

/// The application that says how transparent a layer or entity is.
const TRANSPARENCY: &str = "AcCmTransparency";

/// Application data the conversion turns into IFCCAD.
const CONVERTED_APPLICATIONS: [&str; 8] = [
    "AcadAnnotative",
    "AcadAnnoAV",
    "AcadAnnoPO",
    TRANSPARENCY,
    "AcAecLayerStandard",
    "OPENAEC_IFC_XREF",
    "OPENAEC_IFC_XREF_RELOAD",
    ifcx_content::APPLICATION,
];

/// The applications that say how an object adapts to a drawing scale.
const ANNOTATION_APPLICATIONS: [&str; 2] = ["AcadAnnotative", "AcadAnnoPO"];

/// Whether IFCCAD can say of the entity at `handle` that it adapts to a scale.
fn adapts_to_scale(document: &Document, handle: Handle) -> bool {
    // An attribute of a block is no entity of the drawing itself.
    document.get_entity(handle).is_none_or(|entity| {
        matches!(
            entity,
            EntityType::Insert(_)
                | EntityType::Text(_)
                | EntityType::MText(_)
                | EntityType::AttributeDefinition(_)
                | EntityType::Dimension(_)
                | EntityType::Leader(_)
                | EntityType::MultiLeader(_)
                | EntityType::Tolerance(_)
                | EntityType::Hatch(_)
        )
    })
}

fn is_one_of(names: &[&str], name: &str) -> bool {
    names.iter().any(|known| known.eq_ignore_ascii_case(name))
}

/// Objects that become IFCCAD or follow from it.
fn is_converted(object: &ObjectType) -> bool {
    matches!(
        object,
        ObjectType::Layout(_)
            | ObjectType::Scale(_)
            | ObjectType::TableContent(_)
            | ObjectType::TableTemplate(_)
            | ObjectType::ObjectContextData(_)
            | ObjectType::SpatialFilter(_)
            | ObjectType::FieldList(_)
    )
}

/// Whether every new document already has this record.
fn is_standard(object: &ObjectType) -> bool {
    match object {
        ObjectType::MLineStyle(style) => {
            let standard = MLineStyle {
                handle: style.handle,
                owner: style.owner,
                ..MLineStyle::standard()
            };
            *style == standard
        }
        _ => false,
    }
}

fn record_path(drawing_id: u64, handle: Handle) -> String {
    format!("/cad/d{drawing_id}/record/{}", handle.value())
}

/// The symbol tables, which carry data of their own such as the layer filters
/// and the saved layer states.
macro_rules! tables {
    ($($name:literal => $table:ident, $control:ident);* $(;)?) => {
        pub(super) fn table_handles(document: &Document) -> impl Iterator<Item = (&'static str, Handle)> {
            [$(($name, document.$table.handle())),*].into_iter()
        }

        /// Whether a child of the drawing is a table, and not an object of its own.
        fn is_table(name: &str) -> bool {
            [$($name),*].contains(&name)
        }

        pub(super) fn set_table_handle(document: &mut Document, name: &str, handle: Handle) {
            match name {
                $($name => {
                    document.$table.set_handle(handle);
                    document.header.$control = handle;
                })*
                _ => {}
            }
        }
    };
}
tables! {
    "applicationTable" => app_ids, appid_control_handle;
    "blockTable" => block_records, block_control_handle;
    "dimensionStyleTable" => dim_styles, dimstyle_control_handle;
    "layerTable" => layers, layer_control_handle;
    "linePatternTable" => line_types, linetype_control_handle;
    "modelWindowTable" => vports, vport_control_handle;
    "textStyleTable" => text_styles, style_control_handle;
    "ucsTable" => ucss, ucs_control_handle;
    "viewTable" => views, view_control_handle;
    "viewportEntityTable" => vx_table, vpent_hdr_control_handle;
}

/// The path of a CAD object as what comes before its number, and the number.
fn numbered(path: &str) -> Option<(&str, u64)> {
    let kind = path.trim_end_matches(|digit: char| digit.is_ascii_digit());
    let number = path[kind.len()..].parse().ok()?;
    kind.starts_with("/cad/d").then_some((kind, number))
}

fn unclear_link(attribute: &str) -> String {
    format!("what {attribute} says of an object that got another number")
}

fn record_id(drawing_id: u64, path: &str) -> Option<u64> {
    path.strip_prefix("/cad/d")?
        .strip_prefix(&drawing_id.to_string())?
        .strip_prefix("/record/")?
        .parse()
        .ok()
}

/// The numbers of the records kept in `drawing`. A node that only adds to a
/// layout's block or sheet is no record of its own.
pub(super) fn ids(drawing: &IfccadDocument) -> impl Iterator<Item = u64> + '_ {
    let nodes = &drawing.ifcx.nodes;
    let parts: HashSet<&str> = (nodes.values())
        .flat_map(|node| [LAYOUT_BLOCK, LAYOUT_SHEET].map(|name| node.children.get(name)))
        .chain(
            (nodes
                .get(&format!("/cad/d{}", drawing.drawing_id))
                .into_iter())
            .flat_map(|node| &node.children)
            .filter(|(name, _)| is_row(name))
            .map(|(_, child)| Some(child)),
        )
        .filter_map(|child| child?.as_deref())
        .collect();
    (nodes.keys())
        .filter(move |path| !parts.contains(path.as_str()))
        .filter_map(|path| record_id(drawing.drawing_id, path))
}

/// Whether a child of the drawing is a table entry IFCCAD has no id for, such
/// as the line type "ByBlock" or the block of a reference to a file, or a dictionary it holds in another way, under
/// the name [`identity::named_records`] has.
fn is_row(name: &str) -> bool {
    let name = entry_name(name);
    [
        "LTYPE/",
        "STYLE/",
        "SHAPE/",
        "APPID/",
        "DIMSTYLE/",
        identity::BLOCK,
    ]
    .iter()
    .any(|table| name.starts_with(table))
        || (name.strip_prefix("OBJECT/"))
            .is_some_and(|name| is_one_of(&CONVERTED_DICTIONARIES, name))
}

/// An IFCX child name is one step of a path, so a slash in it is spelled out.
fn child_name(name: &str) -> String {
    name.replace('%', "%25").replace('/', "%2F")
}

fn entry_name(child: &str) -> String {
    child.replace("%2F", "/").replace("%25", "%")
}

// ---------------------------------------------------------------- values

type Lines = Vec<String>;

fn push(lines: &mut Lines, code: i32, value: impl Into<String>) {
    lines.push(code.to_string());
    lines.push(value.into());
}

fn push_point(lines: &mut Lines, code: i32, [x, y, z]: [f64; 3]) {
    push(lines, code, real(x));
    push(lines, code + 10, real(y));
    push(lines, code + 20, real(z));
}

fn real(value: f64) -> String {
    format!("{value:?}")
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut text, byte| {
        write!(text, "{byte:02X}").expect("writing to a string");
        text
    })
}

fn bytes(text: &str) -> Option<Vec<u8>> {
    let digits = text.as_bytes();
    if !digits.len().is_multiple_of(2) {
        return None;
    }
    digits
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .collect()
}

fn handle_text(handle: Handle) -> String {
    format!("{:X}", handle.value())
}

fn parse_handle(text: &str) -> Option<Handle> {
    u64::from_str_radix(text.trim(), 16).ok().map(Handle::new)
}

/// Group codes and values in turn, as pairs.
fn pairs(value: &Value) -> Option<Vec<(i32, &str)>> {
    let lines = value.as_array()?;
    if lines.len() % 2 != 0 {
        return None;
    }
    lines
        .chunks(2)
        .map(|pair| Some((pair[0].as_str()?.trim().parse().ok()?, pair[1].as_str()?)))
        .collect()
}

fn xdata_lines<'a>(records: impl Iterator<Item = &'a ExtendedDataRecord>) -> Lines {
    let mut lines = Lines::new();
    for record in records {
        push(&mut lines, 1001, record.application_name.clone());
        for value in &record.values {
            match value {
                XDataValue::String(text) => push(&mut lines, 1000, text.clone()),
                XDataValue::ControlString(text) => push(&mut lines, 1002, text.clone()),
                XDataValue::LayerName(text) => push(&mut lines, 1003, text.clone()),
                XDataValue::BinaryData(data) => push(&mut lines, 1004, hex(data)),
                XDataValue::Handle(handle) => push(&mut lines, 1005, handle_text(*handle)),
                XDataValue::Point3D(p) => push_point(&mut lines, 1010, array(*p)),
                XDataValue::Position3D(p) => push_point(&mut lines, 1011, array(*p)),
                XDataValue::Displacement3D(p) => push_point(&mut lines, 1012, array(*p)),
                XDataValue::Direction3D(p) => push_point(&mut lines, 1013, array(*p)),
                XDataValue::Real(value) => push(&mut lines, 1040, real(*value)),
                XDataValue::Distance(value) => push(&mut lines, 1041, real(*value)),
                XDataValue::ScaleFactor(value) => push(&mut lines, 1042, real(*value)),
                XDataValue::Integer16(value) => push(&mut lines, 1070, value.to_string()),
                XDataValue::Integer32(value) => push(&mut lines, 1071, value.to_string()),
            }
        }
    }
    lines
}

/// The point whose X the pair at `index` holds.
fn point(pairs: &[(i32, &str)], index: usize) -> Option<[f64; 3]> {
    let (code, x) = pairs[index];
    let axis = |offset: usize| {
        let (at, value) = *pairs.get(index + offset)?;
        (at == code + 10 * offset as i32)
            .then(|| value.trim().parse().ok())
            .flatten()
    };
    Some([x.trim().parse().ok()?, axis(1)?, axis(2)?])
}

fn xdata_records(pairs: &[(i32, &str)]) -> Option<Vec<ExtendedDataRecord>> {
    let mut records: Vec<ExtendedDataRecord> = Vec::new();
    let mut index = 0;
    while index < pairs.len() {
        let (code, text) = pairs[index];
        index += 1;
        if code == 1001 {
            records.push(ExtendedDataRecord::new(text));
            continue;
        }
        let number = text.trim();
        let value = match code {
            1000 => XDataValue::String(text.to_owned()),
            1002 => XDataValue::ControlString(text.to_owned()),
            1003 => XDataValue::LayerName(text.to_owned()),
            1004 => XDataValue::BinaryData(bytes(number)?),
            1005 => XDataValue::Handle(parse_handle(number)?),
            1010..=1013 => {
                let value = vector(point(pairs, index - 1)?);
                index += 2;
                match code {
                    1010 => XDataValue::Point3D(value),
                    1011 => XDataValue::Position3D(value),
                    1012 => XDataValue::Displacement3D(value),
                    _ => XDataValue::Direction3D(value),
                }
            }
            1040 => XDataValue::Real(number.parse().ok()?),
            1041 => XDataValue::Distance(number.parse().ok()?),
            1042 => XDataValue::ScaleFactor(number.parse().ok()?),
            1070 => XDataValue::Integer16(number.parse().ok()?),
            1071 => XDataValue::Integer32(number.parse().ok()?),
            _ => return None,
        };
        records.last_mut()?.add_value(value);
    }
    Some(records)
}

fn xrecord_lines(record: &XRecord) -> Lines {
    let mut lines = Lines::new();
    push(&mut lines, 280, record.cloning_flags.to_value().to_string());
    for entry in &record.entries {
        let code = entry.code;
        match &entry.value {
            XRecordValue::String(text) => push(&mut lines, code, text.clone()),
            XRecordValue::Double(value) => push(&mut lines, code, real(*value)),
            XRecordValue::Int16(value) => push(&mut lines, code, value.to_string()),
            XRecordValue::Int32(value) => push(&mut lines, code, value.to_string()),
            XRecordValue::Int64(value) => push(&mut lines, code, value.to_string()),
            XRecordValue::Byte(value) => push(&mut lines, code, value.to_string()),
            XRecordValue::Bool(value) => push(&mut lines, code, u8::from(*value).to_string()),
            XRecordValue::Handle(value) => push(&mut lines, code, handle_text(*value)),
            XRecordValue::Point3D(x, y, z) => push_point(&mut lines, code, [*x, *y, *z]),
            XRecordValue::Chunk(data) => push(&mut lines, code, hex(data)),
        }
    }
    lines
}

fn xrecord(pairs: &[(i32, &str)]) -> Option<XRecord> {
    let mut record = XRecord::new();
    let (first, rest) = pairs.split_first()?;
    if first.0 != 280 {
        return None;
    }
    record.cloning_flags = DictionaryCloningFlags::from_value(first.1.trim().parse().ok()?);
    let mut index = 0;
    while index < rest.len() {
        let (code, text) = rest[index];
        let number = text.trim();
        let value = match XRecordValueType::from_code(code) {
            XRecordValueType::Double => XRecordValue::Double(number.parse().ok()?),
            XRecordValueType::Byte => XRecordValue::Byte(number.parse().ok()?),
            XRecordValueType::Int16 => XRecordValue::Int16(number.parse().ok()?),
            XRecordValueType::Int32 => XRecordValue::Int32(number.parse().ok()?),
            XRecordValueType::Int64 => XRecordValue::Int64(number.parse().ok()?),
            XRecordValueType::Bool => XRecordValue::Bool(number.parse::<u8>().ok()? != 0),
            XRecordValueType::Handle | XRecordValueType::ObjectId => {
                XRecordValue::Handle(parse_handle(number)?)
            }
            XRecordValueType::Chunk => XRecordValue::Chunk(bytes(number)?),
            XRecordValueType::Point3D => match point(rest, index) {
                Some([x, y, z]) => {
                    index += 2;
                    XRecordValue::Point3D(x, y, z)
                }
                None => XRecordValue::Double(number.parse().ok()?),
            },
            XRecordValueType::String | XRecordValueType::Unknown => {
                XRecordValue::String(text.to_owned())
            }
        };
        record.entries.push(XRecordEntry::new(code, value));
        index += 1;
    }
    Some(record)
}

/// The objects that watch a record, as its groups name them.
fn reactors_in<'t>(lines: impl IntoIterator<Item = &'t str>) -> Vec<Handle> {
    let mut lines = lines.into_iter();
    std::iter::from_fn(|| Some((lines.next()?.trim(), lines.next()?)))
        .skip_while(|group| *group != ("102", "{ACAD_REACTORS"))
        .skip(1)
        .take_while(|(code, _)| *code == "330")
        .filter_map(|(_, value)| parse_handle(value))
        .collect()
}

/// `then` with an object that says itself what watches it and what extends
/// it. The library reads both beside what the document knows of every handle.
macro_rules! with_own_ties {
    ($object:expr, $name:ident => $then:expr) => {
        match $object {
            ObjectType::Associative($name) => Some($then),
            ObjectType::ClassObject($name) => Some($then),
            ObjectType::DataObject($name) => Some($then),
            ObjectType::Dictionary($name) => Some($then),
            ObjectType::DynamicBlock($name) => Some($then),
            ObjectType::GeoData($name) => Some($then),
            ObjectType::Layout($name) => Some($then),
            ObjectType::Material($name) => Some($then),
            ObjectType::ObjectContextData($name) => Some($then),
            ObjectType::PlotSettings($name) => Some($then),
            ObjectType::VisualStyle($name) => Some($then),
            ObjectType::XRecord($name) => Some($then),
            _ => None,
        }
    };
}

/// Name the owner of what a conversion puts in an extension dictionary.
fn set_owner(object: &mut ObjectType, owner: Handle) {
    match object {
        ObjectType::Dictionary(object) => object.owner = owner,
        ObjectType::XRecord(object) => object.owner = owner,
        _ => {}
    }
}

/// Add the boundary sources in `lines` to a hatch.
fn add_sources(document: &mut Document, hatch: Handle, lines: &Value) -> Option<()> {
    let (pairs, []) = lines.as_array()?.as_chunks::<2>() else {
        return None;
    };
    for [index, source] in pairs {
        let source = parse_handle(source.as_str()?)?;
        let index: usize = index.as_str()?.parse().ok()?;
        if document.get_entity(source).is_none() {
            continue;
        }
        let Some(EntityType::Hatch(hatch)) = document.get_entity_mut(hatch) else {
            return None;
        };
        if let Some(path) = hatch.paths.get_mut(index) {
            path.boundary_handles.push(source);
        }
    }
    Some(())
}

/// What watches the object at `handle`.
fn watchers(document: &Document, handle: Handle) -> Vec<Handle> {
    let own = (document.objects.get(&handle))
        .and_then(|object| with_own_ties!(object, object => object.reactors.clone()));
    let mut watchers = match document.objects.get(&handle) {
        Some(ObjectType::ImageDefinition(definition)) => definition.reactors.clone(),
        _ => own.unwrap_or_default(),
    };
    for reactor in document.object_reactors(handle) {
        if !watchers.contains(reactor) {
            watchers.push(*reactor);
        }
    }
    watchers
}

fn dictionary_lines(dictionary: &Dictionary) -> Lines {
    let mut lines = Lines::new();
    push(&mut lines, 280, u8::from(dictionary.hard_owner).to_string());
    push(&mut lines, 281, dictionary.duplicate_cloning.to_string());
    for name in &dictionary.hard_owner_entries {
        push(&mut lines, 3, name.clone());
    }
    lines
}

fn dictionary(pairs: &[(i32, &str)]) -> Dictionary {
    let mut dictionary = Dictionary::new();
    for (code, value) in pairs {
        match code {
            280 => dictionary.hard_owner = value.trim() == "1",
            281 => dictionary.duplicate_cloning = value.trim().parse().unwrap_or(1),
            3 => dictionary.hard_owner_entries.push((*value).to_owned()),
            _ => {}
        }
    }
    dictionary
}

// ---------------------------------------------------------------- writing

/// Add to the drawing what the document holds beyond it.
pub(super) fn export(writer: &mut Writer) -> Result<(), Error> {
    let document = writer.document;
    let prefix = format!("/cad/d{}", writer.drawing.drawing_id);
    let omitted = std::mem::take(&mut writer.omitted);
    let mut owned: HashMap<Handle, Vec<Handle>> = HashMap::new();
    for (handle, object) in &document.objects {
        if matches!(object, ObjectType::Dictionary(_)) {
            continue;
        }
        let owner = document.object_owner(*handle);
        if let Some(owner) = owner.filter(|owner| !owner.is_null()) {
            owned.entry(owner).or_default().push(*handle);
        }
    }
    let sheets: Vec<(Handle, Handle)> = (document.objects.iter())
        .filter_map(|(handle, object)| match object {
            ObjectType::Layout(layout) => {
                Some((*handle, layout::overall_viewport(document, layout)?))
            }
            _ => None,
        })
        .collect();
    let drawing_id = writer.drawing.drawing_id;
    let sheet_paths = (sheets.iter()).map(|(_, sheet)| (*sheet, record_path(drawing_id, *sheet)));
    let paths: BTreeMap<Handle, String> = converted_paths(writer, &prefix)
        .into_iter()
        .chain(sheet_paths)
        .collect();
    let (file, beside, malformed) = ifcx_content::read(document);
    let mut export = Export {
        document,
        drawing_id,
        nodes: BTreeMap::new(),
        dictionaries: HashSet::new(),
        extensions: document.owned_dictionaries().into_iter().collect(),
        pending: Vec::new(),
        lost: BTreeMap::new(),
        owned,
        native: (writer.multi_leader_styles.keys())
            .chain(writer.table_styles.keys())
            .chain(&writer.fields)
            .copied()
            .collect(),
        held: (writer.table_data_links.keys().copied())
            .chain(plot_styles::held(document, &writer.drawing.plot_styles))
            .chain(ifcx_content::held(document))
            .chain(ifc_continuity::held(document))
            .chain(dimension::held_associations(document, &writer.entity_ids))
            .collect(),
        whole: false,
        schemas: &file.schemas,
        paths: &paths,
    };
    let attributes: HashMap<Handle, &EntityCommon> = document
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Insert(insert) => Some(&insert.attributes),
            _ => None,
        })
        .flatten()
        .map(|attribute| (attribute.common.handle, &attribute.common))
        .collect();
    for (handle, path) in &paths {
        let entity = document.get_entity(*handle);
        let common = entity
            .map(EntityType::common)
            .or_else(|| attributes.get(handle).copied());
        let overrides = matches!(
            entity,
            Some(EntityType::Dimension(_) | EntityType::Leader(_) | EntityType::Tolerance(_))
        );
        export.data(path, *handle, common, overrides);
        if let Some(common) = common {
            export.properties(path, common);
            export.reactors(path, &common.reactors, &[]);
            let is_drawn_in_ifccad = matches!(
                entity,
                Some(EntityType::Leader(_) | EntityType::MultiLeader(_) | EntityType::Tolerance(_))
            );
            if let Some(commands) = (common.graphic_data.as_ref())
                .filter(|commands| !commands.is_empty() && !is_drawn_in_ifccad)
            {
                export.set(path, PICTURE, json!(hex(commands)));
            }
        }
        match entity {
            Some(EntityType::Face3D(face)) => {
                if let Some((_, hidden)) = mesh::face_out(face).filter(|(_, h)| !h.is_empty()) {
                    export.set(path, HIDDEN_EDGES, json!(hidden));
                }
            }
            Some(EntityType::Mesh(mesh)) if mesh::reads_as_face(mesh) => {
                export.set(path, TYPE, json!(MESH));
            }
            _ => {}
        }
        export.owned_by(path, *handle);
        if let Some(entity) = entity {
            export.parts(path, entity);
        }
        if let Some(ObjectType::Layout(layout)) = document.objects.get(handle) {
            let block = export.path(layout.block_record);
            export.data(&block, layout.block_record, None, false);
            if export.holds(&block) {
                export.link(path, LAYOUT_BLOCK, block);
            }
        }
    }
    for (layout, sheet) in &sheets {
        if let (Some(layout), true) = (paths.get(layout), export.holds(&paths[sheet])) {
            export.link(layout, LAYOUT_SHEET, paths[sheet].clone());
        }
    }
    for (name, handle) in table_handles(document) {
        let path = export.path(handle);
        export.data(&path, handle, None, false);
        export.owned_by(&path, handle);
        if export.holds(&path) {
            export.link(&prefix, name, path);
        }
    }
    let mut said: HashMap<Handle, Lines> = properties::row_lines(document).collect();
    said.extend(properties::window_lines(
        document,
        &writer.drawing,
        &writer.model_window_handles,
    ));
    for (handle, path) in &paths {
        if let Some(lines) = said.remove(handle) {
            export.set(path, PROPERTIES, json!(lines));
        }
    }
    // What hangs on a reference to an IFC file IFCCAD holds itself.
    let references: HashSet<Handle> = (document.block_records.iter())
        .filter(|record| record.flags.is_xref || record.flags.is_xref_overlay)
        .filter(|record| !ifc_xref::is_ifc_path(&record.xref_path))
        .map(|record| record.handle)
        .collect();
    let mut rows = HashMap::new();
    for (name, handle) in identity::named_records(document) {
        let is_left_out = name.starts_with(identity::BLOCK) && !references.contains(&handle);
        if !is_row(&name) || is_left_out || paths.contains_key(&handle) {
            continue;
        }
        rows.insert(handle, child_name(&name));
        let path = export.path(handle);
        if let Some(lines) = said.remove(&handle) {
            export.set(&path, PROPERTIES, json!(lines));
        }
        export.data(&path, handle, None, false);
        // What a dictionary owns is what it lists.
        if !name.starts_with("OBJECT/") {
            export.owned_by(&path, handle);
        }
        if export.holds(&path) {
            export.link(&prefix, &child_name(&name), path);
        }
    }
    let windows: HashSet<Handle> = (document.vports.iter())
        .map(|window| window.handle)
        .filter(|handle| !handle.is_null() && !paths.contains_key(handle))
        .collect();
    for (handle, lines) in dxf::windows(document, &windows)? {
        let path = export.path(handle);
        export.set(&path, TYPE, json!(dxf::WINDOW));
        export.set(&path, VALUES, json!(lines));
        export.data(&path, handle, None, false);
        export.owned_by(&path, handle);
        export.link(&prefix, &format!("window{}", handle.value()), path);
    }
    if !document.file_dependencies.is_empty() {
        let files = document.file_dependencies.iter().flat_map(file_lines);
        export.set(&prefix, FILES, json!(files.collect::<Lines>()));
    }
    if let Some(root) = document.named_objects_dictionary() {
        let path = format!("{prefix}/{ROOT}");
        for (name, handle) in &root.entries {
            export.entry(&path, name, *handle);
        }
        export.data(
            &path,
            document.header.named_objects_dict_handle,
            None,
            false,
        );
        if export.holds(&path) {
            export.order(&path, root);
            export.link(&prefix, ROOT, path);
        }
    }
    if let Some(ObjectType::Dictionary(scales)) = (document.named_objects_dictionary())
        .and_then(|root| document.objects.get(&root.get("ACAD_SCALELIST")?))
    {
        for (name, handle) in &scales.entries {
            let (Some(id), Some(ObjectType::Scale(scale))) = (
                writer.annotation_scales.get(handle),
                document.objects.get(handle),
            ) else {
                continue;
            };
            if scale.name != *name {
                let path = format!("{prefix}/annotationScale/{}", id.0);
                export.set(&path, ENTRY, json!(name));
            }
        }
    }
    if let Some(carried) = &document.header.dxf_dim_variables {
        export.set(&prefix, DIMENSION_VARIABLES, json!(carried));
    }
    let refused = std::mem::take(&mut writer.refused);
    let kept = export.convert(&omitted, &refused)?;
    for (handle, reason) in &refused {
        if !kept.contains(handle) {
            export.lose(reason.clone());
        }
    }
    let unread: BTreeSet<Handle> = (omitted.iter().map(|entity| entity.handle))
        .chain(refused.keys().copied())
        .filter(|handle| kept.contains(handle))
        .collect();
    writer.cad_records = (unread.into_iter())
        .map(|handle| IfccadCadRecord {
            handle,
            kind: (export.nodes.get(&export.path(handle)))
                .and_then(|node| node.attributes.get(TYPE)?.as_str())
                .map_or_else(|| kind_of(document, handle), str::to_owned),
            reason: refused.get(&handle).cloned(),
        })
        .collect();
    let mut sources: BTreeMap<u64, Lines> = BTreeMap::new();
    for (id, index, source) in std::mem::take(&mut writer.hatch_sources_kept) {
        if document.get_entity(source).is_some() {
            let lines = sources.entry(id).or_default();
            lines.extend([index.to_string(), handle_text(source)]);
        }
    }
    for (id, lines) in sources {
        export.set(&format!("{prefix}/e{id}"), SOURCES, json!(lines));
    }
    let mut drawn = Vec::new();
    let mut blocks: BTreeMap<&String, Lines> = BTreeMap::new();
    for (handle, picture) in std::mem::take(&mut writer.pictures_kept) {
        let Some(path) = paths.get(&handle) else {
            continue;
        };
        match picture.saved {
            Saved::Commands(bytes) => export.set(path, PICTURE, json!(hex(&bytes))),
            Saved::Block { record, scale } => match paths.get(&record) {
                Some(block) => {
                    let id = block.rsplit('/').next().unwrap_or_default().to_owned();
                    (blocks.entry(path).or_default()).extend([picture_scale(scale), id]);
                }
                None => {
                    export.lose(format!("picture: {}", picture.reason));
                    continue;
                }
            },
        }
        drawn.push((handle, format!("picture: {}", picture.reason)));
    }
    for (path, blocks) in blocks {
        export.set(path, PICTURE_BLOCKS, json!(blocks));
    }
    for (handle, reason) in drawn {
        note_record(writer, handle, reason);
    }
    let beside: Vec<_> = (beside.into_iter())
        .map(|(path, mut node)| {
            export.follow(&mut node);
            (path, node)
        })
        .collect();
    let nodes = export.nodes;
    for (name, count) in export.lost {
        for _ in 0..count {
            writer.losses.note(name.clone());
        }
    }
    for _ in 0..malformed {
        writer.losses.note(MALFORMED);
    }
    let content = &mut writer.drawing.ifcx;
    content.header = file.header;
    content.imports = file.imports;
    content.schemas = file.schemas;
    let mut used = BTreeSet::new();
    for (path, node) in beside.into_iter().chain(nodes) {
        used.extend(node.attributes.keys().filter(|name| is_own(name)).cloned());
        let target = content.nodes.entry(path).or_default();
        target.children.extend(node.children);
        target.inherits.extend(node.inherits);
        target.attributes.extend(node.attributes);
    }
    let ids: HashSet<u64> = identity::ids(&writer.drawing).map(|(_, id)| id).collect();
    let standard: HashSet<String> = (identity::named_records(&Document::new()).into_iter())
        .map(|(name, _)| name)
        .collect();
    let mut handles = Lines::new();
    let mut named = identity::named_records(document);
    named.sort();
    for (name, handle) in named {
        let kept = !name.starts_with("OBJECT/")
            || standard.contains(&name)
            || identity::is_made_again(&name);
        if kept && !ids.contains(&handle.value()) {
            handles.extend([name, handle_text(handle)]);
        }
    }
    let mut set = |drawing: &mut IfccadDocument, path: &str, name: &str, lines: Lines| {
        used.insert(name.to_owned());
        let node = drawing.ifcx.nodes.entry(path.to_owned()).or_default();
        node.attributes.insert(name.to_owned(), json!(lines));
    };
    set(&mut writer.drawing, &prefix, HANDLES, handles);
    let mut given = structure_in(
        &writer.drawing,
        #[cfg(feature = "mline-pilot")]
        None,
        &mut Losses::default(),
    )?;
    layout::read_views(
        &writer.drawing,
        &mut given.document,
        &mut given.names,
        &given.papers,
    )?;
    let residues = dxf::residues(document, &mut given.document)?;
    let inexact = exact::inexact(writer, &given.document)?;
    let overrides = overrides(writer, given)?;
    let owners: HashMap<Handle, Handle> = (sheets.iter())
        .map(|(layout, sheet)| (*sheet, *layout))
        .collect();
    for (handle, (values, instead_of)) in residues {
        if let Some(layout) = owners.get(&handle).and_then(|layout| paths.get(layout)) {
            let node = writer.drawing.ifcx.nodes.entry(layout.clone()).or_default();
            (node.children).insert(LAYOUT_SHEET.to_owned(), Some(paths[&handle].clone()));
        }
        let row = rows.remove(&handle).map(|name| {
            let path = record_path(writer.drawing.drawing_id, handle);
            let node = (writer.drawing.ifcx.nodes.entry(prefix.clone())).or_default();
            node.children.insert(name, Some(path.clone()));
            path
        });
        if let Some(path) = paths.get(&handle).or(row.as_ref()) {
            set(&mut writer.drawing, path, VALUES, values);
            set(&mut writer.drawing, path, INSTEAD_OF, instead_of);
            writer.losses.retract(handle);
        }
    }
    for (path, values, instead_of) in overrides {
        set(&mut writer.drawing, &path, VALUES, values);
        set(&mut writer.drawing, &path, INSTEAD_OF, instead_of);
    }
    exact::export(writer, &inexact)?;
    for name in used {
        if let Some(schema) = schema(&name) {
            writer.drawing.ifcx.schemas.insert(name, schema);
        }
    }
    Ok(())
}

/// The settings a dimension has of its own, where IFCCAD gives others: one
/// that repeats its style, or that IFCCAD does not know.
fn overrides(writer: &Writer, given: Structure) -> Result<Vec<(String, Lines, Lines)>, Error> {
    let own: HashMap<u64, &ExtendedDataRecord> = (writer.document.entities())
        .filter_map(|entity| match entity {
            EntityType::Dimension(dimension) => Some(&dimension.base().common),
            _ => None,
        })
        .filter_map(|common| {
            let id = writer.entity_ids.get(&common.handle)?;
            Some((*id, common.extended_data.get_record("ACAD")?))
        })
        .collect();
    let Structure {
        mut document,
        names,
        ..
    } = given;
    let drawing = &writer.drawing;
    let owner = document.header.model_space_block_handle;
    let mut overrides = Vec::new();
    let papers = drawing.paper_layouts.iter().flat_map(|p| &p.entities);
    let blocks = drawing.blocks.iter().flat_map(|block| &block.entities);
    for entity in drawing.model.entities.iter().chain(papers).chain(blocks) {
        let Some(own) = own.get(&entity.id()) else {
            continue;
        };
        let losses = &mut Losses::default();
        let read = add_in(&mut document, entity, owner, drawing, &names, losses)?;
        let read = read.and_then(|handle| document.get_entity(handle));
        let read = read.and_then(|entity| entity.common().extended_data.get_record("ACAD"));
        if !dimension::same_overrides(Some(own), read) {
            overrides.push((
                format!("/cad/d{}/e{}", drawing.drawing_id, entity.id()),
                xdata_lines(std::iter::once(*own)),
                xdata_lines(read.into_iter()),
            ));
        }
    }
    Ok(overrides)
}

/// Tell that IFCCAD lacks something of an entity that travels beside it.
fn note_record(writer: &mut Writer, handle: Handle, reason: String) {
    let known = (writer.cad_records.iter_mut()).find(|record| record.handle == handle);
    if let Some(known) = known {
        known.reason = Some(match known.reason.take() {
            Some(first) => format!("{first}; {reason}"),
            None => reason,
        });
        return;
    }
    writer.cad_records.push(IfccadCadRecord {
        handle,
        kind: kind_of(writer.document, handle),
        reason: Some(reason),
    });
}

/// The saved picture of an entity that IFCCAD cannot draw.
pub(super) struct Picture {
    pub(super) saved: Saved,
    pub(super) reason: String,
}

pub(super) enum Saved {
    /// A block, for the annotation scale it is meant for if for one only.
    Block {
        record: Handle,
        scale: Option<ifccad::IfccadAnnotationScaleId>,
    },
    Commands(Vec<u8>),
}

fn picture_scale(scale: Option<ifccad::IfccadAnnotationScaleId>) -> String {
    scale.map_or_else(|| "none".to_owned(), |scale| scale.0.to_string())
}

fn entity_node(drawing: &IfccadDocument, id: u64) -> Option<&IfcxNode> {
    (drawing.ifcx.nodes).get(&format!("/cad/d{}/e{id}", drawing.drawing_id))
}

/// The mesh `id`, or the 3D face it is in CAD.
pub(super) fn mesh_in(
    drawing: &IfccadDocument,
    id: u64,
    mesh: &ifccad::IfccadMesh,
    losses: &mut Losses,
) -> EntityType {
    let said = |name| entity_node(drawing, id)?.attributes.get(name);
    let hidden: Option<Vec<usize>> = said(HIDDEN_EDGES).map_or(Some(Vec::new()), |edges| {
        serde_json::from_value(edges.clone()).ok()
    });
    let is_mesh = said(TYPE).and_then(Value::as_str) == Some(MESH);
    let face = (hidden.as_ref())
        .filter(|_| !is_mesh)
        .and_then(|hidden| mesh::face_in(mesh, hidden));
    match face {
        Some(face) => EntityType::Face3D(face),
        None => {
            if hidden.is_none_or(|hidden| !hidden.is_empty()) {
                losses.note("the hidden edges of a mesh that is no 3D face");
            }
            EntityType::Mesh(mesh::mesh_in(mesh))
        }
    }
}

/// The block that entity `id` is drawn by, where IFCCAD does not draw it.
pub(super) fn picture_block(
    drawing: &IfccadDocument,
    names: &Names,
    id: u64,
    scale: Option<ifccad::IfccadAnnotationScaleId>,
) -> Option<String> {
    let blocks = (entity_node(drawing, id)?.attributes).get(PICTURE_BLOCKS)?;
    let (pairs, _) = blocks.as_array()?.as_chunks::<2>();
    let scale = picture_scale(scale);
    let [_, block] = pairs.iter().find(|[at, _]| at.as_str() == Some(&scale))?;
    names.blocks.get(&block.as_str()?.parse().ok()?).cloned()
}

/// Whether saved drawing commands hold any: they begin with their size and
/// their number, and many a program saves nothing more.
pub(super) fn draws(commands: &[u8]) -> bool {
    !matches!(commands, [] | [_, _, _, _, 0, 0, 0, 0])
}

/// Keep what the entities in `writer.partial` say that the finished drawing
/// does not. Only opening that drawing tells what it says of them.
pub(super) fn export_partial(writer: &mut Writer) {
    let partial = std::mem::take(&mut writer.partial);
    if partial.is_empty() {
        return;
    }
    let residues = partial_residues(writer, &partial).unwrap_or_default();
    for (handle, missed) in partial {
        let Some((values, instead_of)) = residues.get(&handle) else {
            missed.into_iter().for_each(|what| writer.losses.note(what));
            continue;
        };
        let id = writer.entity_ids[&handle];
        let path = format!("/cad/d{}/e{id}", writer.drawing.drawing_id);
        let nodes = &mut writer.drawing.ifcx;
        let attributes = &mut nodes.nodes.entry(path).or_default().attributes;
        for (name, lines) in [(VALUES, values), (INSTEAD_OF, instead_of)] {
            // The settings a dimension has of its own come last.
            let settings = attributes.get(name).and_then(Value::as_array).cloned();
            let lines = lines.iter().map(|line| json!(line));
            let lines = lines.chain(settings.into_iter().flatten()).collect();
            attributes.insert(name.to_owned(), Value::Array(lines));
            if let Some(schema) = schema(name) {
                nodes.schemas.insert(name.to_owned(), schema);
            }
        }
        note_record(writer, handle, missed.join("; "));
    }
    writer.cad_records.sort_by_key(|record| record.handle);
}

fn partial_residues(
    writer: &mut Writer,
    partial: &BTreeMap<Handle, Vec<String>>,
) -> Result<HashMap<Handle, (Lines, Lines)>, Error> {
    let ids: HashMap<Handle, u64> = (partial.keys())
        .filter_map(|handle| Some((*handle, *writer.entity_ids.get(handle)?)))
        .collect();
    let kept: HashSet<u64> = ids.values().copied().collect();
    let mut opened = None;
    if !needs_whole_drawing(&writer.drawing, &kept) {
        let rest = Rest::set_aside(&mut writer.drawing, kept);
        opened = Ifccad.import_ifccad(&writer.drawing).ok();
        rest.put_back(&mut writer.drawing);
    }
    let mut opened = match opened {
        Some(opened) => opened,
        None => Ifccad.import_ifccad(&writer.drawing)?,
    };
    let handles = (ids.into_iter())
        .filter_map(|(handle, id)| Some((handle, *opened.entity_handles.get(&id)?)))
        .collect();
    dxf::entity_residues(writer.document, &mut opened.document, &handles)
}

/// Whether opening one of these entities takes more than those it names: a
/// viewport is numbered among the others, a picture finds its definition by
/// the name of the file, and a polyline of an old kind is in the preservation.
fn needs_whole_drawing(drawing: &IfccadDocument, ids: &HashSet<u64>) -> bool {
    let is_preserved = drawing.preservation.is_some();
    let papers = drawing.paper_layouts.iter().flat_map(|p| &p.entities);
    let blocks = drawing.blocks.iter().flat_map(|block| &block.entities);
    let mut entities = drawing.model.entities.iter().chain(papers).chain(blocks);
    entities.any(|entity| {
        ids.contains(&entity.id())
            && match entity.as_native().map(|entity| &entity.kind) {
                Some(IfccadEntityKind::Viewport(_) | IfccadEntityKind::Image(_)) => true,
                Some(
                    IfccadEntityKind::PlanarPolyline { .. }
                    | IfccadEntityKind::SpatialPolyline { .. },
                ) => is_preserved,
                _ => false,
            }
    })
}

/// The entities of each block, sheet and the model.
pub(super) fn entity_lists(
    drawing: &mut IfccadDocument,
) -> impl Iterator<Item = &mut Vec<IfccadEntity>> {
    let papers = (drawing.paper_layouts.iter_mut()).map(|paper| &mut paper.entities);
    let blocks = drawing.blocks.iter_mut().map(|block| &mut block.entities);
    std::iter::once(&mut drawing.model.entities)
        .chain(papers)
        .chain(blocks)
}

/// What a drawing holds, while only some of its entities are in it.
struct Rest {
    entities: Vec<Vec<IfccadEntity>>,
    nodes: BTreeMap<String, IfcxNode>,
    preservation: Option<ifccad::IfccadPreservation>,
}

impl Rest {
    /// Leave only the entities `kept`, and those they name, in the drawing.
    fn set_aside(drawing: &mut IfccadDocument, mut kept: HashSet<u64>) -> Self {
        let entities: Vec<_> = entity_lists(drawing).map(std::mem::take).collect();
        let native: HashMap<u64, &IfccadEntityKind> = (entities.iter().flatten())
            .filter_map(|entity| Some((entity.id(), &entity.as_native()?.kind)))
            .collect();
        let mut open: Vec<u64> = kept.iter().copied().collect();
        while let Some(id) = open.pop() {
            let named = native.get(&id).map(|kind| named_entities(kind));
            open.extend(named.into_iter().flatten().filter(|id| kept.insert(*id)));
        }
        for (list, all) in entity_lists(drawing).zip(&entities) {
            let all = all.iter().filter(|entity| entity.as_native().is_some());
            let all = all.filter(|entity| kept.contains(&entity.id()));
            list.extend(all.cloned());
        }
        let nodes = std::mem::take(&mut drawing.ifcx.nodes);
        let root = format!("/cad/d{}", drawing.drawing_id);
        let attributes = kept.iter().flat_map(|id| match native.get(id) {
            Some(IfccadEntityKind::BlockInstance { attributes, .. }) => attributes.as_slice(),
            _ => &[],
        });
        let ids = kept.iter().copied().chain(attributes.map(|own| own.id));
        let paths = ids.map(|id| format!("{root}/e{id}"));
        for path in paths.chain([root.clone()]) {
            if let Some(node) = nodes.get(&path) {
                let attributes = node.attributes.clone();
                let node = IfcxNode {
                    attributes,
                    ..Default::default()
                };
                drawing.ifcx.nodes.insert(path, node);
            }
        }
        Self {
            entities,
            nodes,
            preservation: drawing.preservation.take(),
        }
    }

    fn put_back(self, drawing: &mut IfccadDocument) {
        for (list, all) in entity_lists(drawing).zip(self.entities) {
            *list = all;
        }
        drawing.ifcx.nodes = self.nodes;
        drawing.preservation = self.preservation;
    }
}

/// The other entities an entity needs to be opened.
fn named_entities(kind: &IfccadEntityKind) -> Vec<u64> {
    match kind {
        IfccadEntityKind::Hatch(hatch) => (hatch.loops.iter())
            .flat_map(|hatch_loop| hatch_loop.source_entity_ids.iter().copied())
            .collect(),
        IfccadEntityKind::Dimension(dimension) => {
            let sources = dimension.associations.iter().map(|a| a.source_entity_id);
            let anchors = dimension.ifc_xref_anchors.iter();
            let anchors = anchors.map(|anchor| anchor.placement_entity_id);
            sources.chain(anchors).collect()
        }
        IfccadEntityKind::Leader(leader) => leader.annotation_entity.into_iter().collect(),
        IfccadEntityKind::BlockInstance { attributes, .. } => (attributes.iter())
            .filter_map(|attribute| attribute.value.definition_id)
            .collect(),
        _ => Vec::new(),
    }
}

/// Give a dimension its own settings back, unless others came in their place.
fn restore_overrides(dimension: &mut EntityCommon, residue: &dxf::Residue) -> Option<()> {
    if residue.is_empty() {
        return Some(());
    }
    let data = &mut dimension.extended_data;
    let read = json!(xdata_lines(data.get_record("ACAD").into_iter()));
    if pairs(&read)? == residue.instead_of {
        data.upsert_record(xdata_records(&residue.values)?.pop()?);
    }
    Some(())
}

fn file_lines(file: &FileDependency) -> [String; 9] {
    [
        file.feature.clone(),
        file.file_name.clone(),
        file.found_path.clone(),
        file.fingerprint_guid.clone().unwrap_or_default(),
        file.version_guid.clone().unwrap_or_default(),
        file.timestamp.to_string(),
        file.file_size.to_string(),
        u8::from(file.affects_graphics).to_string(),
        file.reference_count.to_string(),
    ]
}

fn file(lines: &[&str]) -> Option<FileDependency> {
    let [feature, name, found, fingerprint, version, time, size, affects, count] = lines else {
        return None;
    };
    let guid = |text: &str| (!text.is_empty()).then(|| text.to_owned());
    Some(FileDependency {
        feature: (*feature).to_owned(),
        file_name: (*name).to_owned(),
        found_path: (*found).to_owned(),
        fingerprint_guid: guid(fingerprint),
        version_guid: guid(version),
        timestamp: time.parse().ok()?,
        file_size: size.parse().ok()?,
        affects_graphics: *affects == "1",
        reference_count: count.parse().ok()?,
    })
}

/// The files the CAD drawing said it needs. One that IFCCAD knows as well, by
/// another identity since, stays as IFCCAD has it.
fn read_files(document: &mut Document, lines: &Value) -> Option<()> {
    let lines: Vec<&str> = (lines.as_array()?.iter())
        .map(Value::as_str)
        .collect::<Option<_>>()?;
    for lines in lines.chunks(9) {
        let file = file(lines)?;
        let known = document.file_dependencies.iter_mut().find(|known| {
            known.feature.eq_ignore_ascii_case(&file.feature)
                && (known.file_name.replace('\\', "/"))
                    .eq_ignore_ascii_case(&file.file_name.replace('\\', "/"))
        });
        let identity = |file: &FileDependency| {
            (file.fingerprint_guid.as_deref()).and_then(ifccad::normalize_ifccad_fingerprint_guid)
        };
        match known {
            Some(known) if identity(known) == identity(&file) => *known = file,
            Some(_) => {}
            None => document.file_dependencies.push(file),
        }
    }
    Some(())
}

/// An entity IFCCAD has no kind for, and its place in the draw order.
pub(super) struct Omitted {
    pub(super) handle: Handle,
    pub(super) owner: String,
    pub(super) position: usize,
}

/// What the object at `handle` is called in CAD.
fn kind_of(document: &Document, handle: Handle) -> String {
    if let Some(entity) = document.get_entity(handle) {
        let name = dwg::foreign_entity(entity).unwrap_or(entity.as_entity().entity_type());
        return name.to_owned();
    }
    match document.objects.get(&handle) {
        Some(ObjectType::MultiLeaderStyle(_)) => "MLEADERSTYLE".to_owned(),
        Some(ObjectType::TableStyle(_)) => "TABLESTYLE".to_owned(),
        object => object
            .and_then(dwg::foreign_object)
            .map_or_else(|| format!("the object at handle {handle}"), str::to_owned),
    }
}

/// Whether a number of `entity` is infinite or undefined: DXF has no word for
/// it. Its texts may say what they like.
fn has_no_number(entity: &EntityType) -> bool {
    let values = format!("{entity:?}");
    let (mut in_text, mut escaped) = (false, false);
    let outside_texts = |c: char| {
        let is_quote = c == '"' && !std::mem::take(&mut escaped);
        escaped = in_text && c == '\\' && !escaped;
        in_text ^= is_quote;
        is_quote || in_text || !(c.is_alphanumeric() || "_-.".contains(c))
    };
    (values.split(outside_texts)).any(|word| ["NaN", "inf", "-inf"].contains(&word))
}

fn converted_paths(writer: &Writer, prefix: &str) -> Vec<(Handle, String)> {
    let document = writer.document;
    let mut paths: Vec<_> = writer
        .entity_ids
        .iter()
        .map(|(handle, id)| (*handle, format!("{prefix}/e{id}")))
        .chain(
            writer
                .layout_ids
                .iter()
                .map(|(handle, id)| (*handle, format!("{prefix}/layout/{id}"))),
        )
        .chain(
            writer
                .style_handles
                .iter()
                .map(|(handle, id)| (*handle, format!("{prefix}/textStyle/{}", id.0))),
        )
        .chain(document.layers.iter().filter_map(|layer| {
            let id = writer.layers.get(&name_key(&layer.name))?;
            Some((layer.handle, format!("{prefix}/layer/{id}")))
        }))
        .chain(document.block_records.iter().filter_map(|record| {
            let id = (*writer.blocks.get(&name_key(&record.name))?)?;
            Some((record.handle, format!("{prefix}/block/{id}")))
        }))
        .chain(document.line_types.iter().filter_map(|pattern| {
            let id = writer.line_patterns.get(&name_key(&pattern.name))?;
            Some((pattern.handle, format!("{prefix}/linePattern/{}", id.0)))
        }))
        .chain(document.dim_styles.iter().filter_map(|style| {
            let (id, _) = writer.dim_styles.get(&name_key(&style.name))?;
            Some((style.handle, format!("{prefix}/dimensionStyle/{}", id.0)))
        }))
        .chain(
            (writer.model_window_handles.iter())
                .map(|(handle, id)| (*handle, format!("{prefix}/modelWindow/{}", id.0))),
        )
        .chain(document.ucss.iter().filter_map(|ucs| {
            let id = writer.ucs_ids.get(&name_key(&ucs.name))?;
            Some((ucs.handle, format!("{prefix}/ucs/{}", id.0)))
        }))
        .chain(
            (writer.annotation_views.iter())
                .map(|(handle, id)| (*handle, format!("{prefix}/annotationView/{}", id.0))),
        )
        .chain(
            writer
                .table_styles
                .iter()
                .map(|(handle, id)| (*handle, format!("{prefix}/tableStyle/{}", id.0))),
        )
        .chain(
            writer
                .multi_leader_styles
                .iter()
                .map(|(handle, id)| (*handle, format!("{prefix}/multiLeaderStyle/{}", id.0))),
        )
        .filter(|(handle, _)| !handle.is_null())
        .collect();
    if let Some(model) = layout::layout_handle(document, document.header.model_space_block_handle) {
        paths.push((
            model,
            format!("{prefix}/layout/{}", writer.drawing.model.id),
        ));
    }
    paths.sort_by_key(|(handle, _)| handle.value());
    paths
}

struct Export<'a> {
    document: &'a Document,
    drawing_id: u64,
    nodes: BTreeMap<String, IfcxNode>,
    dictionaries: HashSet<Handle>,
    /// The extension dictionary of each object that names its own in no other way.
    extensions: std::collections::HashMap<Handle, Handle>,
    /// Records to be spelled out in DXF, and what refers to each by which name.
    pending: Vec<(Handle, String, String)>,
    /// What DXF cannot say either, by type.
    lost: BTreeMap<String, usize>,
    /// Objects by the record that owns them.
    owned: HashMap<Handle, Vec<Handle>>,
    /// The table and leader styles and the fields IFCCAD holds.
    native: HashSet<Handle>,
    /// What else the converted drawing holds of objects no record is made for.
    held: HashSet<Handle>,
    /// Whether what follows belongs to records kept as CAD has them. Nothing
    /// under those becomes IFCCAD.
    whole: bool,
    schemas: &'a Map<String, Value>,
    /// The path of every object that is IFCCAD.
    paths: &'a BTreeMap<Handle, String>,
}

/// Whether `handle` is a dictionary with nothing in it but such dictionaries.
/// The conversion has no reason to make it again.
fn is_hollow(document: &Document, handle: Handle, depth: usize) -> bool {
    let Some(ObjectType::Dictionary(dictionary)) = document.objects.get(&handle) else {
        return handle.is_null();
    };
    let mut entries = dictionary.entries.iter();
    depth < 8 && entries.all(|(_, entry)| is_hollow(document, *entry, depth + 1))
}

impl Export<'_> {
    fn path(&self, handle: Handle) -> String {
        record_path(self.drawing_id, handle)
    }

    fn link(&mut self, parent: &str, name: &str, path: String) {
        self.nodes
            .entry(parent.to_owned())
            .or_default()
            .children
            .insert(name.to_owned(), Some(path));
    }

    fn set(&mut self, path: &str, name: &str, value: Value) {
        self.nodes
            .entry(path.to_owned())
            .or_default()
            .attributes
            .insert(name.to_owned(), value);
    }

    /// Whether anything is known of `path` yet.
    fn holds(&self, path: &str) -> bool {
        self.nodes.contains_key(path) || self.pending.iter().any(|(_, parent, _)| parent == path)
    }

    /// Whether IFCCAD holds `object`, or every program builds it anew.
    fn is_covered(&self, handle: Handle, object: &ObjectType) -> bool {
        let converted = || is_converted(object) || self.native.contains(&handle);
        !self.whole && converted() || self.document.is_unwritten_object(object)
    }

    /// Whether the conversion leaves what `application` says of an object.
    fn is_unread_application(&self, application: &str) -> bool {
        let read_from_records = application.eq_ignore_ascii_case(ifcx_content::APPLICATION);
        !read_from_records && (self.whole || !is_one_of(&CONVERTED_APPLICATIONS, application))
    }

    fn lose(&mut self, what: impl Into<String>) {
        *self.lost.entry(what.into()).or_default() += 1;
    }

    fn content(&mut self, path: &str, content: Option<ifcx_content::Carried>) {
        let Some((mut own, mut subject)) = content.and_then(ifcx_content::Carried::into_nodes)
        else {
            self.lose(MALFORMED);
            return;
        };
        self.follow(&mut own);
        if let Some((_, subject)) = &mut subject {
            self.follow(subject);
        }
        let node = self.nodes.entry(path.to_owned()).or_default();
        node.children.extend(own.children);
        node.inherits.extend(own.inherits);
        node.attributes.extend(own.attributes);
        let Some((path, subject)) = subject else {
            return;
        };
        match self.nodes.entry(path) {
            Entry::Vacant(place) => {
                place.insert(subject);
            }
            Entry::Occupied(known) if *known.get() == subject => {}
            Entry::Occupied(_) => self.lose(DISAGREEING),
        }
    }

    /// In the document a link names an object by its handle, in the file by
    /// the id it is saved under.
    fn follow(&mut self, node: &mut IfcxNode) {
        let paths = self.paths;
        let unclear = ifcx_content::follow(node, self.schemas, &|link| {
            let (_, handle) = numbered(link)?;
            let path = paths.get(&Handle::new(handle))?;
            (path != link && numbered(path)?.0 == numbered(link)?.0).then(|| path.clone())
        });
        for name in unclear {
            self.lose(unclear_link(&name));
        }
    }

    /// Application data and extension dictionary of the object at `handle`.
    fn data(
        &mut self,
        path: &str,
        handle: Handle,
        entity: Option<&EntityCommon>,
        dimension_overrides: bool,
    ) {
        let document = self.document;
        let data = match entity {
            Some(common) => Some(&common.extended_data),
            None => document.object_xdata(handle),
        };
        if let Some(data) = data.filter(|data| !data.is_empty()) {
            if let Some(content) = data.get_record(ifcx_content::APPLICATION) {
                self.content(path, ifcx_content::from_data(content));
            }
            // IFCCAD has no word for an opaque layer that says so.
            let opaque_layer = || {
                (document.layers.iter())
                    .any(|layer| layer.handle == handle && layer.transparency.is_opaque())
            };
            // IFCCAD says of the kinds that adapt to a scale alone whether they do.
            let is_rigid = entity.is_some() && !adapts_to_scale(document, handle);
            let lines = xdata_lines(data.records().iter().filter(|record| {
                let name = &record.application_name;
                (self.is_unread_application(name)
                    || is_rigid && is_one_of(&ANNOTATION_APPLICATIONS, name)
                    || name.eq_ignore_ascii_case(TRANSPARENCY)
                        && entity.is_none()
                        && opaque_layer())
                    && !(dimension_overrides
                        && record.application_name.eq_ignore_ascii_case("ACAD"))
            }));
            if !lines.is_empty() {
                self.set(path, XDATA, json!(lines));
            }
        }
        if matches!(
            document.objects.get(&handle),
            Some(ObjectType::Layout(_) | ObjectType::XRecord(_))
        ) {
            self.reactors(path, &watchers(document, handle), &[]);
        }
        let dictionary = match entity {
            Some(common) => common.xdictionary_handle,
            None => document.extension_dictionary_handle_in(handle, &self.extensions),
        };
        if let Some(dictionary) = dictionary {
            self.dictionary(path, EXTENSION, dictionary);
        }
    }

    /// The records that belong to `handle` outside any dictionary.
    fn owned_by(&mut self, path: &str, handle: Handle) {
        for owned in self.owned.get(&handle).into_iter().flatten() {
            if !self.is_covered(*owned, &self.document.objects[owned]) {
                let name = format!("{OWNED}{}", owned.value());
                self.pending.push((*owned, path.to_owned(), name));
            }
        }
    }

    /// What is attached to the vertices, faces and end of the entity at `path`.
    /// None of it becomes IFCCAD.
    fn parts(&mut self, path: &str, entity: &EntityType) {
        let outer = std::mem::replace(&mut self.whole, true);
        for Attached { name, handle, data } in parts::attached(entity) {
            let part = self.path(handle);
            let common = EntityCommon {
                extended_data: data.extended_data,
                xdictionary_handle: data.xdictionary_handle,
                ..EntityCommon::new()
            };
            self.data(&part, handle, Some(&common), false);
            self.reactors(&part, &data.reactors, &[]);
            self.owned_by(&part, handle);
            if self.holds(&part) {
                self.link(path, &name, part);
            }
        }
        self.whole = outer;
    }

    /// Dictionary `handle` as the child `name` of `parent`, unless the
    /// conversion already covers all it holds.
    fn dictionary(&mut self, parent: &str, name: &str, handle: Handle) {
        let document = self.document;
        let Some(ObjectType::Dictionary(dictionary)) = document.objects.get(&handle) else {
            return;
        };
        if !self.dictionaries.insert(handle) {
            return;
        }
        let path = self.path(handle);
        for (entry_name, entry) in &dictionary.entries {
            match document.objects.get(entry) {
                Some(ObjectType::XRecord(record))
                    if name == EXTENSION && entry_name == ifcx_content::APPLICATION =>
                {
                    self.held.insert(*entry);
                    self.content(parent, ifcx_content::from_xrecord(record));
                }
                _ => self.entry(&path, entry_name, *entry),
            }
        }
        self.data(&path, handle, None, false);
        // The conversion makes these again for what it puts in them.
        let standard = name == EXTENSION || name.starts_with("ACAD_");
        if standard && !is_hollow(document, handle, 0) && !self.holds(&path) {
            return;
        }
        self.set(&path, TYPE, json!(DICTIONARY));
        self.set(&path, VALUES, json!(dictionary_lines(dictionary)));
        self.order(&path, dictionary);
        self.link(parent, &child_name(name), path);
    }

    fn order(&mut self, path: &str, dictionary: &Dictionary) {
        let names = dictionary.entries.iter().map(|(name, _)| name);
        if !names.clone().is_sorted_by_key(|name| child_name(name)) {
            self.set(path, ORDER, json!(names.collect::<Vec<_>>()));
        }
    }

    fn entry(&mut self, parent: &str, name: &str, handle: Handle) {
        let document = self.document;
        match document.objects.get(&handle) {
            None if handle.is_null() => {}
            None => self.lose(format!("{name}, a dictionary entry without an object")),
            Some(ObjectType::Dictionary(_) | ObjectType::DictionaryWithDefault(_))
                if !self.whole
                    && is_one_of(&CONVERTED_DICTIONARIES, name)
                    && !is_hollow(document, handle, 0) => {}
            Some(ObjectType::Dictionary(_)) => self.dictionary(parent, name, handle),
            Some(ObjectType::XRecord(record)) if dwg::is_read(record) => {
                let path = self.path(handle);
                self.set(&path, TYPE, json!(XRECORD));
                self.set(&path, VALUES, json!(xrecord_lines(record)));
                self.data(&path, handle, None, false);
                self.link(parent, &child_name(name), path);
            }
            Some(object) if self.is_covered(handle, object) || is_standard(object) => {}
            Some(_) => self
                .pending
                .push((handle, parent.to_owned(), child_name(name))),
        }
    }

    /// Spell the pending records and the omitted entities out in DXF.
    /// Returns what the drawing now holds that way.
    fn convert(
        &mut self,
        omitted: &[Omitted],
        refused: &HashMap<Handle, String>,
    ) -> Result<HashSet<Handle>, Error> {
        let document = self.document;
        // None is left behind for want of an object that leads to it: a foreign
        // record names others in ways only its program can follow, and a program
        // may write one its owner does not list.
        let mut unled: Vec<_> = (document.objects.iter())
            .filter(|(handle, object)| {
                dwg::foreign_object(object).is_some()
                    || !matches!(object, ObjectType::XRecord(_))
                        && (refused.contains_key(handle) || !self.is_held(**handle, object))
            })
            .map(|(handle, _)| *handle)
            .collect();
        unled.sort_unstable();
        self.whole = true;
        for entity in omitted {
            let path = self.path(entity.handle);
            let kept = document.get_entity(entity.handle);
            self.data(&path, entity.handle, kept.map(EntityType::common), false);
            self.owned_by(&path, entity.handle);
            if let Some(kept) = kept {
                self.parts(&path, kept);
            }
        }
        let mut objects = HashSet::new();
        self.reach(&mut objects, 0);
        let drawing = format!("/cad/d{}", self.drawing_id);
        for handle in unled {
            if !objects.contains(&handle) {
                let known = self.pending.len();
                let name = format!("{OWNED}{}", handle.value());
                self.pending.push((handle, drawing.clone(), name));
                self.reach(&mut objects, known);
            }
        }
        let entities: HashSet<Handle> = omitted.iter().map(|entity| entity.handle).collect();
        let foreign_objects = (objects.iter()).filter(|handle| {
            (document.objects.get(handle))
                .is_some_and(|object| dwg::foreign_object(object).is_some())
        });
        let foreign_entities = (entities.iter()).filter(|handle| {
            (document.get_entity(**handle))
                .is_some_and(|entity| dwg::foreign_entity(entity).is_some())
        });
        let raw = dwg::encode(document, foreign_objects.chain(foreign_entities).copied())?;
        if !raw.is_empty() || dwg::has_own_classes(document) {
            self.set(&drawing, CLASSES, dwg::classes_value(document));
        }
        objects.retain(|handle| !raw.contains_key(handle));
        let entities: HashSet<Handle> = entities
            .into_iter()
            .filter(|handle| !raw.contains_key(handle))
            .collect();
        let text = dxf::spell_out(document, &objects, &entities)?;
        if !text.header.is_empty() {
            let drawing = format!("/cad/d{}", self.drawing_id);
            self.set(&drawing, HEADER, json!(text.header));
        }
        let mut kept = HashSet::new();
        for (handle, record) in &raw {
            let path = self.path(*handle);
            self.set(&path, TYPE, json!(kind_of(document, *handle)));
            self.set(&path, RECORD, dwg::record_value(record));
            kept.insert(*handle);
        }
        for handle in objects.iter().chain(&entities) {
            let path = self.path(*handle);
            if let Some(record) = text.records.get(handle) {
                self.set(&path, TYPE, json!(record.kind));
                self.set(&path, VALUES, json!(record.values));
                let reactors = match document.get_entity(*handle) {
                    Some(entity) => entity.common().reactors.clone(),
                    None => watchers(document, *handle),
                };
                let said = reactors_in(record.values.iter().map(String::as_str));
                self.reactors(&path, &reactors, &said);
                if let Some(entity) = document.get_entity(*handle) {
                    self.properties(&path, entity.common());
                    if let Some(commands) = &entity.common().graphic_data {
                        self.set(&path, PICTURE, json!(hex(commands)));
                    }
                    if let Some((name, value)) = dwg::beside_dxf(entity) {
                        self.set(&path, name, value);
                    }
                    if has_no_number(entity) {
                        let kind = kind_of(document, *handle);
                        self.lose(format!("{kind}, a value that is no number becomes 0"));
                    }
                }
                kept.insert(*handle);
            } else {
                self.nodes.remove(&path);
                self.lose(kind_of(document, *handle));
            }
        }
        for (handle, parent, name) in std::mem::take(&mut self.pending) {
            if kept.contains(&handle) {
                self.link(&parent, &name, self.path(handle));
            }
        }
        for entity in omitted {
            if kept.contains(&entity.handle) {
                let path = self.path(entity.handle);
                self.set(&path, POSITION, json!(entity.position));
                let name = format!("record{}", entity.handle.value());
                self.link(&entity.owner, &name, path);
            }
        }
        self.miss(&kept);
        Ok(kept)
    }

    /// Whether the drawing holds `object`, but for the records still pending. A
    /// dictionary is its entries, which are held themselves.
    fn is_held(&self, handle: Handle, object: &ObjectType) -> bool {
        matches!(
            object,
            ObjectType::Dictionary(_) | ObjectType::DictionaryWithDefault(_)
        ) || self.held.contains(&handle)
            || self.nodes.contains_key(&self.path(handle))
            || self.is_covered(handle, object)
            || is_standard(object)
    }

    /// Name what the drawing holds in no way at all.
    fn miss(&mut self, kept: &HashSet<Handle>) {
        self.whole = false;
        let missed: Vec<&ObjectType> = (self.document.objects.iter())
            .filter(|(handle, object)| !kept.contains(handle) && !self.is_held(**handle, object))
            .map(|(_, object)| object)
            .collect();
        for object in missed {
            let debug;
            let kind = match object {
                ObjectType::ClassObject(object) => object.dxf_name(),
                ObjectType::DataObject(object) => object.dxf_name(),
                object => {
                    debug = format!("{object:?}");
                    (debug.split(|c: char| !c.is_alphanumeric()).next()).unwrap_or_default()
                }
            };
            self.lose(format!("{kind}, an object no known object leads to"));
        }
    }

    fn properties(&mut self, path: &str, common: &EntityCommon) {
        let lines = properties::lines(common);
        if !lines.is_empty() {
            self.set(path, PROPERTIES, json!(lines));
        }
    }

    /// The objects that watch the one at `path`, but for those already `said`.
    fn reactors(&mut self, path: &str, reactors: &[Handle], said: &[Handle]) {
        let document = self.document;
        let unsaid: Lines = (reactors.iter())
            .filter(|reactor| !said.contains(reactor))
            .filter(|reactor| {
                document.objects.contains_key(reactor) || document.get_entity(**reactor).is_some()
            })
            .map(|reactor| handle_text(*reactor))
            .collect();
        if !unsaid.is_empty() {
            self.set(path, REACTORS, json!(unsaid));
        }
    }

    /// The pending records from `next` on, and everything they lead to.
    fn reach(&mut self, objects: &mut HashSet<Handle>, mut next: usize) {
        while let Some((handle, _, _)) = self.pending.get(next).cloned() {
            next += 1;
            if objects.insert(handle) {
                let path = self.path(handle);
                self.data(&path, handle, None, false);
                self.owned_by(&path, handle);
            }
        }
    }
}

/// The IFCX schema of one of this module's attributes.
fn schema(name: &str) -> Option<Value> {
    let text = || json!({ "dataType": "String" });
    let texts = || json!({ "dataType": "Array", "arrayRestrictions": { "value": { "dataType": "String" } } });
    let value = match name {
        TYPE | ENTRY | BODY | PICTURE => text(),
        VALUES | XDATA | HEADER | HANDLES | INSTEAD_OF | REACTORS | PROPERTIES
        | DIMENSION_VARIABLES | SHAPE | FILES | SOURCES | PICTURE_BLOCKS | STORED | ORDER => {
            texts()
        }
        POSITION => json!({ "dataType": "Integer" }),
        HIDDEN_EDGES => {
            json!({ "dataType": "Array", "arrayRestrictions": { "value": { "dataType": "Integer" } } })
        }
        RECORD => dwg::record_schema(),
        EXACT => dwg::exact_schema(),
        CLASSES => dwg::classes_schema(),
        _ => return None,
    };
    Some(json!({ "value": value }))
}

// ---------------------------------------------------------------- reading

/// Whether an attribute or schema belongs to this module.
fn is_own(name: &str) -> bool {
    name.starts_with(NAMESPACE)
}

/// What [`HANDLES`] says.
pub(super) fn named_handles(drawing: &IfccadDocument) -> Vec<(&str, u64)> {
    let root = drawing
        .ifcx
        .nodes
        .get(&format!("/cad/d{}", drawing.drawing_id));
    let lines = root.and_then(|root| root.attributes.get(HANDLES)?.as_array());
    let (names, _) = lines.map_or(&[][..], Vec::as_slice).as_chunks::<2>();
    (names.iter())
        .filter_map(|[name, handle]| {
            Some((name.as_str()?, parse_handle(handle.as_str()?)?.value()))
        })
        .collect()
}

pub(super) fn scale_entry(drawing: &IfccadDocument, id: u64) -> Option<&str> {
    let path = format!("/cad/d{}/annotationScale/{id}", drawing.drawing_id);
    (drawing.ifcx.nodes.get(&path)?.attributes.get(ENTRY)?).as_str()
}

fn is_window(node: &IfcxNode) -> bool {
    node.attributes.get(TYPE).and_then(Value::as_str) == Some(dxf::WINDOW)
}

/// Whether a window the drawing is seen in is held as a CAD record.
pub(super) fn has_active_window(drawing: &IfccadDocument) -> bool {
    let is_active = |(code, name): (i32, &str)| code == 2 && name.eq_ignore_ascii_case("*Active");
    (drawing.ifcx.nodes.values())
        .filter(|node| is_window(node))
        .filter_map(|node| pairs(node.attributes.get(VALUES)?))
        .any(|pairs| pairs.into_iter().any(is_active))
}

/// The applications the document had registered.
pub(super) fn applications(drawing: &IfccadDocument) -> impl Iterator<Item = &str> {
    (named_handles(drawing).into_iter()).filter_map(|(name, _)| name.strip_prefix("APPID/"))
}

/// The shape files the document had a style for, whether or not a line
/// pattern draws from them.
pub(super) fn shape_files(
    drawing: &IfccadDocument,
) -> impl Iterator<Item = IfccadExternalSourceId> + '_ {
    let named: HashSet<&str> = (named_handles(drawing).into_iter())
        .map(|(name, _)| name)
        .collect();
    (drawing.external_sources.iter())
        .filter(|source| matches!(source.source, ifccad::IfccadExternalSourceContent::Shx {}))
        .filter(move |source| {
            file_sources::cad_path(source)
                .is_ok_and(|path| named.contains(identity::shape_file(&path).as_str()))
        })
        .map(|source| source.id)
}

/// The named objects kept as records, two dictionaries deep, by name.
pub(super) fn named_objects(drawing: &IfccadDocument) -> Vec<(String, u64)> {
    let nodes = &drawing.ifcx.nodes;
    let children = |path: &str| {
        let node = nodes.get(path).into_iter();
        node.flat_map(|node| &node.children)
            .filter_map(|(name, child)| Some((entry_name(name), child.as_deref()?)))
            .collect::<Vec<_>>()
    };
    let mut objects = Vec::new();
    for (name, path) in children(&format!("/cad/d{}/{ROOT}", drawing.drawing_id)) {
        objects.extend(record_id(drawing.drawing_id, path).map(|id| (name.clone(), id)));
        for (entry, path) in children(path) {
            let id = record_id(drawing.drawing_id, path);
            objects.extend(id.map(|id| (format!("{name}/{entry}"), id)));
        }
    }
    objects
}

/// The header variables, before the conversion sets what it knows.
pub(super) fn import_header(
    drawing: &IfccadDocument,
    document: &mut Document,
) -> Result<(), Error> {
    let Some(root) = drawing
        .ifcx
        .nodes
        .get(&format!("/cad/d{}", drawing.drawing_id))
    else {
        return Ok(());
    };
    if let Some(header) = root.attributes.get(HEADER).and_then(pairs) {
        dxf::read_header(document, &header)?;
        document.header.dxf_dim_variables = root
            .attributes
            .get(DIMENSION_VARIABLES)
            .and_then(|names| serde_json::from_value(names.clone()).ok());
    }
    if let Some(classes) = root.attributes.get(CLASSES) {
        dwg::read_classes(document, classes).ok_or("malformed class table")?;
    }
    Ok(())
}

/// What the conversion made of the nodes this module attaches data to.
pub(super) struct Placed<'a> {
    pub(super) names: &'a Names,
    pub(super) entities: &'a HashMap<u64, Handle>,
    /// Block records of the paper layouts, by layout id.
    pub(super) sheets: HashMap<u64, Handle>,
}

impl Placed<'_> {
    /// The object a CAD node became.
    pub(super) fn handle(&self, document: &Document, prefix: &str, path: &str) -> Option<Handle> {
        let step = path.strip_prefix(prefix)?.strip_prefix('/')?;
        if let Some(id) = step.strip_prefix('e').and_then(|id| id.parse().ok()) {
            return self.entities.get(&id).copied();
        }
        let (kind, id) = step.split_once('/')?;
        let id: u64 = id.parse().ok()?;
        match kind {
            "layer" => self.names.layer_handles.get(&id).copied(),
            "layout" => layout::layout_handle(document, self.owner(document, kind, id)?),
            "block" => self.owner(document, kind, id),
            "textStyle" => self
                .names
                .style_handles
                .get(&IfccadTextStyleId(id))
                .copied(),
            "linePattern" => {
                let name = self.names.line_patterns.get(&IfccadLinePatternId(id))?;
                document.line_types.get(name).map(|pattern| pattern.handle)
            }
            "dimensionStyle" => {
                let (name, _, _) = self
                    .names
                    .dim_styles
                    .get(&ifccad::IfccadDimensionStyleId(id))?;
                document.dim_styles.get(name).map(|style| style.handle)
            }
            "tableStyle" => {
                let id = ifccad::IfccadTableStyleId(id);
                self.names.table_styles.get(&id).copied()
            }
            "multiLeaderStyle" => {
                let id = ifccad::IfccadMultiLeaderStyleId(id);
                self.names.multi_leader_styles.get(&id).copied()
            }
            "modelWindow" => {
                let id = ifccad::IfccadModelWindowId(id);
                self.names.model_window_handles.get(&id).copied()
            }
            "annotationView" => {
                let id = ifccad::IfccadAnnotationViewId(id);
                self.names.annotation_views.get(&id).copied()
            }
            "ucs" => {
                let name = self.names.ucs.get(&IfccadUcsId(id))?;
                document.ucss.get(name).map(|ucs| ucs.handle)
            }
            _ => None,
        }
    }

    /// The block record of the layout or block at `path`.
    fn block_record(&self, document: &Document, prefix: &str, path: &str) -> Option<Handle> {
        let (kind, id) = path
            .strip_prefix(prefix)?
            .strip_prefix('/')?
            .split_once('/')?;
        ["layout", "block"]
            .contains(&kind)
            .then(|| self.owner(document, kind, id.parse().ok()?))?
    }

    /// The block record that holds the entities of a layout or block node.
    fn owner(&self, document: &Document, kind: &str, id: u64) -> Option<Handle> {
        match kind {
            "block" => document
                .block_records
                .get(self.names.blocks.get(&id)?)
                .map(|record| record.handle),
            _ => Some(
                self.sheets
                    .get(&id)
                    .copied()
                    .unwrap_or(document.header.model_space_block_handle),
            ),
        }
    }
}

/// What the CAD record of a node says otherwise than IFCCAD.
fn residue(node: &IfcxNode) -> Option<dxf::Residue<'_>> {
    let said = |name: &str| node.attributes.get(name).and_then(pairs);
    Some(dxf::Residue {
        values: said(VALUES)?,
        instead_of: said(INSTEAD_OF)?,
    })
}

/// The nodes of `drawing`, with links to the paths its objects have from now
/// on.
fn followed<'a>(
    drawing: &'a IfccadDocument,
    document: &Document,
    placed: &Placed,
    losses: &mut Losses,
) -> Cow<'a, BTreeMap<String, IfcxNode>> {
    let mut nodes = Cow::Borrowed(&drawing.ifcx.nodes);
    if nodes.is_empty() || !placed.names.identities.renumbers() {
        return nodes;
    }
    let prefix = format!("/cad/d{}", drawing.drawing_id);
    let moved = |link: &str| {
        let (kind, _) = numbered(link)?;
        let handle = placed.handle(document, &prefix, link)?;
        let path = format!("{kind}{}", handle.value());
        (path != link).then_some(path)
    };
    for node in nodes.to_mut().values_mut() {
        for name in ifcx_content::follow(node, &drawing.ifcx.schemas, &moved) {
            losses.note(unclear_link(&name));
        }
    }
    nodes
}

/// Put back what the document held beyond the drawing.
pub(super) fn import(
    drawing: &IfccadDocument,
    document: &mut Document,
    placed: &Placed,
    losses: &mut Losses,
) -> Result<(), Error> {
    let prefix = format!("/cad/d{}", drawing.drawing_id);
    let nodes = followed(drawing, document, placed, losses);
    let nodes: &BTreeMap<_, _> = &nodes;
    let mut import = Import {
        nodes,
        drawing_id: drawing.drawing_id,
        identities: &placed.names.identities,
        inserts: document
            .entities()
            .filter_map(|entity| match entity {
                EntityType::Insert(insert) => Some(insert),
                _ => None,
            })
            .flat_map(|insert| {
                let attributes = insert.attributes.iter();
                attributes.map(|attribute| (attribute.common.handle, insert.common.handle))
            })
            .collect(),
        parts: BTreeMap::new(),
        spelled: Vec::new(),
        placed_nodes: HashSet::new(),
        watched: Vec::new(),
        moved: HashMap::new(),
        losses,
    };
    let root = document.ensure_named_objects_dictionary();
    import.read_records(document, &prefix, root, placed)?;
    for (path, node) in nodes {
        if let Some(owner) = placed.block_record(document, &prefix, path) {
            import.entities(document, node, owner, placed)?;
        }
    }
    let mut residues = HashMap::new();
    let mut partial = HashMap::new();
    for (path, node) in nodes {
        let Some(handle) = placed.handle(document, &prefix, path) else {
            continue;
        };
        if let Some(mut residue) = residue(node) {
            if let Some(EntityType::Dimension(dimension)) = document.get_entity_mut(handle) {
                let settings = residue.split_settings();
                if restore_overrides(&mut dimension.base_mut().common, &settings).is_none() {
                    import.losses.note("malformed settings of a dimension");
                }
            }
            match document.get_entity(handle) {
                None | Some(EntityType::Viewport(_)) => {
                    residues.insert(handle, residue);
                }
                Some(_) if residue.is_empty() => {}
                Some(_) => {
                    partial.insert(handle, residue);
                }
            }
        }
        import.data(document, path, handle);
        import.owned(document, node);
        import.parts(document, node, handle);
        if let Some((_, path)) = node
            .children
            .get(LAYOUT_BLOCK)
            .and_then(|p| import.record(p))
        {
            if let Some(ObjectType::Layout(layout)) = document.objects.get(&handle) {
                import.data(document, path, layout.block_record);
            }
        }
        let sheet = (node.children.get(LAYOUT_SHEET)).and_then(|path| import.record(path));
        if let Some((_, path)) = sheet {
            let sheet = match document.objects.get(&handle) {
                Some(ObjectType::Layout(layout)) => layout::overall_viewport(document, layout),
                _ => None,
            };
            if let Some(sheet) = sheet {
                residues.extend(residue(&nodes[path]).map(|residue| (sheet, residue)));
                import.data(document, path, sheet);
                import.owned(document, &nodes[path]);
            }
        }
    }
    if let Some((path, node)) = nodes.get_key_value(&format!("{prefix}/{ROOT}")) {
        import.entries(document, node, root);
        import.data(document, path, root);
    }
    if let Some(node) = nodes.get(&prefix) {
        import.owned(document, node);
        let rows: HashMap<String, Handle> = match node.children.keys().any(|name| is_row(name)) {
            true => (identity::named_records(document).into_iter())
                .map(|(name, handle)| (name.to_lowercase(), handle))
                .collect(),
            false => HashMap::new(),
        };
        for (name, child) in &node.children {
            let Some((_, path)) = import.record(child).filter(|_| is_row(name)) else {
                continue;
            };
            let name = entry_name(name);
            if let Some(handle) = rows.get(&name.to_lowercase()) {
                residues.extend(residue(&nodes[path]).map(|residue| (*handle, residue)));
                import.data(document, path, *handle);
                import.owned(document, &nodes[path]);
            } else {
                (import.losses).note(format!("what the drawing attached to {name}"));
            }
        }
        if let Some(lines) = node.attributes.get(FILES) {
            if read_files(document, lines).is_none() {
                import.losses.note("malformed list of files");
            }
        }
        for (name, child) in &node.children {
            if let Some((id, path)) = import.record(child).filter(|_| is_table(name)) {
                let handle = Handle::new(id);
                set_table_handle(document, name, handle);
                import.data(document, path, handle);
                import.owned(document, &nodes[path]);
            }
        }
    }
    let file = ifcx_content::File {
        header: drawing.ifcx.header.clone(),
        imports: drawing.ifcx.imports.clone(),
        schemas: (drawing.ifcx.schemas.iter())
            .filter(|(name, _)| !is_own(name))
            .map(|(name, schema)| (name.clone(), schema.clone()))
            .collect(),
    };
    let beside: Vec<_> = nodes
        .keys()
        .filter(|path| !import.placed_nodes.contains(path.as_str()))
        .filter_map(|path| {
            let authored_empty = nodes[path].is_empty().then(IfcxNode::default);
            Some((path.as_str(), import.content(path).or(authored_empty)?))
        })
        .collect();
    ifcx_content::write(document, import.identities, &file, &beside);
    dxf::finish(document, std::mem::take(&mut import.spelled));
    stored::import(drawing, document, placed, import.losses);
    for edited in dxf::amend_entities(document, &partial)? {
        (import.losses).note(format!("what only CAD knew of an edited {edited}"));
    }
    let exact = exact::read(drawing, document, placed, import.losses)?;
    dxf::amend(document, &residues)?;
    // The record of a style does not say its name.
    document.resolve_table_style_names();
    exact::import(document, exact);
    for handle in residues.keys() {
        if let Some(dictionary) = document.extension_dictionary_handle(*handle) {
            import.set_extension(document, *handle, dictionary);
        }
    }
    image::link_definitions(document);
    register_fields(document);
    for (handle, mut watchers) in std::mem::take(&mut import.watched) {
        for watcher in &mut watchers {
            *watcher = import.moved.get(watcher).copied().unwrap_or(*watcher);
        }
        watchers.retain(|reactor| {
            document.objects.contains_key(reactor) || document.get_entity(*reactor).is_some()
        });
        let add = |known: &mut Vec<Handle>| {
            for watcher in &watchers {
                if !known.contains(watcher) {
                    known.push(*watcher);
                }
            }
        };
        if let Some(common) = import.common_mut(document, handle) {
            add(&mut common.reactors);
            continue;
        }
        if let Some(object) = document.objects.get_mut(&handle) {
            if let ObjectType::ImageDefinition(definition) = object {
                add(&mut definition.reactors);
            }
            let _ = with_own_ties!(object, object => add(&mut object.reactors));
        }
        for watcher in &watchers {
            document.add_object_reactor(handle, *watcher);
        }
    }
    for (handle, part) in std::mem::take(&mut import.parts) {
        let entity = document.get_entity_mut(part.entity);
        let part = Attached {
            name: part.name.to_owned(),
            handle,
            data: SubentityData {
                extended_data: part.common.extended_data,
                reactors: part.common.reactors,
                xdictionary_handle: part.common.xdictionary_handle,
            },
        };
        if entity
            .and_then(|entity| parts::attach(entity, part))
            .is_none()
        {
            (import.losses).note("what was attached to a vertex that is no longer there");
        }
    }
    Ok(())
}

/// A part of an entity, until all of that entity is in place.
struct Part<'a> {
    entity: Handle,
    name: &'a str,
    /// Only what is attached to it.
    common: EntityCommon,
}

/// Put the fields that came as records in the list a drawing updates them from.
fn register_fields(document: &mut Document) {
    let listed: HashSet<Handle> = (document.objects.values())
        .filter_map(|object| match object {
            ObjectType::FieldList(list) => Some(&list.fields),
            _ => None,
        })
        .flatten()
        .copied()
        .collect();
    let mut fields: Vec<_> = (document.objects.iter())
        .filter(|(handle, _)| !listed.contains(handle))
        .filter_map(|(_, object)| match object {
            ObjectType::Field(field) => Some(field.as_ref().clone()),
            _ => None,
        })
        .collect();
    if !fields.is_empty() {
        fields.sort_unstable_by_key(|field| field.handle);
        document.register_fields(fields);
    }
}

struct Import<'a> {
    nodes: &'a BTreeMap<String, IfcxNode>,
    drawing_id: u64,
    identities: &'a identity::Identities,
    /// The insert of each block attribute, which no lookup by handle finds.
    inserts: HashMap<Handle, Handle>,
    parts: BTreeMap<Handle, Part<'a>>,
    spelled: Vec<dxf::Spelled>,
    /// The nodes an object of the document stands for.
    placed_nodes: HashSet<&'a str>,
    /// Objects and what watches them, which may be placed later.
    watched: Vec<(Handle, Vec<Handle>)>,
    /// Extension dictionaries the conversion had made already, by the number
    /// they have in the drawing.
    moved: HashMap<Handle, Handle>,
    losses: &'a mut Losses,
}

impl<'a> Import<'a> {
    /// The record a child refers to.
    fn record(&self, child: &'a Option<String>) -> Option<(u64, &'a str)> {
        let path = child.as_ref()?;
        self.nodes.get(path)?;
        Some((record_id(self.drawing_id, path)?, path))
    }

    fn read_records(
        &mut self,
        document: &mut Document,
        prefix: &str,
        root: Handle,
        placed: &Placed,
    ) -> Result<(), Error> {
        let mut owners = HashMap::new();
        for (path, node) in self.nodes {
            if node.children.is_empty() {
                continue;
            }
            let owner = match record_id(self.drawing_id, path) {
                Some(id) => Handle::new(id),
                None if *path == format!("{prefix}/{ROOT}") => root,
                // What no object leads to belongs to the drawing.
                None if path == prefix => {
                    let unled = (node.children.iter()).filter(|(name, _)| name.starts_with(OWNED));
                    owners.extend(unled.filter_map(|(_, child)| Some((child.as_ref()?, root))));
                    continue;
                }
                None => match placed.handle(document, prefix, path) {
                    Some(handle) => handle,
                    None => continue,
                },
            };
            owners.extend(node.children.values().flatten().map(|child| (child, owner)));
        }
        let records = self.nodes.iter().filter_map(|(path, node)| {
            let kind = node.attributes.get(TYPE)?.as_str()?;
            if [DICTIONARY, XRECORD].contains(&kind) {
                return None;
            }
            Some(dxf::Written {
                handle: Handle::new(record_id(self.drawing_id, path)?),
                owner: owners.get(path).copied().unwrap_or_default(),
                kind,
                values: pairs(node.attributes.get(VALUES)?)?,
                is_entity: node.attributes.contains_key(POSITION),
            })
        });
        self.spelled.extend(dxf::read_records(records)?);
        let records = self.nodes.iter().filter_map(|(path, node)| {
            Some(dwg::Written {
                handle: Handle::new(record_id(self.drawing_id, path)?),
                owner: owners.get(path).copied().unwrap_or_default(),
                kind: node.attributes.get(TYPE)?.as_str()?,
                value: node.attributes.get(RECORD)?,
                is_entity: node.attributes.contains_key(POSITION),
            })
        });
        let records = dwg::read_records(document, records, self.losses)?;
        self.spelled.extend(records);
        Ok(())
    }

    fn take(&mut self, handle: Handle) -> Option<ObjectType> {
        self.spelled.iter_mut().find_map(|read| read.take(handle))
    }

    fn take_entity(&mut self, handle: Handle) -> Option<EntityType> {
        (self.spelled.iter_mut()).find_map(|read| read.take_entity(handle))
    }

    /// What a node says that is neither IFCCAD nor a CAD record.
    fn content(&self, path: &str) -> Option<IfcxNode> {
        let node = self.nodes.get(path)?;
        let own = |child: &Option<String>| {
            child.as_deref().is_some_and(|child| {
                record_id(self.drawing_id, child).is_some()
                    || child == format!("/cad/d{}/{ROOT}", self.drawing_id)
            })
        };
        let content = IfcxNode {
            children: (node.children.iter())
                .filter(|(_, child)| !own(child))
                .map(|(name, child)| (name.clone(), child.clone()))
                .collect(),
            inherits: node.inherits.clone(),
            attributes: (node.attributes.iter())
                .filter(|(name, _)| !is_own(name))
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect(),
        };
        (!content.is_empty()).then_some(content)
    }

    fn common_mut<'d>(
        &'d mut self,
        document: &'d mut Document,
        handle: Handle,
    ) -> Option<&'d mut EntityCommon> {
        if let Some(part) = self.parts.get_mut(&handle) {
            return Some(&mut part.common);
        }
        let Some(insert) = self.inserts.get(&handle) else {
            return document.get_entity_mut(handle).map(EntityType::common_mut);
        };
        let Some(EntityType::Insert(insert)) = document.get_entity_mut(*insert) else {
            return None;
        };
        insert
            .attributes
            .iter_mut()
            .map(|attribute| &mut attribute.common)
            .find(|common| common.handle == handle)
    }

    /// Add application data; what the conversion itself wrote stands.
    fn attach_xdata(
        &mut self,
        document: &mut Document,
        handle: Handle,
        records: Vec<ExtendedDataRecord>,
    ) {
        for record in records {
            let application = &record.application_name;
            if !document.app_ids.contains(application) {
                let mut entry = AppId::new(application.clone());
                entry.handle = document.allocate_handle();
                document.app_ids.add_or_replace(entry);
            }
            if let Some(common) = self.common_mut(document, handle) {
                if common.extended_data.get_record(application).is_none() {
                    common.extended_data.add_record(record);
                }
            } else if document
                .object_xdata(handle)
                .is_none_or(|data| data.get_record(application).is_none())
            {
                document.set_object_xdata_record(handle, record);
            }
        }
    }

    fn extension(&mut self, document: &mut Document, handle: Handle) -> Option<Handle> {
        let dictionary = match self.common_mut(document, handle) {
            Some(common) => common.xdictionary_handle,
            None => document.extension_dictionary_handle(handle),
        };
        dictionary.filter(|dictionary| document.objects.contains_key(dictionary))
    }

    fn set_extension(&mut self, document: &mut Document, handle: Handle, dictionary: Handle) {
        if let Some(common) = self.common_mut(document, handle) {
            common.xdictionary_handle = Some(dictionary);
        }
        if let Some(object) = document.objects.get_mut(&handle) {
            let _ = with_own_ties!(object, object => object.xdictionary_handle = Some(dictionary));
        }
        document.set_extension_dictionary(handle, dictionary);
    }

    /// What the node at `path` attaches to the object at `handle`.
    fn data(&mut self, document: &mut Document, path: &'a str, handle: Handle) {
        self.placed_nodes.insert(path);
        let node = &self.nodes[path];
        let lines = |name: &str| {
            let lines = node.attributes.get(name).and_then(Value::as_array);
            lines.into_iter().flatten().filter_map(Value::as_str)
        };
        let mut watchers = reactors_in(lines(VALUES));
        watchers.extend(lines(REACTORS).filter_map(parse_handle));
        if !watchers.is_empty() {
            self.watched.push((handle, watchers));
        }
        if let Some(lines) = node.attributes.get(PROPERTIES) {
            let read = match self.common_mut(document, handle) {
                Some(common) => properties::read(lines, common),
                None => properties::read_row(document, handle, lines),
            };
            if read.is_none() {
                self.losses.note("malformed entity properties");
            }
        }
        if let Some(commands) = node.attributes.get(PICTURE) {
            let commands = commands.as_str().and_then(bytes);
            if commands.is_none() {
                self.losses.note("malformed drawing commands of an entity");
            }
            if let Some(common) = self.common_mut(document, handle) {
                common.graphic_data = commands;
            }
        }
        if let Some(lines) = node.attributes.get(SOURCES) {
            if add_sources(document, handle, lines).is_none() {
                self.losses.note("malformed boundary sources of a hatch");
            }
        }
        if let Some(value) = node.attributes.get(XDATA) {
            match pairs(value).and_then(|pairs| xdata_records(&pairs)) {
                Some(records) => self.attach_xdata(document, handle, records),
                None => self.losses.note("malformed application data"),
            }
        }
        if let Some((id, path)) = node.children.get(EXTENSION).and_then(|p| self.record(p)) {
            self.placed_nodes.insert(path);
            let dictionary = &self.nodes[path];
            let existing = self.extension(document, handle);
            let target = self.new_dictionary(document, handle, id, dictionary);
            if let Some(existing) = existing {
                self.take_over(document, existing, target);
            }
            self.set_extension(document, handle, target);
            self.moved.insert(Handle::new(id), target);
            self.entries(document, dictionary, target);
            self.data(document, path, target);
        }
        let Some(own) = self.content(path) else {
            return;
        };
        let subject = ifcx_content::subject(&own)
            .filter(|path| !path.starts_with("/cad/"))
            .and_then(|path| self.nodes.get_key_value(path));
        let subject = subject.and_then(|(path, _)| {
            self.placed_nodes.insert(path);
            self.content(path)
        });
        match ifcx_content::carrier(&ifcx_content::Carried::new(own, subject)) {
            ifcx_content::Carrier::Data(record) => {
                if let Some(common) = self.common_mut(document, handle) {
                    let data = &mut common.extended_data;
                    if data.get_record(ifcx_content::APPLICATION) != Some(&record) {
                        data.remove_record(ifcx_content::APPLICATION);
                    }
                }
                self.attach_xdata(document, handle, vec![record]);
            }
            ifcx_content::Carrier::Record(mut record) => {
                let dictionary = self.extension(document, handle).unwrap_or_else(|| {
                    let dictionary = document.ensure_extension_dictionary(handle);
                    self.set_extension(document, handle, dictionary);
                    dictionary
                });
                record.handle = document.allocate_handle();
                record.owner = dictionary;
                record.name = ifcx_content::APPLICATION.to_owned();
                let handle = record.handle;
                document.objects.insert(handle, ObjectType::XRecord(record));
                if let Some(ObjectType::Dictionary(entries)) = document.objects.get_mut(&dictionary)
                {
                    entries.insert(ifcx_content::APPLICATION, handle);
                }
            }
        }
    }

    fn new_dictionary(
        &self,
        document: &mut Document,
        owner: Handle,
        id: u64,
        node: &IfcxNode,
    ) -> Handle {
        let handle = self.identities.place(document, Domain::Record, id, None);
        let values = node.attributes.get(VALUES).and_then(pairs);
        let mut dictionary = dictionary(&values.unwrap_or_default());
        dictionary.handle = handle;
        dictionary.owner = owner;
        document
            .objects
            .insert(handle, ObjectType::Dictionary(dictionary));
        handle
    }

    /// Give `target` what the conversion had put in the dictionary `made` for
    /// the same object.
    fn take_over(&self, document: &mut Document, made: Handle, target: Handle) {
        let Some(ObjectType::Dictionary(made)) = document.objects.remove(&made) else {
            return;
        };
        for (_, handle) in &made.entries {
            if let Some(object) = document.objects.get_mut(handle) {
                set_owner(object, target);
            }
        }
        if let Some(ObjectType::Dictionary(dictionary)) = document.objects.get_mut(&target) {
            dictionary.entries = made.entries;
        }
    }

    /// Fill the dictionary at `target` with the records under `node`.
    fn entries(&mut self, document: &mut Document, node: &'a IfcxNode, target: Handle) {
        let mut known: HashMap<String, Handle> = match document.objects.get(&target) {
            Some(ObjectType::Dictionary(dictionary)) => (dictionary.entries.iter())
                .map(|(name, handle)| (name.to_ascii_lowercase(), *handle))
                .collect(),
            _ => return,
        };
        let mut added = Vec::new();
        for (child, path) in &node.children {
            if child == EXTENSION {
                continue;
            }
            let Some((id, path)) = self.record(path) else {
                continue;
            };
            let name = entry_name(child);
            let existing = known.get(&name.to_ascii_lowercase()).copied();
            let Some(handle) = self.object(document, id, path, &name, target, existing) else {
                continue;
            };
            known.insert(name.to_ascii_lowercase(), handle);
            match existing {
                None => added.push((name, handle)),
                Some(existing) if existing != handle => {
                    if let Some(ObjectType::Dictionary(dictionary)) =
                        document.objects.get_mut(&target)
                    {
                        dictionary.insert(name, handle);
                    }
                }
                Some(_) => {}
            }
        }
        if let Some(ObjectType::Dictionary(dictionary)) = document.objects.get_mut(&target) {
            dictionary.entries.extend(added);
            let order = node.attributes.get(ORDER).and_then(Value::as_array);
            let places: HashMap<_, _> = (order.into_iter().flatten().enumerate())
                .filter_map(|(place, name)| Some((name.as_str()?.to_ascii_lowercase(), place)))
                .collect();
            (dictionary.entries).sort_by_cached_key(|(name, _)| {
                let place = places.get(&name.to_ascii_lowercase()).copied();
                (place.unwrap_or(usize::MAX), child_name(name))
            });
        }
    }

    /// The record at `path` as the entry `name` of the dictionary `owner`,
    /// instead of what a new document has there.
    fn object(
        &mut self,
        document: &mut Document,
        id: u64,
        path: &'a str,
        name: &str,
        owner: Handle,
        existing: Option<Handle>,
    ) -> Option<Handle> {
        let node = &self.nodes[path];
        let kind = node.attributes.get(TYPE).and_then(Value::as_str);
        let handle = match kind {
            Some(DICTIONARY) => {
                let existing = existing.filter(|handle| {
                    matches!(
                        document.objects.get(handle),
                        Some(ObjectType::Dictionary(_))
                    )
                });
                let handle = match existing {
                    Some(_) => self
                        .identities
                        .place(document, Domain::Record, id, existing),
                    None => self.new_dictionary(document, owner, id, node),
                };
                self.entries(document, node, handle);
                handle
            }
            Some(XRECORD) if !node.attributes.contains_key(RECORD) => {
                let values = node.attributes.get(VALUES).and_then(pairs);
                let Some(mut record) = values.and_then(|values| xrecord(&values)) else {
                    self.losses.note("a malformed XRECORD");
                    return None;
                };
                let handle = self.identities.place(document, Domain::Record, id, None);
                record.handle = handle;
                record.owner = owner;
                record.name = name.to_owned();
                replace(document, existing, handle, ObjectType::XRecord(record));
                handle
            }
            _ => {
                let converted = existing.is_some_and(|existing| {
                    matches!(
                        document.objects.get(&existing),
                        Some(ObjectType::DictionaryVariable(_))
                    )
                });
                if converted {
                    return existing;
                }
                let handle = Handle::new(id);
                let Some(mut object) = self.take(handle) else {
                    self.losses.note(kind.unwrap_or("a record without a type"));
                    return None;
                };
                if !dimension::take_association(document, &object) {
                    return None;
                }
                if let ObjectType::Group(group) = &mut object {
                    group.name = name.to_owned();
                }
                replace(document, existing, handle, object);
                self.owned(document, node);
                handle
            }
        };
        self.data(document, path, handle);
        Some(handle)
    }

    /// A window of the model IFCCAD has no form for.
    fn window(&mut self, document: &mut Document, node: &'a IfcxNode, path: &'a str, id: Handle) {
        let window = (self.spelled.iter_mut()).find_map(|read| read.take_window(id));
        let Some(window) = window else {
            self.losses.note(dxf::WINDOW);
            return;
        };
        document.vports.add_allow_duplicate(window);
        self.owned(document, node);
        self.data(document, path, id);
    }

    /// What `node` attaches to the parts of the entity at `entity`.
    fn parts(&mut self, document: &mut Document, node: &'a IfcxNode, entity: Handle) {
        for (name, child) in &node.children {
            let Some((id, path)) = self.record(child).filter(|_| parts::is_part(name)) else {
                continue;
            };
            let handle = (self.identities).place(document, Domain::Record, id, None);
            let common = EntityCommon::new();
            let part = Part {
                entity,
                name,
                common,
            };
            self.parts.insert(handle, part);
            self.data(document, path, handle);
            self.owned(document, &self.nodes[path]);
        }
    }

    /// The records an object owns outside any dictionary.
    fn owned(&mut self, document: &mut Document, node: &'a IfcxNode) {
        for (name, path) in &node.children {
            let Some((id, path)) = self.record(path) else {
                continue;
            };
            let node = &self.nodes[path];
            if is_window(node) {
                self.window(document, node, path, Handle::new(id));
                continue;
            }
            let is_place = [EXTENSION, LAYOUT_BLOCK, LAYOUT_SHEET].contains(&name.as_str())
                || parts::is_part(name)
                || is_table(name)
                || is_row(name);
            if is_place || node.attributes.contains_key(POSITION) {
                continue;
            }
            let handle = Handle::new(id);
            let Some(object) = self.take(handle) else {
                let kind = node.attributes.get(TYPE).and_then(Value::as_str);
                self.losses.note(kind.unwrap_or("a record without a type"));
                continue;
            };
            if !dimension::take_association(document, &object) {
                continue;
            }
            document.objects.insert(handle, object);
            self.owned(document, node);
            self.data(document, path, handle);
        }
    }

    /// The entities of `owner` that IFCCAD has no kind for, back at their
    /// place in the draw order.
    fn entities(
        &mut self,
        document: &mut Document,
        node: &'a IfcxNode,
        owner: Handle,
        placed: &Placed,
    ) -> Result<(), Error> {
        let mut entities: Vec<_> = node
            .children
            .values()
            .filter_map(|path| self.record(path))
            .filter_map(|(id, path)| {
                let position = self.nodes[path].attributes.get(POSITION)?.as_u64()?;
                Some((position as usize, id, path))
            })
            .collect();
        if entities.is_empty() {
            return Ok(());
        }
        entities.sort_unstable();
        let mut kept = Vec::with_capacity(entities.len());
        for (position, id, path) in entities {
            let handle = Handle::new(id);
            let Some(mut entity) = self.take_entity(handle) else {
                self.losses.note("an entity kept as DXF");
                continue;
            };
            for name in [BODY, SHAPE] {
                if let Some(value) = self.nodes[path].attributes.get(name) {
                    if dwg::read_beside_dxf(value, &mut entity).is_none() {
                        self.losses.note(format!("a malformed {name}"));
                    }
                }
            }
            let common = entity.common_mut();
            common.owner_handle = owner;
            common.xdictionary_handle = None;
            document.add_entity(entity)?;
            self.data(document, path, handle);
            self.owned(document, &self.nodes[path]);
            self.parts(document, &self.nodes[path], handle);
            kept.push((position, handle));
        }
        let own: HashSet<Handle> = kept.iter().map(|(_, handle)| *handle).collect();
        let native: HashSet<Handle> = placed.entities.values().copied().collect();
        let Some(record) = document
            .block_records
            .iter_mut()
            .find(|record| record.handle == owner)
        else {
            return Ok(());
        };
        let mut others = std::mem::take(&mut record.entity_handles)
            .into_iter()
            .filter(|handle| !own.contains(handle))
            .peekable();
        let order = &mut record.entity_handles;
        // A sheet's own viewport is no part of the drawing's order.
        while let Some(handle) = others.next_if(|handle| !native.contains(handle)) {
            order.push(handle);
        }
        let start = order.len();
        for (position, handle) in kept {
            while order.len() < start + position {
                let Some(other) = others.next() else {
                    break;
                };
                order.push(other);
            }
            order.push(handle);
        }
        order.extend(others);
        Ok(())
    }
}

/// The multilines came before the records, with a style of their own making.
fn restyle(document: &mut Document, from: Handle, to: Handle) {
    let drawn_in_it: Vec<Handle> = document
        .entities()
        .filter(
            |entity| matches!(entity, EntityType::MLine(mline) if mline.style_handle == Some(from)),
        )
        .map(|entity| entity.common().handle)
        .collect();
    for mline in drawn_in_it {
        if let Some(EntityType::MLine(mline)) = document.get_entity_mut(mline) {
            mline.style_handle = Some(to);
        }
    }
}

/// Put `object` at `handle`, in place of what a new document has there.
fn replace(document: &mut Document, existing: Option<Handle>, handle: Handle, object: ObjectType) {
    if let Some(existing) = existing.filter(|existing| *existing != handle) {
        document.objects.remove(&existing);
        if document.header.current_multiline_style_handle == existing {
            document.header.current_multiline_style_handle = handle;
        }
        if matches!(object, ObjectType::MLineStyle(_)) {
            restyle(document, existing, handle);
        }
    }
    document.objects.insert(handle, object);
}
