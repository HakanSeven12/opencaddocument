//! Records in DXF's own words, through the DXF writer and reader.
//!
//! Every type of record those two know keeps all of its content this way,
//! without a description of the type here.

use super::*;
use acadrust::entities::{Dimension, Spline};
use acadrust::objects::SortEntitiesTable;
use acadrust::tables::VPort;
use std::io::Cursor;

/// Header variables IFCCAD holds itself, or that describe the file rather
/// than the drawing.
const CONVERTED_VARIABLES: [&str; 18] = [
    "$ACADVER",
    "$ACADMAINTVER",
    "$DWGCODEPAGE",
    "$HANDSEED",
    "$INSUNITS",
    "$LTSCALE",
    "$PDMODE",
    "$PDSIZE",
    "$CLAYER",
    "$ATTMODE",
    "$XCLIPFRAME",
    "$PSTYLEMODE",
    "$UCSNAME",
    "$UCSORG",
    "$UCSXDIR",
    "$UCSYDIR",
    "$TILEMODE",
    "$AUTHOR",
];

pub(super) struct Record {
    pub(super) kind: String,
    pub(super) values: Lines,
}

pub(super) struct Spelling {
    pub(super) header: Lines,
    pub(super) records: HashMap<Handle, Record>,
}

/// `objects` and `entities` of the document, and its header.
pub(super) fn spell_out(
    document: &Document,
    objects: &HashSet<Handle>,
    entities: &HashSet<Handle>,
) -> Result<Spelling, Error> {
    let mut part = document.clone().snapshot_structure();
    let root = part.header.named_objects_dict_handle;
    part.objects
        .retain(|handle, _| *handle == root || objects.contains(handle));
    for object in part.objects.values_mut() {
        if let ObjectType::SortEntitiesTable(table) = object {
            keep_order(table);
        }
    }
    part.summary_info
        .custom_properties
        .retain(|(name, _)| ![HEADER_ID, DATA_VERSION, DRAWING_ID].contains(&name.as_str()));
    for record in part.block_records.iter_mut() {
        record.entity_handles.clear();
    }
    // The link of a dimension to what it measures is only written with it.
    let associated = objects
        .iter()
        .filter_map(|handle| dimension::associated_dimension(document.objects.get(handle)?));
    for handle in entities
        .iter()
        .copied()
        .chain(associated)
        .collect::<HashSet<_>>()
    {
        if let Some(entity) = document.get_entity(handle) {
            part.add_entity(entity.clone())?;
        }
    }
    let text = write(&part)?;
    let sections = sections(&text);
    let records = records(&part, &sections, |handle| {
        objects.contains(handle) || entities.contains(handle)
    });
    let standard = write(&Document::new())?;
    let standard: HashSet<_> = variables(&self::sections(&standard)).into_iter().collect();
    let mut header = Lines::new();
    for variable in variables(&sections) {
        if CONVERTED_VARIABLES.contains(&variable[0].1) || standard.contains(&variable) {
            continue;
        }
        for (code, value) in variable {
            push(&mut header, code, value);
        }
    }
    settings::write(&part.header, &mut header);
    Ok(Spelling { header, records })
}

/// The records of the objects and entities of `document` that are `wanted`.
fn records(
    document: &Document,
    sections: &[(&str, Pairs<'_>)],
    wanted: impl Fn(&Handle) -> bool,
) -> HashMap<Handle, Record> {
    (sections.iter())
        .filter(|(name, _)| ["OBJECTS", "BLOCKS", "ENTITIES"].contains(name))
        .flat_map(|(_, pairs)| split_records(pairs))
        .filter_map(|(kind, pairs)| {
            let (_, handle) = pairs.iter().find(|(code, _)| *code == 5)?;
            let handle = parse_handle(handle).filter(&wanted)?;
            let kind = kind.to_owned();
            let mut values = own_values(&pairs);
            if let Some(entity) = document.get_entity(handle) {
                add_unwritten(&mut values, entity);
            }
            Some((handle, Record { kind, values }))
        })
        .collect()
}

/// Add what the reader knows and the writer leaves out, because AutoCAD
/// refuses it or makes another curve of it.
fn add_unwritten(values: &mut Lines, entity: &EntityType) {
    let slant = |angle: f64| {
        let mut groups = Lines::new();
        let degrees = angle.to_degrees();
        // The one the reader makes the same angle of.
        let near = [degrees, degrees.next_up(), degrees.next_down()];
        let exact = near.into_iter().find(|near| near.to_radians() == angle);
        if angle != 0.0 {
            push(&mut groups, 52, real(exact.unwrap_or(degrees)));
        }
        ("AcDbAlignedDimension", groups)
    };
    let fit = |spline: &Spline| {
        let mut groups = Lines::new();
        push(&mut groups, 74, spline.fit_points.len().to_string());
        for point in &spline.fit_points {
            push_point(&mut groups, 11, [point.x, point.y, point.z]);
        }
        ("AcDbSpline", groups)
    };
    let (subclass, groups) = match entity {
        EntityType::Dimension(dimension) => match &**dimension {
            Dimension::Aligned(aligned) => slant(aligned.ext_line_rotation),
            Dimension::Linear(linear) => slant(linear.ext_line_rotation),
            _ => return,
        },
        EntityType::Spline(spline) => fit(spline),
        EntityType::Helix(helix) => fit(&helix.spline),
        _ => return,
    };
    let unwritten: HashSet<i32> = told(&groups).iter().map(|(code, _)| *code).collect();
    let (mut completed, mut inside) = (Lines::new(), "");
    for (code, value) in told(values) {
        if code == 100 {
            inside = value;
        }
        if inside != subclass || !unwritten.contains(&code) {
            push(&mut completed, code, value);
        }
        if (code, value) == (100, subclass) {
            completed.extend_from_slice(&groups);
        }
    }
    *values = completed;
}

/// Have a draw order table written as it is. The writer would leave out the
/// entities that are not in the same file, here all of them.
fn keep_order(table: &mut SortEntitiesTable) {
    let mut groups = vec![
        (5, handle_text(table.handle)),
        (330, handle_text(table.owner_handle)),
        (100, SortEntitiesTable::SUBCLASS_MARKER.to_owned()),
        (330, handle_text(table.block_owner_handle)),
    ];
    for entry in table.entries() {
        groups.push((331, handle_text(entry.entity_handle)));
        groups.push((5, handle_text(entry.sort_handle)));
    }
    table.raw_dxf_codes = Some(groups);
    table.raw_dxf_version = Some(VERSION);
}

/// The version every record is spelled in.
const VERSION: acadrust::DxfVersion = acadrust::DxfVersion::AC1032;

fn write(document: &Document) -> Result<String, Error> {
    let bytes = acadrust::DxfWriter::new(document)
        .with_version(VERSION)
        .write_to_vec()?;
    Ok(String::from_utf8(bytes)?)
}

type Pairs<'a> = Vec<(i32, &'a str)>;

/// Each section's name and groups.
fn sections(text: &str) -> Vec<(&str, Pairs<'_>)> {
    let mut lines = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line));
    let mut sections = Vec::new();
    let mut current: Option<(&str, Pairs)> = None;
    while let (Some(code), Some(value)) = (lines.next(), lines.next()) {
        let Ok(code) = code.trim().parse::<i32>() else {
            continue;
        };
        let value = match XRecordValueType::from_code(code) {
            XRecordValueType::String => value,
            _ => value.trim(),
        };
        match (code, value, &mut current) {
            (0, "SECTION", _) => current = Some(("", Pairs::new())),
            (0, "ENDSEC", _) => sections.extend(current.take()),
            (2, name, Some((section, _))) if section.is_empty() => *section = name,
            (_, _, Some((_, pairs))) => pairs.push((code, value)),
            _ => {}
        }
    }
    sections
}

