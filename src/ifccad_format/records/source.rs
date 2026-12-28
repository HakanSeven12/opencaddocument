//! What a stored value follows from, in names and spellings of our own.
//!
//! A drawing holds a digest of these lines. They are part of the format:
//! another name, order or spelling, and the values in the files that are
//! there no longer count. The types they are read from may change freely. A
//! value that is not set gives no line, so one can be added later. A style or
//! scale goes by its name: its number may change with every opening.
use ifccad::dimension::{
    DimensionArcSpan as Span, DimensionDefinition as Definition, DimensionLabel,
    DimensionLabelPart, DimensionOrdinateMode, DimensionRaySign, DimensionTextPlacement,
    DimensionTraversal,
};
use ifccad::text::{
    CharacterFormat, MTextColumnHeight, MTextColumns, MTextFlow, MTextInline, ParagraphFormat,
    TextHeight, TextHorizontalAlignment, TextLayout, TextLineSpacing, TextPosition, TextRun,
    TextStackKind, TextVerticalAlignment,
};
use ifccad::{
    IfccadColor, IfccadDimension, IfccadDimensionGraphicsKind as Part, IfccadDocument, IfccadMText,
    IfccadMTextAnnotationContext, IfccadPlacement, IfccadSpline, IfccadSplineDefinition,
    IfccadText, IfccadTextStyleId,
};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fmt::Display;

/// The names of what an entity refers to, by the numbers it does so with.
pub(super) struct Names<'a> {
    text_styles: HashMap<u64, &'a str>,
    dimension_styles: HashMap<u64, &'a str>,
    scales: HashMap<u64, &'a str>,
}

impl<'a> Names<'a> {
    pub(super) fn new(drawing: &'a IfccadDocument) -> Self {
        let text_styles = drawing.text_styles.iter();
        let dimension_styles = drawing.dimension_styles.iter();
        let scales = drawing.annotation_scales.iter();
        Self {
            text_styles: (text_styles.map(|style| (style.id.0, &*style.name))).collect(),
            dimension_styles: (dimension_styles.map(|style| (style.id.0, &*style.name))).collect(),
            scales: (scales.map(|scale| (scale.id.0, &*scale.name))).collect(),
        }
    }

    pub(super) fn scale(&self, id: u64) -> Option<&'a str> {
        self.scales.get(&id).copied()
    }

    pub(super) fn scale_named(&self, name: &str) -> Option<u64> {
        let mut scales = self.scales.iter();
        scales.find(|(_, own)| **own == name).map(|(id, _)| *id)
    }
}

pub(super) struct Source<'a> {
    names: &'a Names<'a>,
    lines: String,
}

impl<'a> Source<'a> {
    pub(super) fn new(names: &'a Names<'a>) -> Self {
        Self {
            names,
            lines: String::new(),
        }
    }

    pub(super) fn digest(&self) -> String {
        super::hex(&Sha256::digest(&self.lines)[..8])
    }

    fn line(&mut self, name: &str, value: impl Display) {
        self.lines.push_str(&format!("{name} {value}\n"));
    }

    /// With its length, so that no text can look like the next line.
    fn text(&mut self, name: &str, value: &str) {
        self.line(name, format_args!("{} {value}", value.len()));
    }

    /// By their bits: a number has one spelling, whatever writes it.
    fn numbers(&mut self, name: &str, values: &[f64]) {
        let bits = values.iter().map(|value| (value + 0.0).to_bits());
        let bits: Vec<_> = bits.map(|bits| format!("{bits:016x}")).collect();
        self.line(name, bits.join(" "));
    }

    fn number(&mut self, name: &str, value: impl Into<Option<f64>>) {
        if let Some(value) = value.into() {
            self.numbers(name, &[value]);
        }
    }

    fn flag(&mut self, name: &str, is_set: bool) {
        if is_set {
            self.line(name, "yes");
        }
    }

    fn text_style(&mut self, style: IfccadTextStyleId) {
        let style = self.names.text_styles.get(&style.0);
        self.text("style", style.copied().unwrap_or_default());
    }

    fn placement(&mut self, placement: &IfccadPlacement) {
        self.numbers("origin", &placement.origin);
        self.numbers("xAxis", &placement.x_axis);
        self.numbers("yAxis", &placement.y_axis);
    }

    fn runs(&mut self, runs: &[TextRun]) {
        let text: String = runs.iter().map(|run| run.text.as_str()).collect();
        self.text("text", &text);
    }

