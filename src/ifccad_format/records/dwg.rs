//! Records whose content only their own program can read, such as those of
//! Civil 3D, as a DWG file holds them.
//!
//! DXF has no words for them. So their node carries the bytes themselves, and
//! the drawing's node the class table those bytes count in. They name other
//! records by handle, which is why every record keeps its handle.

use super::*;
use acadrust::classes::{DxfClass, ProxyFlags};
use acadrust::entities::solid3d::AcisVersion;
use acadrust::entities::{ExtendedEntityData, RawRecord, UnknownEntity};
use acadrust::io::dwg::filer_record::{FilerRecord, FilerReference};
use acadrust::{DwgReader, DwgWriter, DxfVersion};
use base64::{prelude::BASE64_STANDARD, Engine};
use serde_json::Map;
use std::io::Cursor;

/// The name of a class IFCCAD and DXF know nothing of, or none.
pub(super) fn foreign_entity(entity: &EntityType) -> Option<&str> {
    match entity {
        EntityType::Unknown(entity) => Some(&entity.dxf_name),
        EntityType::RasterImage(image) => Some(&image.stored_class.as_ref()?.dxf_name),
        EntityType::Extended(entity) => match &entity.data {
            data if data.toolset_record().is_some() => Some(entity.class_name()),
            ExtendedEntityData::RegisteredClass(_)
            | ExtendedEntityData::Proxy(_)
            | ExtendedEntityData::Format(_)
            | ExtendedEntityData::LayoutPrintConfig(_) => Some(entity.class_name()),
            _ => None,
        },
        _ => None,
    }
}

/// Whether an XRECORD's groups say all its bytes do.
pub(super) fn is_read(record: &XRecord) -> bool {
    record.entries_complete || record.raw_data.is_empty()
}

pub(super) fn foreign_object(object: &ObjectType) -> Option<&str> {
    match object {
        ObjectType::XRecord(record) if !is_read(record) => Some(XRECORD),
        ObjectType::Unknown { type_name, .. } => Some(type_name),
        ObjectType::RegisteredClass(object) => Some(&object.dxf_name),
        ObjectType::ProxyObject(_) => Some("ACAD_PROXY_OBJECT"),
        object => Some(&object.toolset_record()?.1.dxf_name),
    }
}

/// What the foreign records of `document` refer to, as far as it can be read.
pub(in crate::ifccad_format) fn references(document: &Document) -> HashSet<Handle> {
    let absolute = |own: Handle, reference: &FilerReference| {
        let (own, handle) = (own.value(), reference.handle);
        Handle::new(match reference.code {
            6 => own.wrapping_add(1),
            8 => own.wrapping_sub(1),
            0xA => own.wrapping_add(handle),
            0xC => own.wrapping_sub(handle),
            _ => handle,
        })
    };
    let mut references = HashSet::new();
    let mut add = |own: Handle, record: Option<FilerRecord>| {
        let named = record.iter().flat_map(|record| &record.references);
        references.extend(named.map(|reference| absolute(own, reference)));
    };
    for entity in document.entities() {
        let record = match entity {
            EntityType::Unknown(entity) => entity.filer_record(),
            EntityType::Extended(entity) => {
                (entity.data.toolset_record()).and_then(|(_, data)| data.filer_record())
            }
            _ => None,
        };
        add(entity.common().handle, record);
    }
    for (handle, object) in &document.objects {
        add(*handle, object.filer_record());
    }
    references
}

/// The records of `document` at `handles` that a DWG file can hold.
pub(super) fn encode(
    document: &Document,
    handles: impl IntoIterator<Item = Handle>,
) -> Result<HashMap<Handle, RawRecord>, Error> {
    let mut handles = handles.into_iter().peekable();
    if handles.peek().is_none() {
        return Ok(HashMap::new());
    }
    Ok(DwgWriter::encode_records(document, handles)?)
}

pub(super) fn record_value(record: &RawRecord) -> Value {
    json!({
        "version": record.version.as_str(),
        "handleBits": record.handle_bits,
        "data": BASE64_STANDARD.encode(&record.data),
    })
}

