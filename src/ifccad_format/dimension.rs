//! Dimensions: dimension styles and all nine ordinary definitions with their
//! own style overrides (the `ACAD`/`DSTYLE` extended data) and point
//! associations.
//!
//! The style mapping follows the cad-dimension crate of ifccad (MPL-2.0). IFCX
//! defines independent measurement and presentation values. Unsupported CAD
//! intervals, projected reference state and source selections stay losses. Stored
//! pictures are mapped independently by `dimension_graphics`; this module does
//! not regenerate them or infer their freshness from the definition.

use std::collections::{BTreeMap, HashSet};

use acadrust::entities::{AttachmentPointType, Dimension, DimensionAligned, DimensionLinear};
use acadrust::objects::{
    AssocDimensionAssociation, AssocDimensionReference, AssociativeData, AssociativeObject,
    ObjectType,
};
use acadrust::tables::DimStyle;
use acadrust::xdata::{ExtendedDataRecord, XDataValue};
use ifccad::dimension::{
    evaluate_dimension, resolve_dimension_settings, validate_dimension_definition,
    validate_dimension_settings, validate_dimension_text_placement, DimensionAlternateChoice,
    DimensionAlternateNumberSettings, DimensionAngleFormat, DimensionAppearanceChoice,
    DimensionArcSymbol, DimensionBackground, DimensionCenterMark, DimensionDefinition,
    DimensionDistanceFormat, DimensionExtensionLength, DimensionFactorApplication,
    DimensionFitPlacement, DimensionFractionLayout, DimensionLabel, DimensionLabelPart,
    DimensionLineSpacing, DimensionMarker, DimensionMeasurement, DimensionPadding,
    DimensionPointSelector, DimensionPresentationScale, DimensionRole, DimensionStyleSettings,
    DimensionTextMovement, DimensionTextOrientation, DimensionTextPlacement,
    DimensionToleranceSettings, DimensionZeroSuppression,
};
use ifccad::text::MTextAttachment;
use ifccad::{
    IfccadDimension, IfccadDimensionAssociation, IfccadDimensionOverrides, IfccadDimensionSettings,
    IfccadDimensionStyle,
};

use super::*;

// ---------------------------------------------------------------- DSTYLE

/// Dimension variables by DXF group code, as the per-dimension overrides in
/// a dimension's `ACAD`/`DSTYLE` extended data name them.
macro_rules! variables {
    ($($code:literal $kind:ident $field:ident),* $(,)?) => {
        const CODES: &[i16] = &[$($code),*];

        fn variable(style: &DimStyle, code: i16) -> Option<XDataValue> {
            Some(match code {
                $($code => variables!(@get $kind style.$field),)*
                _ => return None,
            })
        }

        fn set_variable(style: &mut DimStyle, code: i16, value: &XDataValue) {
            match code {
                $($code => variables!(@set $kind style.$field, value),)*
                _ => {}
            }
        }
    };
    (@get real $value:expr) => { XDataValue::Real($value) };
    (@get int $value:expr) => { XDataValue::Integer16($value) };
    (@get bool $value:expr) => { XDataValue::Integer16(i16::from($value)) };
    (@get text $value:expr) => { XDataValue::String($value.clone()) };
    (@get handle $value:expr) => { XDataValue::Handle($value) };
    (@set real $target:expr, $value:expr) => {
        if let XDataValue::Real(v) | XDataValue::Distance(v) | XDataValue::ScaleFactor(v) = $value {
            $target = *v;
        }
    };
    (@set int $target:expr, $value:expr) => {
        if let XDataValue::Integer16(v) = $value { $target = *v; }
    };
    (@set bool $target:expr, $value:expr) => {
        if let XDataValue::Integer16(v) = $value { $target = *v != 0; }
    };
    (@set text $target:expr, $value:expr) => {
        if let XDataValue::String(v) = $value { $target = v.clone(); }
    };
    (@set handle $target:expr, $value:expr) => {
        if let XDataValue::Handle(v) = $value { $target = *v; }
    };
}

variables! {
    3 text dimpost, 4 text dimapost, 40 real dimscale, 41 real dimasz, 42 real dimexo,
    43 real dimdli, 44 real dimexe, 45 real dimrnd, 46 real dimdle, 47 real dimtp,
    48 real dimtm, 49 real dimfxl, 50 real dimjogang, 69 int dimtfill, 70 int dimtfillclr,
    71 bool dimtol, 72 bool dimlim, 73 bool dimtih, 74 bool dimtoh, 75 bool dimse1,
    76 bool dimse2, 77 int dimtad, 78 int dimzin, 79 int dimazin, 90 int dimarcsym,
    140 real dimtxt, 141 real dimcen, 142 real dimtsz, 143 real dimaltf, 144 real dimlfac,
    145 real dimtvp, 146 real dimtfac, 147 real dimgap, 148 real dimaltrnd, 170 bool dimalt,
    171 int dimaltd, 172 bool dimtofl, 173 bool dimsah, 174 bool dimtix, 175 bool dimsoxd,
    176 int dimclrd, 177 int dimclre, 178 int dimclrt, 179 int dimadec, 271 int dimdec,
    272 int dimtdec, 273 int dimaltu, 274 int dimalttd, 275 int dimaunit, 276 int dimfrac,
    277 int dimlunit, 278 int dimdsep, 279 int dimtmove, 280 int dimjust, 281 bool dimsd1,
    282 bool dimsd2, 283 int dimtolj, 284 int dimtzin, 285 int dimaltz, 286 int dimalttz,
    288 bool dimupt, 289 int dimatfit, 290 bool dimfxlon, 294 bool dimtxtdirection,
    295 real dimaltmzf, 296 text dimaltmzs, 297 real dimmzf, 298 text dimmzs,
    340 handle dimtxsty_handle, 341 handle dimldrblk, 342 handle dimblk, 343 handle dimblk1,
    344 handle dimblk2, 345 handle dimltex_handle, 346 handle dimltex1_handle,
    347 handle dimltex2_handle, 371 int dimlwd, 372 int dimlwe,
}

/// DSTYLE variable pairs, shared by evaluation, presence and diagnostics.
fn override_values(common: &EntityCommon) -> Vec<(i16, &XDataValue)> {
    let Some(record) = common.extended_data.get_record("ACAD") else {
        return vec![];
    };
    if !matches!(record.values.first(), Some(XDataValue::String(name)) if name == "DSTYLE") {
        return vec![];
    }
    let mut result = vec![];
    let mut values = record.values[1..].iter();
    while let Some(value) = values.next() {
        if let (XDataValue::Integer16(code), Some(value)) = (value, values.clone().next()) {
            result.push((*code, value));
            values.next();
        }
    }
    result
}
/// `style` with an entity's own overrides applied.
pub(super) fn with_overrides(style: &DimStyle, common: &EntityCommon) -> DimStyle {
    let mut style = style.clone();
    for (code, value) in override_values(common) {
        set_variable(&mut style, code, value);
    }
    style
}
pub(super) fn override_codes(common: &EntityCommon) -> std::collections::BTreeSet<i16> {
    override_values(common)
        .into_iter()
        .map(|(code, _)| code)
        .collect()
}
/// Whether two records set the same variables to the same values, in any order.
pub(super) fn same_overrides(
    a: Option<&ExtendedDataRecord>,
    b: Option<&ExtendedDataRecord>,
) -> bool {
    let settled = |record: &ExtendedDataRecord| {
        let mut values = record.values.clone();
        if let [XDataValue::String(name), XDataValue::ControlString(_), variables @ .., XDataValue::ControlString(_)] =
            values.as_mut_slice()
        {
            if name == "DSTYLE" {
                let (pairs, _) = variables.as_chunks_mut::<2>();
                pairs.sort_by_key(|[code, _]| match code {
                    XDataValue::Integer16(code) => *code,
                    _ => i16::MAX,
                });
            }
        }
        values
    };
    a.map(settled) == b.map(settled)
}