    pub(super) fn line_of_text(&mut self, text: &IfccadText) {
        self.text_style(text.style_id);
        self.placement(&text.placement);
        self.number("rotation", text.rotation);
        self.number("obliqueAngle", text.oblique_angle);
        self.flag("backward", text.backward);
        self.flag("upsideDown", text.upside_down);
        let (layout, height, width_factor, length) = match text.layout {
            TextLayout::Anchored {
                horizontal,
                vertical,
                height,
                width_factor,
            } => {
                let horizontal = match horizontal {
                    TextHorizontalAlignment::Left => "left",
                    TextHorizontalAlignment::Center => "center",
                    TextHorizontalAlignment::Right => "right",
                };
                self.line("horizontal", horizontal);
                let vertical = match vertical {
                    TextVerticalAlignment::Baseline => "baseline",
                    TextVerticalAlignment::Bottom => "bottom",
                    TextVerticalAlignment::Middle => "middle",
                    TextVerticalAlignment::Top => "top",
                };
                self.line("vertical", vertical);
                ("anchored", Some(height), Some(width_factor), None)
            }
            TextLayout::WholeTextMiddle {
                height,
                width_factor,
            } => ("middle", Some(height), Some(width_factor), None),
            TextLayout::Aligned {
                length,
                width_factor,
            } => ("aligned", None, Some(width_factor), Some(length)),
            TextLayout::Fit { length, height } => ("fit", Some(height), None, Some(length)),
        };
        self.line("layout", layout);
        self.number("height", height);
        self.number("widthFactor", width_factor);
        self.number("length", length);
        self.runs(&text.content);
    }

    /// What a paragraph text takes its size from. Where it stands and what
    /// colour it has do not matter to that.
    pub(super) fn paragraphs(&mut self, text: &IfccadMText) {
        self.text_style(text.style_id);
        self.number("height", text.height);
        self.number("wrapWidth", text.wrap_width);
        match text.flow {
            MTextFlow::Horizontal => {}
            MTextFlow::Vertical => self.line("flow", "vertical"),
            MTextFlow::ByStyle => self.line("flow", "byStyle"),
        }
        if let Some(columns) = &text.columns {
            self.columns(columns);
        }
        self.characters(&text.character_format);
        self.paragraph(&text.paragraph_format);
        for paragraph in &text.content {
            self.line("paragraph", "begin");
            self.characters(&paragraph.character_format);
            self.paragraph(&paragraph.paragraph_format);
            for inline in &paragraph.inlines {
                match inline {
                    MTextInline::Run {
                        text,
                        character_format,
                    } => {
                        self.characters(character_format);
                        self.text("text", text);
                    }
                    MTextInline::Tab => self.line("inline", "tab"),
                    MTextInline::LineBreak => self.line("inline", "lineBreak"),
                    MTextInline::ColumnBreak => self.line("inline", "columnBreak"),
                    MTextInline::Stack(stack) => {
                        self.characters(&stack.character_format);
                        let kind = match stack.stack_kind {
                            TextStackKind::Fraction => "fraction",
                            TextStackKind::DiagonalFraction => "diagonalFraction",
                            TextStackKind::Tolerance => "tolerance",
                            TextStackKind::DecimalTolerance => "decimalTolerance",
                        };
                        self.line("stack", kind);
                        self.number("textScale", stack.text_scale);
                        self.text("upper", &stack.upper);
                        self.text("lower", &stack.lower);
                    }
                }
            }
        }
    }

    fn columns(&mut self, columns: &MTextColumns) {
        let (kind, count, width, gutter, height) = match columns {
            MTextColumns::Static {
                count,
                column_width,
                gutter,
                column_height,
                ..
            } => ("static", *count, column_width, gutter, Some(*column_height)),
            MTextColumns::DynamicAutoHeight {
                column_width,
                gutter,
                column_height,
                current_column_count,
                ..
            } => (
                "autoHeight",
                *current_column_count,
                column_width,
                gutter,
                Some(*column_height),
            ),
            MTextColumns::DynamicManualHeight {
                column_width,
                gutter,
                column_heights,
                ..
            } => {
                for height in column_heights {
                    match height {
                        MTextColumnHeight::Fixed { distance } => {
                            self.number("manualHeight", *distance);
                        }
                        MTextColumnHeight::Auto => self.line("manualHeight", "auto"),
                    }
                }
                let count = column_heights.len() as u32;
                ("manualHeight", count, column_width, gutter, None)
            }
        };
        self.line("columns", format_args!("{kind} {count}"));
        self.numbers("columnWidth", &[*width, *gutter]);
        self.number("columnHeight", height);
    }

