//! What every CAD entity can say about its looks that IFCCAD has no word for,
//! as pairs of a name and a value.

use super::*;
use acadrust::entities::R12EntityMetadata;
use acadrust::tables::Layer;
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

pub(super) fn layer_lines(layer: &Layer) -> Lines {
    match layer.material.is_null() {
        true => Lines::new(),
        false => vec![MATERIAL.to_owned(), handle_text(layer.material)],
    }
}

pub(super) fn read_layer(lines: &Value, layer: &mut Layer) -> Option<()> {
    match lines.as_array()?.as_slice() {
        [name, handle] if name == MATERIAL => {
            layer.material = parse_handle(handle.as_str()?)?;
            Some(())
        }
        _ => None,
    }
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