/// The overrides that turn `base` into `effective`, as a `DSTYLE` record.
pub(super) fn overrides_record(
    base: &DimStyle,
    effective: &DimStyle,
) -> Option<ExtendedDataRecord> {
    overrides_record_selected(base, effective, &Default::default())
}
pub(super) fn overrides_record_selected(
    base: &DimStyle,
    effective: &DimStyle,
    present: &std::collections::BTreeSet<i16>,
) -> Option<ExtendedDataRecord> {
    let changed: Vec<i16> = CODES
        .iter()
        .copied()
        .filter(|code| {
            present.contains(code) || variable(base, *code) != variable(effective, *code)
        })
        .collect();
    if changed.is_empty() {
        return None;
    }
    let mut record = ExtendedDataRecord::new("ACAD");
    record.add_value(XDataValue::String("DSTYLE".to_string()));
    record.add_value(XDataValue::ControlString("{".to_string()));
    for code in changed {
        record.add_value(XDataValue::Integer16(code));
        record.add_value(variable(effective, code).expect("listed code"));
    }
    record.add_value(XDataValue::ControlString("}".to_string()));
    Some(record)
}

// ---------------------------------------------------------------- styles

/// Built-in dimension arrowheads by their block names.
const MARKERS: [(&str, DimensionMarker<u64>); 5] = [
    ("_CLOSEDBLANK", DimensionMarker::ClosedOpen),
    ("_OPEN", DimensionMarker::Open),
    ("_DOT", DimensionMarker::Dot),
    ("_OBLIQUE", DimensionMarker::Tick),
    ("_NONE", DimensionMarker::None),
];

/// A dimension style as IFCX settings; what IFCX cannot hold falls back to
/// its default and is reported.
pub(super) fn settings_out(
    style: &DimStyle,
    writer: &mut Writer,
) -> Option<IfccadDimensionSettings> {
    let document = writer.document;
    let text_style = document
        .text_styles
        .iter()
        .find(|t| !style.dimtxsty_handle.is_null() && t.handle == style.dimtxsty_handle)
        .or_else(|| document.text_styles.get(&style.dimtxsty))
        .or_else(|| document.text_styles.get("Standard"))?;
    let text_style_id = *writer.style_handles.get(&text_style.handle)?;
    let mut lost = Vec::new();
    let mut v = DimensionStyleSettings::new(text_style_id);
    v.presentation_scale = if style.annotative {
        DimensionPresentationScale::ByAnnotationScale {
            dormant_factor: if style.dimscale == 0. {
                None
            } else {
                Some(style.dimscale)
            },
        }
    } else if style.dimscale == 0. {
        DimensionPresentationScale::ByViewport
    } else {
        DimensionPresentationScale::Fixed {
            factor: style.dimscale,
        }
    };
    v.dimension_line.extension = style.dimdle;
    v.dimension_line.suppress_first = style.dimsd1;
    v.dimension_line.suppress_second = style.dimsd2;
    v.dimension_line.appearance.color = color_choice_out(style.dimclrd, style.dimclrd_true_color);
    v.dimension_line.appearance.line_weight = weight_choice_out(style.dimlwd);
    v.dimension_line.appearance.line_pattern = pattern_choice_out(style.dimltex_handle, writer);
    for (first, extension) in [
        (true, &mut v.extension_lines.first),
        (false, &mut v.extension_lines.second),
    ] {
        extension.offset = style.dimexo;
        extension.extension = style.dimexe;
        extension.suppressed = if first { style.dimse1 } else { style.dimse2 };
        extension.length = match style.dimfxlon {
            true => DimensionExtensionLength::Fixed {
                length: style.dimfxl,
            },
            false => DimensionExtensionLength::Automatic,
        };
        extension.appearance.color = color_choice_out(style.dimclre, style.dimclre_true_color);
        extension.appearance.line_weight = weight_choice_out(style.dimlwe);
        let pattern = if first {
            style.dimltex1_handle
        } else {
            style.dimltex2_handle
        };
        extension.appearance.line_pattern = pattern_choice_out(pattern, writer);
    }
    let (first, second) = match style.dimsah {
        true => (
            (style.dimblk1, &style.dimblk1_name),
            (style.dimblk2, &style.dimblk2_name),
        ),
        false => (
            (style.dimblk, &style.dimblk_name),
            (style.dimblk, &style.dimblk_name),
        ),
    };
    v.arrows.first = marker_out(first.0, first.1, writer);
    v.arrows.second = marker_out(second.0, second.1, writer);
    v.arrows.size = style.dimasz;
    v.arrows.tick_size = style.dimtsz;
    v.arrows.center_mark = match style.dimcen {
        0.0 => DimensionCenterMark::None,
        size if size > 0.0 => DimensionCenterMark::Mark { size },
        size => DimensionCenterMark::Lines { size: -size },
    };
    v.text.height = match text_style.height {
        height if height > 0.0 => height,
        _ => style.dimtxt,
    };
    v.text.gap = style.dimgap;
    v.text.attachment = match style.dimtad {
        0 => MTextAttachment::MiddleCenter,
        1 => MTextAttachment::BottomCenter,
        _ => {
            lost.push("text placement (DIMTAD)");
            MTextAttachment::BottomCenter
        }
    };
    if style.dimjust != 0 || style.dimtxtdirection || (style.dimtad == 0 && style.dimtvp != 0.0) {
        lost.push("text justification (DIMJUST, DIMTVP, DIMTXTDIRECTION)");
    }
    v.text.inside_orientation = orientation(style.dimtih);
    v.text.outside_orientation = orientation(style.dimtoh);
    v.text.movement = match style.dimtmove {
        0 => DimensionTextMovement::MoveDimensionLine,
        2 => DimensionTextMovement::Free,
        _ => DimensionTextMovement::AddLeader,
    };
    v.text.appearance.color = color_choice_out(style.dimclrt, style.dimclrt_true_color);
    let padding = DimensionPadding::Relative { factor: 0.0 };
    v.text.background = match style.dimtfill {
        1 => DimensionBackground::Canvas {
            opacity: 1.0,
            padding,
        },
        2 => match color_choice_out(style.dimtfillclr, style.dimtfillclr_true_color) {
            DimensionAppearanceChoice::Explicit(color) => DimensionBackground::Color {
                color,
                opacity: 1.0,
                padding,
            },
            _ => DimensionBackground::Canvas {
                opacity: 1.0,
                padding,
            },
        },
        _ => DimensionBackground::None,
    };
    v.fit.preferred_placement = match style.dimatfit {
        1 => DimensionFitPlacement::ArrowsInside,
        2 => DimensionFitPlacement::TextInside,
        _ => DimensionFitPlacement::BestFit,
    };
    if style.dimsoxd {
        lost.push("outside arrow suppression (DIMSOXD)");
    }
    v.fit.force_text_inside = style.dimtix;
    v.fit.keep_dimension_line_outside = style.dimtofl;
    let primary = &mut v.numbers.primary;
    primary.measurement_factor = match style.dimlfac.abs() {
        0.0 => 1.0,
        factor => factor,
    };
    primary.application = match style.dimlfac < 0.0 {
        true => DimensionFactorApplication::PaperOnly,
        false => DimensionFactorApplication::AllOwners,
    };
    primary.format = distance_format(style.dimlunit);
    primary.fraction_layout = match style.dimfrac {
        0 => DimensionFractionLayout::Horizontal,
        1 => DimensionFractionLayout::Diagonal,
        _ => DimensionFractionLayout::Inline,
    };
    primary.fraction_scale = match style.dimtfac {
        scale if scale > 0.0 => scale,
        _ => 1.0,
    };
    primary.precision = precision(style.dimdec);
    primary.decimal_separator = match style.dimdsep {
        0 => '.',
        code => char::from_u32(code as u32).unwrap_or('.'),
    };
    primary.rounding_increment = style.dimrnd.max(0.0);
    primary.zero_suppression = zero_suppression(style.dimzin);
    (primary.prefix, primary.suffix) = prefix_suffix(&style.dimpost);
    primary.angle_format = match style.dimaunit {
        1 => DimensionAngleFormat::DegreesMinutesSeconds,
        2 => DimensionAngleFormat::Grads,
        3 => DimensionAngleFormat::Radians,
        _ => DimensionAngleFormat::DecimalDegrees,
    };
    primary.arc_symbol = match style.dimarcsym {
        1 => DimensionArcSymbol::Above,
        2 => DimensionArcSymbol::None,
        _ => DimensionArcSymbol::Before,
    };
    let separator = primary.decimal_separator;
    let fraction_scale = primary.fraction_scale;
    if style.dimalt {
        let (prefix, suffix) = prefix_suffix(&style.dimapost);
        let (format, fraction_layout) = match style.dimaltu {
            4 => (
                DimensionDistanceFormat::Architectural,
                DimensionFractionLayout::Horizontal,
            ),
            5 => (
                DimensionDistanceFormat::Fractional,
                DimensionFractionLayout::Horizontal,
            ),
            6 => (
                DimensionDistanceFormat::Architectural,
                DimensionFractionLayout::Inline,
            ),
            7 => (
                DimensionDistanceFormat::Fractional,
                DimensionFractionLayout::Inline,
            ),
            code => (distance_format(code), DimensionFractionLayout::Inline),
        };
        v.numbers.alternate = Some(DimensionAlternateNumberSettings {
            fraction_layout,
            fraction_scale,
            factor: style.dimaltf,
            format,
            precision: precision(style.dimaltd),
            decimal_separator: separator,
            rounding_increment: style.dimaltrnd.max(0.0),
            zero_suppression: zero_suppression(style.dimaltz),
            prefix,
            suffix,
        });
    }
    v.numbers.tolerance = match (style.dimlim, style.dimtol) {
        (true, _) => DimensionToleranceSettings::Limits {
            upper: style.dimtp,
            lower: style.dimtm,
            precision: precision(style.dimtdec),
        },
        (false, true) => DimensionToleranceSettings::Deviations {
            upper: style.dimtp,
            lower: style.dimtm,
            precision: precision(style.dimtdec),
        },
        (false, false) => DimensionToleranceSettings::None,
    };
    for what in lost {
        writer
            .losses
            .note(format!("dimension style {}: {what}", style.name));
    }
    match validate_dimension_settings(&v) {
        Ok(()) => Some(v),
        Err(_) => {
            writer
                .losses
                .note(format!("the settings of dimension style {}", style.name));
            Some(DimensionStyleSettings::new(text_style_id))
        }
    }
}