/// The header section's variables, each with its values.
fn variables<'a>(sections: &[(&'a str, Pairs<'a>)]) -> Vec<Pairs<'a>> {
    let mut variables: Vec<Pairs> = Vec::new();
    for (_, pairs) in sections.iter().filter(|(name, _)| *name == "HEADER") {
        for pair in pairs {
            match (pair.0, variables.last_mut()) {
                (9, _) => variables.push(vec![*pair]),
                (_, Some(variable)) => variable.push(*pair),
                _ => {}
            }
        }
    }
    variables
}

/// The records that are part of the entity before them.
const PARTS: [&str; 3] = ["VERTEX", "ATTRIB", "SEQEND"];

/// A section's records; what makes up one compound entity stays together.
fn split_records<'a>(pairs: &[(i32, &'a str)]) -> Vec<(&'a str, Pairs<'a>)> {
    let mut records: Vec<(&str, Pairs)> = Vec::new();
    for (code, value) in pairs {
        match (code, *value, records.last_mut()) {
            (0, part, Some((_, record))) if PARTS.contains(&part) => record.push((0, value)),
            (0, _, _) => records.push((value, Pairs::new())),
            (_, _, Some((_, record))) => record.push((*code, value)),
            _ => {}
        }
    }
    records
}

/// What a record says beyond its handle, owner, extension dictionary and
/// application data, which its node says already.
fn own_values(pairs: &[(i32, &str)]) -> Lines {
    let own = pairs
        .iter()
        .position(|(code, _)| *code == 0)
        .unwrap_or(pairs.len());
    let data = pairs[..own]
        .iter()
        .position(|(code, _)| *code == 1001)
        .filter(|start| pairs[*start..own].iter().all(|(code, _)| *code >= 1000))
        .unwrap_or(own);
    let mut lines = Lines::new();
    let (mut handle, mut owner, mut group) = (false, false, None);
    for (code, value) in &pairs[..data] {
        match (*code, group) {
            (102, None) if value.starts_with('{') => group = Some(*value),
            (102, Some(name)) => {
                group = None;
                if name == "{ACAD_XDICTIONARY" {
                    continue;
                }
            }
            (5, None) if !handle => {
                handle = true;
                continue;
            }
            (330, None) if !owner => {
                owner = true;
                continue;
            }
            _ => {}
        }
        if group == Some("{ACAD_XDICTIONARY") {
            continue;
        }
        push(&mut lines, *code, *value);
    }
    // The parts of a compound entity get new handles where they are read.
    let (mut handle, mut owner) = (false, false);
    for (code, value) in &pairs[own..] {
        match code {
            0 => (handle, owner) = (false, false),
            5 if !std::mem::replace(&mut handle, true) => continue,
            330 if !std::mem::replace(&mut owner, true) => continue,
            _ => {}
        }
        push(&mut lines, *code, *value);
    }
    lines
}

