//! Authored font selectors and qualified STYLE descriptor fields; no file lookup.
use super::*;
use acadrust::tables::TextStyle;

const BOLD: u32 = 0x0200_0000;
const ITALIC: u32 = 0x0100_0000;
const PITCH_FAMILY: u32 = 0xf3;
const KNOWN: u32 = BOLD | ITALIC | 0xff00 | PITCH_FAMILY;

pub(super) fn preflight_font_requests(
    drawing: &IfccadDocument,
    losses: &mut Losses,
) -> Result<(), Error> {
    use ifccad::text::MTextInline;
    fn mtext(
        drawing: &IfccadDocument,
        character: &ifccad::text::CharacterFormat<IfccadColor>,
        content: &[ifccad::text::MTextParagraph<IfccadColor>],
        path: &str,
        losses: &mut Losses,
    ) -> Result<(), Error> {
        let mut authored = Vec::new();
        let mut emitted = Vec::new();
        let global = character.font.as_ref();
        if let Some(font) = global {
            authored.push((font, format!("{path}/characterFormat/font")));
        }
        for (p, paragraph) in content.iter().enumerate() {
            let parent = paragraph.character_format.font.as_ref().or(global);
            if let Some(font) = paragraph.character_format.font.as_ref() {
                authored.push((font, format!("{path}/content/{p}/characterFormat/font")));
            }
            for (i, inline) in paragraph.inlines.iter().enumerate() {
                let format = match inline {
                    MTextInline::Run {
                        character_format, ..
                    } => character_format,
                    MTextInline::Stack(stack) => &stack.character_format,
                    _ => continue,
                };
                if let Some(font) = format.font.as_ref() {
                    authored.push((
                        font,
                        format!("{path}/content/{p}/inlines/{i}/characterFormat/font"),
                    ));
                }
                if let Some(font) = format.font.as_ref().or(parent) {
                    emitted.push(font);
                }
            }
        }
        for (font, location) in authored {
            let active = emitted.iter().any(|other| std::ptr::eq(*other, font));
            let projected = file_sources::materialize_font(drawing, font)?;
            let (field, selected) = if projected.primary_source.is_some() {
                (
                    "primarySource",
                    projected
                        .cad_font_name
                        .as_ref()
                        .ok_or("missing materialized font path")?,
                )
            } else if let Some(family) = &font.family {
                ("family", family)
            } else if let Some(name) = &font.cad_font_name {
                ("cadFontName", name)
            } else {
                continue;
            };
            let selected = if projected.primary_source.is_some() {
                selected.replace('\\', "/")
            } else {
                selected.clone()
            };
            if active && selected.contains(['|', ';', '\\', '{', '}']) {
                return Err(format!("{location}/{field}: unsupported MText font request cannot be written without changing its name").into());
            }
            if !active {
                losses.note(format!(
                    "{location}: authored dormant font override has no emitted MText scope"
                ));
            }
            if font.primary_source.is_some() && font.family.is_some() {
                losses.note(format!("{location}/family: additional family selector has no MText grammar field; bound file retained"));
            } else if font.family.is_some() && font.cad_font_name.is_some() {
                losses.note(format!("{location}/cadFontName: additional selector has no MText grammar field; family retained"));
            }
            if font.big_font_name.is_some() || font.big_font_source.is_some() {
                let field = if font.big_font_source.is_some() {
                    "bigFontSource"
                } else {
                    "bigFontName"
                };
                losses.note(format!(
                    "{location}/{field}: selector has no MText grammar field"
                ));
            }
        }
        Ok(())
    }
    for entity in drawing
        .model
        .entities
        .iter()
        .chain(drawing.paper_layouts.iter().flat_map(|p| &p.entities))
        .chain(drawing.blocks.iter().flat_map(|b| &b.entities))
    {
        let Some(entity) = entity.as_native() else {
            continue;
        };
        if !file_fonts::may_have_fonts(&entity.kind) {
            continue;
        }
        let mut kind = entity.kind.clone();
        file_fonts::texts(&mut kind, |text, slot| {
            mtext(
                drawing,
                &text.character_format,
                &text.content,
                &format!("/cad/d{}/e{}/{slot}", drawing.drawing_id, entity.id),
                losses,
            )
        })?;
        file_fonts::graphic_fonts(&mut kind, |font, _| {
            for id in [font.primary_source, font.big_font_source]
                .into_iter()
                .flatten()
            {
                file_sources::cad_path(file_sources::source(drawing, id)?)?;
            }
            Ok(())
        })?;
    }
    for style in &drawing.multi_leader_styles {
        mtext(
            drawing,
            &style.default_m_text.character_format,
            &style.default_m_text.content,
            &format!(
                "/cad/d{}/multiLeaderStyle/{}/defaultMText",
                drawing.drawing_id, style.id.0
            ),
            losses,
        )?;
    }
    Ok(())
}

