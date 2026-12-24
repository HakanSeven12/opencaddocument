//! Values a CAD file keeps although they follow from others: the size of a
//! text as last drawn, the point a centred text begins at, the middle of a
//! dimension text, the drawing commands beside an entity. No program that reads IFCCAD needs them, and no message is
//! due over them, but one that reads the CAD file finds what was there.
//!
//! Each is written only where opening the drawing would give another value,
//! with a digest of what it follows from. After an edit in IFCX that digest
//! no longer fits, and the value is left out instead of coming back stale.
use super::*;
use acadrust::entities::{AttributeEntity, MText};
use acadrust::objects::{MTextContext, ObjectContextKind};
use ifccad::{
    IfccadAttributeAnnotationContext, IfccadDimensionGraphicsKind as Part, IfccadMText, IfccadText,
};
use sha2::{Digest, Sha256};
use std::fmt::{self, Debug, Display, Formatter, Write};

/// What a value belongs to, seen from the entity it is written with.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Own,
    /// A member of the picture it is drawn by.
    Picture(usize),
    /// How it looks at an annotation scale.
    Scale(u64),
    /// A member of its picture at an annotation scale.
    ScalePicture(u64, usize),
}

impl Display for Place {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        match self {
            Self::Own => write!(f, "own"),
            Self::Picture(index) => write!(f, "picture/{index}"),
            Self::Scale(scale) => write!(f, "scale/{scale}"),
            Self::ScalePicture(scale, index) => write!(f, "scale/{scale}/picture/{index}"),
        }
    }
}

impl Place {
    fn parse(text: &str) -> Option<Self> {
        Some(match *text.split('/').collect::<Vec<_>>() {
            ["own"] => Self::Own,
            ["picture", index] => Self::Picture(index.parse().ok()?),
            ["scale", scale] => Self::Scale(scale.parse().ok()?),
            ["scale", scale, "picture", index] => {
                Self::ScalePicture(scale.parse().ok()?, index.parse().ok()?)
            }
            _ => return None,
        })
    }
}