/// The document's tables, styles and viewports in DXF.
fn write_tables(document: &mut Document) -> Result<String, Error> {
    let mut part = document.snapshot_structure();
    let root = part.header.named_objects_dict_handle;
    // The writer leaves out a reference to an object that is not there.
    let shown: HashSet<Handle> = (document.entities())
        .filter_map(|entity| match entity {
            EntityType::Viewport(viewport) => Some([
                viewport.visual_style_handle,
                viewport.background_handle,
                viewport.shade_plot_handle,
                viewport.sun_handle,
            ]),
            _ => None,
        })
        .flatten()
        .collect();
    part.objects.retain(|handle, object| {
        *handle == root
            || shown.contains(handle)
            || matches!(
                object,
                ObjectType::TableStyle(_) | ObjectType::MultiLeaderStyle(_) | ObjectType::Layout(_)
            )
    });
    for record in part.block_records.iter_mut() {
        record.entity_handles.clear();
    }
    for entity in document.entities() {
        if matches!(entity, EntityType::Viewport(_)) {
            part.add_entity(entity.clone())?;
        }
    }
    // A reader finds the text style by its name when the handle is not there.
    let texts = part.text_styles.clone();
    for style in part.dim_styles.iter_mut() {
        if let (true, Some(text)) = (style.dimtxsty_handle.is_null(), texts.get(&style.dimtxsty)) {
            style.dimtxsty_handle = text.handle;
        }
    }
    write(&part)
}

/// Whether a record of this section can say more than IFCCAD does.
fn is_amended(section: &str, record: &[(i32, &str)]) -> bool {
    match section {
        "TABLES" | "OBJECTS" => true,
        "BLOCKS" | "ENTITIES" => matches!(record.first(), Some((0, "VIEWPORT"))),
        _ => false,
    }
}

/// The windows of the model that are no window of the drawing in use, whole.
pub(super) fn windows(
    document: &Document,
    handles: &HashSet<Handle>,
) -> Result<Vec<(Handle, Lines)>, Error> {
    if handles.is_empty() {
        return Ok(Vec::new());
    }
    let mut part = document.clone().snapshot_structure();
    part.objects.clear();
    let text = write(&part)?;
    Ok(table_records(&sections(&text))
        .filter(|(handle, record)| record[0].1 == WINDOW && handles.contains(handle))
        .map(|(handle, record)| (handle, lines(own_pairs(record))))
        .collect())
}

/// One record of a table, one style or one viewport: the pairs between two
/// groups 0.
fn table_records<'a, 'b>(
    sections: &'b [(&'a str, Pairs<'a>)],
) -> impl Iterator<Item = (Handle, &'b [(i32, &'a str)])> {
    (sections.iter())
        .flat_map(|(name, pairs)| {
            let records = pairs.chunk_by(|_, (code, _)| *code != 0);
            records.filter(|record| is_amended(name, record))
        })
        .filter_map(|record| Some((parse_handle(record[handle_at(record)?].1)?, record)))
}

fn handle_at(record: &[(i32, &str)]) -> Option<usize> {
    let code = match record.first()? {
        (0, "DIMSTYLE") => 105,
        _ => 5,
    };
    record.iter().position(|(at, _)| *at == code)
}

/// Which groups say what the record itself is: neither its name, handle and
/// owner nor what is attached to it.
fn own_groups(record: &[(i32, &str)]) -> Vec<bool> {
    let handle = handle_at(record);
    let owner = record.iter().position(|(code, _)| *code == 330);
    let mut attached = false;
    (record.iter().enumerate())
        .map(|(index, (code, value))| {
            let edge = *code == 102;
            attached = (attached || edge && value.starts_with('{')) && !(edge && *value == "}");
            let named = index == 0 || Some(index) == handle || Some(index) == owner;
            !(named || attached || edge || *code >= 1000)
        })
        .collect()
}

fn own_pairs<'a>(record: &[(i32, &'a str)]) -> Pairs<'a> {
    masked(record, &own_groups(record))
}

fn masked<'a>(record: &[(i32, &'a str)], own: &[bool]) -> Pairs<'a> {
    (record.iter().zip(own))
        .filter_map(|(pair, own)| own.then_some(*pair))
        .collect()
}

/// Whether two values of a group say the same, up to the last digits a
/// conversion of units can change.
fn same(code: i32, a: &str, b: &str) -> bool {
    let number = |text: &str| text.trim().parse::<f64>().ok();
    a == b
        || XRecordValueType::from_code(code) == XRecordValueType::Double
            && matches!((number(a), number(b)), (Some(a), Some(b))
                if (a - b).abs() <= 1e-12 * a.abs().max(b.abs()))
}

/// Marks an object inside another, such as the columns of a text, the way 100
/// marks a subclass.
const EMBEDDED: i32 = 101;

/// A window of the model, or one of a layout of windows saved by name.
pub(super) const WINDOW: &str = "VPORT";

/// A group by the subclass it stands in and its code.
type Key<'a> = (&'a str, i32);

fn keyed<'a>(pairs: &[(i32, &'a str)]) -> BTreeMap<Key<'a>, Vec<&'a str>> {
    let mut groups: BTreeMap<Key, Vec<&str>> = BTreeMap::new();
    let mut subclass = "";
    for (code, value) in pairs {
        match *code {
            100 | EMBEDDED => subclass = value,
            _ => groups.entry((subclass, *code)).or_default().push(value),
        }
    }
    groups
}

fn alike(code: i32, a: Option<&Vec<&str>>, b: Option<&Vec<&str>>) -> bool {
    let (a, b) = (
        a.map_or(&[][..], Vec::as_slice),
        b.map_or(&[][..], Vec::as_slice),
    );
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(code, a, b))
}

/// What a record says that its IFCCAD form does not. Every group stands
/// under the subclass marker it belongs to.
pub(super) struct Residue<'a> {
    /// The groups as the CAD record has them.
    pub(super) values: Pairs<'a>,
    /// The same groups of the record IFCCAD gives.
    pub(super) instead_of: Pairs<'a>,
}

impl<'a> Residue<'a> {
    pub(super) fn is_empty(&self) -> bool {
        self.values.is_empty() && self.instead_of.is_empty()
    }