/// IFCX settings as a dimension style named `name`.
pub(super) fn style_in(
    name: &str,
    v: &IfccadDimensionSettings,
    names: &Names,
    document: &Document,
) -> DimStyle {
    let mut style = document
        .dim_styles
        .get(name)
        .cloned()
        .unwrap_or_else(|| DimStyle::new(name));
    style.dimscale = match v.presentation_scale {
        DimensionPresentationScale::Fixed { factor } => factor,
        DimensionPresentationScale::ByViewport => 0.,
        DimensionPresentationScale::ByAnnotationScale { dormant_factor } => {
            dormant_factor.unwrap_or(0.)
        }
    };
    style.dimdle = v.dimension_line.extension;
    style.dimsd1 = v.dimension_line.suppress_first;
    style.dimsd2 = v.dimension_line.suppress_second;
    (style.dimclrd, style.dimclrd_true_color) = color_choice_in(&v.dimension_line.appearance.color);
    style.dimlwd = weight_choice_in(&v.dimension_line.appearance.line_weight);
    style.dimltex_handle =
        pattern_choice_in(&v.dimension_line.appearance.line_pattern, names, document);
    let first = &v.extension_lines.first;
    let second = &v.extension_lines.second;
    style.dimexo = first.offset;
    style.dimexe = first.extension;
    style.dimse1 = first.suppressed;
    style.dimse2 = second.suppressed;
    match first.length {
        DimensionExtensionLength::Automatic => style.dimfxlon = false,
        DimensionExtensionLength::Fixed { length } => {
            style.dimfxlon = true;
            style.dimfxl = length;
        }
    }
    (style.dimclre, style.dimclre_true_color) = color_choice_in(&first.appearance.color);
    style.dimlwe = weight_choice_in(&first.appearance.line_weight);
    style.dimltex1_handle = pattern_choice_in(&first.appearance.line_pattern, names, document);
    style.dimltex2_handle = pattern_choice_in(&second.appearance.line_pattern, names, document);
    style.dimasz = v.arrows.size;
    style.dimtsz = v.arrows.tick_size;
    style.dimsah = v.arrows.first != v.arrows.second;
    let (first_block, first_name) = marker_in(&v.arrows.first, names, document);
    let (second_block, second_name) = marker_in(&v.arrows.second, names, document);
    match style.dimsah {
        true => {
            (style.dimblk1, style.dimblk1_name) = (first_block, first_name);
            (style.dimblk2, style.dimblk2_name) = (second_block, second_name);
        }
        false => (style.dimblk, style.dimblk_name) = (first_block, first_name),
    }
    style.dimcen = match v.arrows.center_mark {
        DimensionCenterMark::None => 0.0,
        DimensionCenterMark::Mark { size } => size,
        DimensionCenterMark::Lines { size } => -size,
    };
    if let Some((style_name, handle)) = names
        .styles
        .get(&v.text.style)
        .zip(names.style_handles.get(&v.text.style))
    {
        style.dimtxsty = style_name.clone();
        style.dimtxsty_handle = *handle;
    }
    style.dimtxt = v.text.height;
    style.dimgap = v.text.gap;
    style.dimtad = match v.text.attachment {
        MTextAttachment::MiddleCenter
        | MTextAttachment::MiddleLeft
        | MTextAttachment::MiddleRight => 0,
        _ => 1,
    };
    style.dimtih = v.text.inside_orientation == DimensionTextOrientation::Horizontal;
    style.dimtoh = v.text.outside_orientation == DimensionTextOrientation::Horizontal;
    style.dimtmove = match v.text.movement {
        DimensionTextMovement::MoveDimensionLine => 0,
        DimensionTextMovement::AddLeader => 1,
        DimensionTextMovement::Free => 2,
    };
    (style.dimclrt, style.dimclrt_true_color) = color_choice_in(&v.text.appearance.color);
    match &v.text.background {
        DimensionBackground::None => style.dimtfill = 0,
        DimensionBackground::Canvas { .. } => style.dimtfill = 1,
        DimensionBackground::Color { color, .. } => {
            style.dimtfill = 2;
            (style.dimtfillclr, style.dimtfillclr_true_color) =
                color_choice_in(&DimensionAppearanceChoice::Explicit(color.clone()));
        }
    }
    style.dimatfit = match v.fit.preferred_placement {
        DimensionFitPlacement::ArrowsInside => 1,
        DimensionFitPlacement::TextInside => 2,
        DimensionFitPlacement::BestFit => 3,
    };
    style.dimtix = v.fit.force_text_inside;
    style.dimtofl = v.fit.keep_dimension_line_outside;
    let primary = &v.numbers.primary;
    style.dimlfac = match primary.application {
        DimensionFactorApplication::PaperOnly => -primary.measurement_factor,
        DimensionFactorApplication::AllOwners => primary.measurement_factor,
    };
    style.dimlunit = format_code(primary.format);
    style.dimdec = i16::from(primary.precision);
    style.dimdsep = match primary.decimal_separator {
        '.' => 0,
        separator => i16::try_from(separator as u32).unwrap_or(0),
    };
    style.dimrnd = primary.rounding_increment;
    style.dimzin = zero_code(primary.zero_suppression);
    style.dimpost = post(&primary.prefix, &primary.suffix);
    style.dimaunit = match primary.angle_format {
        DimensionAngleFormat::DecimalDegrees => 0,
        DimensionAngleFormat::DegreesMinutesSeconds => 1,
        DimensionAngleFormat::Grads => 2,
        DimensionAngleFormat::Radians => 3,
    };
    style.dimfrac = match primary.fraction_layout {
        DimensionFractionLayout::Horizontal => 0,
        DimensionFractionLayout::Diagonal => 1,
        DimensionFractionLayout::Inline => 2,
    };
    style.dimtfac = primary.fraction_scale;
    style.dimarcsym = match primary.arc_symbol {
        DimensionArcSymbol::Before => 0,
        DimensionArcSymbol::Above => 1,
        DimensionArcSymbol::None => 2,
    };
    match &v.numbers.alternate {
        Some(alternate) => {
            style.dimalt = true;
            style.dimaltf = alternate.factor;
            style.dimaltu = match (alternate.format, alternate.fraction_layout) {
                (DimensionDistanceFormat::Architectural, DimensionFractionLayout::Horizontal) => 4,
                (DimensionDistanceFormat::Fractional, DimensionFractionLayout::Horizontal) => 5,
                (DimensionDistanceFormat::Architectural, _) => 6,
                (DimensionDistanceFormat::Fractional, _) => 7,
                (format, _) => format_code(format),
            };
            style.dimaltd = i16::from(alternate.precision);
            style.dimaltrnd = alternate.rounding_increment;
            style.dimaltz = zero_code(alternate.zero_suppression);
            style.dimapost = post(&alternate.prefix, &alternate.suffix);
        }
        None => style.dimalt = false,
    }
    (style.dimtol, style.dimlim) = match v.numbers.tolerance {
        DimensionToleranceSettings::None => (false, false),
        DimensionToleranceSettings::Deviations {
            upper,
            lower,
            precision,
        } => {
            (style.dimtp, style.dimtm, style.dimtdec) = (upper, lower, i16::from(precision));
            (true, false)
        }
        DimensionToleranceSettings::Limits {
            upper,
            lower,
            precision,
        } => {
            (style.dimtp, style.dimtm, style.dimtdec) = (upper, lower, i16::from(precision));
            (false, true)
        }
    };
    style
}

