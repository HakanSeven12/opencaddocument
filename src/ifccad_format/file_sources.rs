//! File consumers share descriptors, but keep their own CAD object identities.
use super::*;
use ifccad::{
    IfccadExternalSource as Source, IfccadExternalSourceContent as Content,
    IfccadExternalSourceFormat as Kind, IfccadExternalSourceId as Id,
};

type TextParts<'a> = (
    &'a ifccad::text::CharacterFormat<IfccadColor>,
    &'a ifccad::text::ParagraphFormat,
    &'a [ifccad::text::MTextParagraph<IfccadColor>],
);

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(super) enum Role {
    Symbol,
    PrimaryFont,
    BigFont,
    PlotStyle,
    TableFile,
    Image,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub(super) struct Key {
    pub owner: Handle,
    pub role: Role,
    pub slot: String,
}
impl Key {
    /// Every image that shows the file at `path` shares its source.
    pub fn image(path: &str) -> Self {
        Self {
            owner: Handle::NULL,
            role: Role::Image,
            slot: path.to_owned(),
        }
    }

    pub fn new(owner: Handle, role: Role) -> Self {
        Self {
            owner,
            role,
            slot: String::new(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct State {
    pub sources: BTreeMap<Id, Source>,
    pub bindings: HashMap<Key, Id>,
    pub history: HashMap<Key, Vec<Id>>,
    pub ambiguous_fonts: std::collections::HashSet<(Handle, String)>,
    pub fonts: HashMap<(Handle, String), FontRequest>,
    pub texts: HashMap<(Handle, String), TextSnapshot>,
    pub defaults: HashMap<
        Handle,
        (
            ifccad::IfccadMultiLeaderDefaultText,
            Vec<ifccad::text::MTextParagraph<IfccadColor>>,
        ),
    >,
}

#[derive(Clone, Debug)]
pub(super) struct TextSnapshot {
    original: ifccad::IfccadMText,
    projected: Vec<ifccad::text::MTextParagraph<IfccadColor>>,
}
impl State {
    pub fn new(drawing: &IfccadDocument) -> Self {
        Self {
            sources: drawing
                .external_sources
                .iter()
                .filter(|s| {
                    s.source.base_point().is_none()
                        && !matches!(s.source, ifccad::IfccadExternalSourceContent::Ifc { .. })
                })
                .map(|s| (s.id, s.clone()))
                .collect(),
            ..Default::default()
        }
    }
    pub fn remember(
        &mut self,
        drawing: &IfccadDocument,
        names: &Names,
        document: &Document,
        handles: &HashMap<u64, Handle>,
    ) -> Result<(), Error> {
        for source in &drawing.external_sources {
            if matches!(source.source, Content::Image {}) {
                self.bindings
                    .insert(Key::image(&cad_path(source)?), source.id);
            }
        }
        for (id, handle) in &names.symbols {
            self.bindings.insert(Key::new(*handle, Role::Symbol), *id);
        }
        for style in &drawing.text_styles {
            let Some(handle) = names.style_handles.get(&style.id) else {
                continue;
            };
            let font = &style.properties.font;
            self.fonts.insert((*handle, String::new()), font.clone());
            for (role, id) in [
                (Role::PrimaryFont, font.primary_source),
                (Role::BigFont, font.big_font_source),
            ] {
                if let Some(id) = id {
                    self.bindings.insert(Key::new(*handle, role), id);
                }
            }
        }
        for object in document.objects.values() {
            let acadrust::objects::ObjectType::Layout(layout) = object else {
                continue;
            };
            let id = if layout.name.eq_ignore_ascii_case("Model") {
                Some(drawing.model.id)
            } else {
                drawing
                    .paper_layouts
                    .iter()
                    .find(|p| p.name.eq_ignore_ascii_case(&layout.name))
                    .map(|p| p.id)
            };
            if let Some(source) = id.and_then(|id| drawing.plot_styles.layout_sources.get(&id)) {
                self.bindings
                    .insert(Key::new(layout.handle, Role::PlotStyle), *source);
            }
        }
        for style in &drawing.multi_leader_styles {
            let Some(owner) = names.multi_leader_styles.get(&style.id).copied() else {
                continue;
            };
            if !file_fonts::has_file_bindings(
                &style.default_m_text.character_format,
                &style.default_m_text.content,
            ) {
                continue;
            }
            let mut projected = style.default_m_text.clone();
            file_fonts::formats(
                &mut projected.character_format,
                &mut projected.content,
                |font, _| {
                    *font = materialize_font(drawing, font)?;
                    if font.primary_source.is_some() {
                        font.cad_font_name =
                            font.cad_font_name.take().map(|p| p.replace('\\', "/"));
                    }
                    Ok(())
                },
            )?;
            let encoded = text::emit_mtext(
                &projected.character_format,
                &projected.paragraph_format,
                &projected.content,
            );
            self.defaults.insert(
                owner,
                (style.default_m_text.clone(), text::parse_mtext(&encoded)),
            );
            let mut original = style.default_m_text.clone();
            file_fonts::formats(
                &mut original.character_format,
                &mut original.content,
                |font, slot| {
                    self.remember_font(owner, &format!("defaultMText/{slot}"), font);
                    Ok(())
                },
            )?;
            self.remember_projected_fonts(
                owner,
                "defaultMText",
                (
                    &original.character_format,
                    &original.paragraph_format,
                    &original.content,
                ),
                (
                    &projected.character_format,
                    &projected.paragraph_format,
                    &projected.content,
                ),
            )?;
        }
        for link in &drawing.table_data_links {
            if let ifccad::IfccadTableDataLinkSource::File { source_id, .. } = &link.settings.source
            {
                if let Some(handle) = names.table_data_links.get(&link.id) {
                    self.bindings
                        .insert(Key::new(*handle, Role::TableFile), *source_id);
                }
            }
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
            let Some(owner) = handles.get(&entity.id).copied() else {
                continue;
            };
            if !matches!(
                entity.kind,
                IfccadEntityKind::MText(_)
                    | IfccadEntityKind::Dimension(_)
                    | IfccadEntityKind::Table(_)
                    | IfccadEntityKind::MultiLeader(_)
                    | IfccadEntityKind::AttributeDefinition(_)
                    | IfccadEntityKind::BlockInstance { .. }
                    | IfccadEntityKind::Leader(_)
                    | IfccadEntityKind::Tolerance(_)
            ) {
                continue;
            }
            let mut kind = entity.kind.clone();
            file_fonts::texts(&mut kind, |text, path| {
                if !file_fonts::has_file_bindings(&text.character_format, &text.content) {
                    return Ok(());
                }
                let projected = file_fonts::materialize_text(names, text)?;
                let encoded = text::emit_mtext(
                    &projected.character_format,
                    &projected.paragraph_format,
                    &projected.content,
                );
                self.texts.insert(
                    (owner, path.into()),
                    TextSnapshot {
                        original: text.clone(),
                        projected: text::parse_mtext(&encoded),
                    },
                );
                file_fonts::formats(
                    &mut text.character_format,
                    &mut text.content,
                    |font, slot| {
                        self.remember_font(owner, &format!("{path}/{slot}"), font);
                        Ok(())
                    },
                )?;
                self.remember_projected_fonts(
                    owner,
                    path,
                    (
                        &text.character_format,
                        &text.paragraph_format,
                        &text.content,
                    ),
                    (
                        &projected.character_format,
                        &projected.paragraph_format,
                        &projected.content,
                    ),
                )
            })?;
            file_fonts::graphic_fonts(&mut kind, |font, slot| {
                self.remember_font(owner, slot, &graphic_request(font));
                Ok(())
            })?;
        }
        for (key, id) in self.bindings.clone() {
            self.bind(key, id);
        }
        Ok(())
    }

    fn bind(&mut self, key: Key, id: Id) {
        let history = self.history.entry(key.clone()).or_default();
        if let Some(previous) = self.bindings.insert(key, id) {
            if !history.contains(&previous) {
                history.push(previous);
            }
        }
        if !history.contains(&id) {
            history.push(id);
        }
    }

    pub(super) fn select_plot_source(
        &mut self,
        owner: Handle,
        selected: &Source,
        counters: &mut ifccad::IfccadIdCounters,
    ) -> Result<Id, Error> {
        if !matches!(selected.source, Content::Ctb { .. } | Content::Stb { .. }) {
            return Err("plot-style binding requires CTB or STB content".into());
        }
        selected.validate()?;
        cad_path(selected)?;
        let key = Key::new(owner, Role::PlotStyle);
        let current = self.bindings.get(&key).copied();
        let known = current
            .into_iter()
            .chain(self.history.get(&key).into_iter().flatten().copied())
            .filter_map(|id| self.sources.get(&id))
            .find(|old| {
                old.location == selected.location
                    && old.source == selected.source
                    && old.name == selected.name
                    && old.cad_path_spelling == selected.cad_path_spelling
            })
            .map(|s| s.id);
        let reusable = current.filter(|id| {
            self.sources.get(id).is_some_and(|old| {
                old.location == selected.location && old.source.format() == selected.source.format()
            }) && self.bindings.values().filter(|value| *value == id).count() == 1
        });
        let id = match known.or(reusable) {
            Some(id) => id,
            None => counters.allocate_external_source_id()?,
        };
        let mut source = selected.clone();
        source.id = id;
        self.sources.insert(id, source);
        self.bind(key, id);
        Ok(id)
    }

    fn remember_font(&mut self, owner: Handle, slot: &str, font: &FontRequest) {
        self.fonts.insert((owner, slot.into()), font.clone());
        for (role, id) in [
            (Role::PrimaryFont, font.primary_source),
            (Role::BigFont, font.big_font_source),
        ] {
            if let Some(id) = id {
                self.bind(
                    Key {
                        owner,
                        role,
                        slot: slot.into(),
                    },
                    id,
                );
            } else {
                let key = Key {
                    owner,
                    role,
                    slot: slot.into(),
                };
                self.bindings.remove(&key);
                self.history.remove(&key);
            }
        }
    }

    fn remember_projected_fonts(
        &mut self,
        owner: Handle,
        path: &str,
        original: TextParts<'_>,
        projected: TextParts<'_>,
    ) -> Result<(), Error> {
        let mut character = original.0.clone();
        let mut content = original.2.to_vec();
        let mut candidates = Vec::new();
        let sources = self.sources.values().cloned().collect::<Vec<_>>();
        file_fonts::formats(&mut character, &mut content, |font, _| {
            let projected = materialize_font_sources(&sources, font)?;
            let signature = font_signature(&projected);
            if !candidates.iter().any(|(old, _)| old == font) {
                candidates.push((font.clone(), signature));
            }
            Ok(())
        })?;
        let encoded = text::emit_mtext(projected.0, projected.1, projected.2);
        let mut parsed = text::parse_mtext(&encoded);
        file_fonts::formats(&mut Default::default(), &mut parsed, |font, slot| {
            let signature = font_signature(font);
            let matches = candidates
                .iter()
                .filter(|(_, candidate)| *candidate == signature)
                .collect::<Vec<_>>();
            let slot = format!("{path}/{slot}");
            if let [candidate] = matches.as_slice() {
                self.remember_font(owner, &slot, &candidate.0);
            } else {
                // A merged CAD scope cannot establish which original source ID
                // was intended. Keep the descriptors, do not guess by filename.
                for role in [Role::PrimaryFont, Role::BigFont] {
                    let key = Key {
                        owner,
                        role,
                        slot: slot.clone(),
                    };
                    self.bindings.remove(&key);
                    self.history.remove(&key);
                }
                self.fonts.remove(&(owner, slot.clone()));
                if matches.len() > 1 {
                    self.ambiguous_fonts.insert((owner, slot));
                }
            }
            Ok(())
        })
    }
}

fn font_signature(font: &FontRequest) -> Option<FontRequest> {
    let mut font = font.clone();
    if font.primary_source.is_some() {
        font.cad_font_name = font.cad_font_name.take().map(|p| p.replace('\\', "/"));
    }
    let character = ifccad::text::CharacterFormat {
        font: Some(font),
        ..Default::default()
    };
    let content = [ifccad::text::MTextParagraph {
        inlines: vec![ifccad::text::MTextInline::Run {
            text: "x".into(),
            character_format: Default::default(),
        }],
        ..Default::default()
    }];
    let mut parsed =
        text::parse_mtext(&text::emit_mtext(&character, &Default::default(), &content));
    let mut result = None;
    let _ = file_fonts::formats(&mut Default::default(), &mut parsed, |font, _| {
        result = Some(font.clone());
        Ok(())
    });
    result
}

/// Qualify a whole-file CAD path, retaining a matching literal CAD spelling.
/// Unsupported URI schemes remain errors even when spelling metadata matches.
/// This conversion performs no resolution, filesystem access or download.
pub fn cad_path(source: &Source) -> Result<String, Error> {
    let qualified = external_sources::external_source_location_to_cad_path(&source.location)?;
    if let Some(spelling) = &source.cad_path_spelling {
        let first = spelling.split(['/', '\\']).next().unwrap_or_default();
        let literal = !first.contains(':')
            || (first.len() == 2
                && first.as_bytes()[0].is_ascii_alphabetic()
                && first.as_bytes()[1] == b':')
            || external_sources::is_from_drive_folder(first);
        if literal
            && external_sources::external_source_location_from_cad_path(spelling)
                .is_ok_and(|location| location == source.location)
        {
            return Ok(spelling.clone());
        }
    }
    Ok(qualified)
}

pub(super) fn source(drawing: &IfccadDocument, id: Id) -> Result<&Source, Error> {
    drawing
        .external_sources
        .iter()
        .find(|s| s.id == id)
        .ok_or_else(|| format!("missing external file source {}", id.0).into())
}

fn same_location(source: &Source, location: &ifccad::IfccadExternalSourceLocation) -> bool {
    source.location == *location
        || external_sources::external_source_location_to_cad_path(&source.location)
            .and_then(|path| external_sources::external_source_location_from_cad_path(&path))
            .is_ok_and(|projected| projected == *location)
}

pub(super) fn register(
    writer: &mut Writer<'_>,
    key: Key,
    request: &str,
    content: Content,
) -> Result<Id, Error> {
    let location = external_sources::external_source_location_from_cad_path(request)?;
    let retained = writer
        .file_sources
        .bindings
        .get(&key)
        .into_iter()
        .chain(writer.file_sources.history.get(&key).into_iter().flatten())
        .filter_map(|id| writer.file_sources.sources.get(id))
        .find(|old| old.source.format() == content.format() && same_location(old, &location))
        .cloned();
    let source = match retained {
        Some(source) => source,
        None => Source {
            id: writer.drawing.id_counters.allocate_external_source_id()?,
            name: request
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(request)
                .to_owned(),
            location,
            cad_path_spelling: Some(request.into()),
            source: content,
        },
    };
    source.validate()?;
    if !writer
        .drawing
        .external_sources
        .iter()
        .any(|s| s.id == source.id)
    {
        writer.drawing.external_sources.push(source.clone());
    }
    writer.file_sources.bind(key, source.id);
    writer
        .file_sources
        .sources
        .insert(source.id, source.clone());
    Ok(source.id)
}

fn font_kind(writer: &Writer<'_>, key: &Key, request: &str) -> Option<Content> {
    if let Ok(location) = external_sources::external_source_location_from_cad_path(request) {
        if let Some(known) = writer
            .file_sources
            .bindings
            .get(key)
            .into_iter()
            .chain(writer.file_sources.history.get(key).into_iter().flatten())
            .filter_map(|id| writer.file_sources.sources.get(id))
            .find(|source| {
                matches!(source.source, Content::Shx {} | Content::Font {})
                    && same_location(source, &location)
            })
        {
            return Some(known.source.clone());
        }
    }
    let extension = request.rsplit('.').next().unwrap_or("");
    if extension.eq_ignore_ascii_case("shx") {
        return Some(Content::Shx {});
    }
    if ["ttf", "otf", "ttc"]
        .iter()
        .any(|e| extension.eq_ignore_ascii_case(e))
    {
        return Some(Content::Font {});
    }
    writer
        .file_sources
        .bindings
        .get(key)
        .and_then(|id| writer.file_sources.sources.get(id))
        .and_then(|s| match s.source.format() {
            Kind::Shx => Some(Content::Shx {}),
            Kind::Font => Some(Content::Font {}),
            _ => None,
        })
}
pub(super) fn bind_font(
    writer: &mut Writer<'_>,
    owner: Handle,
    font: FontRequest,
) -> Result<FontRequest, Error> {
    bind_font_at(writer, owner, "", font)
}
fn bind_font_at(
    writer: &mut Writer<'_>,
    owner: Handle,
    slot: &str,
    mut font: FontRequest,
) -> Result<FontRequest, Error> {
    if font.primary_source.is_none()
        && font.big_font_source.is_none()
        && writer
            .file_sources
            .ambiguous_fonts
            .contains(&(owner, slot.into()))
    {
        writer.block_losses.located_loss(owner, format!(
            "{slot}: ambiguous merged font scope after editing; original file-source associations cannot be recovered, and their descriptors remain retained"
        ));
    }
    for (role, id) in [
        (Role::PrimaryFont, font.primary_source),
        (Role::BigFont, font.big_font_source),
    ] {
        if let Some(id) = id {
            writer.file_sources.bindings.insert(
                Key {
                    owner,
                    role,
                    slot: slot.into(),
                },
                id,
            );
        }
    }
    let original = writer
        .file_sources
        .fonts
        .get(&(owner, slot.into()))
        .cloned();
    if font.primary_source.is_some() || font.big_font_source.is_some() {
        font = materialize_font(&writer.drawing, &font)?;
    }
    let key = Key {
        owner,
        role: Role::PrimaryFont,
        slot: slot.into(),
    };
    if let Some(request) = font.cad_font_name.clone().filter(|s| !s.is_empty()) {
        if let Some(content) = font_kind(writer, &key, &request) {
            font.primary_source = Some(register(writer, key, &request, content)?);
        }
    }
    if let Some(request) = font.big_font_name.clone().filter(|s| !s.is_empty()) {
        font.big_font_source = Some(register(
            writer,
            Key {
                owner,
                role: Role::BigFont,
                slot: slot.into(),
            },
            &request,
            Content::Shx {},
        )?);
    }
    if let Some(original) = original {
        if original.primary_source.is_some() && original.primary_source == font.primary_source {
            font.cad_font_name = original.cad_font_name;
        }
        if original.big_font_source.is_some() && original.big_font_source == font.big_font_source {
            font.big_font_name = original.big_font_name.clone();
        }
        if !slot.is_empty()
            && original.primary_source.is_some()
            && original.primary_source == font.primary_source
        {
            // Inline CAD grammar has no second family or Big Font field. An
            // unchanged primary scope still identifies those native requests.
            if font.family.is_none() {
                font.family = original.family;
            }
            if font.big_font_name.is_none() {
                font.big_font_name = original.big_font_name;
                font.big_font_source = original.big_font_source;
            }
        }
    }
    Ok(font)
}

fn graphic_request(font: &ifccad::IfccadLeaderGraphicFont) -> FontRequest {
    FontRequest {
        cad_font_name: (!font.font_file.is_empty()).then(|| font.font_file.clone()),
        big_font_name: (!font.big_font_file.is_empty()).then(|| font.big_font_file.clone()),
        primary_source: font.primary_source,
        big_font_source: font.big_font_source,
        ..Default::default()
    }
}

pub(super) fn bind_entity_fonts(
    writer: &mut Writer<'_>,
    owner: Handle,
    kind: &mut IfccadEntityKind,
) -> Result<(), Error> {
    file_fonts::texts(kind, |text, path| {
        if let Some(saved) = writer.file_sources.texts.get(&(owner, path.into())) {
            if text::picture_native_content(text) == saved.projected {
                text.character_format = saved.original.character_format.clone();
                text.content = saved.original.content.clone();
            }
        }
        file_fonts::formats(
            &mut text.character_format,
            &mut text.content,
            |font, slot| {
                *font = bind_font_at(writer, owner, &format!("{path}/{slot}"), font.clone())?;
                Ok(())
            },
        )
    })?;
    file_fonts::graphic_fonts(kind, |font, slot| {
        let request = bind_font_at(writer, owner, slot, graphic_request(font))?;
        font.primary_source = request.primary_source;
        font.big_font_source = request.big_font_source;
        font.font_file = request.cad_font_name.unwrap_or_default();
        font.big_font_file = request.big_font_name.unwrap_or_default();
        Ok(())
    })
}

pub(super) fn bind_default_fonts(
    writer: &mut Writer<'_>,
    owner: Handle,
    value: &mut ifccad::IfccadMultiLeaderDefaultText,
) -> Result<(), Error> {
    let encoded = text::emit_mtext(
        &value.character_format,
        &value.paragraph_format,
        &value.content,
    );
    if let Some((original, projected)) = writer.file_sources.defaults.get(&owner) {
        if text::parse_mtext(&encoded) == *projected {
            *value = original.clone();
        }
    }
    file_fonts::formats(
        &mut value.character_format,
        &mut value.content,
        |font, slot| {
            *font = bind_font_at(writer, owner, &format!("defaultMText/{slot}"), font.clone())?;
            Ok(())
        },
    )
}
pub(super) fn materialize_font(
    drawing: &IfccadDocument,
    font: &FontRequest,
) -> Result<FontRequest, Error> {
    materialize_font_sources(&drawing.external_sources, font)
}
pub(super) fn materialize_font_sources(
    sources: &[Source],
    font: &FontRequest,
) -> Result<FontRequest, Error> {
    let mut result = font.clone();
    if let Some(id) = font.primary_source {
        result.cad_font_name = Some(cad_path(
            sources
                .iter()
                .find(|s| s.id == id)
                .ok_or("missing font source")?,
        )?);
    }
    if let Some(id) = font.big_font_source {
        result.big_font_name = Some(cad_path(
            sources
                .iter()
                .find(|s| s.id == id)
                .ok_or("missing Big Font source")?,
        )?);
    }
    Ok(result)
}

fn extraction_adapter(adapter: &str) -> bool {
    adapter == "OpenCADStudio.DataExtraction.DataLinkAdapter"
        || adapter.ends_with(".DataExtraction.DxDataLinkAdapter")
}

fn table_path_has_basis(location: &ifccad::IfccadExternalSourceLocation, path_option: i16) -> bool {
    path_option != 1
        || !matches!(location,
        ifccad::IfccadExternalSourceLocation::UriReference { uri }
        if !uri.get(..5).is_some_and(|scheme| scheme.eq_ignore_ascii_case("file:")))
}

pub(super) fn diagnose_cad_metadata_loss(
    drawing: &IfccadDocument,
    losses: &mut Losses,
) -> Result<(), Error> {
    let mut used = std::collections::BTreeSet::new();
    let mut font = |font: &FontRequest| {
        used.extend(
            [font.primary_source, font.big_font_source]
                .into_iter()
                .flatten(),
        );
    };
    for style in &drawing.text_styles {
        font(&style.properties.font);
    }
    for style in &drawing.multi_leader_styles {
        let mut value = style.default_m_text.clone();
        file_fonts::formats(
            &mut value.character_format,
            &mut value.content,
            |value, _| {
                font(value);
                Ok(())
            },
        )?;
    }
    let entities = || {
        (drawing.model.entities.iter())
            .chain(drawing.paper_layouts.iter().flat_map(|p| &p.entities))
            .chain(drawing.blocks.iter().flat_map(|b| &b.entities))
            .filter_map(|entity| entity.as_native())
    };
    for entity in entities() {
        if !file_fonts::may_have_fonts(&entity.kind) {
            continue;
        }
        let mut kind = entity.kind.clone();
        file_fonts::texts(&mut kind, |text, _| {
            file_fonts::formats(&mut text.character_format, &mut text.content, |value, _| {
                font(value);
                Ok(())
            })
        })?;
        file_fonts::graphic_fonts(&mut kind, |value, _| {
            font(&graphic_request(value));
            Ok(())
        })?;
    }
    used.extend(entities().filter_map(|entity| match &entity.kind {
        ifccad::IfccadEntityKind::Image(image) => Some(image.source_id),
        _ => None,
    }));
    for pattern in &drawing.line_patterns {
        for element in &pattern.pattern {
            if let Some(ifccad::IfccadLinePatternMarker::Symbol {
                symbol_source_id, ..
            }) = element.marker
            {
                used.insert(symbol_source_id);
            }
        }
    }
    used.extend(records::shape_files(drawing));
    used.extend(drawing.plot_styles.layout_sources.values().copied());
    for link in &drawing.table_data_links {
        if let ifccad::IfccadTableDataLinkSource::File { source_id, .. } = link.settings.source {
            used.insert(source_id);
        }
    }
    for source in drawing.external_sources.iter().filter(|s| {
        s.source.base_point().is_none()
            && !matches!(s.source, ifccad::IfccadExternalSourceContent::Ifc { .. })
    }) {
        let path = format!(
            "/cad/d{}/externalSource/{}",
            drawing.drawing_id, source.id.0
        );
        if !used.contains(&source.id) {
            losses.note(format!("{path}: unused file-source descriptor has no CAD consumer; native context is required to retain it"));
            continue;
        }
        if let Ok(request) = cad_path(source) {
            let name = request.rsplit(['/', '\\']).next().unwrap_or(&request);
            if source.name != name {
                losses.note(format!(
                    "{path}/name: external file-source display name has no CAD file-request field"
                ));
            }
            if source
                .cad_path_spelling
                .as_ref()
                .is_some_and(|spelling| spelling != &request)
            {
                losses.note(format!("{path}/cadPathSpelling: stale spelling metadata is not written over the authoritative location"));
            }
        }
    }
    Ok(())
}
pub(super) fn table_source_out(
    writer: &mut Writer<'_>,
    owner: Handle,
    adapter: &str,
    connection: &str,
    path_option: i16,
) -> Result<ifccad::IfccadTableDataLinkSource, Error> {
    use ifccad::IfccadTableDataLinkSource as Link;
    let raw = || Link::AdapterConnection {
        connection: connection.into(),
    };
    if connection.is_empty() {
        return Ok(raw());
    }
    let (path, selection) = if adapter == "AcExcel" {
        let start = connection.rfind(['/', '\\']).map_or(0, |at| at + 1);
        if let Some(at) = connection[start..].find('!') {
            let at = start + at;
            let path = &connection[..at];
            // A delimiter after a recognizable spreadsheet filename is qualified;
            // an exclamation within a filename is not guessed into a selection.
            if ![".xlsx", ".xls", ".xlsm", ".xlsb", ".csv"]
                .iter()
                .any(|ext| path.to_ascii_lowercase().ends_with(ext))
            {
                return Ok(raw());
            }
            (path, Some(connection[at + 1..].to_owned()))
        } else {
            (connection, None)
        }
    } else if extraction_adapter(adapter) {
        (connection, None)
    } else {
        return Ok(raw());
    };
    let Ok(location) = external_sources::external_source_location_from_cad_path(path) else {
        return Ok(raw());
    };
    if external_sources::external_source_location_to_cad_path(&location).is_err() {
        return Ok(raw());
    }
    if !table_path_has_basis(&location, path_option) {
        return Ok(raw());
    }
    let source_id = register(
        writer,
        Key::new(owner, Role::TableFile),
        path,
        Content::DataFile {},
    )?;
    Ok(Link::File {
        source_id,
        selection,
    })
}
pub(super) fn table_connection(
    drawing: &IfccadDocument,
    settings: &ifccad::IfccadTableDataLinkSettings,
) -> Result<String, Error> {
    use ifccad::IfccadTableDataLinkSource as Link;
    match &settings.source {
        Link::AdapterConnection { connection } => Ok(connection.clone()),
        Link::File {
            source_id,
            selection,
        } => {
            if settings.adapter != "AcExcel" && !extraction_adapter(&settings.adapter) {
                return Err("table adapter has no qualified CAD file-connection mapping".into());
            }
            if extraction_adapter(&settings.adapter) && selection.is_some() {
                return Err(
                    "data extraction settings files do not have a CAD source selection".into(),
                );
            }
            let source = source(drawing, *source_id)?;
            let path = cad_path(source)?;
            if !table_path_has_basis(&source.location, settings.path_option) {
                return Err(
                    "table path mode has no qualified basis for this relative file URI".into(),
                );
            }
            if settings.adapter == "AcExcel"
                && path
                    .rsplit(['/', '\\'])
                    .next()
                    .is_some_and(|p| p.contains('!'))
            {
                return Err(
                    "AcExcel cannot distinguish this filename from its selection delimiter".into(),
                );
            }
            Ok(match selection {
                Some(selection) => format!("{path}!{selection}"),
                None => path,
            })
        }
    }
}

#[cfg(test)]
mod locator_tests {
    use super::*;

    #[test]
    fn spelling_cannot_qualify_an_unsupported_uri() {
        let source = Source {
            id: Id(1),
            name: "Remote font".into(),
            location: ifccad::IfccadExternalSourceLocation::UriReference {
                uri: "https://example.invalid/font.shx".into(),
            },
            cad_path_spelling: Some("https://example.invalid/font.shx".into()),
            source: Content::Shx {},
        };
        assert!(cad_path(&source).is_err());
    }
}