    fn characters(&mut self, format: &CharacterFormat<IfccadColor>) {
        if let Some(font) = &format.font {
            let names = [
                ("fontFamily", &font.family),
                ("fontFile", &font.cad_font_name),
                ("bigFontFile", &font.big_font_name),
            ];
            for (name, value) in names {
                if let Some(value) = value {
                    self.text(name, value);
                }
            }
            for (name, value) in [("bold", font.bold), ("italic", font.italic)] {
                if let Some(value) = value {
                    self.line(name, if value { "yes" } else { "no" });
                }
            }
        }
        match format.height {
            Some(TextHeight::Relative { factor }) => self.number("relativeHeight", factor),
            Some(TextHeight::Absolute { distance }) => self.number("absoluteHeight", distance),
            None => {}
        }
        self.number("widthFactor", format.width_factor);
        self.number("tracking", format.tracking);
        self.number("obliqueAngle", format.oblique_angle);
        if let Some(position) = format.position {
            let position = match position {
                TextPosition::Bottom => "bottom",
                TextPosition::Center => "center",
                TextPosition::Top => "top",
            };
            self.line("position", position);
        }
    }

    fn paragraph(&mut self, format: &ParagraphFormat) {
        self.number("leftIndent", format.left_indent_factor);
        self.number("rightIndent", format.right_indent_factor);
        self.number("firstLineIndent", format.first_line_indent_factor);
        self.number("spaceBefore", format.space_before);
        self.number("spaceAfter", format.space_after);
        match format.line_spacing {
            Some(TextLineSpacing::Exact { distance }) => self.number("exactSpacing", distance),
            Some(TextLineSpacing::AtLeast { distance }) => self.number("leastSpacing", distance),
            Some(TextLineSpacing::Multiple { factor }) => self.number("spacingFactor", factor),
            None => {}
        }
        for stop in format.tab_stops.iter().flatten() {
            self.number("tabStop", stop.position_factor);
        }
    }

    /// The room a paragraph text has at an annotation scale.
    pub(super) fn room(&mut self, context: &IfccadMTextAnnotationContext) {
        let room = [context.rectangle_width, context.rectangle_height];
        self.numbers("room", &room);
        if let Some(columns) = &context.columns {
            self.line("roomColumns", columns.count);
            self.numbers("roomColumnWidth", &[columns.width, columns.gutter]);
            self.numbers("roomColumnHeights", &columns.heights);
        }
    }

    /// What a dimension measures, what its text says and how it is drawn. The
    /// settings it has of its own show in the picture.
    pub(super) fn dimension(&mut self, dimension: &IfccadDimension) {
        let style = self.names.dimension_styles.get(&dimension.style_id.0);
        self.text("style", style.copied().unwrap_or_default());
        self.placement(&dimension.placement);
        self.definition(&dimension.definition);
        match &dimension.text_placement {
            DimensionTextPlacement::StyleDriven => {}
            DimensionTextPlacement::Explicit {
                position, rotation, ..
            } => {
                self.numbers("textPosition", position);
                self.number("textRotation", *rotation);
            }
        }
        match &dimension.label {
            DimensionLabel::Generated => {}
            DimensionLabel::Suppressed => self.line("label", "none"),
            DimensionLabel::Template(parts) => {
                for part in parts {
                    match part {
                        DimensionLabelPart::Literal(runs) => self.runs(runs),
                        DimensionLabelPart::Measurement => self.line("label", "measurement"),
                    }
                }
            }
        }
        for part in dimension.graphics.iter().flat_map(|picture| &picture.parts) {
            match &part.kind {
                Part::Text(text) => self.line_of_text(text),
                Part::MText(text) => {
                    self.placement(&text.placement);
                    self.paragraphs(text);
                }
                _ => {}
            }
        }
    }

    fn traversal(&mut self, traversal: &DimensionTraversal) {
        match traversal {
            DimensionTraversal::Counterclockwise => {}
            DimensionTraversal::Clockwise => self.line("traversal", "clockwise"),
        }
    }

