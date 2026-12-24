//! Objects of which a DWG file says more than IFCCAD or DXF: styles of tables
//! and leaders, materials, visual styles and the sun.
//!
//! The bytes of the DWG record stand beside the form everyone can read, with
//! a digest of that form. They are only there when that form reads back as
//! another object, and once it is edited in IFCX they no longer count.
use super::stored::digest;
use super::*;
use acadrust::classes::DxfClass;
use acadrust::objects::TableStyle;
use acadrust::DxfVersion;

/// The kinds that can stand in the file as a DXF record: styles only when
/// IFCCAD refuses them.
const RECORDS: [&str; 5] = [
    "MATERIAL",
    "MLEADERSTYLE",
    "SUN",
    "TABLESTYLE",
    "VISUALSTYLE",
];

/// The class table the records here count in, from number 500 on. It belongs
/// to the format: another order makes the files written before unreadable.
const CLASSES: [(&str, &str); 5] = [
    ("MATERIAL", "AcDbMaterial"),
    ("MLEADERSTYLE", "AcDbMLeaderStyle"),
    ("SUN", "AcDbSun"),
    ("TABLESTYLE", "AcDbTableStyle"),
    ("VISUALSTYLE", "AcDbVisualStyle"),
];

/// A document for the records alone, whatever version and classes the drawing
/// has. The records refer to text styles and line types of `drawing`.
fn apart(drawing: &Document) -> Document {
    let mut document = Document::new();
    document.objects.retain(|_, object| {
        use ObjectType::{Dictionary, DictionaryWithDefault, Layout, MLineStyle, PlaceHolder};
        matches!(
            object,
            Dictionary(_) | DictionaryWithDefault(_) | Layout(_) | MLineStyle(_) | PlaceHolder(_)
        )
    });
    let left: HashSet<Handle> = document.objects.keys().copied().collect();
    for object in document.objects.values_mut() {
        if let ObjectType::Dictionary(dictionary) = object {
            dictionary.entries.retain(|(_, entry)| left.contains(entry));
        }
    }
    let away = |own| (Handle::new(own), Handle::new(own | 1 << 41));
    let moves = (1..document.next_handle()).map(away).collect();
    identity::renumber(&mut document, &moves);
    document.text_styles.clone_from(&drawing.text_styles);
    document.line_types.clone_from(&drawing.line_types);
    document.classes.clear();
    for (number, (name, class_name)) in (500..).zip(CLASSES) {
        let mut class = DxfClass::new(name, class_name);
        class.class_number = number;
        document.classes.push_preserving(class);
    }
    document
}

/// The version whose record holds all of `object`. A visual style up to 2007
/// has its properties in another form: 24 of them, in a fixed order. A table
/// style of that time has rows only, and a later record would make up cells.
fn version(object: &ObjectType) -> DxfVersion {
    match object {
        ObjectType::TableStyle(style) if has_rows_only(style) => DxfVersion::AC1021,
        ObjectType::VisualStyle(style) if style.properties.len() == 24 => DxfVersion::AC1021,
        _ => DxfVersion::AC1032,
    }
}

fn has_rows_only(style: &TableStyle) -> bool {
    style.modern_style.is_none() && style.modern_overrides.is_empty()
}

/// The handle of an object there, out of the way of the document's own.
fn handle_apart(handle: Handle) -> Handle {
    Handle::new(handle.value() | 1 << 40)
}

/// Where such an object stands, and a digest of its readable form.
struct Form {
    path: String,
    handle: Handle,
    kind: &'static str,
    digest: String,
}