    fn between(cad: Pairs<'a>, given: Pairs<'a>) -> Option<Self> {
        let (a, b) = (keyed(&cad), keyed(&given));
        let differing: BTreeSet<Key> = (a.keys().chain(b.keys()))
            .filter(|key| !alike(key.1, a.get(key), b.get(key)))
            .copied()
            .collect();
        if differing.is_empty() {
            return None;
        }
        let count = |groups: &BTreeMap<Key, Vec<&str>>, key| groups.get(key).map_or(0, Vec::len);
        // Repeated groups mean something by their order among the others.
        let whole: BTreeSet<&str> = (differing.iter())
            .filter(|key| count(&a, key).max(count(&b, key)) > 1)
            .map(|(subclass, _)| *subclass)
            .collect();
        let part = |pairs: Pairs<'a>| {
            let (mut kept, mut marker, mut marked) = (Pairs::new(), (100, ""), "");
            for (code, value) in pairs {
                let subclass = marker.1;
                if matches!(code, 100 | EMBEDDED) {
                    marker = (code, value);
                } else if whole.contains(subclass) || differing.contains(&(subclass, code)) {
                    if marked != subclass {
                        kept.push(marker);
                        marked = subclass;
                    }
                    kept.push((code, value));
                }
            }
            kept
        };
        Some(Self {
            values: part(cad),
            instead_of: part(given),
        })
    }

    /// `record` with these values. A group that IFCCAD has been given another
    /// value for since keeps that one.
    fn amend(&self, record: &[(i32, &'a str)], own: &[bool]) -> Option<Amended<'a>> {
        let (values, instead_of) = (keyed(&self.values), keyed(&self.instead_of));
        let current = keyed(&masked(record, own));
        let keys: BTreeSet<Key> = values.keys().chain(instead_of.keys()).copied().collect();
        let repeated = |key: &Key| {
            [&values, &instead_of]
                .iter()
                .any(|groups| groups.get(key).is_some_and(|v| v.len() > 1))
        };
        let untouched = |key: &Key| alike(key.1, current.get(key), instead_of.get(key));
        let refused: BTreeSet<&str> = (keys.iter())
            .filter(|key| keys.iter().any(|other| other.0 == key.0 && repeated(other)))
            .filter(|key| !untouched(key))
            .map(|(subclass, _)| *subclass)
            .collect();
        let taken: BTreeSet<Key> = (keys.into_iter())
            .filter(|key| !refused.contains(key.0) && untouched(key))
            .collect();
        let is_edited = (values.keys().chain(instead_of.keys()))
            .any(|key| !taken.contains(key) && !alike(key.1, current.get(key), values.get(key)));
        if taken.is_empty() {
            return is_edited.then(|| Amended {
                record: record.to_vec(),
                is_edited,
            });
        }
        let end = own.iter().rposition(|own| *own)? + 1;
        let mut amended = Pairs::new();
        let mut placed = BTreeSet::new();
        let mut subclass = "";
        let mut place = |subclass: &'a str, amended: &mut Pairs<'a>| {
            if !placed.insert(subclass) {
                return;
            }
            let mut inside = "";
            for (code, value) in &self.values {
                match *code {
                    100 | EMBEDDED => inside = value,
                    _ if inside == subclass && taken.contains(&(inside, *code)) => {
                        amended.push((*code, value));
                    }
                    _ => {}
                }
            }
        };
        for (index, (code, value)) in record.iter().enumerate() {
            let marks = own[index] && matches!(*code, 100 | EMBEDDED);
            if index == end || marks {
                place(subclass, &mut amended);
            }
            if marks {
                subclass = value;
            } else if own[index] && taken.contains(&(subclass, *code)) {
                continue;
            }
            amended.push((*code, value));
        }
        place(subclass, &mut amended);
        for marker in (self.values.iter()).filter(|(code, _)| matches!(*code, 100 | EMBEDDED)) {
            if taken.iter().any(|(subclass, _)| *subclass == marker.1)
                && !(record.iter().zip(own)).any(|(pair, own)| *own && pair == marker)
            {
                amended.push(*marker);
                place(marker.1, &mut amended);
            }
        }
        Some(Amended {
            record: amended,
            is_edited,
        })
    }

    /// Take off what this says of the settings a dimension has of its own.
    pub(super) fn split_settings(&mut self) -> Self {
        let split = |pairs: &mut Pairs<'a>| {
            let at = pairs.iter().position(|(code, _)| *code == 1001);
            pairs.split_off(at.unwrap_or(pairs.len()))
        };
        Self {
            values: split(&mut self.values),
            instead_of: split(&mut self.instead_of),
        }
    }
}

struct Amended<'a> {
    record: Pairs<'a>,
    /// Whether a value was given up for one that IFCCAD has been given since.
    is_edited: bool,
}

/// Which groups of an entity say what it is. What every entity has and the
/// block that draws a dimension or a table are IFCCAD's own.
fn entity_groups(record: &[(i32, &str)]) -> Vec<bool> {
    let (mut attached, mut subclass) = (false, "");
    (record.iter())
        .map(|(code, value)| {
            let edge = *code == 102;
            attached = (attached || edge && value.starts_with('{')) && !(edge && *value == "}");
            if matches!(*code, 100 | EMBEDDED) && !attached {
                subclass = value;
                return true;
            }
            let common = ["", "AcDbEntity"].contains(&subclass);
            let block = matches!(
                (subclass, *code),
                ("AcDbDimension" | "AcDbBlockReference", 2) | ("AcDbTable", 343)
            );
            !(common || block || attached || edge || *code >= 1000)
        })
        .collect()
}