/// What a DWG file says of an entity that its DXF record does not: the body of
/// a solid in binary form, and which shape of which file a shape is.
pub(super) fn beside_dxf(entity: &EntityType) -> Option<(&'static str, Value)> {
    let data = match entity {
        EntityType::Solid3D(solid) => &solid.acis_data,
        EntityType::Region(region) => &region.acis_data,
        EntityType::Body(body) => &body.acis_data,
        EntityType::Surface(surface) => &surface.acis_data,
        EntityType::Shape(shape) => {
            let style = handle_text(shape.style_handle.unwrap_or_default());
            return Some((SHAPE, json!([shape.shape_number.to_string(), style])));
        }
        _ => return None,
    };
    (data.is_binary && !data.sab_data.is_empty())
        .then(|| (BODY, json!(BASE64_STANDARD.encode(&data.sab_data))))
}

pub(super) fn read_beside_dxf(value: &Value, entity: &mut EntityType) -> Option<()> {
    let data = match entity {
        EntityType::Solid3D(solid) => &mut solid.acis_data,
        EntityType::Region(region) => &mut region.acis_data,
        EntityType::Body(body) => &mut body.acis_data,
        EntityType::Surface(surface) => &mut surface.acis_data,
        EntityType::Shape(shape) => {
            shape.shape_number = value[0].as_str()?.parse().ok()?;
            let style = parse_handle(value[1].as_str()?)?;
            shape.style_handle = (!style.is_null()).then_some(style);
            return Some(());
        }
        _ => return None,
    };
    data.sab_data = BASE64_STANDARD.decode(value.as_str()?).ok()?;
    data.sat_data.clear();
    data.is_binary = true;
    data.version = AcisVersion::Version2;
    Some(())
}

fn record(value: &Value) -> Option<RawRecord> {
    Some(RawRecord {
        version: DxfVersion::parse(value["version"].as_str()?)?,
        handle_bits: value["handleBits"].as_i64()?,
        data: BASE64_STANDARD.decode(value["data"].as_str()?).ok()?,
    })
}

fn object_schema(members: &[(&str, &str)]) -> Value {
    let values: Map<String, Value> = (members.iter())
        .map(|(name, kind)| ((*name).to_owned(), json!({ "dataType": kind })))
        .collect();
    json!({ "dataType": "Object", "objectRestrictions": { "values": values } })
}

const RECORD_MEMBERS: [(&str, &str); 3] = [
    ("version", "String"),
    ("handleBits", "Integer"),
    ("data", "String"),
];

pub(super) fn record_schema() -> Value {
    object_schema(&RECORD_MEMBERS)
}

/// Where a record beside a readable form says how that form read when it was
/// written, as a record too.
pub(super) const READABLE: &str = "insteadOf";

pub(super) fn exact_schema() -> Value {
    let mut schema = record_schema();
    schema["objectRestrictions"]["values"][READABLE] = record_schema();
    schema
}

pub(super) fn classes_schema() -> Value {
    let class = object_schema(&[
        ("name", "String"),
        ("className", "String"),
        ("application", "String"),
        ("number", "Integer"),
        ("itemClass", "Integer"),
        ("isEntity", "Boolean"),
        ("wasProxy", "Boolean"),
        ("proxyFlags", "Integer"),
        ("instances", "Integer"),
        ("dwgVersion", "Integer"),
        ("maintenanceVersion", "Integer"),
        ("reserved1", "Integer"),
        ("reserved2", "Integer"),
    ]);
    json!({ "dataType": "Array", "arrayRestrictions": { "value": class } })
}

/// The class table, in its order: a record's type code counts in it.
pub(super) fn classes_value(document: &Document) -> Value {
    let class = |class: &DxfClass| {
        json!({
            "name": class.dxf_name,
            "className": class.cpp_class_name,
            "application": class.application_name,
            "number": class.class_number,
            "itemClass": class.item_class_id,
            "isEntity": class.is_an_entity,
            "wasProxy": class.was_zombie,
            "proxyFlags": class.proxy_flags.0,
            "instances": class.instance_count,
            "dwgVersion": class.dwg_version,
            "maintenanceVersion": class.maintenance_version,
            "reserved1": class.unknown1,
            "reserved2": class.unknown2,
        })
    };
    document.classes.iter().map(class).collect()
}