fn forms(
    drawing: &IfccadDocument,
    table_styles: &HashMap<u64, Handle>,
    leader_styles: &HashMap<u64, Handle>,
) -> Vec<Form> {
    let prefix = format!("/cad/d{}", drawing.drawing_id);
    let nodes = &drawing.ifcx.nodes;
    let form = |path: String, handle: Option<&Handle>, kind, style: &dyn std::fmt::Debug| {
        let beside = nodes.get(&path).map(|node| &node.attributes);
        let beside = beside.map(|own| (own.get(VALUES), own.get(INSTEAD_OF)));
        Some(Form {
            digest: digest((style, beside.unwrap_or_default()))?,
            handle: *handle?,
            kind,
            path,
        })
    };
    let tables = drawing.table_styles.iter().filter_map(|style| {
        let path = format!("{prefix}/tableStyle/{}", style.id.0);
        form(path, table_styles.get(&style.id.0), "TABLESTYLE", style)
    });
    let leaders = drawing.multi_leader_styles.iter().filter_map(|style| {
        let path = format!("{prefix}/multiLeaderStyle/{}", style.id.0);
        form(path, leader_styles.get(&style.id.0), "MLEADERSTYLE", style)
    });
    let records = nodes.iter().filter_map(|(path, node)| {
        let kind = node.attributes.get(TYPE)?.as_str()?;
        let kind = RECORDS.into_iter().find(|known| *known == kind)?;
        let handle = Handle::new(record_id(drawing.drawing_id, path)?);
        form(path.clone(), Some(&handle), kind, &())
    });
    tables.chain(leaders).chain(records).collect()
}

fn written(writer: &Writer) -> Vec<Form> {
    let tables = (writer.table_styles.iter()).map(|(handle, id)| (id.0, *handle));
    let leaders = (writer.multi_leader_styles.iter()).map(|(handle, id)| (id.0, *handle));
    forms(&writer.drawing, &tables.collect(), &leaders.collect())
}

fn moved(object: &ObjectType, handle: Handle) -> ObjectType {
    let mut object = object.clone();
    match &mut object {
        ObjectType::TableStyle(object) => object.handle = handle,
        ObjectType::MultiLeaderStyle(object) => object.handle = handle,
        ObjectType::Material(object) => object.handle = handle,
        ObjectType::ClassObject(object) => object.handle = handle,
        ObjectType::VisualStyle(object) => object.handle = handle,
        _ => {}
    }
    object
}

/// Give an object the place in the drawing that `own` has.
fn take_place(object: &mut ObjectType, own: &ObjectType) {
    macro_rules! keep {
        ($new:ident, $own:ident: $($($field:ident).+),*) => {
            $( $new.$($field).+.clone_from(&$own.$($field).+); )*
        };
    }
    match (object, own) {
        (ObjectType::TableStyle(new), ObjectType::TableStyle(own)) => {
            keep!(new, own: handle, owner_handle, name, annotative, modern_cell_style_handle,
                data_row_style.text_style_name, header_row_style.text_style_name,
                title_row_style.text_style_name);
        }
        (ObjectType::MultiLeaderStyle(new), ObjectType::MultiLeaderStyle(own)) => {
            keep!(new, own: handle, owner_handle, name);
        }
        (ObjectType::Material(new), ObjectType::Material(own)) => {
            keep!(new, own: handle, owner, reactors, xdictionary_handle);
        }
        (ObjectType::ClassObject(new), ObjectType::ClassObject(own)) => {
            keep!(new, own: handle, owner, reactors, xdictionary_handle);
        }
        (ObjectType::VisualStyle(new), ObjectType::VisualStyle(own)) => {
            keep!(new, own: handle, owner, reactors, xdictionary_handle,
                restored_from_roundtrip);
        }
        _ => {}
    }
}

