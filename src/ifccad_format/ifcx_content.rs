//! IFCX content that is neither IFCCAD nor a CAD record: attributes other
//! schemas put on drawing objects, and nodes beside the drawing.
//!
//! The document carries it as application data, so it is edited, undone,
//! copied and exchanged like everything else a drawing holds. What belongs to
//! an object is that object's `IFCX` data, a JSON object with the node's
//! `attributes`, `children` and `inherits`. The rest is in the named
//! dictionary `IFCX`: one XRECORD for the file, and one for every node that is
//! no drawing object.
//!
//! An object can draw a thing that has a node of its own, a tree or a pipe
//! under the id it has everywhere. The object names that node in
//! `openaec::drawing::subject`, and in the document it carries the node's
//! content along as the member `subject`. So the thing goes where its object
//! goes, into a copy, a block or another drawing. In the file the node stands
//! once, however many objects draw it.

use super::identity::Identities;
use super::*;
use acadrust::objects::{Dictionary, ObjectType, XRecord, XRecordEntry, XRecordValue};
use acadrust::xdata::{ExtendedDataRecord, XDataValue};
use ifccad::IfcxNode;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Map, Value};

/// The application, and the XRECORD in an object's extension dictionary that
/// holds what is too long for application data.
pub(super) const APPLICATION: &str = "IFCX";
pub(super) const DICTIONARY: &str = "IFCX";
const FILE: &str = "FILE";
const NODES: &str = "NODES";
/// The longest text one group may hold.
const GROUP_LIMIT: usize = 250;
/// How much application data an object may carry, with room left for others.
const DATA_LIMIT: usize = 12_000;
const TEXT: i32 = 1;

/// The path of the node of the thing an object draws. A label or a section
/// line only refers to it: through `inherits` it would become that thing.
const SUBJECT: &str = "openaec::drawing::subject";

/// What an object carries: its own content, and that of its subject.
#[derive(Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Carried {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    children: BTreeMap<String, Option<String>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    inherits: BTreeMap<String, Option<String>>,
    #[serde(skip_serializing_if = "Map::is_empty")]
    attributes: Map<String, Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    subject: Option<IfcxNode>,
}

impl Carried {
    pub(super) fn new(own: IfcxNode, subject: Option<IfcxNode>) -> Self {
        Self {
            children: own.children,
            inherits: own.inherits,
            attributes: own.attributes,
            subject,
        }
    }

    /// The object's own content, and the node of its subject with its path.
    /// None when a subject has no path.
    pub(super) fn into_nodes(self) -> Option<(IfcxNode, Option<(String, IfcxNode)>)> {
        let subject = match self.subject {
            Some(node) => Some((self.attributes.get(SUBJECT)?.as_str()?.to_owned(), node)),
            None => None,
        };
        let own = IfcxNode {
            children: self.children,
            inherits: self.inherits,
            attributes: self.attributes,
        };
        Some((own, subject))
    }
}

/// Lead the links of `node` to where `moved` says their target is now. A
/// schema tells a link from a text that looks like one, so the names of
/// attributes without a schema that hold such a path are returned.
pub(super) fn follow(
    node: &mut IfcxNode,
    schemas: &Map<String, Value>,
    moved: &impl Fn(&str) -> Option<String>,
) -> Vec<String> {
    let links = node.children.values_mut().chain(node.inherits.values_mut());
    for link in links.flatten() {
        if let Some(path) = moved(link) {
            *link = path;
        }
    }
    let mut unclear = Vec::new();
    for (name, value) in &mut node.attributes {
        match schemas.get(name) {
            _ if name == SUBJECT => follow_value(&json!({ "dataType": "Reference" }), value, moved),
            Some(schema) => follow_value(&schema["value"], value, moved),
            None if mentions(value, moved) => unclear.push(name.clone()),
            None => {}
        }
    }
    unclear
}

fn follow_value(schema: &Value, value: &mut Value, moved: &impl Fn(&str) -> Option<String>) {
    match (schema["dataType"].as_str(), value) {
        (Some("Reference"), Value::String(link)) => {
            if let Some(path) = moved(link) {
                *link = path;
            }
        }
        (Some("Array"), Value::Array(items)) => {
            let schema = &schema["arrayRestrictions"]["value"];
            for item in items {
                follow_value(schema, item, moved);
            }
        }
        (Some("Object"), Value::Object(fields)) => {
            let schemas = &schema["objectRestrictions"]["values"];
            for (name, field) in fields {
                follow_value(&schemas[name], field, moved);
            }
        }
        _ => {}
    }
}

fn mentions(value: &Value, moved: &impl Fn(&str) -> Option<String>) -> bool {
    match value {
        Value::String(text) => moved(text).is_some(),
        Value::Array(items) => items.iter().any(|item| mentions(item, moved)),
        Value::Object(fields) => fields.values().any(|field| mentions(field, moved)),
        _ => false,
    }
}

/// The path of the thing the object of this node draws.
pub(super) fn subject(node: &IfcxNode) -> Option<&str> {
    node.attributes.get(SUBJECT)?.as_str()
}

/// Header members, imports and schemas of the file.
#[derive(Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct File {
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub(super) header: Map<String, Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) imports: Vec<Value>,
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub(super) schemas: Map<String, Value>,
}

/// A node that is no drawing object. Dictionary names ignore case and paths
/// do not, so the path is part of the record.
#[derive(Serialize, Deserialize)]
struct Beside<'a> {
    path: std::borrow::Cow<'a, str>,
    node: std::borrow::Cow<'a, IfcxNode>,
}

fn groups(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        let mut end = rest.len().min(GROUP_LIMIT);
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        let (group, after) = rest.split_at(end);
        rest = after;
        (!group.is_empty()).then_some(group)
    })
}

