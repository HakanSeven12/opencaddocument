//! What every CAD entity can say about its looks that IFCCAD has no word for,
//! as pairs of a name and a value.

use super::*;
use acadrust::entities::R12EntityMetadata;
use acadrust::types::LineWeight;

const MATERIAL: &str = "material";
const VISUAL_STYLE: &str = "visualStyle";
const FACE_STYLE: &str = "faceVisualStyle";
const EDGE_STYLE: &str = "edgeVisualStyle";
const SHADOWS: &str = "shadows";
const COLOR_NAME: &str = "colorName";
const COLOR_BOOK: &str = "colorBook";
const LINE_WEIGHT: &str = "lineWeight";
const VIEWPORT: &str = "viewport";
const CHILD_VIEWPORT: &str = "childViewport";
const BY_BLOCK: &str = "byBlock";
const DEFAULT: &str = "default";
const NONE: &str = "none";
const REFERENCE: &str = "externalReference";
/// How many units a dimension below one unit is given in, and the same for
/// its alternate units. DXF leaves both out.
const SUB_UNIT: &str = "subUnitFactor";
const ALTERNATE_SUB_UNIT: &str = "alternateSubUnitFactor";
const DEFAULT_FACTOR: f64 = 100.0;
/// Where a dimension puts its text and arrows, as files up to R14 say it.
const OLD_FIT: &str = "fitR14";
/// The colour behind the text of a dimension, for a style that fills nothing.
const UNUSED_FILL: &str = "unusedFillColor";
/// Whether a window goes back to the UCS it stores, where IFCCAD has to say
/// that the UCS in use is another one.
const OWN_UCS: &str = "ucsPerViewport";

fn number(viewport: Option<u16>) -> String {
    viewport.map_or_else(|| NONE.to_owned(), |number| number.to_string())
}

pub(super) fn lines(common: &EntityCommon) -> Lines {
    let mut lines = Lines::new();
    let mut say = |name: &str, value: String| lines.extend([name.to_owned(), value]);
    let styles = [
        (VISUAL_STYLE, common.full_visual_style_handle),
        (FACE_STYLE, common.face_visual_style_handle),
        (EDGE_STYLE, common.edge_visual_style_handle),
        (COLOR_BOOK, common.color_book_handle),
    ];
    for (name, handle) in styles {
        if let Some(handle) = handle.filter(|handle| !handle.is_null()) {
            say(name, handle_text(handle));
        }
    }
    match (common.material_flags, common.material_handle) {
        (1, _) => say(MATERIAL, BY_BLOCK.to_owned()),
        (_, Some(handle)) if !handle.is_null() => say(MATERIAL, handle_text(handle)),
        _ => {}
    }
    if common.shadow_flags != 0 {
        say(SHADOWS, common.shadow_flags.to_string());
    }
    if let Some(name) = &common.color_name {
        say(COLOR_NAME, name.clone());
    }
    if common.line_weight == LineWeight::Default {
        say(LINE_WEIGHT, DEFAULT.to_owned());
    }
    if let Some(r12) = &common.r12_metadata {
        say(VIEWPORT, number(r12.viewport));
        for child in &r12.child_viewports {
            say(CHILD_VIEWPORT, number(*child));
        }
    }
    lines
}

/// What an entry of a table says that IFCCAD has no word for: the material of
/// a layer, the external reference an entry came with, and settings of
/// a dimension style.
pub(super) fn row_lines(document: &Document) -> impl Iterator<Item = (Handle, Lines)> + '_ {
    let none = Handle::NULL;
    let layers = (document.layers.iter())
        .map(move |row| (row.handle, row.material, row.xref_block_record_handle));
    let patterns = (document.line_types.iter())
        .map(move |row| (row.handle, none, row.xref_block_record_handle));
    let texts = (document.text_styles.iter())
        .map(move |row| (row.handle, none, row.xref_block_record_handle));
    let dimensions =
        (document.dim_styles.iter()).map(move |row| (row.handle, none, row.xref_handle));
    let systems = (document.ucss.iter()).map(move |row| (row.handle, none, row.xref_handle));
    let views = (document.views.iter()).map(move |row| (row.handle, none, row.xref_handle));
    let applications =
        (document.app_ids.iter()).map(move |row| (row.handle, none, row.xref_block_record_handle));
    let rows = (layers.chain(patterns).chain(texts))
        .chain(dimensions.chain(systems).chain(views))
        .chain(applications);
    let mut settings: HashMap<Handle, Lines> = (document.dim_styles.iter())
        .map(|row| {
            let factors = [(SUB_UNIT, row.dimmzf), (ALTERNATE_SUB_UNIT, row.dimaltmzf)];
            let own = (factors.into_iter()).filter(|(_, factor)| *factor != DEFAULT_FACTOR);
            let lines = own.flat_map(|(name, factor)| [name.to_owned(), factor.to_string()]);
            let mut lines: Lines = lines.collect();
            if row.dimfit != 0 {
                lines.extend([OLD_FIT.to_owned(), row.dimfit.to_string()]);
            }
            if row.dimtfill == 0 && row.dimtfillclr != 0 {
                lines.extend([UNUSED_FILL.to_owned(), row.dimtfillclr.to_string()]);
            }
            (row.handle, lines)
        })
        .collect();
    rows.filter_map(move |(handle, material, reference)| {
        let lines: Lines = [(MATERIAL, material), (REFERENCE, reference)]
            .into_iter()
            .filter(|(_, handle)| !handle.is_null())
            .flat_map(|(name, handle)| [name.to_owned(), handle_text(handle)])
            .chain(settings.remove(&handle).unwrap_or_default())
            .collect();
        (!lines.is_empty()).then_some((handle, lines))
    })
}