/// The values a file stores that opening would not give, by name.
type Stored = Vec<(&'static str, String)>;

const INSERTION: &str = "insertion";
const ALIGNMENT: &str = "alignment";
const EXTENTS: &str = "extents";
const ANNOTATIVE: &str = "annotative";
const MIDDLE: &str = "middle";
const FLAGS: &str = "flags";
/// The text of a dimension that shows what it measures: empty or `<>`.
const MEASURED: &str = "measured";
/// The one line that stands for an attribute of more lines.
const LINE: &str = "line";
/// How a spline without fit points was drawn.
const KNOTS: &str = "knots";
/// The drawing commands the entity is shown by.
const COMMANDS: &str = "commands";

fn numbers<const N: usize>(values: [f64; N]) -> String {
    values.map(real).join(" ")
}

fn read_numbers<const N: usize>(text: &str) -> Option<[f64; N]> {
    let values: Result<Vec<f64>, _> = text.split(' ').map(str::parse).collect();
    values.ok()?.try_into().ok()
}

fn coordinates(point: Vector3) -> String {
    numbers([point.x, point.y, point.z])
}

fn point_of(text: &str) -> Option<Vector3> {
    let [x, y, z] = read_numbers(text)?;
    Some(Vector3::new(x, y, z))
}

/// The two points of a text, where IFCCAD keeps the one it stands at.
macro_rules! points {
    ($text:expr, $horizontal:ident, $vertical:ident, $alignment:expr) => {{
        let mut stored = Stored::new();
        let (insertion, alignment) = ($text.insertion_point, $alignment);
        let at_the_left = $text.horizontal_alignment == $horizontal::Left
            && $text.vertical_alignment == $vertical::Baseline;
        let between_both = matches!(
            $text.horizontal_alignment,
            $horizontal::Aligned | $horizontal::Fit
        );
        if insertion != alignment {
            if at_the_left {
                stored.push((ALIGNMENT, coordinates(alignment)));
            } else if !between_both {
                stored.push((INSERTION, coordinates(insertion)));
            }
        }
        stored
    }};
}

fn of_mtext(text: &MText) -> Stored {
    let size = [text.extents_width, text.extents_height];
    let mut stored = Stored::new();
    if size != [0.0; 2] {
        stored.push((EXTENTS, numbers(size)));
    }
    if text.is_annotative {
        stored.push((ANNOTATIVE, "1".into()));
    }
    stored
}

macro_rules! of_attribute {
    ($attribute:expr) => {{
        use acadrust::entities::attribute_definition::{
            HorizontalAlignment as H, VerticalAlignment as V,
        };
        let mut stored = points!($attribute, H, V, $attribute.alignment_point);
        stored.extend(
            $attribute
                .embedded_mtext
                .iter()
                .flat_map(|text| of_mtext(text)),
        );
        stored.extend(
            $attribute
                .single_line_value
                .clone()
                .map(|line| (LINE, line)),
        );
        stored
    }};
}

fn of_entity(entity: &EntityType, is_part: bool) -> Stored {
    match entity {
        EntityType::Text(text) => {
            use acadrust::entities::{TextHorizontalAlignment as H, TextVerticalAlignment as V};
            points!(
                text,
                H,
                V,
                text.alignment_point.unwrap_or(text.insertion_point)
            )
        }
        EntityType::MText(text) => {
            let mut stored = of_mtext(text);
            // IFCCAD says itself that a text of the drawing adapts to a scale.
            stored.retain(|(name, _)| is_part || *name != ANNOTATIVE);
            stored
        }
        EntityType::AttributeDefinition(definition) => of_attribute!(definition),
        EntityType::Dimension(dimension) => {
            let base = dimension.base();
            let mut stored = Stored::new();
            if !base.text_user_positioned && base.text_middle_point != Vector3::ZERO {
                stored.push((MIDDLE, coordinates(base.text_middle_point)));
            }
            if base.dwg_flags_byte & !1 != 0 {
                stored.push((FLAGS, base.dwg_flags_byte.to_string()));
            }
            if base.text == "<>" {
                stored.push((MEASURED, base.text.clone()));
            }
            stored
        }
        EntityType::Spline(spline) if spline.fit_points.is_empty() => {
            match [spline.knot_parameterization, spline.dwg_flags1] {
                [0, 1] => Stored::new(),
                drawn => vec![(KNOTS, drawn.map(|value| value.to_string()).join(" "))],
            }
        }
        _ => Stored::new(),
    }
}

fn commands(entity: &EntityType) -> Option<(&'static str, String)> {
    match entity {
        // IFCCAD draws these itself.
        EntityType::Leader(_) | EntityType::MultiLeader(_) | EntityType::Tolerance(_) => None,
        _ => Some((COMMANDS, hex(entity.common().graphic_data.as_deref()?))),
    }
}

fn give_mtext(text: &mut MText, name: &str, value: &str) -> Option<()> {
    match name {
        EXTENTS => [text.extents_width, text.extents_height] = read_numbers(value)?,
        ANNOTATIVE => text.is_annotative = true,
        _ => return None,
    }
    Some(())
}

macro_rules! give_attribute {
    ($attribute:expr, $name:expr, $value:expr) => {
        match $name {
            INSERTION => $attribute.insertion_point = point_of($value)?,
            ALIGNMENT => $attribute.alignment_point = point_of($value)?,
            LINE => $attribute.single_line_value = Some($value.to_owned()),
            _ => give_mtext($attribute.embedded_mtext.as_mut()?, $name, $value)?,
        }
    };
}

fn give_entity(entity: &mut EntityType, name: &str, value: &str) -> Option<()> {
    match (entity, name) {
        (entity, COMMANDS) => entity.common_mut().graphic_data = Some(bytes(value)?),
        (EntityType::Text(text), INSERTION) => text.insertion_point = point_of(value)?,
        (EntityType::Text(text), ALIGNMENT) => text.alignment_point = Some(point_of(value)?),
        (EntityType::MText(text), _) => give_mtext(text, name, value)?,
        (EntityType::AttributeDefinition(definition), _) => {
            give_attribute!(definition, name, value);
        }
        (EntityType::Dimension(dimension), _) => {
            let base = dimension.base_mut();
            match name {
                MIDDLE => base.text_middle_point = point_of(value)?,
                FLAGS => {
                    let flags: u8 = value.parse().ok()?;
                    base.dwg_flags_byte = (flags & !1) | (base.dwg_flags_byte & 1);
                }
                MEASURED => value.clone_into(&mut base.text),
                _ => return None,
            }
        }
        (EntityType::Spline(spline), KNOTS) => {
            let (parameterization, flags) = value.split_once(' ')?;
            spline.knot_parameterization = parameterization.parse().ok()?;
            spline.dwg_flags1 = flags.parse().ok()?;
        }
        _ => return None,
    }
    Some(())
}

/// The size of the text in what an entity is at an annotation scale.
fn context_text(kind: &mut ObjectContextKind) -> Option<&mut MTextContext> {
    match kind {
        ObjectContextKind::MText(text) => Some(text),
        ObjectContextKind::MTextAttribute(text) => Some(&mut text.context.as_mut()?.mtext),
        _ => None,
    }
}

/// What an entity is at each annotation scale, by the number of the scale.
fn contexts(document: &Document, common: &EntityCommon, known: &Known) -> Vec<(u64, Handle)> {
    let entry = |owner: Handle, name: &str| match document.objects.get(&owner) {
        Some(ObjectType::Dictionary(dictionary)) => dictionary.get(name),
        _ => None,
    };
    let collection = (common.xdictionary_handle)
        .and_then(|extension| entry(extension, "AcDbContextDataManager"))
        .and_then(|manager| entry(manager, "ACDB_ANNOTATIONSCALES"));
    let Some(ObjectType::Dictionary(collection)) =
        collection.and_then(|collection| document.objects.get(&collection))
    else {
        return Vec::new();
    };
    (collection.entries.iter())
        .filter_map(|(_, handle)| match document.objects.get(handle) {
            Some(ObjectType::ObjectContextData(context)) => {
                Some((*known.scales.get(&context.scale)?, *handle))
            }
            _ => None,
        })
        .collect()
}

/// The name of the block an entity is drawn by.
fn picture<'a>(document: &'a Document, entity: &EntityType) -> Option<&'a str> {
    let name = match entity {
        EntityType::Dimension(dimension) => &dimension.base().block_name,
        EntityType::Table(table) => &table.block_name,
        _ => return None,
    };
    Some(&document.block_records.get(name)?.name)
}