/// Whether the file declares a class a new document lacks. No record of such
/// a class can be written without it.
pub(super) fn has_own_classes(document: &Document) -> bool {
    let standard = Document::new();
    (document.classes.iter()).any(|class| !standard.classes.contains(&class.dxf_name))
}

fn class(value: &Value) -> Option<DxfClass> {
    let text = |name: &str| value[name].as_str().map(str::to_owned);
    fn number<T: TryFrom<i64>>(value: &Value) -> Option<T> {
        value.as_i64()?.try_into().ok()
    }
    Some(DxfClass {
        dxf_name: text("name")?,
        cpp_class_name: text("className")?,
        application_name: text("application")?,
        class_number: number(&value["number"])?,
        item_class_id: number(&value["itemClass"])?,
        is_an_entity: value["isEntity"].as_bool()?,
        was_zombie: value["wasProxy"].as_bool()?,
        proxy_flags: ProxyFlags(number(&value["proxyFlags"])?),
        instance_count: number(&value["instances"])?,
        dwg_version: number(&value["dwgVersion"])?,
        maintenance_version: number(&value["maintenanceVersion"])?,
        unknown1: number(&value["reserved1"])?,
        unknown2: number(&value["reserved2"])?,
    })
}

/// Give the document the class table of the file, before the conversion adds
/// classes of its own behind it.
pub(super) fn read_classes(document: &mut Document, value: &Value) -> Option<()> {
    let classes: Option<Vec<_>> = value.as_array()?.iter().map(class).collect();
    let own = std::mem::take(&mut document.classes);
    for class in classes? {
        document.classes.push_preserving(class);
    }
    for class in own.iter() {
        if !document.classes.contains(&class.dxf_name) {
            document.classes.add_or_update(class.clone());
        }
    }
    Some(())
}

/// A record as its node gives it.
pub(super) struct Written<'a> {
    pub(super) handle: Handle,
    pub(super) owner: Handle,
    pub(super) kind: &'a str,
    pub(super) value: &'a Value,
    pub(super) is_entity: bool,
}

/// Read the records the way a DWG file with them would be read, between the
/// tables of `document`. The document takes the version of its records: a
/// DWG file of another version cannot hold them.
pub(super) fn read_records<'a>(
    document: &mut Document,
    records: impl Iterator<Item = Written<'a>>,
    losses: &mut Losses,
) -> Result<Vec<dxf::Spelled>, Error> {
    type Version<'a> = (DxfVersion, Vec<(Written<'a>, RawRecord)>);
    let mut versions: BTreeMap<&str, Version> = BTreeMap::new();
    for written in records {
        match record(written.value) {
            Some(raw) => (versions.entry(raw.version.as_str()))
                .or_insert_with(|| (raw.version, Vec::new()))
                .1
                .push((written, raw)),
            None => losses.note(format!("a malformed {}", written.kind)),
        }
    }
    let mut read = Vec::with_capacity(versions.len());
    for (version, records) in versions.into_values() {
        document.version = version;
        document.dwg_source_version = Some(version);
        let handles = records.iter().map(|(written, _)| written.handle).collect();
        let mut part = document.snapshot_structure();
        for block in part.block_records.iter_mut() {
            block.entity_handles.clear();
        }
        for (written, raw) in records {
            if written.is_entity {
                let mut entity = UnknownEntity::new(written.kind);
                entity.common.handle = written.handle;
                entity.common.owner_handle = written.owner;
                entity.raw_dwg_data = Some(raw.data);
                entity.dwg_handle_bits = raw.handle_bits;
                entity.dwg_source_version = Some(version);
                part.add_entity(EntityType::Unknown(entity))?;
            } else {
                let object = ObjectType::Unknown {
                    type_name: written.kind.to_owned(),
                    handle: written.handle,
                    owner: written.owner,
                    raw_dxf_codes: None,
                    raw_dwg_data: Some(raw.data),
                    raw_dwg_handle_bits: raw.handle_bits,
                    raw_dwg_version: Some(version),
                };
                part.objects.insert(written.handle, object);
            }
        }
        let file = DwgWriter::write_to_vec(&part)?;
        let file = DwgReader::from_stream(Cursor::new(file)).read()?;
        read.push(dxf::Spelled::new(file.into(), handles));
    }
    Ok(read)
}