    fn definition(&mut self, definition: &Definition) {
        match definition {
            Definition::Linear {
                first_point,
                second_point,
                direction_angle,
                dimension_line_point,
                extension_direction_angle,
            } => {
                self.line("measures", "linear");
                self.numbers("firstPoint", first_point);
                self.numbers("secondPoint", second_point);
                self.number("direction", *direction_angle);
                self.numbers("linePoint", dimension_line_point);
                self.number("extensionDirection", *extension_direction_angle);
            }
            Definition::Aligned {
                first_point,
                second_point,
                dimension_line_point,
                extension_direction_angle,
            } => {
                self.line("measures", "aligned");
                self.numbers("firstPoint", first_point);
                self.numbers("secondPoint", second_point);
                self.numbers("linePoint", dimension_line_point);
                self.number("extensionDirection", *extension_direction_angle);
            }
            Definition::AngularTwoLines {
                line1_start,
                line1_end,
                line2_start,
                line2_end,
                ray1_sign,
                ray2_sign,
                traversal,
                dimension_arc_point,
            } => {
                self.line("measures", "angleOfLines");
                self.numbers("firstStart", line1_start);
                self.numbers("firstEnd", line1_end);
                self.numbers("secondStart", line2_start);
                self.numbers("secondEnd", line2_end);
                self.flag("firstNegative", *ray1_sign == DimensionRaySign::Negative);
                self.flag("secondNegative", *ray2_sign == DimensionRaySign::Negative);
                self.traversal(traversal);
                self.numbers("arcPoint", dimension_arc_point);
            }
            Definition::AngularThreePoints {
                vertex,
                first_point,
                second_point,
                traversal,
                dimension_arc_point,
            } => {
                self.line("measures", "angleOfPoints");
                self.numbers("vertex", vertex);
                self.numbers("firstPoint", first_point);
                self.numbers("secondPoint", second_point);
                self.traversal(traversal);
                self.numbers("arcPoint", dimension_arc_point);
            }
            Definition::Radius {
                center,
                curve_point,
                leader_length,
            } => {
                self.line("measures", "radius");
                self.numbers("center", center);
                self.numbers("curvePoint", curve_point);
                self.number("leaderLength", *leader_length);
            }
            Definition::Diameter {
                first_diameter_point,
                second_diameter_point,
                leader_length,
            } => {
                self.line("measures", "diameter");
                self.numbers("firstPoint", first_diameter_point);
                self.numbers("secondPoint", second_diameter_point);
                self.number("leaderLength", *leader_length);
            }
            Definition::Ordinate {
                origin,
                feature_point,
                axis_angle,
                leader_end,
                value_mode,
            } => {
                self.line("measures", "ordinate");
                self.numbers("zeroPoint", origin);
                self.numbers("featurePoint", feature_point);
                self.number("axis", *axis_angle);
                self.numbers("leaderEnd", leader_end);
                self.flag("signed", *value_mode == DimensionOrdinateMode::Signed);
            }
            Definition::ArcLength {
                center,
                radius,
                start_parameter,
                sweep,
                dimension_arc_point,
                leader,
            } => {
                self.line("measures", "arcLength");
                self.numbers("center", center);
                self.number("radius", *radius);
                self.number("start", *start_parameter);
                match sweep {
                    Span::Partial { radians } => self.number("sweep", *radians),
                    Span::Full { traversal } => {
                        self.line("sweep", "full");
                        self.traversal(traversal);
                    }
                }
                self.numbers("arcPoint", dimension_arc_point);
                if let Some(leader) = leader {
                    self.numbers("leaderStart", &leader.start);
                    self.numbers("leaderEnd", &leader.end);
                }
            }
            Definition::JoggedRadius {
                center,
                curve_point,
                display_center,
                jog_point,
                jog_angle,
            } => {
                self.line("measures", "joggedRadius");
                self.numbers("center", center);
                self.numbers("curvePoint", curve_point);
                self.numbers("displayCenter", display_center);
                self.numbers("jogPoint", jog_point);
                self.number("jogAngle", *jog_angle);
            }
        }
    }

    /// The control points of a spline that has them.
    pub(super) fn spline(&mut self, spline: &IfccadSpline) -> Option<()> {
        use ifccad::geometry_kernel::SplineKnots::{Full, PeriodicCycle};
        let IfccadSplineDefinition::Control { basis, .. } = &spline.definition else {
            return None;
        };
        self.line("degree", basis.degree);
        match &basis.knots {
            Full(knots) => self.numbers("knots", knots),
            PeriodicCycle(knots) => self.numbers("periodicKnots", knots),
        }
        self.numbers("points", basis.points.as_flattened());
        if let Some(weights) = &basis.weights {
            self.numbers("weights", weights);
        }
        Some(())
    }
}