/// What the stored handles of scales and blocks stand for.
struct Known {
    scales: HashMap<Handle, u64>,
    blocks: HashMap<Handle, String>,
}

impl Known {
    fn new(document: &Document, scales: HashMap<Handle, u64>) -> Self {
        let blocks = (document.block_records.iter())
            .map(|record| (record.handle, record.name.clone()))
            .collect();
        Self { scales, blocks }
    }
}

/// The form IFCCAD has of an entity, or of an attribute of a block.
#[derive(Clone, Copy)]
enum Form<'a> {
    Entity(&'a IfccadEntityKind),
    Attribute(&'a ifccad::IfccadAttributeValue),
}

struct Digested(Sha256);

impl Write for Digested {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.0.update(text.as_bytes());
        Ok(())
    }
}

pub(super) fn digest(value: impl Debug) -> Option<String> {
    let mut digest = Digested(Sha256::new());
    write!(digest, "{value:?}").ok()?;
    Some(hex(&digest.0.finalize()[..8]))
}

fn text_source(text: &IfccadText) -> impl Debug + '_ {
    let look = (text.oblique_angle, text.backward, text.upside_down);
    let place = (&text.placement, text.rotation, &text.layout);
    (text.style_id, place, look, &text.content)
}

/// A text keeps its size where it goes.
fn mtext_source(text: &IfccadMText) -> impl Debug + '_ {
    let size = (text.height, text.wrap_width, &text.columns);
    let formats = (&text.character_format, &text.paragraph_format);
    (text.style_id, size, formats, &text.content)
}