fn orientation(horizontal: bool) -> DimensionTextOrientation {
    match horizontal {
        true => DimensionTextOrientation::Horizontal,
        false => DimensionTextOrientation::Aligned,
    }
}

fn distance_format(code: i16) -> DimensionDistanceFormat {
    match code {
        1 => DimensionDistanceFormat::Scientific,
        3 => DimensionDistanceFormat::Engineering,
        4 => DimensionDistanceFormat::Architectural,
        5 => DimensionDistanceFormat::Fractional,
        _ => DimensionDistanceFormat::Decimal,
    }
}

fn format_code(format: DimensionDistanceFormat) -> i16 {
    match format {
        DimensionDistanceFormat::Scientific => 1,
        DimensionDistanceFormat::Decimal => 2,
        DimensionDistanceFormat::Engineering => 3,
        DimensionDistanceFormat::Architectural => 4,
        DimensionDistanceFormat::Fractional => 5,
    }
}

fn precision(value: i16) -> u8 {
    value.clamp(0, 8) as u8
}

fn zero_suppression(code: i16) -> DimensionZeroSuppression {
    DimensionZeroSuppression {
        leading: code & 4 != 0,
        trailing: code & 8 != 0,
        zero_feet: code & 1 == 0,
        zero_inches: code & 2 == 0,
    }
}

fn zero_code(value: DimensionZeroSuppression) -> i16 {
    i16::from(!value.zero_feet)
        + 2 * i16::from(!value.zero_inches)
        + 4 * i16::from(value.leading)
        + 8 * i16::from(value.trailing)
}

/// DIMPOST: text around the measurement `<>`; without one, a suffix.
fn prefix_suffix(value: &str) -> (String, String) {
    match value.split_once("<>") {
        Some((prefix, suffix)) => (prefix.to_string(), suffix.to_string()),
        None => (String::new(), value.to_string()),
    }
}

fn post(prefix: &str, suffix: &str) -> String {
    match (prefix.is_empty(), suffix.is_empty()) {
        (true, true) => String::new(),
        _ => format!("{prefix}<>{suffix}"),
    }
}

fn color_choice_out(
    index: i16,
    true_color: Option<Color>,
) -> DimensionAppearanceChoice<IfccadColor> {
    if let Some(color) = true_color.and_then(color_out) {
        return DimensionAppearanceChoice::Explicit(color);
    }
    match index {
        256 => DimensionAppearanceChoice::ByLayer,
        1..=255 => color_out(Color::Index(index as u8)).map_or(
            DimensionAppearanceChoice::InheritEntity,
            DimensionAppearanceChoice::Explicit,
        ),
        _ => DimensionAppearanceChoice::InheritEntity,
    }
}

fn color_choice_in(choice: &DimensionAppearanceChoice<IfccadColor>) -> (i16, Option<Color>) {
    match choice {
        DimensionAppearanceChoice::InheritEntity | DimensionAppearanceChoice::ByBlock => (0, None),
        DimensionAppearanceChoice::ByLayer => (256, None),
        DimensionAppearanceChoice::Explicit(color) => match color_in(color) {
            Color::Index(index) => (i16::from(index), None),
            color => (0, Some(color)),
        },
    }
}

fn weight_choice_out(weight: i16) -> DimensionAppearanceChoice<f64> {
    match weight {
        -1 => DimensionAppearanceChoice::ByLayer,
        0..=211 => DimensionAppearanceChoice::Explicit(f64::from(weight) / 100.0),
        _ => DimensionAppearanceChoice::InheritEntity,
    }
}

fn weight_choice_in(choice: &DimensionAppearanceChoice<f64>) -> i16 {
    match choice {
        DimensionAppearanceChoice::ByLayer => -1,
        DimensionAppearanceChoice::Explicit(millimetres) => (millimetres * 100.0).round() as i16,
        _ => -2,
    }
}

fn pattern_choice_out(
    handle: Handle,
    writer: &Writer,
) -> DimensionAppearanceChoice<IfccadLinePatternId> {
    writer
        .document
        .line_types
        .iter()
        .find(|linetype| !handle.is_null() && linetype.handle == handle)
        .and_then(|linetype| writer.line_patterns.get(&name_key(&linetype.name)))
        .map_or(DimensionAppearanceChoice::InheritEntity, |id| {
            DimensionAppearanceChoice::Explicit(*id)
        })
}

fn pattern_choice_in(
    choice: &DimensionAppearanceChoice<IfccadLinePatternId>,
    names: &Names,
    document: &Document,
) -> Handle {
    match choice {
        DimensionAppearanceChoice::Explicit(id) => names
            .line_patterns
            .get(id)
            .and_then(|name| document.line_types.get(name))
            .map_or(Handle::NULL, |linetype| linetype.handle),
        _ => Handle::NULL,
    }
}

fn marker_out(handle: Handle, name: &str, writer: &mut Writer) -> DimensionMarker<u64> {
    let document = writer.document;
    let block = document
        .block_records
        .iter()
        .find(|record| !handle.is_null() && record.handle == handle)
        .map(|record| record.name.clone())
        .unwrap_or_else(|| name.to_string());
    if block.is_empty() || block.eq_ignore_ascii_case("_CLOSEDFILLED") {
        return DimensionMarker::ClosedFilled;
    }
    if let Some((_, marker)) = MARKERS.iter().find(|(n, _)| block.eq_ignore_ascii_case(n)) {
        return marker.clone();
    }
    match writer.block(&block) {
        Ok(Some(id)) => DimensionMarker::LocalBlock { block: id },
        _ => {
            writer
                .losses
                .note(format!("the dimension arrowhead {block}"));
            DimensionMarker::ClosedFilled
        }
    }
}