fn json(content: &impl Serialize) -> String {
    serde_json::to_string(content).expect("IFCX content has text keys")
}

fn xrecord(content: &impl Serialize) -> XRecord {
    let mut record = XRecord::new();
    record.entries = groups(&json(content))
        .map(|group| XRecordEntry::new(TEXT, XRecordValue::String(group.to_owned())))
        .collect();
    record
}

fn parse<T: DeserializeOwned>(record: &XRecord) -> Option<T> {
    let text: String = record
        .entries
        .iter()
        .filter_map(|entry| match &entry.value {
            XRecordValue::String(text) => Some(text.as_str()),
            _ => None,
        })
        .collect();
    serde_json::from_str(&text).ok()
}

/// An object's content, from its application data.
pub(super) fn from_data(record: &ExtendedDataRecord) -> Option<Carried> {
    let text: String = record
        .values
        .iter()
        .filter_map(|value| match value {
            XDataValue::String(text) => Some(text.as_str()),
            _ => None,
        })
        .collect();
    serde_json::from_str(&text).ok()
}

/// An object's content, from its extension dictionary.
pub(super) fn from_xrecord(record: &XRecord) -> Option<Carried> {
    parse(record)
}

/// How an object carries its content.
pub(super) enum Carrier {
    Data(ExtendedDataRecord),
    Record(XRecord),
}

pub(super) fn carrier(content: &Carried) -> Carrier {
    let text = json(content);
    if text.len() > DATA_LIMIT {
        return Carrier::Record(xrecord(content));
    }
    let mut record = ExtendedDataRecord::new(APPLICATION);
    for group in groups(&text) {
        record.add_value(XDataValue::String(group.to_owned()));
    }
    Carrier::Data(record)
}

/// The file's own content and the nodes beside the drawing. The error counts
/// the records that hold neither.
pub(super) fn read(document: &Document) -> (File, Vec<(String, IfcxNode)>, usize) {
    let dictionary = |handle: Option<Handle>| match document.objects.get(&handle?)? {
        ObjectType::Dictionary(dictionary) => Some(dictionary),
        _ => None,
    };
    let record = |handle: Handle| match document.objects.get(&handle) {
        Some(ObjectType::XRecord(record)) => Some(record),
        _ => None,
    };
    let Some(content) = dictionary(document.get_subdictionary(DICTIONARY)) else {
        return Default::default();
    };
    let mut malformed = 0;
    let file = match content.get(FILE) {
        None => File::default(),
        Some(handle) => record(handle).and_then(parse).unwrap_or_else(|| {
            malformed += 1;
            File::default()
        }),
    };
    let nodes = dictionary(content.get(NODES))
        .into_iter()
        .flat_map(|nodes| &nodes.entries)
        .filter_map(|(_, handle)| {
            let node: Option<Beside> = record(*handle).and_then(parse);
            malformed += usize::from(node.is_none());
            node.map(|beside| (beside.path.into_owned(), beside.node.into_owned()))
        })
        .collect();
    (file, nodes, malformed)
}

/// The records that [`read`] reads, and the dictionaries they are in.
pub(super) fn held(document: &Document) -> Vec<Handle> {
    let entries = |handle: Handle| match document.objects.get(&handle) {
        Some(ObjectType::Dictionary(dictionary)) => dictionary.entries.as_slice(),
        _ => &[],
    };
    let Some(content) = document.get_subdictionary(DICTIONARY) else {
        return Vec::new();
    };
    let content = entries(content);
    let nodes = (content.iter())
        .filter(|(name, _)| name == NODES)
        .flat_map(|(_, nodes)| entries(*nodes));
    (content.iter())
        .chain(nodes)
        .map(|(_, handle)| *handle)
        .collect()
}

pub(super) fn write(
    document: &mut Document,
    identities: &Identities,
    file: &File,
    nodes: &[(&str, IfcxNode)],
) {
    if *file == File::default() && nodes.is_empty() {
        return;
    }
    let root = document.ensure_named_objects_dictionary();
    let own = |document: &mut Document, name: &str| {
        let name = format!("OBJECT/{DICTIONARY}{name}");
        identities.own(document, &name)
    };
    let mut content = Dictionary::new();
    content.handle = own(document, "");
    content.owner = root;
    if *file != File::default() {
        let handle = own(document, &format!("/{FILE}"));
        add(document, &mut content, FILE, handle, xrecord(file));
    }
    if !nodes.is_empty() {
        let mut dictionary = Dictionary::new();
        dictionary.handle = own(document, &format!("/{NODES}"));
        dictionary.owner = content.handle;
        dictionary.hard_owner = true;
        for (index, (path, node)) in nodes.iter().enumerate() {
            let beside = Beside {
                path: (*path).into(),
                node: std::borrow::Cow::Borrowed(node),
            };
            let (name, handle) = ((index + 1).to_string(), document.allocate_handle());
            add(document, &mut dictionary, &name, handle, xrecord(&beside));
        }
        content.add_entry(NODES, dictionary.handle);
        (document.objects).insert(dictionary.handle, ObjectType::Dictionary(dictionary));
    }
    if let Some(ObjectType::Dictionary(root)) = document.objects.get_mut(&root) {
        root.insert(DICTIONARY, content.handle);
    }
    (document.objects).insert(content.handle, ObjectType::Dictionary(content));
}

fn add(
    document: &mut Document,
    dictionary: &mut Dictionary,
    name: &str,
    handle: Handle,
    mut record: XRecord,
) {
    record.handle = handle;
    record.owner = dictionary.handle;
    record.name = name.to_owned();
    dictionary.add_entry(name, handle);
    document.objects.insert(handle, ObjectType::XRecord(record));
}