pub(super) fn font_from_cad_style(
    style: &TextStyle,
    location: &str,
    losses: &mut Losses,
) -> Result<FontRequest, Error> {
    let optional = |value: &String| (!value.is_empty()).then(|| value.clone());
    let mut font = FontRequest {
        family: optional(&style.true_type_font),
        cad_font_name: optional(&style.font_file),
        big_font_name: optional(&style.big_font_file),
        ..Default::default()
    };
    if font.family.is_none() && font.cad_font_name.is_none() {
        // IFCCAD asks for a font. This is the one CAD draws such a style with.
        font.cad_font_name = Some("txt".to_owned());
        losses.retained_note(Loss {
            handle: Some(style.handle),
            message: format!("{location}: the style names no font, so IFCCAD says txt"),
        });
    }
    let flags = style.true_type_font_flags as u32;
    if font.family.is_some() {
        font.bold = Some(flags & BOLD != 0);
        font.italic = Some(flags & ITALIC != 0);
        font.charset = Some(((flags >> 8) & 0xff) as u16);
        font.pitch = Some((flags & PITCH_FAMILY) as u8);
        if flags & !KNOWN != 0 {
            losses.note(format!(
                "{location}: unknown TrueType flag bits {:#x}",
                flags & !KNOWN
            ));
        }
    } else if style.true_type_font_flags != 34 {
        losses.note(format!("{location}: TrueType descriptor without a family"));
    }
    Ok(font)
}

pub(super) fn font_to_cad_style(
    font: &FontRequest,
    style: &mut TextStyle,
    location: &str,
    losses: &mut Losses,
) -> Result<(), Error> {
    if font.charset.is_some_and(|value| value > 255) {
        return Err(format!("{location}/charset: unsupported STYLE charset outside 0..255").into());
    }
    if font
        .pitch
        .is_some_and(|value| u32::from(value) & !PITCH_FAMILY != 0)
    {
        return Err(format!("{location}/pitch: unsupported STYLE pitch/family bits").into());
    }
    if font.family.as_ref().is_some_and(|name| name.trim() != name) {
        return Err(
            format!("{location}/family: codec cannot retain surrounding whitespace").into(),
        );
    }
    if font.family.is_none()
        && (font.bold.is_some()
            || font.italic.is_some()
            || font.charset.is_some()
            || font.pitch.is_some())
    {
        return Err(format!(
            "{location}: STYLE descriptor requires a family for physical retention"
        )
        .into());
    }
    style.font_file = font.cad_font_name.clone().unwrap_or_default();
    style.big_font_file = font.big_font_name.clone().unwrap_or_default();
    style.true_type_font = font.family.clone().unwrap_or_default();
    style.true_type_font_flags = ((if font.bold.unwrap_or(false) { BOLD } else { 0 })
        | (if font.italic.unwrap_or(false) {
            ITALIC
        } else {
            0
        })
        | (u32::from(font.charset.unwrap_or(0)) << 8)
        | u32::from(font.pitch.unwrap_or(34))) as i32;
    if font.family.is_some()
        && (font.bold.is_none()
            || font.italic.is_none()
            || font.charset.is_none()
            || font.pitch.is_none())
    {
        losses.retained_note(Loss { handle: None, message:format!("{location}: unspecified STYLE face fields materialized as bold=false, italic=false, charset=0, pitch=34 where absent; request names retained") });
    }
    Ok(())
}