/// A marker as an arrowhead block handle and name; built-in ones by name,
/// for the CAD to supply.
fn marker_in(
    marker: &DimensionMarker<u64>,
    names: &Names,
    document: &Document,
) -> (Handle, String) {
    let name = match marker {
        DimensionMarker::ClosedFilled => return (Handle::NULL, String::new()),
        DimensionMarker::LocalBlock { block } => {
            names.blocks.get(block).cloned().unwrap_or_default()
        }
        other => MARKERS
            .iter()
            .find(|(_, m)| m == other)
            .map(|(name, _)| name.to_string())
            .unwrap_or_default(),
    };
    let handle = document
        .block_records
        .get(&name)
        .map_or(Handle::NULL, |r| r.handle);
    (handle, name)
}

/// The dimension styles; fills the writer's style ids and base settings.
pub(super) fn write_styles(writer: &mut Writer) -> Result<(), Error> {
    let document = writer.document;
    for style in document.dim_styles.iter() {
        write_style(writer, &style.name)?;
    }
    Ok(())
}

/// Registers the dimension style `name` once. A style whose arrowhead
/// block holds a leader of a style not registered yet registers that one
/// first.
pub(super) fn write_style(writer: &mut Writer, name: &str) -> Result<(), Error> {
    let document = writer.document;
    let key = name_key(name);
    let Some(style) = document.dim_styles.get(name) else {
        return Ok(());
    };
    if writer.dim_styles.contains_key(&key) || !writer.dim_styles_pending.insert(key.clone()) {
        return Ok(());
    }
    let settings = settings_out(style, writer);
    writer.dim_styles_pending.remove(&key);
    let Some(settings) = settings else {
        writer
            .losses
            .note(format!("dimension style {}", style.name));
        return Ok(());
    };
    // Registered while its own arrowhead converted.
    if writer.dim_styles.contains_key(&key) {
        return Ok(());
    }
    let id = match writer.identities.id(Domain::DimensionStyle, style.handle) {
        Some(id) => ifccad::IfccadDimensionStyleId(id),
        None => writer.drawing.id_counters.allocate_dimension_style_id()?,
    };
    writer
        .dim_styles
        .insert(key.clone(), (id, settings.clone()));
    let leader_arrow = leader::arrow_out(style.dimldrblk, writer)?;
    writer.drawing.dimension_styles.push(IfccadDimensionStyle {
        annotative: style.annotative,
        leader_arrow,
        id,
        name: style.name.clone(),
        settings,
        type_overrides: BTreeMap::new(),
    });
    Ok(())
}

/// The dimension styles, after the blocks their arrowheads may use.
pub(super) fn read_styles(
    drawing: &IfccadDocument,
    document: &mut Document,
    names: &mut Names,
    losses: &mut Losses,
) -> Result<(), Error> {
    for style in &drawing.dimension_styles {
        if !style.type_overrides.is_empty() {
            losses.note(format!(
                "per-kind settings of dimension style {}",
                style.name
            ));
        }
        let mut converted = style_in(&style.name, &style.settings, names, document);
        let annotation_sizing = matches!(
            style.settings.presentation_scale,
            DimensionPresentationScale::ByAnnotationScale { .. }
        );
        if style.annotative != annotation_sizing {
            losses.note(format!(
                "dimension style {} sizing intent conflicts with its saved annotative flag in CAD",
                style.name
            ));
        }
        converted.annotative = style.annotative;
        converted.dimldrblk = leader::arrow_in(style.leader_arrow, names, document)?;
        let existing = document.dim_styles.get(&style.name).map(|v| v.handle);
        converted.handle =
            names
                .identities
                .place(document, Domain::DimensionStyle, style.id.0, existing);
        document.dim_styles.add_or_replace(converted);
        names.dim_styles.insert(
            style.id,
            (
                style.name.clone(),
                style.settings.clone(),
                style.type_overrides.clone(),
            ),
        );
    }
    Ok(())
}

// ---------------------------------------------------------------- dimensions

pub(super) fn dimension_out(
    writer: &mut Writer,
    dimension: &Dimension,
) -> Option<IfccadEntityKind> {
    let base = dimension.base();
    let (first, second, line, rotation, oblique) = match dimension {
        Dimension::Linear(d) => (
            d.first_point,
            d.second_point,
            d.definition_point,
            Some(d.rotation),
            d.ext_line_rotation,
        ),
        Dimension::Aligned(d) => (
            d.first_point,
            d.second_point,
            d.definition_point,
            None,
            d.ext_line_rotation,
        ),
        Dimension::Angular2Ln(d) => (Vector3::ZERO, Vector3::ZERO, d.dimension_arc, None, 0.),
        Dimension::Ordinate(d) => (Vector3::ZERO, Vector3::ZERO, d.leader_endpoint, None, 0.),
        Dimension::LargeRadial(d) => (Vector3::ZERO, Vector3::ZERO, d.override_center, None, 0.),
        Dimension::Radius(_) | Dimension::Diameter(_) if base.text_user_positioned => (
            Vector3::ZERO,
            Vector3::ZERO,
            ocs_to_world(base.text_middle_point, base.normal),
            None,
            0.,
        ),
        _ => (
            Vector3::ZERO,
            Vector3::ZERO,
            dimension.definition_point(),
            None,
            0.0,
        ),
    };
    write_style(writer, &base.style_name).ok()?;
    let key = name_key(&base.style_name);
    let key = match writer.dim_styles.contains_key(&key) {
        true => key,
        false => "standard".to_string(),
    };
    let (style_id, base_settings) = writer.dim_styles.get(&key)?.clone();
    let document = writer.document;
    let style = document
        .dim_styles
        .iter()
        .find(|s| name_key(&s.name) == key)?;

    let normal = base.normal;
    let origin = to_ocs(line, normal);
    if !matches!(dimension, Dimension::Linear(_) | Dimension::Aligned(_))
        && base.text_user_positioned
        && base.text_middle_point.z != origin.z
    {
        writer
            .losses
            .note("dimension text lies outside its representable presentation plane");
        return None;
    }
    let local = |point: Vector3| {
        let p = to_ocs(point, normal);
        [p.x - origin.x, p.y - origin.y, p.z - origin.z]
    };
    let definition = if !matches!(dimension, Dimension::Linear(_) | Dimension::Aligned(_)) {
        match super::dimension_kinds::from_cad(dimension, &local) {
            Some(v) => v,
            None => {
                writer
                    .losses
                    .note("unsupported dimension interval, sector or spatial reference state");
                return None;
            }
        }
    } else {
        match rotation {
            Some(angle) => DimensionDefinition::Linear {
                first_point: local(first),
                second_point: local(second),
                direction_angle: angle,
                dimension_line_point: [0.0, 0.0],
                extension_direction_angle: (oblique != 0.0).then_some(angle + oblique),
            },
            None => {
                if oblique != 0.0 {
                    writer
                        .losses
                        .note("oblique extension lines of aligned dimensions");
                }
                DimensionDefinition::Aligned {
                    first_point: local(first),
                    second_point: local(second),
                    dimension_line_point: [0.0, 0.0],
                    extension_direction_angle: None,
                }
            }
        }
    };
    validate_dimension_definition(&definition).ok()?;
    let text_placement = match base.text_user_positioned {
        true => DimensionTextPlacement::Explicit {
            position: [
                base.text_middle_point.x - origin.x,
                base.text_middle_point.y - origin.y,
            ],
            rotation: base.text_rotation,
            attachment: attachment_out(base.attachment_point),
        },
        false => DimensionTextPlacement::StyleDriven,
    };
    if validate_dimension_text_placement(&text_placement).is_err() {
        return None;
    }

    // Own overrides: the style's settings against those with the DSTYLE
    // record applied, plus what CAD keeps on the entity.
    let effective_style = with_overrides(style, &base.common);
    let mut effective = match overrides_record(style, &effective_style) {
        None => base_settings.clone(),
        Some(_) => {
            // The style's own losses were reported with the style.
            let losses = std::mem::take(&mut writer.losses);
            let settings = settings_out(&effective_style, writer);
            writer.losses = losses;
            settings?
        }
    };
    effective.arrows.flip_first = base.flip_arrow1;
    effective.arrows.flip_second = base.flip_arrow2;
    effective.text.line_spacing = match base.line_spacing_style {
        2 => DimensionLineSpacing::Exact {
            factor: base.line_spacing_factor,
        },
        _ => DimensionLineSpacing::AtLeast {
            factor: base.line_spacing_factor,
        },
    };
    let overrides = overrides_between(&base_settings, &effective);
    if base.horizontal_direction != 0.0 {
        writer.losses.note("dimension text direction");
    }
    if let Ok(measurement) = evaluate_dimension(&definition) {
        let measured = measured(measurement);
        let given = base.actual_measurement;
        if (given - measured).abs() > 1e-9 * measured.abs().max(1.0) {
            writer.losses.note("the measurement a dimension gives");
        }
    }
    let mut unsaid = Losses::default();
    let associations = associations_out(document, dimension, &mut unsaid);
    let unsaid = unsaid.take_messages();
    if !unsaid.is_empty() {
        let own = base.common.handle;
        let links = (document.objects.iter())
            .filter(|(_, object)| associated_dimension(object) == Some(own))
            .map(|(handle, _)| (*handle, unsaid.join("; ")));
        writer.refused.extend(links);
    }
    if !associations.is_empty() {
        writer
            .dimension_sources
            .insert(base.common.handle, associations);
    }
    Some(IfccadEntityKind::Dimension(Box::new(IfccadDimension {
        annotation: None,
        placement: placement_out(origin, normal, 0.0),
        style_id,
        definition,
        text_placement,
        label: label_out(base.text_override()),
        overrides,
        associations: Vec::new(),
        ifc_xref_anchors: Vec::new(),
        graphics: None,
    })))
}