/// Those that `given`, the same drawing by IFCCAD alone, or the DXF record
/// does not give back.
pub(super) fn inexact(writer: &Writer, given: &Document) -> Result<BTreeSet<Handle>, Error> {
    let nodes = &writer.drawing.ifcx.nodes;
    let forms = written(writer);
    let records = forms.iter().filter_map(|form| {
        Some(dxf::Written {
            handle: form.handle,
            owner: Handle::NULL,
            kind: form.kind,
            values: pairs(nodes.get(&form.path)?.attributes.get(VALUES)?)?,
            is_entity: false,
        })
    });
    let mut read = dxf::read_records(records.filter(|record| RECORDS.contains(&record.kind)))?;
    let mut comes_back = |handle: Handle, own: &ObjectType| {
        let spelled = read.as_mut().and_then(|read| read.take(handle));
        let read = spelled.or_else(|| given.objects.get(&handle).cloned());
        read.is_some_and(|mut read| {
            take_place(&mut read, own);
            read == *own
        })
    };
    let handles = forms.iter().map(|form| form.handle);
    Ok(handles
        .filter(|handle| {
            let own = writer.document.objects.get(handle);
            own.is_some_and(|own| !comes_back(*handle, own))
        })
        .collect())
}

/// Give those their DWG record, once all else of them is written.
pub(super) fn export(writer: &mut Writer, inexact: &BTreeSet<Handle>) -> Result<(), Error> {
    if inexact.is_empty() {
        return Ok(());
    }
    let mut document = apart(writer.document);
    let mut versions: HashMap<DxfVersion, Vec<Handle>> = HashMap::new();
    for handle in inexact {
        if let Some(object) = writer.document.objects.get(handle) {
            let handle = handle_apart(*handle);
            versions.entry(version(object)).or_default().push(handle);
            document.objects.insert(handle, moved(object, handle));
        }
    }
    let mut raw = HashMap::new();
    for (version, handles) in versions {
        document.version = version;
        raw.extend(dwg::encode(&document, handles)?);
    }
    for form in written(writer) {
        if let Some(record) = raw.get(&handle_apart(form.handle)) {
            let mut value = dwg::record_value(record);
            value["of"] = json!(form.digest);
            let node = (writer.drawing.ifcx.nodes.entry(form.path)).or_default();
            node.attributes.insert(EXACT.to_owned(), value);
        }
    }
    let schema = super::schema(EXACT).map(|schema| (EXACT.to_owned(), schema));
    writer.drawing.ifcx.schemas.extend(schema);
    Ok(())
}

/// Read them back where the form beside them is as it was.
pub(super) fn import(
    drawing: &IfccadDocument,
    document: &mut Document,
    placed: &Placed,
    losses: &mut Losses,
) -> Result<(), Error> {
    let nodes = &drawing.ifcx.nodes;
    if !nodes
        .values()
        .any(|node| node.attributes.contains_key(EXACT))
    {
        return Ok(());
    }
    let names = placed.names;
    let tables = (names.table_styles.iter()).map(|(id, handle)| (id.0, *handle));
    let leaders = (names.multi_leader_styles.iter()).map(|(id, handle)| (id.0, *handle));
    let mut forms = forms(drawing, &tables.collect(), &leaders.collect());
    let value = |form: &Form| nodes.get(&form.path)?.attributes.get(EXACT);
    forms.retain(|form| value(form).is_some_and(|value| value["of"] == form.digest.as_str()));
    let records = forms.iter().filter_map(|form| {
        Some(dwg::Written {
            handle: handle_apart(form.handle),
            owner: Handle::NULL,
            kind: form.kind,
            value: value(form)?,
            is_entity: false,
        })
    });
    let mut read = dwg::read_records(&mut apart(document), records, losses)?;
    let without_base: HashSet<Handle> = (drawing.table_styles.iter())
        .filter(|style| style.settings.base_style.is_none())
        .filter_map(|style| names.table_styles.get(&style.id).copied())
        .collect();
    for form in &forms {
        let handle = handle_apart(form.handle);
        let new = read.iter_mut().find_map(|read| read.take(handle));
        if let (Some(mut new), Some(own)) = (new, document.objects.get_mut(&form.handle)) {
            if std::mem::discriminant(&new) == std::mem::discriminant(own) {
                take_place(&mut new, own);
                // The DWG writer made one up.
                if let (ObjectType::TableStyle(style), true) =
                    (&mut new, without_base.contains(&form.handle))
                {
                    style.modern_style = None;
                }
                *own = new;
            }
        }
    }
    Ok(())
}