/// An entity and its parts, such as an insert and its attributes. Each part
/// begins with the group 0 that names it.
fn parts<'a, 'b>(record: &'b [(i32, &'a str)]) -> Vec<&'b [(i32, &'a str)]> {
    let first = record.first().is_none_or(|(code, _)| *code == 0);
    let mut parts: Vec<_> = record.chunk_by(|_, (code, _)| *code != 0).collect();
    if first {
        parts.insert(0, &[]);
    }
    parts
}

fn part_kinds<'a>(parts: &[&[(i32, &'a str)]]) -> Vec<Option<&'a str>> {
    let name = |part: &&[(i32, &'a str)]| Some(part.first().filter(|(code, _)| *code == 0)?.1);
    parts.iter().map(name).collect()
}

fn lines(pairs: impl IntoIterator<Item = (i32, impl Into<String>)>) -> Lines {
    let mut lines = Lines::new();
    for (code, value) in pairs {
        push(&mut lines, code, value);
    }
    lines
}

/// What the entities of `document` say that their IFCCAD form does not.
/// `given` names each one's entity in the drawing by IFCCAD alone. One that
/// has other parts there is told in full, begun by the name of its kind.
pub(super) fn entity_residues(
    document: &Document,
    given: &mut Document,
    handles: &HashMap<Handle, Handle>,
) -> Result<HashMap<Handle, (Lines, Lines)>, Error> {
    let cad = entity_records(&mut document.clone(), handles.keys().copied())?;
    let given = entity_records(given, handles.values().copied())?;
    let mut residues = HashMap::new();
    for (handle, read) in handles {
        let (Some(cad), Some(given)) = (cad.get(handle), given.get(read)) else {
            continue;
        };
        let (own, read) = (told(&cad.values), told(&given.values));
        let (own_parts, read_parts) = (parts(&own), parts(&read));
        if cad.kind != given.kind || part_kinds(&own_parts) != part_kinds(&read_parts) {
            let whole = |kind: &str, pairs: &Pairs| {
                lines(std::iter::once((0, kind)).chain(pairs.iter().copied()))
            };
            residues.insert(*handle, (whole(&cad.kind, &own), whole(&given.kind, &read)));
            continue;
        }
        let (mut values, mut instead_of, mut differs) = (Pairs::new(), Pairs::new(), false);
        for (own, read) in own_parts.into_iter().zip(read_parts) {
            let name = own.first().filter(|(code, _)| *code == 0);
            values.extend(name);
            instead_of.extend(name);
            let own = masked(own, &entity_groups(own));
            let read = masked(read, &entity_groups(read));
            if let Some(residue) = Residue::between(own, read) {
                values.extend(residue.values);
                instead_of.extend(residue.instead_of);
                differs = true;
            }
        }
        if differs {
            residues.insert(*handle, (lines(values), lines(instead_of)));
        }
    }
    Ok(residues)
}

/// Lines as the groups they are.
fn told(lines: &Lines) -> Pairs<'_> {
    (lines.as_chunks().0.iter())
        .filter_map(|[code, value]| Some((code.parse().ok()?, value.as_str())))
        .collect()
}

fn entity_records(
    document: &mut Document,
    handles: impl Iterator<Item = Handle>,
) -> Result<HashMap<Handle, Record>, Error> {
    let mut part = document.snapshot_structure();
    let root = part.header.named_objects_dict_handle;
    part.objects.retain(|handle, _| *handle == root);
    for record in part.block_records.iter_mut() {
        record.entity_handles.clear();
    }
    let handles: HashSet<Handle> = handles.collect();
    for handle in &handles {
        if let Some(entity) = document.get_entity(*handle) {
            part.add_entity(entity.clone())?;
        }
    }
    let text = write(&part)?;
    Ok(records(&part, &sections(&text), |handle| {
        handles.contains(handle)
    }))
}

/// Give the entities back what IFCCAD does not say of them. Returns the kinds
/// of those edited since where that no longer fits.
pub(super) fn amend_entities(
    document: &mut Document,
    residues: &HashMap<Handle, Residue>,
) -> Result<Vec<String>, Error> {
    if residues.is_empty() {
        return Ok(Vec::new());
    }
    let current = entity_records(document, residues.keys().copied())?;
    let mut edited = Vec::new();
    let mut amended = Vec::new();
    for (handle, residue) in residues {
        let Some(record) = current.get(handle) else {
            continue;
        };
        let (kind, own, is_edited) = amend_entity(record, residue);
        if is_edited {
            edited.push(record.kind.clone());
        }
        amended.push(Written {
            handle: *handle,
            owner: Handle::NULL,
            kind,
            values: own,
            is_entity: true,
        });
    }
    let Some(mut read) = read_records(amended.into_iter())? else {
        return Ok(edited);
    };
    for handle in residues.keys() {
        let Some(new) = read.take_entity(*handle) else {
            continue;
        };
        let added = match &new {
            EntityType::Insert(insert) => insert.attributes.len(),
            _ => 0,
        };
        let added: Vec<Handle> = (0..added).map(|_| document.allocate_handle()).collect();
        if let Some(own) = document.get_entity_mut(*handle) {
            take_place(new, own, &added);
        }
    }
    Ok(edited)
}