fn part_digest(part: Option<&ifccad::IfccadDimensionGraphicsPart>) -> Option<String> {
    match &part?.kind {
        Part::Text(text) => digest(text_source(text)),
        Part::MText(text) => digest(mtext_source(text)),
        _ => None,
    }
}

impl Form<'_> {
    /// A digest of what the values at `place` follow from. None where IFCCAD
    /// has no such place, so that opening the drawing gives what CAD had.
    fn digest(self, place: Place) -> Option<String> {
        let attribute = match self {
            Self::Entity(IfccadEntityKind::AttributeDefinition(definition)) => {
                Some((&definition.text, &definition.m_text, &definition.annotation))
            }
            Self::Attribute(value) => Some((&value.text, &value.m_text, &value.annotation)),
            Self::Entity(_) => None,
        };
        if let Some((text, mtext, annotation)) = attribute {
            let own = (
                text_source(text),
                (mtext.as_ref()).map(|text| mtext_source(&text.text)),
            );
            return match place {
                Place::Own => digest(own),
                Place::Scale(scale) => {
                    let contexts = &annotation.as_ref()?.contexts;
                    let context = contexts.iter().find(|c| c.key.scale_id.0 == scale)?;
                    let context = context.presentation.as_ref()?;
                    let has_size =
                        matches!(context, IfccadAttributeAnnotationContext::MText { .. });
                    has_size.then(|| digest((own, context)))?
                }
                _ => None,
            };
        }
        let Self::Entity(kind) = self else {
            return None;
        };
        match (kind, place) {
            (IfccadEntityKind::Text(text), Place::Own) => digest(text_source(text)),
            (IfccadEntityKind::MText(text), Place::Own) => digest(mtext_source(text)),
            (IfccadEntityKind::MText(text), Place::Scale(scale)) => {
                let contexts = &text.annotation.as_ref()?.contexts;
                let context = contexts.iter().find(|c| c.key.scale_id.0 == scale)?;
                digest((mtext_source(text), context.presentation.as_ref()?))
            }
            (IfccadEntityKind::Dimension(value), Place::Own) => {
                let look = (value.style_id, &value.overrides);
                let text = (&value.text_placement, &value.label);
                digest((&value.placement, &value.definition, text, look))
            }
            (IfccadEntityKind::Dimension(value), Place::Picture(index)) => {
                part_digest(value.graphics.as_ref()?.parts.get(index))
            }
            (IfccadEntityKind::Dimension(value), Place::ScalePicture(scale, index)) => {
                let contexts = &value.annotation.as_ref()?.contexts;
                let context = contexts.iter().find(|c| c.key.scale_id.0 == scale)?;
                let graphics = context.presentation.as_ref()?.graphics.as_ref()?;
                part_digest(graphics.parts.get(index))
            }
            (IfccadEntityKind::Table(value), Place::Picture(index)) => {
                part_digest(value.graphics.as_ref()?.parts.get(index))
            }
            (_, Place::Own) => digest(kind),
            _ => None,
        }
    }
}