fn measured(measurement: DimensionMeasurement) -> f64 {
    match measurement {
        DimensionMeasurement::Distance(value) | DimensionMeasurement::Angle(value) => value,
    }
}

pub(super) fn dimension_in(
    source: &IfccadDimension,
    document: &Document,
    names: &Names,
    losses: &mut Losses,
) -> Option<EntityType> {
    let (style_name, base_settings, kinds) = names.dim_styles.get(&source.style_id)?;
    let (origin, normal, frame) = placement_in(&source.placement);
    let (sin, cos) = frame.sin_cos();
    // Frame coordinates to the OCS of the normal, then to the world.
    let ocs = |[u, v, w]: [f64; 3]| {
        Vector3::new(
            origin.x + u * cos - v * sin,
            origin.y + u * sin + v * cos,
            origin.z + w,
        )
    };
    let world = |p: [f64; 3]| ocs_to_world(ocs(p), normal);
    let (line, _) = match &source.definition {
        DimensionDefinition::Linear {
            dimension_line_point,
            extension_direction_angle,
            ..
        }
        | DimensionDefinition::Aligned {
            dimension_line_point,
            extension_direction_angle,
            ..
        } => (*dimension_line_point, *extension_direction_angle),
        _ => ([0.0, 0.0], None),
    };
    let line = world([line[0], line[1], 0.0]);
    let mut dimension = match &source.definition {
        DimensionDefinition::Linear {
            first_point,
            second_point,
            direction_angle,
            extension_direction_angle,
            ..
        } => {
            let mut d = DimensionLinear::new(world(*first_point), world(*second_point));
            d.definition_point = line;
            d.rotation = direction_angle + frame;
            d.ext_line_rotation =
                extension_direction_angle.map_or(0.0, |angle| angle - direction_angle);
            Dimension::Linear(d)
        }
        DimensionDefinition::Aligned {
            first_point,
            second_point,
            ..
        } => {
            let mut d = DimensionAligned::new(world(*first_point), world(*second_point));
            d.definition_point = line;
            Dimension::Aligned(d)
        }
        _ => super::dimension_kinds::into_cad(&source.definition, &world, frame)?,
    };
    let kind = source.definition.kind();
    let effective = resolve_dimension_settings(base_settings, kind, kinds, &source.overrides);
    if !matches!(
        source.definition,
        DimensionDefinition::Linear { .. } | DimensionDefinition::Aligned { .. }
    ) {
        let inherited = resolve_dimension_settings(base_settings, kind, kinds, &Default::default());
        if overrides_between(&inherited, &effective) != source.overrides {
            losses
                .note("dimension authored override presence normalized; effective values retained");
        }
    }
    let dimension_point = dimension.definition_point();
    let base = dimension.base_mut();
    base.style_name = style_name.clone();
    base.normal = normal;
    base.definition_point = dimension_point;
    if let Ok(measurement) = evaluate_dimension(&source.definition) {
        base.actual_measurement = measured(measurement);
    }
    base.set_text_override(label_in(&source.label));
    if let DimensionTextPlacement::Explicit {
        position,
        rotation,
        attachment,
    } = &source.text_placement
    {
        base.text_middle_point = ocs([position[0], position[1], 0.0]);
        base.text_user_positioned = true;
        base.text_rotation = *rotation;
        base.attachment_point = attachment_in(*attachment);
    }
    base.flip_arrow1 = effective.arrows.flip_first;
    base.flip_arrow2 = effective.arrows.flip_second;
    (base.line_spacing_style, base.line_spacing_factor) = match effective.text.line_spacing {
        DimensionLineSpacing::AtLeast { factor } => (1, factor),
        DimensionLineSpacing::Exact { factor } => (2, factor),
    };
    let style = document.dim_styles.get(style_name)?;
    let effective_style = style_in(style_name, &effective, names, document);
    if let Some(record) = overrides_record(style, &effective_style) {
        base.common.extended_data.upsert_record(record);
    }
    Some(EntityType::Dimension(Box::new(dimension)))
}

/// The settings that differ between `base` and `effective`, as overrides.
pub(super) fn overrides_between(
    base: &IfccadDimensionSettings,
    effective: &IfccadDimensionSettings,
) -> IfccadDimensionOverrides {
    let mut o = IfccadDimensionOverrides::default();
    macro_rules! differ {
        ($($($field:ident).+),+ $(,)?) => { $(
            if base.$($field).+ != effective.$($field).+ {
                o.$($field).+ = Some(effective.$($field).+.clone());
            }
        )+ };
    }
    differ!(
        dimension_line.appearance.color,
        dimension_line.appearance.opacity,
        dimension_line.appearance.line_pattern,
        dimension_line.appearance.line_weight,
        dimension_line.extension,
        dimension_line.suppress_first,
        dimension_line.suppress_second,
        extension_lines.first.appearance.color,
        extension_lines.first.appearance.opacity,
        extension_lines.first.appearance.line_pattern,
        extension_lines.first.appearance.line_weight,
        extension_lines.first.offset,
        extension_lines.first.extension,
        extension_lines.first.suppressed,
        extension_lines.first.length,
        extension_lines.second.appearance.color,
        extension_lines.second.appearance.opacity,
        extension_lines.second.appearance.line_pattern,
        extension_lines.second.appearance.line_weight,
        extension_lines.second.offset,
        extension_lines.second.extension,
        extension_lines.second.suppressed,
        extension_lines.second.length,
        arrows.first,
        arrows.second,
        arrows.size,
        arrows.tick_size,
        arrows.flip_first,
        arrows.flip_second,
        arrows.center_mark,
        text.appearance.color,
        text.appearance.opacity,
        text.appearance.line_pattern,
        text.appearance.line_weight,
        text.style,
        text.height,
        text.attachment,
        text.inside_orientation,
        text.outside_orientation,
        text.gap,
        text.movement,
        text.line_spacing,
        text.background,
        fit.preferred_placement,
        fit.force_text_inside,
        fit.keep_dimension_line_outside,
        numbers.primary.measurement_factor,
        numbers.primary.application,
        numbers.primary.format,
        numbers.primary.angle_format,
        numbers.primary.precision,
        numbers.primary.decimal_separator,
        numbers.primary.rounding_increment,
        numbers.primary.zero_suppression,
        numbers.primary.prefix,
        numbers.primary.suffix,
        numbers.primary.arc_symbol,
        numbers.primary.fraction_layout,
        numbers.primary.fraction_scale,
    );
    if base.numbers.alternate != effective.numbers.alternate {
        o.numbers.alternate = Some(match &effective.numbers.alternate {
            Some(alternate) => DimensionAlternateChoice::Enabled(alternate.clone()),
            None => DimensionAlternateChoice::None,
        });
    }
    if base.numbers.tolerance != effective.numbers.tolerance {
        o.numbers.tolerance = Some(effective.numbers.tolerance.clone());
    }
    if base.presentation_scale != effective.presentation_scale {
        o.presentation_scale = Some(effective.presentation_scale);
    }
    o
}