/// What a window says of its UCS where IFCCAD says otherwise.
pub(super) fn window_lines<'a>(
    document: &'a Document,
    drawing: &'a IfccadDocument,
    ids: &'a HashMap<Handle, ifccad::IfccadModelWindowId>,
) -> impl Iterator<Item = (Handle, Lines)> + 'a {
    document.vports.iter().filter_map(|vport| {
        let id = ids.get(&vport.handle)?;
        let window = drawing
            .model_windows
            .iter()
            .find(|window| window.id == *id)?;
        let own = vport.ucs_per_viewport;
        (window.use_stored_ucs != own)
            .then(|| (vport.handle, vec![OWN_UCS.to_owned(), own.to_string()]))
    })
}

pub(super) fn read_row(document: &mut Document, handle: Handle, lines: &Value) -> Option<()> {
    let (pairs, []) = lines.as_array()?.as_chunks::<2>() else {
        return None;
    };
    for [name, value] in pairs {
        let (name, value) = (name.as_str()?, value.as_str()?);
        if [SUB_UNIT, ALTERNATE_SUB_UNIT, OLD_FIT, UNUSED_FILL].contains(&name) {
            let style = (document.dim_styles.iter_mut()).find(|row| row.handle == handle)?;
            match name {
                SUB_UNIT => style.dimmzf = value.parse().ok()?,
                ALTERNATE_SUB_UNIT => style.dimaltmzf = value.parse().ok()?,
                OLD_FIT => style.dimfit = value.parse().ok()?,
                _ if style.dimtfill == 0 => style.dimtfillclr = value.parse().ok()?,
                _ => {}
            }
            continue;
        }
        if name == OWN_UCS {
            let window = (document.vports.iter_mut()).find(|row| row.handle == handle)?;
            window.ucs_per_viewport = value.parse().ok()?;
            continue;
        }
        let value = parse_handle(value)?;
        match name {
            MATERIAL => (document.layers.iter_mut())
                .find(|row| row.handle == handle)
                .map(|row| row.material = value)?,
            REFERENCE => {
                *reference_mut(document, handle)? = value;
                // IFCCAD holds the file of shapes, and no style that names it.
                (document.text_styles.iter_mut())
                    .filter(|row| row.handle == handle && row.is_shape_file)
                    .for_each(|row| row.xref_dependent = true);
            }
            _ => return None,
        }
    }
    Some(())
}

/// Where the table entry at `handle` says which external reference it came with.
fn reference_mut(document: &mut Document, handle: Handle) -> Option<&mut Handle> {
    let document = &mut **document;
    let layers =
        (document.layers.iter_mut()).map(|row| (row.handle, &mut row.xref_block_record_handle));
    let patterns =
        (document.line_types.iter_mut()).map(|row| (row.handle, &mut row.xref_block_record_handle));
    let texts = (document.text_styles.iter_mut())
        .map(|row| (row.handle, &mut row.xref_block_record_handle));
    let dimensions = (document.dim_styles.iter_mut()).map(|row| (row.handle, &mut row.xref_handle));
    let systems = (document.ucss.iter_mut()).map(|row| (row.handle, &mut row.xref_handle));
    let views = (document.views.iter_mut()).map(|row| (row.handle, &mut row.xref_handle));
    let applications =
        (document.app_ids.iter_mut()).map(|row| (row.handle, &mut row.xref_block_record_handle));
    (layers.chain(patterns).chain(texts))
        .chain(dimensions.chain(systems).chain(views))
        .chain(applications)
        .find_map(|(row, reference)| (row == handle).then_some(reference))
}

/// Take over the properties in `lines`; `None` when they are malformed.
pub(super) fn read(lines: &Value, common: &mut EntityCommon) -> Option<()> {
    let lines: Vec<&str> = (lines.as_array()?.iter())
        .map(Value::as_str)
        .collect::<Option<_>>()?;
    for pair in lines.chunks(2) {
        let [name, value] = *pair else {
            return None;
        };
        let handle = || parse_handle(value);
        let viewport = || match value {
            NONE => Some(None),
            value => value.parse().ok().map(Some),
        };
        match name {
            MATERIAL if value == BY_BLOCK => common.material_flags = 1,
            MATERIAL => {
                common.material_flags = 3;
                common.material_handle = Some(handle()?);
            }
            VISUAL_STYLE => common.full_visual_style_handle = Some(handle()?),
            FACE_STYLE => common.face_visual_style_handle = Some(handle()?),
            EDGE_STYLE => common.edge_visual_style_handle = Some(handle()?),
            COLOR_BOOK => common.color_book_handle = Some(handle()?),
            SHADOWS => common.shadow_flags = value.parse().ok()?,
            COLOR_NAME => common.color_name = Some(value.to_owned()),
            LINE_WEIGHT if value == DEFAULT => common.line_weight = LineWeight::Default,
            VIEWPORT => {
                common
                    .r12_metadata
                    .get_or_insert_with(R12EntityMetadata::default)
                    .viewport = viewport()?;
            }
            CHILD_VIEWPORT => {
                let r12 = common.r12_metadata.as_mut()?;
                r12.child_viewports.push(viewport()?);
            }
            _ => return None,
        }
    }
    Some(())
}