/// Every entity and block attribute IFCCAD holds, with the block it is on.
fn forms(drawing: &IfccadDocument) -> impl Iterator<Item = (u64, Option<u64>, Form<'_>)> {
    let papers = drawing.paper_layouts.iter().flat_map(|p| &p.entities);
    let blocks = drawing.blocks.iter().flat_map(|block| &block.entities);
    let entities = drawing.model.entities.iter().chain(papers).chain(blocks);
    (entities.filter_map(IfccadEntity::as_native)).flat_map(|entity| {
        let attributes = match &entity.kind {
            IfccadEntityKind::BlockInstance { attributes, .. } => attributes.as_slice(),
            _ => &[],
        };
        let attributes = (attributes.iter()).map(|attribute| {
            (
                attribute.id,
                Some(entity.id),
                Form::Attribute(&attribute.value),
            )
        });
        std::iter::once((entity.id, None, Form::Entity(&entity.kind))).chain(attributes)
    })
}

/// What a file stores of an entity that follows from the rest of it.
fn stored(
    document: &Document,
    entity: &EntityType,
    attribute: Option<&AttributeEntity>,
    known: &Known,
) -> Vec<(Place, Stored)> {
    let own = match attribute {
        Some(attribute) => of_attribute!(attribute),
        None => {
            let mut own = of_entity(entity, false);
            own.extend(commands(entity));
            own
        }
    };
    let mut all = vec![(Place::Own, own)];
    let picture = picture(document, entity).filter(|_| attribute.is_none());
    if let Some(picture) = picture {
        let members = document.entities_in_block(picture).enumerate();
        all.extend(members.map(|(index, part)| (Place::Picture(index), of_entity(part, true))));
    }
    let common = attribute.map_or(entity.common(), |attribute| &attribute.common);
    for (scale, handle) in contexts(document, common, known) {
        let Some(ObjectType::ObjectContextData(context)) = document.objects.get(&handle) else {
            continue;
        };
        if let ObjectContextKind::Dim(shown) = &context.kind {
            let own = known.blocks.get(&shown.block).map(String::as_str);
            if let Some(own) = own.filter(|own| Some(*own) != picture) {
                let members = document.entities_in_block(own).enumerate();
                all.extend(members.map(|(index, part)| {
                    (Place::ScalePicture(scale, index), of_entity(part, true))
                }));
            }
        } else if let Some(text) = context_text(&mut context.kind.clone()) {
            let size = [text.extents_width, text.extents_height];
            if size != [0.0; 2] {
                all.push((Place::Scale(scale), vec![(EXTENTS, numbers(size))]));
            }
        }
    }
    all
}

/// Write these values beside the entities of the finished drawing.
pub(in super::super) fn export(writer: &mut Writer) {
    let document = writer.document;
    let handles: HashMap<u64, Handle> = (writer.entity_ids.iter())
        .map(|(handle, id)| (*id, *handle))
        .collect();
    let scales = (writer.annotation_scales.iter()).map(|(handle, id)| (*handle, id.0));
    let known = Known::new(document, scales.collect());
    let mut beside = Vec::new();
    for (id, holder, form) in forms(&writer.drawing) {
        let handle = handles.get(&holder.unwrap_or(id));
        let Some(entity) = handle.and_then(|handle| document.get_entity(*handle)) else {
            continue;
        };
        let attribute = match (holder, entity) {
            (Some(_), EntityType::Insert(insert)) => {
                let own = handles.get(&id);
                (insert.attributes.iter()).find(|attribute| Some(&attribute.common.handle) == own)
            }
            _ => None,
        };
        if holder.is_some() && attribute.is_none() {
            continue;
        }
        let mut lines = Lines::new();
        for (place, stored) in stored(document, entity, attribute, &known) {
            if stored.is_empty() {
                continue;
            }
            let Some(digest) = form.digest(place) else {
                continue;
            };
            for (name, value) in stored {
                lines.extend([place.to_string(), name.to_owned(), digest.clone(), value]);
            }
        }
        if !lines.is_empty() {
            beside.push((id, lines));
        }
    }
    if beside.is_empty() {
        return;
    }
    let drawing_id = writer.drawing.drawing_id;
    let ifcx = &mut writer.drawing.ifcx;
    for (id, lines) in beside {
        let node = ifcx.nodes.entry(format!("/cad/d{drawing_id}/e{id}"));
        let attributes = &mut node.or_default().attributes;
        attributes.insert(STORED.to_owned(), json!(lines));
    }
    if let Some(schema) = schema(STORED) {
        ifcx.schemas.insert(STORED.to_owned(), schema);
    }
}