fn label_out(text: Option<&str>) -> DimensionLabel {
    let text = match text {
        None | Some("") | Some("<>") => return DimensionLabel::Generated,
        Some(" ") => return DimensionLabel::Suppressed,
        Some(text) => text,
    };
    let literal = |text: &str| {
        DimensionLabelPart::Literal(vec![TextRun {
            text: text.to_string(),
            underline: false,
            overline: false,
            strike_through: false,
        }])
    };
    let mut parts = Vec::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("<>") {
        if !before.is_empty() {
            parts.push(literal(before));
        }
        parts.push(DimensionLabelPart::Measurement);
        rest = after;
    }
    if !rest.is_empty() {
        parts.push(literal(rest));
    }
    DimensionLabel::Template(parts)
}

fn label_in(label: &DimensionLabel) -> Option<String> {
    match label {
        DimensionLabel::Generated => None,
        DimensionLabel::Suppressed => Some(" ".to_string()),
        DimensionLabel::Template(parts) => Some(
            parts
                .iter()
                .map(|part| match part {
                    DimensionLabelPart::Measurement => "<>".to_string(),
                    DimensionLabelPart::Literal(runs) => {
                        runs.iter().map(|run| run.text.as_str()).collect()
                    }
                })
                .collect(),
        ),
    }
}

fn attachment_out(point: AttachmentPointType) -> MTextAttachment {
    match point {
        AttachmentPointType::TopLeft => MTextAttachment::TopLeft,
        AttachmentPointType::TopCenter => MTextAttachment::TopCenter,
        AttachmentPointType::TopRight => MTextAttachment::TopRight,
        AttachmentPointType::MiddleLeft => MTextAttachment::MiddleLeft,
        AttachmentPointType::MiddleCenter => MTextAttachment::MiddleCenter,
        AttachmentPointType::MiddleRight => MTextAttachment::MiddleRight,
        AttachmentPointType::BottomLeft => MTextAttachment::BottomLeft,
        AttachmentPointType::BottomCenter => MTextAttachment::BottomCenter,
        AttachmentPointType::BottomRight => MTextAttachment::BottomRight,
    }
}

fn attachment_in(attachment: MTextAttachment) -> AttachmentPointType {
    match attachment {
        MTextAttachment::TopLeft => AttachmentPointType::TopLeft,
        MTextAttachment::TopCenter => AttachmentPointType::TopCenter,
        MTextAttachment::TopRight => AttachmentPointType::TopRight,
        MTextAttachment::MiddleLeft => AttachmentPointType::MiddleLeft,
        MTextAttachment::MiddleCenter => AttachmentPointType::MiddleCenter,
        MTextAttachment::MiddleRight => AttachmentPointType::MiddleRight,
        MTextAttachment::BottomLeft => AttachmentPointType::BottomLeft,
        MTextAttachment::BottomCenter => AttachmentPointType::BottomCenter,
        MTextAttachment::BottomRight => AttachmentPointType::BottomRight,
    }
}

/// An OCS point in world coordinates.
fn ocs_to_world(point: Vector3, normal: Vector3) -> Vector3 {
    Matrix3::arbitrary_axis(normal).transform_point(point)
}

// ---------------------------------------------------------------- associations

type PointLink = (DimensionRole, Handle, DimensionPointSelector);

fn association(object: &ObjectType) -> Option<&AssocDimensionAssociation> {
    let ObjectType::Associative(object) = object else {
        return None;
    };
    match &object.data {
        AssociativeData::DimensionAssociation(association) => Some(association),
        _ => None,
    }
}

/// The dimension whose DIMASSOC `object` is.
pub(super) fn associated_dimension(object: &ObjectType) -> Option<Handle> {
    association(object).map(|association| association.dimension)
}

/// The DIMASSOCs of the dimensions in `ids`, whose export says what of them it
/// left out.
pub(super) fn held_associations<'a>(
    document: &'a Document,
    ids: &'a HashMap<Handle, u64>,
) -> impl Iterator<Item = Handle> + 'a {
    (document.objects.iter())
        .filter(|(_, object)| associated_dimension(object).is_some_and(|d| ids.contains_key(&d)))
        .map(|(handle, _)| *handle)
}

/// Whether `kept`, an object as the CAD file had it, takes its place. A
/// DIMASSOC then replaces the one read for its dimension, but gives way when
/// the drawing has associated the dimension otherwise since.
pub(super) fn take_association(document: &mut Document, kept: &ObjectType) -> bool {
    let Some(kept) = association(kept) else {
        return true;
    };
    let read = (document.objects.iter())
        .filter_map(|(handle, object)| Some((*handle, association(object)?)))
        .find(|(_, read)| read.dimension == kept.dimension);
    let Some((handle, read)) = read else {
        return true;
    };
    let Some(EntityType::Dimension(dimension)) = document.get_entity(kept.dimension) else {
        return true;
    };
    let losses = &mut Losses::default();
    let known = point_links(document, dimension, kept, losses);
    let agrees =
        (point_links(document, dimension, read, losses).iter()).all(|link| known.contains(link));
    if agrees {
        document.objects.remove(&handle);
    }
    agrees
}

/// A dimension's point associations: role, source entity and the point of
/// it, from the dimension's DIMASSOC object.
fn associations_out(
    document: &Document,
    dimension: &Dimension,
    losses: &mut Losses,
) -> Vec<PointLink> {
    let handle = dimension.base().common.handle;
    let mut associations = (document.objects.values())
        .filter_map(association)
        .filter(|association| association.dimension == handle);
    let Some(association) = associations.next() else {
        return Vec::new();
    };
    if associations.next().is_some() {
        losses.note("unsupported chained dimension association");
        return Vec::new();
    }
    point_links(document, dimension, association, losses)
}