fn amend_entity<'a>(record: &'a Record, residue: &Residue<'a>) -> (&'a str, Pairs<'a>, bool) {
    let current = told(&record.values);
    if let (Some((0, kind)), Some((0, given))) =
        (residue.values.first(), residue.instead_of.first())
    {
        if !PARTS.contains(kind) {
            let own = |pairs: &[(i32, &'a str)]| masked(pairs, &entity_groups(pairs));
            let (now, then) = (own(&current), own(&residue.instead_of[1..]));
            let untouched = *given == record.kind
                && now.len() == then.len()
                && (now.iter().zip(&then)).all(|(a, b)| a.0 == b.0 && same(a.0, a.1, b.1));
            return match untouched {
                true => (kind, residue.values[1..].to_vec(), false),
                false => (&record.kind, current, true),
            };
        }
    }
    let (values, instead_of) = (parts(&residue.values), parts(&residue.instead_of));
    let current_parts = parts(&current);
    if part_kinds(&values) != part_kinds(&current_parts) || values.len() != instead_of.len() {
        return (&record.kind, current, true);
    }
    let (mut amended, mut is_edited) = (Pairs::new(), false);
    for (part, (values, instead_of)) in current_parts
        .into_iter()
        .zip(values.into_iter().zip(instead_of))
    {
        let residue = Residue {
            values: values.to_vec(),
            instead_of: instead_of.to_vec(),
        };
        match residue.amend(part, &entity_groups(part)) {
            Some(new) => {
                amended.extend(new.record);
                is_edited |= new.is_edited;
            }
            None => amended.extend(part),
        }
    }
    (&record.kind, amended, is_edited)
}

/// Have an entity stand where `own` stands, with what is attached to that.
fn take_place(mut new: EntityType, own: &mut EntityType, added: &[Handle]) {
    *new.common_mut() = own.common().clone();
    match (&mut new, &*own) {
        (EntityType::Dimension(new), EntityType::Dimension(own)) => {
            let (new, own) = (new.base_mut(), own.base());
            new.block_name.clone_from(&own.block_name);
            // DXF has no group for it.
            new.dwg_flags_byte = own.dwg_flags_byte;
        }
        (EntityType::Table(new), EntityType::Table(own)) => {
            new.block_name.clone_from(&own.block_name);
            new.block_record_handle = own.block_record_handle;
        }
        (EntityType::Insert(new), EntityType::Insert(own)) => {
            for ((index, attribute), added) in new.attributes.iter_mut().enumerate().zip(added) {
                let known = own.attributes.get(index);
                match known.filter(|known| known.tag == attribute.tag) {
                    Some(known) => attribute.common = known.common.clone(),
                    None => {
                        attribute.common.handle = *added;
                        attribute.common.owner_handle = own.common.handle;
                    }
                }
            }
        }
        (EntityType::Polyline3D(new), EntityType::Polyline3D(own)) => {
            for (index, vertex) in new.vertices.iter_mut().enumerate() {
                let known = own.vertices.get(index);
                vertex.handle = known.map_or(Handle::NULL, |known| known.handle);
            }
            new.seqend_handle = own.seqend_handle;
        }
        _ => {}
    }
    *own = new;
}

/// What the tables and styles of `document` say that those of `given`, the
/// same drawing by IFCCAD alone, do not.
pub(super) fn residues(
    document: &Document,
    given: &mut Document,
) -> Result<BTreeMap<Handle, (Lines, Lines)>, Error> {
    let (cad, given) = (write_tables(&mut document.clone())?, write_tables(given)?);
    let (cad, given) = (sections(&cad), sections(&given));
    let given: HashMap<Handle, _> = table_records(&given).collect();
    Ok(table_records(&cad)
        .filter_map(|(handle, record)| {
            let given = given.get(&handle)?;
            let residue = Residue::between(own_pairs(record), own_pairs(given))?;
            Some((handle, (lines(residue.values), lines(residue.instead_of))))
        })
        .collect())
}

/// Give the tables and styles back what IFCCAD does not say of them.
pub(super) fn amend(
    document: &mut Document,
    residues: &HashMap<Handle, Residue>,
) -> Result<(), Error> {
    if residues.is_empty() {
        return Ok(());
    }
    let text = write_tables(document)?;
    let sections = sections(&text);
    let mut amended = HashSet::new();
    let mut text = String::new();
    for (name, pairs) in &sections {
        section(&mut text, name, |text| {
            for record in pairs.chunk_by(|_, (code, _)| *code != 0) {
                let handle = handle_at(record).and_then(|at| parse_handle(record[at].1));
                let new = handle.filter(|_| is_amended(name, record));
                let new = new.and_then(|handle| {
                    let new = residues.get(&handle)?.amend(record, &own_groups(record))?;
                    amended.insert(handle);
                    Some(new.record)
                });
                for (code, value) in new.as_deref().unwrap_or(record) {
                    group(text, *code, value);
                }
            }
        });
    }
    group(&mut text, 0, "EOF");
    let mut read = read(text)?;
    // DXF does not give the colour of a fill that is off.
    for style in read
        .dim_styles
        .iter_mut()
        .filter(|style| style.dimtfill == 0)
    {
        if let Some(own) = document.dim_styles.get(&style.name) {
            style.dimtfillclr = own.dimtfillclr;
        }
    }
    // Styles of shape files all have no name, so each entry is found by its
    // handle. DXF says that an entry came with a reference, and not with
    // which. It has no group for the factors of a dimension style, and one
    // for the old fit only up to R14.
    macro_rules! take {
        ($($table:ident keeps $($field:ident),+;)*) => { $(
            let entries = read.$table.iter().filter(|entry| amended.contains(&entry.handle));
            let mut entries: HashMap<Handle, _> =
                entries.map(|entry| (entry.handle, entry.clone())).collect();
            for own in document.$table.iter_mut() {
                if let Some(mut entry) = entries.remove(&own.handle) {
                    $( entry.$field = own.$field; )+
                    *own = entry;
                }
            }
        )* };
    }
    take! {
        layers keeps material, xref_block_record_handle;
        line_types keeps xref_block_record_handle;
        text_styles keeps xref_block_record_handle;
        dim_styles keeps xref_handle, dimmzf, dimaltmzf, dimfit;
        ucss keeps xref_handle;
        views keeps xref_handle;
        app_ids keeps xref_block_record_handle;
    }
    // Windows share one name, so each is found by its handle.
    for window in document.vports.iter_mut() {
        let new = read.vports.iter().find(|new| new.handle == window.handle);
        if let Some(new) = new.filter(|new| amended.contains(&new.handle)) {
            *window = new.clone();
        }
    }
    for handle in &amended {
        if let (Some(EntityType::Viewport(new)), Some(EntityType::Viewport(own))) =
            (read.get_entity(*handle), document.get_entity_mut(*handle))
        {
            let common = std::mem::take(&mut own.common);
            *own = new.clone();
            own.common = EntityCommon {
                layer: std::mem::take(&mut own.common.layer),
                color: own.common.color,
                line_weight: own.common.line_weight,
                linetype: std::mem::take(&mut own.common.linetype),
                ..common
            };
        }
    }
    for block in read.block_records.iter_mut() {
        let Some(own) = document.block_records.get_mut(&block.name) else {
            continue;
        };
        if amended.contains(&own.handle) {
            let mut block = block.clone();
            block.block_entity_handle = own.block_entity_handle;
            block.block_end_handle = own.block_end_handle;
            block.base_point = own.base_point;
            block.layout = own.layout;
            block.entity_handles = std::mem::take(&mut own.entity_handles);
            block.insert_handles = std::mem::take(&mut own.insert_handles);
            *own = block;
        }
    }
    for handle in amended {
        if let Some(mut object) = read.objects.remove(&handle) {
            // Some objects are named by their dictionary alone.
            // The reader keeps the groups it read beside the fields it filled.
            match (&mut object, document.objects.get(&handle)) {
                (ObjectType::MultiLeaderStyle(new), Some(ObjectType::MultiLeaderStyle(own))) => {
                    new.name = own.name.clone();
                }
                (ObjectType::TableStyle(new), Some(ObjectType::TableStyle(own))) => {
                    new.name = own.name.clone();
                    new.raw_dxf_codes = None;
                }
                (ObjectType::Layout(new), _) => new.raw_plot_settings_codes = None,
                _ => {}
            }
            document.objects.insert(handle, object);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- reading

/// A record as its node describes it.
pub(super) struct Written<'a> {
    pub(super) handle: Handle,
    pub(super) owner: Handle,
    pub(super) kind: &'a str,
    pub(super) values: Pairs<'a>,
    pub(super) is_entity: bool,
}

/// Records read back, until they take their place in a document.
pub(super) struct Spelled {
    document: Document,
    /// Those not taken yet. The rest of `document` only came with them.
    left: HashSet<Handle>,
    taken: HashSet<Handle>,
}

impl Spelled {
    pub(super) fn new(document: Document, handles: HashSet<Handle>) -> Self {
        Self {
            document,
            left: handles,
            taken: HashSet::new(),
        }
    }

    pub(super) fn take(&mut self, handle: Handle) -> Option<ObjectType> {
        if !self.left.remove(&handle) {
            return None;
        }
        self.taken.insert(handle);
        self.document.objects.remove(&handle)
    }

    pub(super) fn take_window(&mut self, handle: Handle) -> Option<VPort> {
        if !self.left.remove(&handle) {
            return None;
        }
        let mut windows = self.document.vports.iter();
        windows.find(|window| window.handle == handle).cloned()
    }

    pub(super) fn take_entity(&mut self, handle: Handle) -> Option<EntityType> {
        if !self.left.remove(&handle) {
            return None;
        }
        // Removing it here would take what it owns along.
        self.document.get_entity(handle).cloned()
    }
}

pub(super) fn read_records<'a>(
    records: impl Iterator<Item = Written<'a>>,
) -> Result<Option<Spelled>, Error> {
    let (windows, records): (Vec<_>, Vec<_>) = records.partition(|record| record.kind == WINDOW);
    let (entities, objects): (Vec<_>, Vec<_>) =
        (records.into_iter()).partition(|record| record.is_entity);
    if windows.is_empty() && entities.is_empty() && objects.is_empty() {
        return Ok(None);
    }
    let mut text = String::new();
    section(&mut text, "HEADER", |text| {
        group(text, 9, "$ACADVER");
        group(text, 1, "AC1032");
    });
    section(&mut text, "TABLES", |text| {
        group(text, 0, "TABLE");
        group(text, 2, WINDOW);
        group(text, 70, &windows.len().to_string());
        for record in &windows {
            record.write(text);
        }
        group(text, 0, "ENDTAB");
    });
    section(&mut text, "ENTITIES", |text| {
        for record in &entities {
            record.write(text);
        }
    });
    section(&mut text, "OBJECTS", |text| {
        for record in &objects {
            record.write(text);
        }
    });
    group(&mut text, 0, "EOF");
    let handles = entities
        .iter()
        .chain(&objects)
        .chain(&windows)
        .map(|record| record.handle)
        .collect();
    Ok(Some(Spelled::new(read(text)?, handles)))
}

impl Written<'_> {
    fn write(&self, text: &mut String) {
        group(text, 0, self.kind);
        group(text, 5, &handle_text(self.handle));
        let own = self
            .values
            .iter()
            .position(|(code, _)| *code == 100)
            .unwrap_or(0);
        for (code, value) in &self.values[..own] {
            group(text, *code, value);
        }
        if !self.is_entity {
            group(text, 330, &handle_text(self.owner));
        }
        for (code, value) in &self.values[own..] {
            group(text, *code, value);
        }
    }
}

fn group(text: &mut String, code: i32, value: &str) {
    use std::fmt::Write as _;
    write!(text, "{code:>3}\n{value}\n").expect("writing to a string");
}

fn section(text: &mut String, name: &str, content: impl FnOnce(&mut String)) {
    group(text, 0, "SECTION");
    group(text, 2, name);
    content(text);
    group(text, 0, "ENDSEC");
}

fn read(text: String) -> Result<Document, Error> {
    Ok(crate::DxfReader::from_reader(Cursor::new(text.into_bytes()))?.read()?)
}

/// Take over the header variables in `header`. The references a new document
/// makes to its own records stay.
pub(super) fn read_header(document: &mut Document, header: &[(i32, &str)]) -> Result<(), Error> {
    let mut text = String::new();
    section(&mut text, "HEADER", |text| {
        group(text, 9, "$ACADVER");
        group(text, 1, "AC1032");
        for (code, value) in header {
            group(text, *code, value);
        }
    });
    group(&mut text, 0, "EOF");
    let read = read(text)?;
    let own = std::mem::replace(&mut document.header, read.header.clone());
    settings::read(header, &mut document.header);
    let header = &mut document.header;
    macro_rules! keep {
        ($($field:ident),* $(,)?) => { $(header.$field = own.$field;)* };
    }
    keep!(
        handle_seed,
        model_space_ucs_handle,
        paper_space_ucs_handle,
        current_layer_handle,
        current_text_style_handle,
        current_linetype_handle,
        current_dimstyle_handle,
        current_multiline_style_handle,
        dim_text_style_handle,
        dim_linetype_handle,
        dim_linetype1_handle,
        dim_linetype2_handle,
        dim_arrow_block_handle,
        dim_arrow_block1_handle,
        dim_arrow_block2_handle,
        dim_leader_arrow_block_handle,
        block_control_handle,
        layer_control_handle,
        style_control_handle,
        linetype_control_handle,
        view_control_handle,
        ucs_control_handle,
        vport_control_handle,
        appid_control_handle,
        dimstyle_control_handle,
        vpent_hdr_control_handle,
        current_vx_handle,
        named_objects_dict_handle,
        acad_group_dict_handle,
        acad_mlinestyle_dict_handle,
        acad_layout_dict_handle,
        acad_plotsettings_dict_handle,
        acad_plotstylename_dict_handle,
        acad_material_dict_handle,
        acad_color_dict_handle,
        acad_visualstyle_dict_handle,
        model_space_block_handle,
        paper_space_block_handle,
        bylayer_linetype_handle,
        byblock_linetype_handle,
        continuous_linetype_handle,
    );
    document.summary_info = read.summary_info.clone();
    Ok(())
}

/// What the reader derived from the records, and the current styles by name.
pub(super) fn finish(document: &mut Document, spelled: Vec<Spelled>) {
    let text = (document.text_styles)
        .get(&document.header.current_text_style_name)
        .map(|style| style.handle);
    let dimension = (document.dim_styles)
        .get(&document.header.current_dimstyle_name)
        .map(|style| style.handle);
    let pattern = (document.line_types)
        .get(&document.header.current_linetype_name)
        .map(|pattern| pattern.handle);
    let named = &document.header;
    let style = |name: &str| document.text_styles.get(name).map(|style| style.handle);
    let line = |name: &str| document.line_types.get(name).map(|line| line.handle);
    // A block for an arrow has an underscore its name in the header lacks.
    let arrow = |name: &str| {
        let own = [name.to_owned(), format!("_{name}")];
        let found = own.iter().find_map(|name| document.block_records.get(name));
        found.filter(|_| !name.is_empty()).map(|block| block.handle)
    };
    let found = [
        style(&named.dim_text_style_name),
        line(&named.dim_linetype_name),
        line(&named.dim_linetype1_name),
        line(&named.dim_linetype2_name),
        arrow(&named.dim_arrow_block),
        arrow(&named.dim_arrow_block1),
        arrow(&named.dim_arrow_block2),
        arrow(&named.dim_leader_arrow_block),
    ];
    let header = &mut document.header;
    let handles = [
        &mut header.dim_text_style_handle,
        &mut header.dim_linetype_handle,
        &mut header.dim_linetype1_handle,
        &mut header.dim_linetype2_handle,
        &mut header.dim_arrow_block_handle,
        &mut header.dim_arrow_block1_handle,
        &mut header.dim_arrow_block2_handle,
        &mut header.dim_leader_arrow_block_handle,
    ];
    for (handle, found) in handles.into_iter().zip(found) {
        *handle = found.unwrap_or(*handle);
    }
    header.current_text_style_handle = text.unwrap_or(header.current_text_style_handle);
    header.current_dimstyle_handle = dimension.unwrap_or(header.current_dimstyle_handle);
    header.current_linetype_handle = pattern.unwrap_or(header.current_linetype_handle);
    for spelled in &spelled {
        carry(document, spelled);
    }
}

fn carry(
    document: &mut Document,
    Spelled {
        document: read,
        taken,
        ..
    }: &Spelled,
) {
    macro_rules! carry {
        ($($field:ident),*) => { $(
            document.$field.extend(
                read.$field.iter()
                    .filter(|(handle, _)| taken.contains(handle))
                    .map(|(handle, value)| (*handle, value.clone())),
            );
        )* };
    }
    carry!(
        block_visibility_params,
        block_representations,
        context_scales,
        fields,
        dgn_ls_definitions,
        dgn_ls_components
    );
    let groups: Vec<(Handle, Vec<Handle>)> = document
        .groups()
        .filter(|group| taken.contains(&group.handle))
        .map(|group| (group.handle, group.entities.clone()))
        .collect();
    for (group, members) in groups {
        for member in members {
            if let Some(entity) = document.get_entity_mut(member) {
                let reactors = &mut entity.common_mut().reactors;
                if !reactors.contains(&group) {
                    reactors.push(group);
                }
            }
        }
    }
}