/// Put these values back where what they follow from is as it was.
pub(super) fn import(
    drawing: &IfccadDocument,
    document: &mut Document,
    placed: &Placed,
    losses: &mut Losses,
) {
    let prefix = format!("/cad/d{}/e", drawing.drawing_id);
    let beside: HashMap<u64, &Value> = (drawing.ifcx.nodes.iter())
        .filter_map(|(path, node)| {
            let lines = node.attributes.get(STORED)?;
            Some((path.strip_prefix(&prefix)?.parse().ok()?, lines))
        })
        .collect();
    if beside.is_empty() {
        return;
    }
    let scales = (placed.names.annotation_scales.iter())
        .map(|(id, handle)| (*handle, id.0))
        .collect();
    let known = Known::new(document, scales);
    for (id, holder, form) in forms(drawing) {
        let (Some(lines), Some(own), Some(handle)) = (
            beside.get(&id),
            placed.entities.get(&id),
            placed.entities.get(&holder.unwrap_or(id)),
        ) else {
            continue;
        };
        let attribute = holder.map(|_| *own);
        if give(document, *handle, attribute, form, lines, &known).is_none() {
            losses.note("malformed stored values of an entity");
        }
    }
}

fn give(
    document: &mut Document,
    handle: Handle,
    attribute: Option<Handle>,
    form: Form,
    lines: &Value,
    known: &Known,
) -> Option<()> {
    let lines: Option<Vec<&str>> = lines.as_array()?.iter().map(Value::as_str).collect();
    let lines = lines?;
    let (rows, []) = lines.as_chunks::<4>() else {
        return None;
    };
    for &[place, name, digest, value] in rows {
        let place = Place::parse(place)?;
        if form.digest(place).as_deref() != Some(digest) {
            continue;
        }
        let entity = document.get_entity(handle)?;
        let held = match (attribute, entity) {
            (Some(own), EntityType::Insert(insert)) => {
                let mut attributes = insert.attributes.iter();
                &attributes
                    .find(|attribute| attribute.common.handle == own)?
                    .common
            }
            _ => entity.common(),
        };
        let at_scale = |scale| {
            let mut contexts = contexts(document, held, known).into_iter();
            Some(contexts.find(|(shown, _)| *shown == scale)?.1)
        };
        let part = match place {
            Place::Own => None,
            Place::Picture(index) => {
                let mut members = document.entities_in_block(picture(document, entity)?);
                Some(members.nth(index)?.common().handle)
            }
            Place::Scale(scale) => {
                let context = at_scale(scale)?;
                let Some(ObjectType::ObjectContextData(context)) =
                    document.objects.get_mut(&context)
                else {
                    return None;
                };
                let text = context_text(&mut context.kind)?;
                [text.extents_width, text.extents_height] = read_numbers(value)?;
                continue;
            }
            Place::ScalePicture(scale, index) => {
                let block = match document.objects.get(&at_scale(scale)?)? {
                    ObjectType::ObjectContextData(context) => match &context.kind {
                        ObjectContextKind::Dim(shown) => shown.block,
                        _ => return None,
                    },
                    _ => return None,
                };
                let mut members = document.entities_in_block(known.blocks.get(&block)?);
                Some(members.nth(index)?.common().handle)
            }
        };
        let target = document.get_entity_mut(part.unwrap_or(handle))?;
        match (attribute, target) {
            (Some(own), EntityType::Insert(insert)) => {
                let mut attributes = insert.attributes.iter_mut();
                let attribute = attributes.find(|attribute| attribute.common.handle == own)?;
                give_attribute!(attribute, name, value);
            }
            (_, target) => give_entity(target, name, value)?,
        }
    }
    Some(())
}