fn point_links(
    document: &Document,
    dimension: &Dimension,
    association: &AssocDimensionAssociation,
    losses: &mut Losses,
) -> Vec<PointLink> {
    if association.trans_space || association.rotated_type != 0 {
        losses.note("unsupported trans-space or rotated dimension association");
        return Vec::new();
    }
    let mut out = Vec::new();
    for (slot, references) in association.references.iter().enumerate() {
        if references.is_empty() {
            continue;
        }
        if association.associativity & (1 << slot) == 0 {
            losses.note("dimension association references in an inactive slot");
            continue;
        }
        let [reference] = references.as_slice() else {
            losses.note("chained dimension point references");
            continue;
        };
        if super::ifc_anchors::placement(document, reference).is_some() {
            continue;
        }
        if reference.class_name != "AcDbOsnapPointRef"
            || !reference.xref_paths.is_empty()
            || !reference.intersection_objects.is_empty()
            || !reference.intersection_xref_paths.is_empty()
            || reference.has_last_point_reference
            || !matches!(reference.main_subent_type, 0 | 1)
        {
            losses.note("unsupported dimension point reference path, class or subentity state");
            continue;
        }
        let [source] = reference.xrefs.as_slice() else {
            losses.note("dimension point reference without one direct source");
            continue;
        };
        // A vertex reference identifies a stable endpoint even after editing
        // the source leaves its cached osnap_point stale. Unspecified legacy
        // references still need an unambiguous stored endpoint coordinate.
        let selector = match (
            reference.osnap_type,
            reference.main_subent_type,
            reference.main_gs_marker,
            document.get_entity(*source),
        ) {
            (13, 0 | 1, 0, Some(EntityType::Line(_))) | (1, 1, 0, Some(EntityType::Line(_))) => {
                DimensionPointSelector::Start
            }
            (1, 1, 1, Some(EntityType::Line(_))) => DimensionPointSelector::End,
            (1, 0, 0, Some(EntityType::Line(line))) if reference.osnap_point == line.start => {
                DimensionPointSelector::Start
            }
            (1, 0, 0, Some(EntityType::Line(line))) if reference.osnap_point == line.end => {
                DimensionPointSelector::End
            }
            (3, 0 | 1, 0, Some(EntityType::Circle(_) | EntityType::Arc(_))) => {
                DimensionPointSelector::Center
            }
            (4, 0 | 1, 0, Some(EntityType::Point(_))) => DimensionPointSelector::Position,
            _ => {
                losses.note("unsupported or ambiguous dimension source selector");
                continue;
            }
        };
        let role = match (dimension, slot) {
            (Dimension::Linear(_) | Dimension::Aligned(_), 0) => DimensionRole::FirstPoint,
            (Dimension::Linear(_) | Dimension::Aligned(_), 1) => DimensionRole::SecondPoint,
            (Dimension::Radius(_) | Dimension::LargeRadial(_), 0) => DimensionRole::CurvePoint,
            (Dimension::Radius(_) | Dimension::LargeRadial(_), 1) => DimensionRole::Center,
            (Dimension::Diameter(_), 0) => DimensionRole::FirstDiameterPoint,
            (Dimension::Diameter(_), 1) => DimensionRole::SecondDiameterPoint,
            (Dimension::Angular2Ln(_), 0) => DimensionRole::Line1Start,
            (Dimension::Angular2Ln(_), 1) => DimensionRole::Line1End,
            (Dimension::Angular2Ln(_), 2) => DimensionRole::Line2Start,
            (Dimension::Angular2Ln(_), 3) => DimensionRole::Line2End,
            (Dimension::Angular3Pt(_), 0) => DimensionRole::FirstLegPoint,
            (Dimension::Angular3Pt(_), 1) => DimensionRole::SecondLegPoint,
            (Dimension::Angular3Pt(_), 2) => DimensionRole::Vertex,
            (Dimension::Ordinate(_), 0) => DimensionRole::Origin,
            (Dimension::Ordinate(_), 1) => DimensionRole::FeaturePoint,
            (Dimension::Arc(_), 1) => DimensionRole::Center,
            (Dimension::Arc(_), 2) => DimensionRole::ArcStart,
            (Dimension::Arc(_), 3) => DimensionRole::ArcEnd,
            _ => {
                losses.note("unsupported dimension association role");
                continue;
            }
        };
        out.push((role, *source, selector));
    }
    out
}

/// Point each dimension at its source entities, the ones in its scope.
pub(super) fn link_associations(
    entities: &mut [IfccadEntity],
    ids: &HashMap<Handle, u64>,
    sources: &HashMap<Handle, Vec<(DimensionRole, Handle, DimensionPointSelector)>>,
    losses: &mut Losses,
) {
    let scope: HashSet<u64> = entities.iter().map(IfccadEntity::id).collect();
    let here: HashMap<Handle, u64> = ids
        .iter()
        .filter(|(_, id)| scope.contains(id))
        .map(|(handle, id)| (*handle, *id))
        .collect();
    let by_id: HashMap<u64, Handle> = here.iter().map(|(handle, id)| (*id, *handle)).collect();
    for entity in entities {
        let IfccadEntity::Native(IfccadNativeEntity {
            id,
            kind: IfccadEntityKind::Dimension(dimension),
            ..
        }) = entity
        else {
            continue;
        };
        let Some(links) = by_id.get(id).and_then(|handle| sources.get(handle)) else {
            continue;
        };
        dimension.associations = links
            .iter()
            .filter_map(|(role, source, selector)| {
                let Some(source_entity_id) = here.get(source).copied() else {
                    losses.note("dimension source was omitted or belongs to another owner");
                    return None;
                };
                Some(IfccadDimensionAssociation {
                    role: *role,
                    source_entity_id,
                    selector: *selector,
                })
            })
            .collect();
    }
}

/// DIMASSOC objects for the dimensions read with point associations.
pub(super) fn associations_in(
    drawing: &IfccadDocument,
    document: &mut Document,
    handles: &HashMap<u64, Handle>,
    losses: &mut Losses,
) -> Result<(), Error> {
    let mut issued_ifc_lines = super::ifc_anchors::IssuedLines::default();
    let scopes = drawing.blocks.iter().map(|block| &block.entities);
    let papers = drawing.paper_layouts.iter().map(|paper| &paper.entities);
    for entity in scopes
        .chain(papers)
        .chain([&drawing.model.entities])
        .flatten()
    {
        let Some(IfccadNativeEntity {
            id,
            kind: IfccadEntityKind::Dimension(dimension),
            ..
        }) = entity.as_native()
        else {
            continue;
        };
        let Some(handle) = handles.get(id).copied() else {
            continue;
        };
        let mut association = AssocDimensionAssociation {
            dimension: handle,
            ..Default::default()
        };
        for link in &dimension.associations {
            let Some(source) = handles.get(&link.source_entity_id).copied() else {
                losses.note("dimension source entity was not converted");
                continue;
            };
            let (osnap_type, osnap_point, main_subent_type, main_gs_marker) =
                match (link.selector, document.get_entity(source)) {
                    // Vertex markers distinguish both ends of the same source in
                    // the shared editor's associative refresh path.
                    (DimensionPointSelector::Start, Some(EntityType::Line(line))) => {
                        (13, line.start, 1, 0)
                    }
                    (DimensionPointSelector::End, Some(EntityType::Line(line))) => {
                        (1, line.end, 1, 1)
                    }
                    (DimensionPointSelector::Center, Some(EntityType::Circle(circle))) => {
                        (3, ocs_to_world(circle.center, circle.normal), 0, 0)
                    }
                    (DimensionPointSelector::Center, Some(EntityType::Arc(arc))) => {
                        (3, ocs_to_world(arc.center, arc.normal), 0, 0)
                    }
                    (DimensionPointSelector::Position, Some(EntityType::Point(point))) => {
                        (4, point.location, 0, 0)
                    }
                    _ => {
                        losses.note("unsupported dimension source selector");
                        continue;
                    }
                };
            let slot = match link.role {
                DimensionRole::FirstPoint
                | DimensionRole::CurvePoint
                | DimensionRole::FirstDiameterPoint
                | DimensionRole::Line1Start
                | DimensionRole::FirstLegPoint
                | DimensionRole::Origin => 0,
                DimensionRole::SecondPoint
                | DimensionRole::SecondDiameterPoint
                | DimensionRole::Line1End
                | DimensionRole::SecondLegPoint
                | DimensionRole::FeaturePoint
                | DimensionRole::Center => 1,
                DimensionRole::Line2Start | DimensionRole::Vertex | DimensionRole::ArcStart => 2,
                DimensionRole::Line2End | DimensionRole::ArcEnd => 3,
            };
            association.associativity |= 1 << slot;
            association.references[slot].push(AssocDimensionReference {
                class_name: "AcDbOsnapPointRef".to_string(),
                osnap_type,
                xrefs: vec![source],
                osnap_point,
                main_subent_type,
                main_gs_marker,
                ..Default::default()
            });
        }
        for anchor in &dimension.ifc_xref_anchors {
            issued_ifc_lines.check(drawing, anchor)?;
            let (slot, reference) = super::ifc_anchors::to_cad(dimension, anchor, handles)?;
            association.associativity |= 1 << slot;
            association.references[slot].push(reference);
        }
        if association.associativity == 0 {
            continue;
        }
        let mut object = AssociativeObject::new("DIMASSOC", "AcDbDimAssoc");
        object.handle = document.allocate_handle();
        object.owner = handle;
        object.data = AssociativeData::DimensionAssociation(association);
        document
            .objects
            .insert(object.handle, ObjectType::Associative(object));
    }
    Ok(())
}
