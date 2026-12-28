//! The IFCCAD profile through the ifccad library. ifccad reads and writes the files; the
//! mapping between its drawing model and a [`Document`] lives here, so the two
//! libraries never depend on each other.
//!
//! The mapping covers the drawing tables, block
//! definitions, paper layouts with their viewports and plot settings, the
//! workspace state, and every IFCX entity kind. Stored dimension graphics use
//! native CAD picture blocks within a supported planar profile. Pictures
//! outside that profile and semantics IFCX cannot hold are reported as losses.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::f64::consts::TAU;
use std::rc::Rc;

use acadrust::entities::{
    Arc, Block, BlockEnd, Circle, Ellipse, EntityCommon, Insert, Line, LwPolyline, LwVertex, Point,
    Polyline3D, Solid, Text, TextHorizontalAlignment, TextVerticalAlignment,
};
use acadrust::tables::{BlockRecord, Layer};
use acadrust::types::{Color, Handle, LineWeight, Matrix3, Transparency, Vector2, Vector3};
use acadrust::EntityType;
use ifccad::text::{
    validate_text_runs, FontRequest, TextHorizontalAlignment as Horizontal, TextLayout, TextRun,
    TextVerticalAlignment as Vertical,
};
use ifccad::{
    encode_ifccad_document, load_ifccad_bytes, IfccadBlockDefinition, IfccadBlockTransform,
    IfccadColor, IfccadDocument, IfccadEntity, IfccadEntityAppearance, IfccadEntityKind,
    IfccadExternalSourceId, IfccadFilledQuadrilateral, IfccadHeader, IfccadLinePatternGeneration,
    IfccadLinePatternId, IfccadMode, IfccadNativeEntity, IfccadPaperLayout, IfccadPlacement,
    IfccadPlanarPolylineWidths, IfccadPlotStyleMode, IfccadText, IfccadTextStyleId, IfccadUcsId,
    IfccadUcsSelection,
};

use crate::{Document, Error, Format, Loss, Placement};
use identity::Domain;

mod annotation;
mod annotation_attributes;
mod annotation_dimension;
mod annotation_hatch;
mod annotation_leader;
mod annotation_policy;
mod annotation_views;
mod attribute_fields;
mod attributes;
mod dimension;
mod dimension_graphics;
mod dimension_kinds;
mod external_sources;
mod file_fonts;
mod file_sources;
pub use file_sources::cad_path as external_source_cad_path;
mod ifc_anchors;
mod ifc_continuity;
mod ifc_xref;
mod instance_clip;
mod xref;
pub use external_sources::{
    dwg_external_source_content, dwg_xref_fingerprint_guid, dxf_external_source_content,
    external_source_location_from_cad_path, external_source_location_to_cad_path,
    ifccad_external_source_content, loaded_ifccad_external_source_content,
    validate_cad_external_sources,
};
mod font;
mod hatch;
mod identity;
mod ifcx_content;
mod image;
mod layout;
mod leader;
mod leader_graphics;
mod mesh;
mod multi_leader;
mod plot_styles;
mod records;
mod spline;
pub use spline::SplineExchangeTarget;
mod table;
mod table_fields;
mod table_resources;
mod table_style;
mod tables;
mod text;

// Custom document properties that carry an IFCX file's identity through
// editing, so a drawing read from IFCX is written back as the same drawing.
const HEADER_ID: &str = "IFCX id";
const FIRST_DATA_VERSION: &str = "0.1.0";
/// The author IFCX asks for when the document names none.
const NO_AUTHOR: &str = "OpenCAD";
const DATA_VERSION: &str = "IFCX data version";
const DRAWING_ID: &str = "IFCX drawing id";

/// An empty drawing: a model layout and the continuous line pattern (id 0)
/// that layers and entities refer to.
const TEMPLATE: &str = r#"{
  "header": {
    "id": "opencad-drawing",
    "ifcxVersion": "ifcx_alpha",
    "dataVersion": "0.1.0",
    "author": "OpenCAD",
    "timestamp": "1970-01-01T00:00:00Z"
  },
  "imports": [{ "uri": "urn:example:ifccad:0.16.0" }],
  "schemas": {},
  "data": [
    {
      "path": "/cad/d1",
      "children": {
        "linePattern0": "/cad/d1/linePattern/0",
        "model": "/cad/d1/layout/1"
      },
      "attributes": {
        "ifccad::drawing": {
          "lengthUnit": "mm",
          "nextBlockId": 1,
          "nextAnnotationScaleId": 1,
          "nextEntityId": 1,
          "nextLayerId": 1,
          "nextLayoutId": 2,
          "nextLinePatternId": 1,
          "nextExternalSourceId": 1,
          "profileVersion": "0.16.0",
          "nextUcsId": 1,
          "nextModelWindowId": 1
        }
      }
    },
    {
      "path": "/cad/d1/linePattern/0",
      "attributes": { "ifccad::linePattern": { "name": "Continuous", "pattern": [] } }
    },
    {
      "path": "/cad/d1/layout/1",
      "attributes": { "ifccad::layout": { "kind": "Model", "tabIndex": 0 } }
    }
  ]
}"#;

/// INSUNITS codes 0-24 in order, as IFCX length-unit tokens.
const UNITS: [&str; 25] = [
    "unitless",
    "in",
    "ft",
    "mi",
    "mm",
    "cm",
    "m",
    "km",
    "microin",
    "mil",
    "yd",
    "angstrom",
    "nm",
    "um",
    "dm",
    "dam",
    "hm",
    "Gm",
    "au",
    "ly",
    "pc",
    "usSurveyFoot",
    "usSurveyInch",
    "usSurveyYard",
    "usSurveyMile",
];

/// IFCCAD file IO (IFCX syntax, `.ifcx` files) and conversion between [`IfccadDocument`] and [`Document`].
pub struct Ifccad;

#[cfg(feature = "mline-pilot")]
mod polyline_supplement;
#[cfg(feature = "mline-pilot")]
mod selection_preservation;
#[cfg(feature = "mline-pilot")]
pub use selection_preservation::IfccadRoundtripContext;

/// The result of importing a logical IFCCAD drawing into the shared CAD model.
#[derive(Debug)]
pub struct IfccadImportOutcome {
    /// The converted CAD drawing.
    pub document: Document,
    /// Conversion diagnostics, including content loss and retained-picture numerical observations.
    pub losses: Vec<Loss>,
    /// What reads otherwise without anything being gone, such as a rounded
    /// last digit.
    pub remarks: Vec<Loss>,
    /// Source IFCCAD entity IDs mapped to handles in `document`.
    ///
    /// Includes converted entities in Model, Paper and block definitions.
    /// Omitted entities have no entry. Generated CAD helpers (such as dimension
    /// picture primitives) have no separate IFCCAD entity ID and are not mapped.
    /// A block member is mapped once, not once per insert occurrence.
    pub entity_handles: BTreeMap<u64, Handle>,
}

/// The result of exporting the shared CAD model to a logical IFCCAD drawing.
#[derive(Debug)]
pub struct IfccadExportOutcome {
    /// The converted drawing, validated by ifccad.
    pub drawing: IfccadDocument,
    /// Conversion diagnostics, including content loss and retained-picture numerical observations.
    pub losses: Vec<Loss>,
    /// What reads otherwise without anything being gone: a rounded last
    /// digit, or a size every program computes again.
    pub remarks: Vec<Loss>,
    /// Source CAD handles mapped to entity IDs in `drawing`.
    ///
    /// Includes converted entities in Model, Paper and block definitions.
    /// Omitted entities and CAD helpers encoded as dimension-picture parts have
    /// no entry. A block member is mapped once, not per insert occurrence.
    pub entity_ids: BTreeMap<Handle, u64>,
    /// What `drawing` holds as CAD records, for want of a form in IFCCAD that
    /// says all of it: a remark, not a loss.
    pub cad_records: Vec<IfccadCadRecord>,
}

/// An object that is safe in the drawing, but that only a CAD program can read
/// whole because IFCCAD has no form for it or for part of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IfccadCadRecord {
    pub handle: Handle,
    /// Its name in CAD, such as `WIPEOUT`.
    pub kind: String,
    /// Why this one does not fit, when IFCCAD does have a form for its kind.
    pub reason: Option<String>,
}

impl Format for Ifccad {
    fn name(&self) -> &str {
        "IFCCAD"
    }

    fn extensions(&self) -> &[&str] {
        &["ifcx"]
    }

    fn read(&self, bytes: &[u8]) -> Result<(Document, Vec<Loss>), Error> {
        let drawing = load_ifccad_bytes(bytes, Default::default())?.into_document();
        let outcome = self.import_checked(&drawing)?;
        Ok((outcome.document, outcome.losses))
    }

    fn write(&self, document: &Document) -> Result<(Vec<u8>, Vec<Loss>), Error> {
        let outcome = self.export_ifccad(document)?;
        let encoded = encode_ifccad_document(&outcome.drawing)?;
        Ok((encoded.bytes().to_vec(), outcome.losses))
    }
}

impl Ifccad {
    /// Check whether the bound external plot tables can share one CAD delivery.
    /// DXF and DWG identify these tables by file name alone.
    pub fn validate_cad_plot_style_bindings(&self, drawing: &IfccadDocument) -> Result<(), Error> {
        plot_styles::validate_cad_bindings(drawing)
    }

    /// Check existing CAD layouts carrying IFCCAD plot-source metadata.
    pub fn validate_cad_plot_style_sources<'a>(
        &self,
        layouts: impl IntoIterator<Item = (&'a str, &'a ifccad::IfccadExternalSource)>,
    ) -> Result<(), Error> {
        plot_styles::validate_cad_sources(layouts)
    }

    /// Convert a logical IFCCAD drawing into a [`Document`] without a JSON bridge.
    ///
    /// Validates `drawing` before mapping it. Uses the same mapping, rounding and
    /// loss reporting as [`Format::read`]; this is not a lossless conversion.
    /// Only the supplied logical drawing is converted, not any enclosing IFCX
    /// source graph. Entity associations refer to this conversion's output.
    ///
    /// # Errors
    ///
    /// Returns an error if IFCCAD validation or CAD document construction fails.
    pub fn import_ifccad(&self, drawing: &IfccadDocument) -> Result<IfccadImportOutcome, Error> {
        ifccad::validate_ifccad_document(drawing)?;
        self.import_checked(drawing)
    }

    /// Convert an immutable projection returned by the strict drawing reader.
    /// The CAD destination checks and loss reporting still apply.
    pub fn import_loaded_ifccad(
        &self,
        loaded: &ifccad::LoadedIfccadDrawing,
    ) -> Result<IfccadImportOutcome, Error> {
        self.import_checked(loaded.document())
    }

    fn import_checked(&self, drawing: &IfccadDocument) -> Result<IfccadImportOutcome, Error> {
        if let Some(source) = drawing.external_sources.iter().find(|source| {
            source.source.base_point().is_some()
                && source.source.format() != ifccad::IfccadExternalSourceFormat::Dwg
        }) {
            return Err(format!(
                "XREF {}: convert the external source to DWG before CAD export",
                source.name
            )
            .into());
        }
        self.import_ifccad_inner(
            drawing,
            #[cfg(feature = "mline-pilot")]
            None,
        )
    }

    /// Convert a drawing and return the context needed to retain blocked content.
    ///
    /// The MLINE pilot accepts only its own ModelSpace preservation records.
    /// Other records require an editing route that can keep them on save.
    #[cfg(feature = "mline-pilot")]
    pub fn import_ifccad_preserving(
        &self,
        drawing: &IfccadDocument,
    ) -> Result<(IfccadImportOutcome, IfccadRoundtripContext), Error> {
        ifccad::validate_ifccad_document(drawing)?;
        self.import_preserving_checked(drawing)
    }

    /// Import a strict reader result for editing, retaining the same context
    /// and checking the same preservation scope as the logical drawing path.
    #[cfg(feature = "mline-pilot")]
    pub fn import_loaded_ifccad_preserving(
        &self,
        loaded: &ifccad::LoadedIfccadDrawing,
    ) -> Result<(IfccadImportOutcome, IfccadRoundtripContext), Error> {
        self.import_preserving_checked(loaded.document())
    }

    #[cfg(feature = "mline-pilot")]
    fn import_preserving_checked(
        &self,
        drawing: &IfccadDocument,
    ) -> Result<(IfccadImportOutcome, IfccadRoundtripContext), Error> {
        let mut context = IfccadRoundtripContext::new(drawing);
        let imported = self.import_ifccad_inner(drawing, Some(&mut context))?;
        context.remember_name(&imported.document);
        Ok((imported, context))
    }

    fn import_ifccad_inner(
        &self,
        drawing: &IfccadDocument,
        #[cfg(feature = "mline-pilot")] mut context: Option<&mut IfccadRoundtripContext>,
    ) -> Result<IfccadImportOutcome, Error> {
        #[cfg(feature = "mline-pilot")]
        selection_preservation::check_preservation_scope(drawing)?;
        let mut losses = Losses::default();
        font::preflight_font_requests(drawing, &mut losses)?;
        #[cfg(feature = "mline-pilot")]
        let retains_file_metadata = context.is_some();
        #[cfg(not(feature = "mline-pilot"))]
        let retains_file_metadata = false;
        if !retains_file_metadata {
            file_sources::diagnose_cad_metadata_loss(drawing, &mut losses)?;
        }
        let Structure {
            mut document,
            mut names,
            blocks,
            papers,
            #[cfg(feature = "mline-pilot")]
            polyline_children,
        } = structure_in(
            drawing,
            #[cfg(feature = "mline-pilot")]
            context.as_deref_mut(),
            &mut losses,
        )?;
        let mut sheets: Vec<&IfccadPaperLayout> = drawing.paper_layouts.iter().collect();
        sheets.sort_by_key(|paper| paper.tab_index);
        let sheets: Vec<_> = papers
            .iter()
            .zip(sheets)
            .map(|(owner, paper)| (*owner, paper))
            .collect();
        let model = (Handle::NULL, &drawing.model.entities);
        let mut handles = HashMap::new();
        let paper_entities = sheets
            .iter()
            .map(|(owner, paper)| (*owner, &paper.entities));
        for (owner, entities) in blocks.into_iter().chain(paper_entities).chain([model]) {
            for entity in entities {
                #[cfg(feature = "mline-pilot")]
                if entity.as_opaque().is_some() {
                    continue;
                }
                if let Some(handle) =
                    add_in(&mut document, entity, owner, drawing, &names, &mut losses)?
                {
                    handles.insert(entity.id(), handle);
                }
            }
        }
        for e in drawing
            .model
            .entities
            .iter()
            .chain(drawing.paper_layouts.iter().flat_map(|p| &p.entities))
            .chain(drawing.blocks.iter().flat_map(|b| &b.entities))
            .filter_map(|e| e.as_native())
        {
            if let IfccadEntityKind::BlockInstance { attributes, .. } = &e.kind {
                if let Some(handle) = handles.get(&e.id).copied() {
                    attributes::children_in(
                        &mut document,
                        handle,
                        attributes,
                        &names,
                        &mut losses,
                        &mut handles,
                    )?;
                }
            }
        }
        attributes::finish_import(drawing, &mut document, &names, &handles, &mut losses)?;
        table::finish_import(drawing, &mut document, &mut handles, &mut losses)?;
        table_resources::import(drawing, &mut document, &names, &handles, &mut losses)?;
        // Hatch boundaries refer to entities that may come after them.
        let scopes = drawing.blocks.iter().map(|block| &block.entities);
        let papers_entities = drawing.paper_layouts.iter().map(|paper| &paper.entities);
        for entity in scopes
            .chain(papers_entities)
            .chain([&drawing.model.entities])
            .flatten()
        {
            let Some(IfccadNativeEntity {
                id,
                kind: IfccadEntityKind::Hatch(hatch),
                ..
            }) = entity.as_native()
            else {
                continue;
            };
            let Some(EntityType::Hatch(converted)) = handles
                .get(id)
                .and_then(|handle| document.get_entity_mut(*handle))
            else {
                continue;
            };
            for (path, hatch_loop) in converted.paths.iter_mut().zip(&hatch.loops) {
                path.boundary_handles = hatch_loop
                    .source_entity_ids
                    .iter()
                    .filter_map(|id| handles.get(id).copied())
                    .collect();
            }
        }
        layout::finish(drawing, &mut document, &mut names, &papers, &handles)?;
        annotation_policy::import(drawing, &mut document, &names, &handles)?;
        annotation_hatch::import_all(drawing, &mut document, &names, &handles, &mut losses)?;
        annotation_dimension::import_all(drawing, &mut document, &names, &handles, &mut losses)?;
        dimension::associations_in(drawing, &mut document, &handles, &mut losses)?;
        leader::link_import(drawing, &mut document, &handles)?;
        annotation_leader::import(drawing, &mut document, &names, &handles, &mut losses)?;
        #[cfg(feature = "mline-pilot")]
        if let Some(context) = context.as_deref_mut() {
            context.remember_file_sources(drawing, &document, &names, &handles)?;
            context.remember_instance_clips(drawing, &document, &handles)?;
        }
        #[cfg(feature = "mline-pilot")]
        selection_preservation::restore(
            drawing,
            &mut document,
            &names,
            &mut handles,
            &mut losses,
            context.as_deref_mut(),
            &sheets,
        )?;
        #[cfg(feature = "mline-pilot")]
        polyline_supplement::restore(
            drawing,
            &mut document,
            &handles,
            &mut losses,
            context,
            polyline_children,
        )?;
        plot_styles::assignments_in(drawing, &mut document, &names, &handles, &mut losses)?;
        let placed = records::Placed {
            names: &names,
            entities: &handles,
            sheets: sheets
                .iter()
                .map(|(owner, paper)| (paper.id, *owner))
                .collect(),
        };
        names.identities.settle_objects(&mut document);
        records::import(drawing, &mut document, &placed, &mut losses)?;
        let (losses, remarks) = losses.into_parts();
        Ok(IfccadImportOutcome {
            document,
            losses,
            remarks,
            entity_handles: handles.into_iter().collect(),
        })
    }

    /// Convert a [`Document`] into a validated logical IFCCAD drawing.
    ///
    /// Uses the same mapping, rounding and loss reporting as [`Format::write`],
    /// without encoding and reparsing the result. Entity associations refer to
    /// this conversion's output. An object's ID is its CAD handle, unless a
    /// [round-trip context](IfccadRoundtripContext) knows it by another one or
    /// the handle is not unique.
    /// Encode the result with [`ifccad::encode_ifccad_document`] when IFCX JSON
    /// bytes are needed.
    ///
    /// # Examples
    ///
    /// ```
    /// use opencaddocument::{Document, Ifccad};
    ///
    /// let exported = Ifccad.export_ifccad(&Document::new())?;
    /// let imported = Ifccad.import_ifccad(&exported.drawing)?;
    /// assert!(exported.losses.is_empty());
    /// assert!(imported.losses.is_empty());
    /// # Ok::<(), opencaddocument::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns an error if conversion or validation of the resulting drawing fails.
    pub fn export_ifccad(&self, document: &Document) -> Result<IfccadExportOutcome, Error> {
        self.export_ifccad_inner(
            document,
            #[cfg(feature = "mline-pilot")]
            None,
        )
    }

    /// Export the current document together with blocked content from its import.
    ///
    /// Pass the context from the same editing session as `document`.
    /// Successful conversion advances the session's ID watermarks.
    #[cfg(feature = "mline-pilot")]
    pub fn export_ifccad_preserving(
        &self,
        document: &Document,
        context: &mut IfccadRoundtripContext,
    ) -> Result<IfccadExportOutcome, Error> {
        let mut candidate = context.clone();
        let outcome = self.export_ifccad_inner(document, Some(&mut candidate))?;
        *context = candidate;
        Ok(outcome)
    }

    fn export_ifccad_inner(
        &self,
        document: &Document,
        #[cfg(feature = "mline-pilot")] mut context: Option<&mut IfccadRoundtripContext>,
    ) -> Result<IfccadExportOutcome, Error> {
        #[cfg(feature = "mline-pilot")]
        let given = document;
        // What IFCCAD has no word for hangs on a handle.
        let mut numbered = Cow::Borrowed(document);
        if lacks_handles(document) {
            numbered.to_mut().assign_table_entry_handles();
        }
        records::number_parts(&mut numbered);
        let document = &*numbered;
        #[cfg(feature = "mline-pilot")]
        let identities = context.as_deref().map(|context| context.identities());
        #[cfg(not(feature = "mline-pilot"))]
        let identities: Option<&identity::Identities> = None;
        let identities = Rc::new(identities.cloned().unwrap_or_default().unique_in(document));
        let mut drawing = first_drawing(document, &identities)?;
        #[cfg(feature = "mline-pilot")]
        if let Some(context) = context.as_deref() {
            context.reserve_ids(document, &mut drawing)?;
            identity::raise_counters(document, &mut drawing.id_counters);
        }
        drawing.length_unit = unit_name(document.header.insertion_units);
        drawing.instance_clip_frame = match document.header.xclip_frame {
            0 => ifccad::IfccadClipFrameMode::Hidden,
            1 => ifccad::IfccadClipFrameMode::DisplayAndPlot,
            2 => ifccad::IfccadClipFrameMode::DisplayOnly,
            _ => return Err("invalid XCLIPFRAME".into()),
        };
        drawing.plot_style_mode = if document.header.plotstyle_mode {
            IfccadPlotStyleMode::ColorDependent
        } else {
            IfccadPlotStyleMode::Named
        };
        drawing.attribute_visibility = match document.header.attribute_visibility {
            0 => ifccad::IfccadAttributeVisibility::HideAll,
            1 => ifccad::IfccadAttributeVisibility::Normal,
            2 => ifccad::IfccadAttributeVisibility::ShowAll,
            _ => return Err(annotation::invalid("invalid ATTMODE")),
        };
        let mut writer = Writer {
            file_sources: {
                #[cfg(feature = "mline-pilot")]
                {
                    context
                        .as_deref()
                        .map(|c| c.file_source_state().clone())
                        .unwrap_or_default()
                }
                #[cfg(not(feature = "mline-pilot"))]
                {
                    Default::default()
                }
            },
            external_sources: HashMap::new(),
            ifc_xrefs: HashMap::new(),
            #[cfg(feature = "mline-pilot")]
            roundtrip: context.as_deref(),
            table_data_links: HashMap::new(),
            table_styles: HashMap::new(),
            table_picture: false,
            annotation_scales: HashMap::new(),
            multi_leader_styles: HashMap::new(),
            annotation_views: HashMap::new(),
            model_window_handles: HashMap::new(),
            document,
            drawing,
            identities,
            omitted: Vec::new(),
            refused: HashMap::new(),
            partial: Default::default(),
            data_tables: HashMap::new(),
            cad_records: Vec::new(),
            losses: Losses::default(),
            block_losses: Losses::default(),
            layers: HashMap::new(),
            line_patterns: HashMap::new(),
            styles: HashMap::new(),
            style_handles: HashMap::new(),
            symbols: HashMap::new(),
            blocks: HashMap::new(),
            #[cfg(feature = "mline-pilot")]
            block_ids: HashMap::new(),
            entity_ids: HashMap::new(),
            hatch_sources: HashMap::new(),
            hatch_sources_kept: Vec::new(),
            #[cfg(feature = "mline-pilot")]
            uncaptured: HashMap::new(),
            #[cfg(feature = "mline-pilot")]
            packages: HashMap::new(),
            viewport_clips: HashMap::new(),
            picture_blocks: HashMap::new(),
            pictures_kept: Vec::new(),
            fields: HashSet::new(),
            layout_ids: HashMap::new(),
            ucs_ids: HashMap::new(),
            dim_styles: HashMap::new(),
            dim_styles_pending: std::collections::HashSet::new(),
            dimension_sources: HashMap::new(),
        };

        #[cfg(feature = "mline-pilot")]
        let native_ifc_identities = writer.roundtrip.map(|context| context.ifc_identities());
        #[cfg(not(feature = "mline-pilot"))]
        let native_ifc_identities = None;
        writer.ifc_xrefs =
            ifc_xref::read_definitions(document, &mut writer.drawing, native_ifc_identities)?;
        annotation::write_scales(&mut writer)?;
        annotation_views::export(&mut writer)?;
        tables::write(&mut writer)?;
        dimension::write_styles(&mut writer)?;
        multi_leader::export_styles(&mut writer)?;
        table_resources::export(&mut writer)?;
        table_style::export_styles(&mut writer)?;

        #[cfg(feature = "mline-pilot")]
        let model_entities = selection_preservation::model_entities(document);
        #[cfg(feature = "mline-pilot")]
        let mut opaque = selection_preservation::capture_group(
            &mut writer,
            &model_entities,
            selection_preservation::Owner::Model,
        )?;
        #[cfg(not(feature = "mline-pilot"))]
        let model_entities = document.model_space_entities();
        let path = format!(
            "/cad/d{}/layout/{}",
            writer.drawing.drawing_id, writer.drawing.model.id
        );
        for (position, entity) in model_entities.into_iter().enumerate() {
            #[cfg(feature = "mline-pilot")]
            if let Some(root) = opaque.remove(&entity.common().handle) {
                writer.drawing.model.entities.push(root);
                continue;
            }
            if let Some(entity) = writer.member(entity, &path, position)? {
                writer.drawing.model.entities.push(entity);
            }
        }
        let referred = records::references(document);
        for record in document.block_records.iter() {
            if !record.is_anonymous() || referred.contains(&record.handle) {
                writer.block(&record.name)?;
            }
        }
        layout::write(&mut writer)?;
        // The picture of a dimension or table goes with it. Any other block
        // without a name is kept, also when nothing is known to insert it.
        for may_be_picture in [false, true] {
            let pictures = writer.pictures();
            for record in document.block_records.iter() {
                let name = name_key(&record.name);
                let is_picture = name.starts_with("*d") || name.starts_with("*t");
                if is_picture == may_be_picture && !pictures.contains(&name) {
                    writer.block(&record.name)?;
                }
            }
        }
        layout::link_clips(&mut writer);
        attributes::finish_export(&mut writer);
        leader::link_export(&mut writer);
        let ids = &writer.entity_ids;
        let sources = &writer.hatch_sources;
        let drawing = &mut writer.drawing;
        let scopes = drawing.blocks.iter_mut().map(|block| &mut block.entities);
        let papers = drawing
            .paper_layouts
            .iter_mut()
            .map(|paper| &mut paper.entities);
        for entities in scopes.chain(papers).chain([&mut drawing.model.entities]) {
            link_hatches(entities, ids, sources, &mut writer.hatch_sources_kept);
            dimension::link_associations(
                entities,
                ids,
                &writer.dimension_sources,
                &mut writer.losses,
            );
        }
        ifc_anchors::export(&mut writer)?;

        annotation_hatch::export_all(&mut writer);
        annotation_policy::export(&mut writer);
        table::finish_export(&mut writer);
        table_resources::bind_export(&mut writer);
        table_style::check_templates(&mut writer);
        #[cfg(feature = "mline-pilot")]
        if let Some(context) = context.as_deref() {
            context.emit(&mut writer)?;
        }
        plot_styles::assignments_out(&mut writer);
        let block_losses = std::mem::take(&mut writer.block_losses);
        writer.losses.merge(block_losses);
        records::export(&mut writer)?;
        writer.drawing.sort_by_id();
        records::export_stored(&mut writer);
        records::export_partial(&mut writer);
        ifccad::validate_ifccad_document(&writer.drawing)?;
        #[cfg(feature = "mline-pilot")]
        let saved = context
            .as_deref()
            .map(|_| selection_preservation::SavedIdentities::from_writer(&writer, given));
        let (losses, remarks) = writer.losses.into_parts();
        let outcome = IfccadExportOutcome {
            drawing: writer.drawing,
            losses,
            remarks,
            entity_ids: writer.entity_ids.into_iter().collect(),
            cad_records: writer.cad_records,
        };
        #[cfg(feature = "mline-pilot")]
        if let (Some(context), Some(saved)) = (context.take(), saved) {
            context.remember_export(saved);
        }
        Ok(outcome)
    }
}

/// A name in the drawing as a key. CAD takes names that differ in the case of
/// a letter for the same one, an `Ä` as much as an `A`.
fn name_key(name: &str) -> String {
    match name.is_ascii() {
        true => name.to_ascii_lowercase(),
        false => acadrust::tables::normalize_name(name).to_ascii_lowercase(),
    }
}

/// Whether a command, or a file from before handles, made a table entry
/// without one.
fn lacks_handles(document: &Document) -> bool {
    fn lacks<T: acadrust::tables::TableEntry>(table: &acadrust::tables::Table<T>) -> bool {
        table.iter().any(|entry| entry.handle().is_null())
    }
    lacks(&document.layers)
        || lacks(&document.line_types)
        || lacks(&document.text_styles)
        || lacks(&document.dim_styles)
        || lacks(&document.app_ids)
        || lacks(&document.views)
        || lacks(&document.vports)
        || lacks(&document.ucss)
        || lacks(&document.block_records)
}

/// The empty drawing a first export of `document` starts from: what it is
/// called, and the numbers its ids go on from.
fn first_drawing(
    document: &Document,
    identities: &identity::Identities,
) -> Result<IfccadDocument, Error> {
    let mut drawing = load_ifccad_bytes(TEMPLATE.as_bytes(), Default::default())?.into_document();
    let info = &document.summary_info;
    let get = |name: &str| {
        info.custom_properties
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
    };
    drawing.header = IfccadHeader {
        id: get(HEADER_ID).unwrap_or_else(|| header_id(document)),
        data_version: get(DATA_VERSION).unwrap_or_else(|| FIRST_DATA_VERSION.to_string()),
        author: match info.author.as_str() {
            "" => NO_AUTHOR.to_string(),
            author => author.to_string(),
        },
        timestamp: rfc3339(now_seconds()),
    };
    drawing.drawing_id = get(DRAWING_ID)
        .and_then(|id| id.parse().ok())
        .unwrap_or_else(|| identity::drawing_id(document));
    identity::raise_counters(document, &mut drawing.id_counters);
    let model = layout::layout_handle(document, document.header.model_space_block_handle);
    if let Some(model) = model.and_then(|model| identities.id(Domain::Layout, model)) {
        drawing.model.id = model;
    }
    Ok(drawing)
}

/// The IFCX id of a document that was not read from IFCX.
fn header_id(document: &Document) -> String {
    ifccad::normalize_ifccad_fingerprint_guid(&document.header.fingerprint_guid)
        .unwrap_or_else(|| "opencad-drawing".to_string())
}

/// A drawing's document before its entities: settings, tables, styles, empty
/// blocks and sheets.
struct Structure<'a> {
    document: Document,
    names: Names,
    /// The members of each block, by the block record to own them.
    blocks: Vec<(Handle, &'a Vec<IfccadEntity>)>,
    /// The block records of the sheets, in tab order.
    papers: Vec<Handle>,
    #[cfg(feature = "mline-pilot")]
    polyline_children: polyline_supplement::ImportChildren,
}

fn structure_in<'a>(
    drawing: &'a IfccadDocument,
    #[cfg(feature = "mline-pilot")] context: Option<&mut IfccadRoundtripContext>,
    losses: &mut Losses,
) -> Result<Structure<'a>, Error> {
    #[cfg(feature = "mline-pilot")]
    let retains_file_metadata = context.is_some();
    #[cfg(not(feature = "mline-pilot"))]
    let retains_file_metadata = false;
    let identities = identity::Identities::plan(drawing);
    let mut document = identities.new_document(drawing);
    #[cfg(feature = "mline-pilot")]
    let polyline_children = polyline_supplement::reserve_children(drawing, &mut document)?;
    records::import_header(drawing, &mut document)?;
    document.header.insertion_units = unit_code(&drawing.length_unit);
    document.header.plotstyle_mode = drawing.plot_style_mode == IfccadPlotStyleMode::ColorDependent;
    document.header.xclip_frame = match drawing.instance_clip_frame {
        ifccad::IfccadClipFrameMode::Hidden => 0,
        ifccad::IfccadClipFrameMode::DisplayAndPlot => 1,
        ifccad::IfccadClipFrameMode::DisplayOnly => 2,
    };
    document.header.attribute_visibility = match drawing.attribute_visibility {
        ifccad::IfccadAttributeVisibility::Normal => 1,
        ifccad::IfccadAttributeVisibility::HideAll => 0,
        ifccad::IfccadAttributeVisibility::ShowAll => 2,
    };
    let derived = [
        (HEADER_ID, header_id(&document), drawing.header.id.clone()),
        (
            DATA_VERSION,
            FIRST_DATA_VERSION.to_string(),
            drawing.header.data_version.clone(),
        ),
        (
            DRAWING_ID,
            identity::drawing_id(&document).to_string(),
            drawing.drawing_id.to_string(),
        ),
    ];
    // A drawing without a fingerprint gets a creation date at its first save,
    // so the number derived from the two would then be another one.
    let settled = identity::has_identity(&document);
    let info = &mut document.summary_info;
    for (name, derived, given) in derived {
        if given != derived || (name == DRAWING_ID && !settled) {
            set(&mut info.custom_properties, name, given);
        }
    }
    if info.author.is_empty() && drawing.header.author != NO_AUTHOR {
        info.author = drawing.header.author.clone();
    }

    let mut names = Names {
        identities,
        file_sources: drawing.external_sources.clone(),
        ..Default::default()
    };
    xref::sources_in(drawing, &mut document, &mut names, losses)?;
    ifc_xref::add_blocks(drawing, &mut document, &mut names, retains_file_metadata)?;
    #[cfg(feature = "mline-pilot")]
    if let Some(context) = context {
        context.remember_external_sources(drawing, &document, &names);
    }
    annotation::read_scales(drawing, &mut document, &mut names);
    annotation_views::import(drawing, &mut document, &mut names)?;
    tables::read(drawing, &mut document, &mut names, losses)?;
    table_resources::allocate(drawing, &mut document, &mut names);

    // Every definition exists before any member is converted, so inserts
    // of blocks defined later in the file resolve.
    let mut blocks = Vec::new();
    for block in &drawing.blocks {
        let mut record = BlockRecord::new(block.name.clone());
        if record.is_model_space()
            || record.is_paper_space()
            || document.block_records.get(&block.name).is_some()
        {
            losses.note(format!("block {}", block.name));
            continue;
        }
        record.description = block.description.clone();
        record.flags.anonymous = block.anonymous;
        record.explodable = block.explodable;
        record.scale_uniformly = block.uniform_scaling;
        record.base_point = vector(block.base_point);
        record.units = unit_code(&block.insertion_unit);
        record.flags.has_attributes = (block.entities.iter())
            .filter_map(IfccadEntity::as_native)
            .any(|entity| matches!(entity.kind, IfccadEntityKind::AttributeDefinition(_)));
        record.handle =
            names
                .identities
                .place(&mut document, identity::Domain::Block, block.id, None);
        let name = format!("{}{}", identity::BLOCK, block.name);
        record.block_entity_handle =
            (names.identities).own(&mut document, &format!("{name}/BLOCK"));
        record.block_end_handle = (names.identities).own(&mut document, &format!("{name}/ENDBLK"));
        let mut start = Block::new(block.name.clone(), record.base_point);
        start.description = block.description.clone();
        start.common.handle = record.block_entity_handle;
        start.common.owner_handle = record.handle;
        let mut end = BlockEnd::new();
        end.common.handle = record.block_end_handle;
        end.common.owner_handle = record.handle;
        annotation::import_definition(block.annotation, record.handle, &mut document, losses)?;
        names.blocks.insert(block.id, block.name.clone());
        blocks.push((record.handle, &block.entities));
        document.block_records.add(record)?;
        document.add_entity(EntityType::Block(start))?;
        document.add_entity(EntityType::BlockEnd(end))?;
    }
    leader::prepare_none_arrow(drawing, &mut document)?;
    dimension::read_styles(drawing, &mut document, &mut names, losses)?;
    multi_leader::import_styles(drawing, &mut document, &mut names)?;
    table_style::import_styles(drawing, &mut document, &mut names)?;
    let papers = layout::read(drawing, &mut document, &names.identities, losses)?;
    Ok(Structure {
        document,
        names,
        blocks,
        papers,
        #[cfg(feature = "mline-pilot")]
        polyline_children,
    })
}

/// Point each hatch loop at its boundary source entities, the ones that are
/// in the same scope and can bound a hatch.
fn link_hatches(
    entities: &mut [IfccadEntity],
    ids: &HashMap<Handle, u64>,
    sources: &HashMap<u64, Vec<Vec<Handle>>>,
    kept: &mut Vec<(u64, usize, Handle)>,
) {
    let eligible: std::collections::HashSet<u64> = entities
        .iter()
        .filter_map(IfccadEntity::as_native)
        .filter(|entity| entity.kind.is_hatch_boundary_source())
        .map(|entity| entity.id)
        .collect();
    for entity in entities {
        let IfccadEntity::Native(IfccadNativeEntity {
            id,
            kind: IfccadEntityKind::Hatch(hatch),
            ..
        }) = entity
        else {
            continue;
        };
        let Some(handles) = sources.get(id) else {
            continue;
        };
        for (index, (hatch_loop, handles)) in hatch.loops.iter_mut().zip(handles).enumerate() {
            hatch_loop.source_entity_ids.clear();
            for handle in handles {
                match ids.get(handle).filter(|id| eligible.contains(id)) {
                    Some(source) => hatch_loop.source_entity_ids.push(*source),
                    None => kept.push((*id, index, *handle)),
                }
            }
        }
    }
}

/// Names of what IFCX refers to by id.
#[derive(Default)]
struct Names {
    identities: identity::Identities,
    file_sources: Vec<ifccad::IfccadExternalSource>,
    external_sources: HashMap<
        (
            ifccad::IfccadExternalSourceId,
            ifccad::IfccadXrefReferenceType,
        ),
        String,
    >,
    ifc_xrefs: HashMap<
        ifccad::IfccadIfcXrefDefinitionId,
        (String, Vec<acadrust::xdata::ExtendedDataRecord>),
    >,
    table_data_links: HashMap<ifccad::IfccadTableDataLinkId, Handle>,
    table_styles: HashMap<ifccad::IfccadTableStyleId, Handle>,
    multi_leader_styles: HashMap<ifccad::IfccadMultiLeaderStyleId, Handle>,
    annotation_views: HashMap<ifccad::IfccadAnnotationViewId, Handle>,
    model_window_handles: HashMap<ifccad::IfccadModelWindowId, Handle>,
    annotation_scales: HashMap<ifccad::IfccadAnnotationScaleId, Handle>,
    layers: HashMap<u64, String>,
    layer_handles: HashMap<u64, Handle>,
    /// Dimension styles: name, settings and per-kind overrides.
    dim_styles: HashMap<
        ifccad::IfccadDimensionStyleId,
        (
            String,
            ifccad::IfccadDimensionSettings,
            BTreeMap<ifccad::dimension::DimensionKind, ifccad::IfccadDimensionOverrides>,
        ),
    >,
    line_patterns: HashMap<IfccadLinePatternId, String>,
    styles: HashMap<IfccadTextStyleId, String>,
    style_handles: HashMap<IfccadTextStyleId, Handle>,
    symbols: HashMap<IfccadExternalSourceId, Handle>,
    blocks: HashMap<u64, String>,
    ucs: HashMap<IfccadUcsId, String>,
}

fn add_in(
    document: &mut Document,
    entity: &IfccadEntity,
    owner: Handle,
    drawing: &IfccadDocument,
    names: &Names,
    losses: &mut Losses,
) -> Result<Option<Handle>, Error> {
    let IfccadEntity::Native(entity) = entity else {
        losses.note("an entity ifccad keeps only as opaque data");
        return Ok(None);
    };
    let converted = match &entity.kind {
        IfccadEntityKind::Xref(source) => xref::insert_in(source, names, losses),
        IfccadEntityKind::Dimension(source) => {
            dimension::dimension_in(source, document, names, losses)
        }
        IfccadEntityKind::Leader(source) => Some(leader::leader_in(source, document, names)?),
        IfccadEntityKind::Tolerance(source) => Some(leader::tolerance_in(source, document, names)?),
        IfccadEntityKind::Spline(source) => Some(EntityType::Spline(spline::to_cad(source)?)),
        IfccadEntityKind::Table(source) => Some(EntityType::Table(Box::new(table::input(
            source, document, names,
        )?))),
        // A hatch whose boundary cannot be rebuilt is a loss, not a failed import.
        IfccadEntityKind::Hatch(source) => hatch::hatch_in(source).ok(),
        IfccadEntityKind::MultiLeader(source) => {
            Some(multi_leader::import(source, names, document, losses)?)
        }
        IfccadEntityKind::Image(source) => Some(image::image_in(source, names)?),
        IfccadEntityKind::Mesh(source) => {
            Some(records::mesh_in(drawing, entity.id, source, losses))
        }
        kind => entity_in(kind, names, losses),
    };
    let Some(mut converted) = converted else {
        losses.note(kind_name(&entity.kind));
        return Ok(None);
    };
    let common = converted.common_mut();
    common.handle = names.identities.handle(Domain::Entity, entity.id);
    common.owner_handle = owner;
    common.layer = names
        .layers
        .get(&entity.layer_id)
        .cloned()
        .unwrap_or_else(|| "0".to_string());
    appearance_in(&entity.appearance, names, common, losses);
    common.invisible = !entity.visible;
    common.linetype_scale = entity.line_pattern_scale;
    if let EntityType::Polyline3D(polyline) = &mut converted {
        let layer = &polyline.common.layer;
        for vertex in &mut polyline.vertices {
            vertex.layer.clone_from(layer);
        }
    }
    if let (IfccadEntityKind::Dimension(source), EntityType::Dimension(target)) =
        (&entity.kind, &mut converted)
    {
        if let Some(name) = dimension_graphics::import(
            source,
            entity.id,
            entity.layer_id,
            owner,
            drawing,
            document,
            names,
            losses,
        )?
        .or_else(|| records::picture_block(drawing, names, entity.id, None))
        {
            target.base_mut().block_name = name;
        }
    }
    let picture = match &entity.kind {
        IfccadEntityKind::Leader(value) => value.graphics.as_ref(),
        IfccadEntityKind::MultiLeader(value) => value.graphics.as_ref(),
        IfccadEntityKind::Tolerance(value) => value.graphics.as_ref(),
        _ => None,
    };
    if let (IfccadEntityKind::Table(source), EntityType::Table(target)) =
        (&entity.kind, &mut converted)
    {
        if let Some(graphics) = &source.graphics {
            if let Some((name, handle)) = dimension_graphics::import_table(
                graphics, entity.id, drawing, document, names, losses,
            )? {
                target.block_name = name;
                target.block_record_handle = Some(handle);
            }
        } else if let Some(name) = records::picture_block(drawing, names, entity.id, None) {
            let record = document.block_records.get(&name);
            target.block_record_handle = record.map(|record| record.handle);
            target.block_name = name;
        }
    }
    if let Some(picture) = picture {
        // A saved picture that cannot be restored is dropped; the entity
        // is drawn from its own data.
        match leader_graphics::restore(drawing, document, names, picture, losses) {
            Ok(data) => converted.common_mut().graphic_data = Some(data),
            Err(error) => losses.note(format!(
                "{} saved picture dropped: {error}",
                kind_name(&entity.kind)
            )),
        }
    }
    let cad_color = converted.common().color;
    let handle = document.add_entity(converted)?;
    let clip = match &entity.kind {
        IfccadEntityKind::Xref(xref) => xref.clip.as_deref(),
        IfccadEntityKind::BlockInstance { clip, .. } => clip.as_deref(),
        _ => None,
    };
    if let Some(clip) = clip {
        instance_clip::attach(document, handle, clip, losses)?;
    }
    if let IfccadMode::Explicit(color) = &entity.appearance.color {
        note_indexed_color_loss(
            losses,
            color,
            cad_color,
            handle,
            format_args!("IFCCAD entity {}", entity.id),
        );
    }
    annotation::import_entity(&entity.kind, handle, document, names, losses)?;
    Ok(Some(handle))
}

struct Writer<'a> {
    file_sources: file_sources::State,
    external_sources: HashMap<Handle, ifccad::IfccadExternalSourceId>,
    ifc_xrefs: HashMap<Handle, ifccad::IfccadIfcXrefDefinitionId>,
    #[cfg(feature = "mline-pilot")]
    roundtrip: Option<&'a IfccadRoundtripContext>,
    table_data_links: HashMap<Handle, ifccad::IfccadTableDataLinkId>,
    table_styles: HashMap<Handle, ifccad::IfccadTableStyleId>,
    table_picture: bool,
    multi_leader_styles: HashMap<Handle, ifccad::IfccadMultiLeaderStyleId>,
    annotation_views: HashMap<Handle, ifccad::IfccadAnnotationViewId>,
    model_window_handles: HashMap<Handle, ifccad::IfccadModelWindowId>,
    annotation_scales: HashMap<Handle, ifccad::IfccadAnnotationScaleId>,
    document: &'a Document,
    drawing: IfccadDocument,
    identities: Rc<identity::Identities>,
    /// Entities IFCCAD has no kind for.
    omitted: Vec<records::Omitted>,
    /// Why IFCCAD could not hold an object it has a kind for.
    refused: HashMap<Handle, String>,
    /// Entities IFCCAD holds, and what of each it does not.
    partial: std::collections::BTreeMap<Handle, Vec<String>>,
    data_tables: HashMap<ifccad::IfccadDataTableId, Handle>,
    cad_records: Vec<IfccadCadRecord>,
    losses: Losses,
    /// What is lost outside the values of the entity at hand, such as in a
    /// block or a picture. No CAD record of that entity makes up for it.
    block_losses: Losses,
    layers: HashMap<String, u64>,
    /// Line pattern ids by lower-case linetype name.
    line_patterns: HashMap<String, IfccadLinePatternId>,
    styles: HashMap<String, IfccadTextStyleId>,
    style_handles: HashMap<Handle, IfccadTextStyleId>,
    /// Symbol sources by the handle of their shape-file style.
    symbols: HashMap<Handle, IfccadExternalSourceId>,
    /// Block ids by lower-case name; `None` for blocks IFCX cannot hold.
    blocks: HashMap<String, Option<u64>>,
    #[cfg(feature = "mline-pilot")]
    block_ids: HashMap<Handle, u64>,
    entity_ids: HashMap<Handle, u64>,
    /// Boundary source handles of each hatch loop, by hatch id.
    hatch_sources: HashMap<u64, Vec<Vec<Handle>>>,
    /// The sources IFCCAD cannot name, by hatch id and loop.
    hatch_sources_kept: Vec<(u64, usize, Handle)>,
    /// Why an entity to be preserved is converted on its own instead.
    #[cfg(feature = "mline-pilot")]
    uncaptured: HashMap<Handle, String>,
    #[cfg(feature = "mline-pilot")]
    packages: selection_preservation::Packages,
    /// Clip boundary of each clipped viewport, by viewport handle.
    viewport_clips: HashMap<Handle, Handle>,
    /// The entity each picture block belongs to, by lower-case block name.
    picture_blocks: HashMap<String, Handle>,
    /// The pictures IFCCAD cannot draw, and the entity each belongs to.
    pictures_kept: Vec<(Handle, records::Picture)>,
    /// The fields IFCCAD holds, with the attribute or table they belong to.
    fields: HashSet<Handle>,
    /// Paper layout ids by LAYOUT object handle.
    layout_ids: HashMap<Handle, u64>,
    ucs_ids: HashMap<String, IfccadUcsId>,
    /// Dimension style ids and settings by lower-case name.
    dim_styles: HashMap<
        String,
        (
            ifccad::IfccadDimensionStyleId,
            ifccad::IfccadDimensionSettings,
        ),
    >,
    /// Dimension styles being registered, so a marker block that uses its
    /// own style does not register it again.
    dim_styles_pending: std::collections::HashSet<String>,
    /// Point associations of each associated dimension, by its handle.
    dimension_sources: HashMap<
        Handle,
        Vec<(
            ifccad::dimension::DimensionRole,
            Handle,
            ifccad::dimension::DimensionPointSelector,
        )>,
    >,
}

impl Writer<'_> {
    fn entity_id(&mut self, handle: Handle) -> Result<u64, Error> {
        if let Some(id) = self.entity_ids.get(&handle) {
            return Ok(*id);
        }
        #[cfg(feature = "mline-pilot")]
        let existing = self.roundtrip.and_then(|context| context.entity_id(handle));
        #[cfg(not(feature = "mline-pilot"))]
        let existing = None;
        let id = match existing.or_else(|| self.identities.id(Domain::Entity, handle)) {
            Some(id) => id,
            None => self.drawing.id_counters.allocate_entity_id()?,
        };
        self.entity_ids.insert(handle, id);
        Ok(id)
    }

    #[cfg(feature = "mline-pilot")]
    fn preserved_identity(
        &mut self,
        handle: Handle,
    ) -> Result<
        (
            ifccad::IfccadPreservationRecordId,
            Vec<ifccad::IfccadPreservationBinding>,
        ),
        Error,
    > {
        if let Some(identity) = self
            .roundtrip
            .and_then(|context| context.preserved_identity(handle))
        {
            return Ok(identity);
        }
        Ok((
            self.drawing.id_counters.allocate_preservation_record_id()?,
            Vec::new(),
        ))
    }

    /// The blocks that converted dimensions and tables are drawn by, which
    /// IFCCAD holds as their picture.
    fn pictures(&self) -> HashSet<String> {
        let kept: HashSet<Handle> = (self.pictures_kept.iter())
            .filter_map(|(_, picture)| match picture.saved {
                records::Saved::Block { record, .. } => Some(record),
                records::Saved::Commands(_) => None,
            })
            .collect();
        let is_kept = |name: &str| {
            let record = self.document.block_records.get(name);
            record.is_some_and(|record| kept.contains(&record.handle))
        };
        (self.picture_blocks.iter())
            .filter(|(name, entity)| self.entity_ids.contains_key(entity) && !is_kept(name))
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// `entity` as a member of `owner`, the path of a layout or block. What
    /// IFCCAD has no kind for, or cannot hold as it is, is left to the CAD
    /// records: one entity never keeps a drawing from being saved.
    fn member(
        &mut self,
        entity: &EntityType,
        owner: &str,
        position: usize,
    ) -> Result<Option<IfccadEntity>, Error> {
        let outer = std::mem::take(&mut self.losses);
        let converted = self.entity(entity).unwrap_or_else(|reason| {
            self.forget(entity);
            self.refused
                .insert(entity.common().handle, reason.to_string());
            None
        });
        let mut losses = std::mem::replace(&mut self.losses, outer);
        if converted.is_some() {
            let handle = entity.common().handle;
            let missed = losses.take_messages();
            if !missed.is_empty() && self.identities.id(Domain::Entity, handle).is_some() {
                self.partial.insert(handle, missed);
            } else {
                missed.into_iter().for_each(|what| self.losses.note(what));
            }
            self.losses.merge(losses);
            #[cfg(feature = "mline-pilot")]
            if let Some(reason) = self.uncaptured.remove(&entity.common().handle) {
                self.losses.located_loss(entity.common().handle, reason);
            }
        } else {
            self.omitted.push(records::Omitted {
                handle: entity.common().handle,
                owner: owner.to_owned(),
                position,
            });
        }
        Ok(converted)
    }

    /// Leave an entity that has its place in the drawing already to the CAD
    /// records, as [`Self::member`] does at once.
    fn leave_out(&mut self, handle: Handle, reason: String) {
        let Some(id) = self.entity_ids.get(&handle).copied() else {
            return;
        };
        if let Some(entity) = self.document.get_entity(handle) {
            self.forget(entity);
        }
        let cad = format!("/cad/d{}", self.drawing.drawing_id);
        let blocks = (self.drawing.blocks.iter_mut())
            .map(|block| (format!("{cad}/block/{}", block.id), &mut block.entities));
        let papers = (self.drawing.paper_layouts.iter_mut())
            .map(|paper| (format!("{cad}/layout/{}", paper.id), &mut paper.entities));
        let model = &mut self.drawing.model;
        let model = (format!("{cad}/layout/{}", model.id), &mut model.entities);
        for (owner, entities) in blocks.chain(papers).chain([model]) {
            let Some(mut position) = entities.iter().position(|entity| entity.id() == id) else {
                continue;
            };
            entities.remove(position);
            let mut before: Vec<_> = (self.omitted.iter())
                .filter(|omitted| omitted.owner == owner)
                .map(|omitted| omitted.position)
                .collect();
            before.sort_unstable();
            position += (before.into_iter()).fold(0, |passed, at| {
                passed + usize::from(at <= position + passed)
            });
            self.omitted.push(records::Omitted {
                handle,
                owner,
                position,
            });
            break;
        }
        self.hatch_sources_kept.retain(|(hatch, ..)| *hatch != id);
        self.refused.insert(handle, reason);
    }

    /// Drop what a conversion that failed had registered.
    fn forget(&mut self, entity: &EntityType) {
        let handle = entity.common().handle;
        self.entity_ids.remove(&handle);
        self.dimension_sources.remove(&handle);
        if let EntityType::Insert(insert) = entity {
            for attribute in &insert.attributes {
                self.entity_ids.remove(&attribute.common.handle);
            }
        }
    }

    fn entity(&mut self, entity: &EntityType) -> Result<Option<IfccadEntity>, Error> {
        if !matches!(
            entity,
            EntityType::Leader(_) | EntityType::MultiLeader(_) | EntityType::Tolerance(_)
        ) {
            if (entity.common().graphic_data.as_ref()).is_some_and(|data| records::draws(data)) {
                return Err("drawing commands of its own".into());
            }
            return self.entity_value(entity);
        }
        let owner = format!(
            "{} {}",
            entity.as_entity().entity_type(),
            entity.common().handle
        );
        let before = self.losses.content_snapshot();
        let value = self
            .entity_value(entity)
            .map_err(|error| annotation::invalid(&format!("{owner}: {error}")));
        self.losses.locate_new_content(&before, &owner);
        value
    }
    fn entity_value(&mut self, entity: &EntityType) -> Result<Option<IfccadEntity>, Error> {
        let Some(mut kind) = self.kind(entity)? else {
            return Ok(None);
        };
        if let EntityType::Insert(insert) = entity {
            match instance_clip::out(self, insert)? {
                instance_clip::ClipExport::Absent => {}
                instance_clip::ClipExport::Present(clip) => match &mut kind {
                    IfccadEntityKind::Xref(xref) => xref.clip = Some(clip),
                    IfccadEntityKind::BlockInstance { clip: value, .. } => *value = Some(clip),
                    _ => return Err("clip attached to non-instance conversion".into()),
                },
                instance_clip::ClipExport::Unsupported => return Ok(None),
            }
        }
        if let (EntityType::Dimension(source), IfccadEntityKind::Dimension(target)) =
            (entity, &mut kind)
        {
            // A picture is a block, which the record of the dimension lacks.
            let own = std::mem::take(&mut self.losses);
            let graphics = dimension_graphics::capture(self, source, &target.placement, None);
            let picture = std::mem::replace(&mut self.losses, own);
            self.block_losses.merge(picture);
            target.graphics = graphics?;
        }
        annotation::export_entity(self, entity, &mut kind)?;
        annotation_leader::export(self, entity, &mut kind)?;
        let picture = match &mut kind {
            IfccadEntityKind::Leader(value) => Some(&mut value.graphics),
            IfccadEntityKind::MultiLeader(value) => Some(&mut value.graphics),
            IfccadEntityKind::Tolerance(value) => Some(&mut value.graphics),
            _ => None,
        };
        if let Some(picture) = picture {
            let commands = entity.common().graphic_data.as_deref();
            *picture = match (leader_graphics::capture(self, commands), commands) {
                (Ok(captured), _) => captured,
                (Err(reason), commands) => {
                    let picture = records::Picture {
                        saved: records::Saved::Commands(commands.unwrap_or_default().to_vec()),
                        reason: reason.to_string(),
                    };
                    self.pictures_kept.push((entity.common().handle, picture));
                    None
                }
            };
        }
        let own = std::mem::take(&mut self.losses);
        let scales = annotation_dimension::export_entity(self, entity, &mut kind);
        let pictures = std::mem::replace(&mut self.losses, own);
        self.block_losses.merge(pictures);
        scales?;
        file_sources::bind_entity_fonts(self, entity.common().handle, &mut kind)?;
        let common = entity.common();
        // A table gets its cell resources once every entity is converted.
        if !matches!(kind, IfccadEntityKind::Table(_)) {
            let model = self.document.header.model_space_block_handle;
            ifccad::validate_ifccad_entity_kind(
                &self.drawing,
                &kind,
                common.owner_handle == model,
            )?;
        }
        let layer_id = match self.layers.get(&name_key(&common.layer)) {
            Some(id) => *id,
            None if common.layer.is_empty() => self.layers.get("0").copied().unwrap_or(0),
            // A name without a layer means a layer as every new one is.
            None => tables::layer_out(self, &Layer::new(common.layer.clone()))?,
        };
        let id = self.entity_id(common.handle)?;
        if let EntityType::Hatch(hatch) = entity {
            let sources: Vec<_> = hatch
                .paths
                .iter()
                .map(|p| p.boundary_handles.clone())
                .collect();
            if sources.iter().any(|handles| !handles.is_empty()) {
                self.hatch_sources.insert(id, sources);
            }
        }
        #[cfg(feature = "mline-pilot")]
        if matches!(entity, EntityType::Polyline2D(_)) {
            polyline_supplement::capture(self, entity, id, &kind)?;
        }
        Ok(Some(IfccadEntity::Native(IfccadNativeEntity {
            id,
            visible: !common.invisible,
            layer_id,
            appearance: appearance_out(common, &self.line_patterns, &mut self.block_losses),
            line_pattern_scale: common.linetype_scale,
            kind,
        })))
    }

    /// The id of block `name`, converting its definition the first time.
    fn block(&mut self, name: &str) -> Result<Option<u64>, Error> {
        let key = name_key(name);
        if let Some(id) = self.blocks.get(&key) {
            return Ok(*id);
        }
        let document = self.document;
        let Some(record) = document.block_records.get(name) else {
            return Ok(None);
        };
        if record.flags.is_external && !record.flags.is_xref && !record.flags.is_xref_overlay {
            self.blocks.insert(key, None);
            return Ok(None);
        }
        if record.flags.is_xref || record.flags.is_xref_overlay {
            if !ifc_xref::is_ifc_path(&record.xref_path) {
                self.external_source(record)?;
            }
            self.blocks.insert(key, None);
            return Ok(None);
        }
        if record.is_layout()
            || record.is_model_space()
            || record.is_paper_space()
            || record.flags.is_xref
            || record.flags.is_xref_overlay
        {
            self.blocks.insert(key, None);
            return Ok(None);
        }
        // The id is known before the members convert, so a block that
        // (wrongly) inserts itself does not recurse forever.
        #[cfg(feature = "mline-pilot")]
        let saved_id = self.roundtrip.and_then(|context| context.block_id(record));
        #[cfg(not(feature = "mline-pilot"))]
        let saved_id = None;
        let id = match saved_id.or_else(|| self.identities.id(Domain::Block, record.handle)) {
            Some(id) => id,
            None => self.drawing.id_counters.allocate_block_id()?,
        };
        self.blocks.insert(key.clone(), Some(id));
        #[cfg(feature = "mline-pilot")]
        self.block_ids.insert(record.handle, id);
        let outer = std::mem::take(&mut self.losses);
        let converted = self.block_members(record, id);
        let losses = std::mem::replace(&mut self.losses, outer);
        self.block_losses.merge(losses);
        if converted.is_err() {
            // A block that did not convert keeps no id: a later use must
            // not refer to a definition that was never written.
            self.blocks.remove(&key);
            #[cfg(feature = "mline-pilot")]
            self.block_ids.remove(&record.handle);
        }
        converted.map(Some)
    }

    fn block_members(&mut self, record: &BlockRecord, id: u64) -> Result<u64, Error> {
        let document = self.document;
        let mut entities = Vec::new();
        let members = dimension_graphics::ordered_members(document, record)?;
        #[cfg(feature = "mline-pilot")]
        let mut opaque = if members
            .iter()
            .any(|entity| selection_preservation::needs_preservation(entity))
            && crate::selection::block_definition::is_local(document, record)
        {
            selection_preservation::capture_group(
                self,
                &members,
                selection_preservation::Owner::Block(record.handle),
            )?
        } else {
            HashMap::new()
        };
        let path = format!("/cad/d{}/block/{id}", self.drawing.drawing_id);
        for (position, entity) in members.into_iter().enumerate() {
            #[cfg(feature = "mline-pilot")]
            if let Some(root) = opaque.remove(&entity.common().handle) {
                entities.push(root);
                continue;
            }
            if let Some(entity) = self.member(entity, &path, position)? {
                entities.push(entity);
            }
        }
        let annotation = annotation::export_definition(
            document,
            record.handle,
            Some(record.block_entity_handle),
            None,
            &mut self.losses,
        )?;
        self.drawing.blocks.push(IfccadBlockDefinition {
            annotation,
            description: record.description.clone(),
            anonymous: record.is_anonymous(),
            explodable: record.explodable,
            uniform_scaling: record.scale_uniformly,
            bounds_quality: None,
            id,
            name: record.name.clone(),
            base_point: array(record.base_point),
            insertion_unit: unit_name(record.units),
            bounds: None,
            entities,
        });
        Ok(id)
    }

    fn kind(&mut self, entity: &EntityType) -> Result<Option<IfccadEntityKind>, Error> {
        Ok(Some(match entity {
            EntityType::Line(line) => IfccadEntityKind::LineSegment {
                start: array(line.start),
                end: array(line.end),
                thickness: line.thickness,
                extrusion_direction: array(unit_direction(line.normal)?),
            },
            EntityType::Point(point) => IfccadEntityKind::Point {
                placement: point_placement(
                    point.location,
                    unit_direction(point.normal)?,
                    point.x_axis_angle,
                ),
                thickness: point.thickness,
            },
            EntityType::Circle(circle) => IfccadEntityKind::Circle {
                radius: circle.radius,
                placement: placement_out(circle.center, unit_direction(circle.normal)?, 0.0),
                thickness: circle.thickness,
            },
            EntityType::Arc(arc) => IfccadEntityKind::Arc {
                radius: arc.radius,
                start_parameter: arc.start_angle,
                sweep_parameter: match (arc.end_angle - arc.start_angle).rem_euclid(TAU) {
                    0.0 => TAU,
                    sweep => sweep,
                },
                placement: placement_out(arc.center, unit_direction(arc.normal)?, 0.0),
                thickness: arc.thickness,
            },
            EntityType::Ellipse(ellipse) => {
                let axis = to_ocs(ellipse.major_axis, ellipse.normal);
                let major = axis.x.hypot(axis.y);
                let minor = major * ellipse.minor_axis_ratio;
                if !(major > 0.0 && minor > 0.0 && minor <= major) {
                    return Ok(None);
                }
                let placement = placement_out(
                    to_ocs(ellipse.center, ellipse.normal),
                    ellipse.normal,
                    axis.y.atan2(axis.x),
                );
                match (ellipse.end_parameter - ellipse.start_parameter).rem_euclid(TAU) {
                    0.0 => IfccadEntityKind::Ellipse {
                        semi_major_radius: major,
                        semi_minor_radius: minor,
                        placement,
                    },
                    sweep => IfccadEntityKind::EllipseArc {
                        semi_major_radius: major,
                        semi_minor_radius: minor,
                        start_parameter: ellipse.start_parameter,
                        sweep_parameter: sweep,
                        placement,
                    },
                }
            }
            EntityType::LwPolyline(polyline) => lw_polyline_kind(polyline)?,
            EntityType::Polyline2D(polyline) => {
                if polyline.flags.bits() & !129 != 0
                    || polyline.smooth_surface as i32 != 0
                    || polyline
                        .vertices
                        .iter()
                        .any(|v| v.flags.bits() != 0 || v.curve_tangent != 0. || v.location.z != 0.)
                {
                    return Ok(None);
                }
                self.losses.retained.push(Loss {handle:Some(polyline.common.handle),message:
                    if cfg!(feature = "mline-pilot") {"classic POLYLINE source form and vertex IDs use a guarded supplement; original default/override presence remains unavailable".into()} else {"classic POLYLINE mapped to PlanarPolyline; original default/override presence is unavailable or unassessed in the codec model; direct CAD return uses LWPOLYLINE".into()}});
                // The supplement holds these or says that it does not.
                if !cfg!(feature = "mline-pilot") && records::has_own_points(entity) {
                    self.losses
                        .note("the data and line weights of the points of a polyline");
                }
                if !cfg!(feature = "mline-pilot") && polyline.vertices.iter().any(|v| v.id != 0) {
                    self.losses.retained.push(Loss {
                        handle: Some(polyline.common.handle),
                        message: "classic POLYLINE vertex identifiers are not retained".into(),
                    });
                }
                classic_polyline_kind(polyline)?
            }
            EntityType::Polyline3D(polyline) => {
                if polyline.flags.spline_fit {
                    self.losses.note("the spline fit of a 3D polyline");
                }
                // Spline frame control points (flag 16) are not on the curve.
                let vertices: Vec<_> = polyline
                    .vertices
                    .iter()
                    .filter(|vertex| vertex.flags & 16 == 0)
                    .map(|vertex| array(vertex.position))
                    .collect();
                if vertices.len() < 2 {
                    return Ok(None);
                }
                IfccadEntityKind::SpatialPolyline {
                    vertices,
                    closed: polyline.flags.closed,
                    line_pattern_generation: generation(polyline.flags.linetype_continuous),
                }
            }
            EntityType::Solid(solid) => {
                let corners = [
                    solid.first_corner,
                    solid.second_corner,
                    solid.third_corner,
                    solid.fourth_corner,
                ];
                let elevation = solid.first_corner.z;
                if corners.iter().any(|corner| corner.z != elevation) {
                    return Ok(None);
                }
                let quadrilateral = IfccadFilledQuadrilateral {
                    placement: placement_out(Vector3::new(0.0, 0.0, elevation), solid.normal, 0.0),
                    corners: corners.map(|corner| [corner.x, corner.y]),
                    thickness: solid.thickness,
                };
                match solid.is_trace {
                    true => IfccadEntityKind::Trace(quadrilateral),
                    false => IfccadEntityKind::Solid(quadrilateral),
                }
            }
            EntityType::AttributeDefinition(a) => {
                return Ok(attributes::definition_out(self, a)?
                    .map(|v| IfccadEntityKind::AttributeDefinition(Box::new(v))))
            }
            EntityType::Text(text) => {
                let Some(&style_id) = self.styles.get(&name_key(&text.style)) else {
                    return Ok(None);
                };
                let content = text::text_runs(&text.value);
                if !(text.height > 0.0 && text.width_factor > 0.0)
                    || validate_text_runs(&content).is_err()
                {
                    return Ok(None);
                }
                let start = text.insertion_point;
                let alignment = text.alignment_point.unwrap_or(start);
                type H = TextHorizontalAlignment;
                // The point the text hangs from, its rotation, the rotation of
                // its frame, and how it is laid out.
                let (origin, rotation, frame, layout) = match text.horizontal_alignment {
                    H::Aligned | H::Fit => {
                        let (dx, dy) = (alignment.x - start.x, alignment.y - start.y);
                        let length = dx.hypot(dy);
                        if length <= 0.0 {
                            return Ok(None);
                        }
                        let (layout, is_sized) = match text.horizontal_alignment {
                            H::Aligned => {
                                let width_factor = text.width_factor;
                                let layout = TextLayout::Aligned {
                                    length,
                                    width_factor,
                                };
                                (layout, text.height != 1.0)
                            }
                            _ => {
                                let height = text.height;
                                (TextLayout::Fit { length, height }, text.width_factor != 1.0)
                            }
                        };
                        if is_sized {
                            (self.losses).note("the size that a text between two points came to");
                        }
                        (start, 0.0, dy.atan2(dx), layout)
                    }
                    H::Middle => (
                        alignment,
                        text.rotation,
                        0.0,
                        TextLayout::WholeTextMiddle {
                            height: text.height,
                            width_factor: text.width_factor,
                        },
                    ),
                    horizontal => {
                        let vertical = match text.vertical_alignment {
                            TextVerticalAlignment::Baseline => Vertical::Baseline,
                            TextVerticalAlignment::Bottom => Vertical::Bottom,
                            TextVerticalAlignment::Middle => Vertical::Middle,
                            TextVerticalAlignment::Top => Vertical::Top,
                        };
                        let horizontal = match horizontal {
                            H::Left => Horizontal::Left,
                            H::Center => Horizontal::Center,
                            _ => Horizontal::Right,
                        };
                        let origin = match (horizontal, vertical) {
                            (Horizontal::Left, Vertical::Baseline) => start,
                            _ => alignment,
                        };
                        let layout = TextLayout::Anchored {
                            horizontal,
                            vertical,
                            height: text.height,
                            width_factor: text.width_factor,
                        };
                        (origin, text.rotation, 0.0, layout)
                    }
                };
                IfccadEntityKind::Text(IfccadText {
                    annotation: None,
                    style_id,
                    placement: placement_out(origin, text.normal, frame),
                    rotation,
                    backward: text.generation_flags & 2 != 0,
                    upside_down: text.generation_flags & 4 != 0,
                    layout,
                    oblique_angle: text.oblique_angle,
                    thickness: text.thickness,
                    content,
                })
            }
            EntityType::Leader(value) => return leader::leader_out(self, value).map(Some),
            EntityType::MultiLeader(value) => return multi_leader::export(self, value).map(Some),
            EntityType::Tolerance(value) => return leader::tolerance_out(self, value).map(Some),
            // A spline IFCX cannot hold is reported as a loss by the caller.
            EntityType::Spline(value) => match spline::out(value) {
                Ok(spline) => IfccadEntityKind::Spline(Box::new(spline)),
                Err(_) => return Ok(None),
            },
            EntityType::MText(mtext) => return Ok(text::mtext_out(self, mtext)),
            EntityType::Hatch(hatch) => return Ok(hatch::hatch_out(hatch, &mut self.losses)),
            EntityType::Viewport(viewport) => return Ok(layout::viewport_out(self, viewport)),
            EntityType::Table(value) => {
                return table::out(self, value)
                    .map(|value| value.map(|table| IfccadEntityKind::Table(Box::new(table))));
            }
            EntityType::Dimension(dimension) => {
                return Ok(dimension::dimension_out(self, dimension))
            }
            EntityType::Insert(insert) => {
                if let Some(record) = self.document.block_records.get(&insert.block_name) {
                    if record.flags.is_xref || record.flags.is_xref_overlay {
                        return self.xref_kind(insert, record);
                    }
                }
                if insert.is_array() {
                    return Ok(None);
                }
                let Some(definition_id) = self.block(&insert.block_name)? else {
                    return Ok(None);
                };
                let attributes = attributes::children_out(self, insert)?;
                IfccadEntityKind::BlockInstance {
                    clip: None,
                    attributes,
                    annotation: None,
                    definition_id,
                    transform: IfccadBlockTransform {
                        placement: placement_out(insert.insert_point, insert.normal, 0.0),
                        rotation: insert.rotation,
                        scale: [insert.x_scale(), insert.y_scale(), insert.z_scale()],
                    },
                }
            }
            EntityType::Mesh(mesh) => return Ok(mesh::mesh_out(mesh)),
            EntityType::Face3D(face) => {
                return Ok(
                    mesh::face_out(face).map(|(mesh, _)| IfccadEntityKind::Mesh(Box::new(mesh)))
                );
            }
            // One of a class of its own says more than IFCCAD has words for.
            EntityType::RasterImage(image) if image.stored_class.is_none() => {
                return Ok(image::image_out(self, image))
            }
            _ => return Ok(None),
        }))
    }
}

/// Content omissions and separately staged retained-content observations.
#[derive(Default)]
struct Losses {
    content: BTreeMap<String, usize>,
    located: Vec<Loss>,
    retained: Vec<Loss>,
}

impl Losses {
    fn note(&mut self, what: impl Into<String>) {
        *self.content.entry(what.into()).or_default() += 1;
    }

    fn has_content_loss(&self) -> bool {
        !self.content.is_empty() || !self.located.is_empty()
    }
    fn content_snapshot(&self) -> BTreeMap<String, usize> {
        self.content.clone()
    }
    fn retained_note(&mut self, note: Loss) {
        self.retained.push(note);
    }
    /// What is lost so far, which someone else then answers for.
    fn take_messages(&mut self) -> Vec<String> {
        let content = std::mem::take(&mut self.content).into_keys();
        let located = std::mem::take(&mut self.located).into_iter();
        content.chain(located.map(|loss| loss.message)).collect()
    }

    fn located_loss(&mut self, handle: Handle, message: String) {
        self.located.push(Loss {
            handle: (!handle.is_null()).then_some(handle),
            message,
        });
    }
    /// What IFCCAD does not hold of the object at `handle` travels beside it.
    fn retract(&mut self, handle: Handle) {
        self.located.retain(|loss| loss.handle != Some(handle));
    }
    fn merge(&mut self, other: Self) {
        for (what, count) in other.content {
            *self.content.entry(what).or_default() += count;
        }
        self.located.extend(other.located);
        self.retained.extend(other.retained);
    }
    fn locate_new_content(&mut self, before: &BTreeMap<String, usize>, prefix: &str) {
        for (key, count) in self.content_snapshot() {
            let previous = before.get(&key).copied().unwrap_or(0);
            if count > previous {
                if previous == 0 {
                    self.content.remove(&key);
                } else {
                    self.content.insert(key.clone(), previous);
                }
                *self.content.entry(format!("{prefix}: {key}")).or_default() += count - previous;
            }
        }
    }

    /// The losses, and the remarks.
    fn into_parts(self) -> (Vec<Loss>, Vec<Loss>) {
        let losses = (self.content)
            .into_iter()
            .map(|(what, count)| Loss {
                handle: None,
                message: match count {
                    1 => format!("{what}: not converted"),
                    n => format!("{what}: not converted ({n}×)"),
                },
            })
            .chain(self.located)
            .collect();
        (losses, self.retained)
    }
}

fn entity_in(kind: &IfccadEntityKind, names: &Names, losses: &mut Losses) -> Option<EntityType> {
    Some(match kind {
        IfccadEntityKind::Xref(source) => return xref::insert_in(source, names, losses),
        IfccadEntityKind::AttributeDefinition(a) => {
            return attributes::definition_in(a, names, losses)
        }
        IfccadEntityKind::LineSegment {
            start,
            end,
            thickness,
            extrusion_direction,
        } => {
            let mut line = Line::from_points(vector(*start), vector(*end));
            line.thickness = *thickness;
            line.normal = vector(*extrusion_direction);
            EntityType::Line(line)
        }
        IfccadEntityKind::Point {
            placement,
            thickness,
        } => {
            let mut point = Point::new();
            point.location = vector(placement.origin);
            let (_, normal, rotation) = placement_in(placement);
            point.normal = normal;
            point.x_axis_angle = rotation;
            point.thickness = *thickness;
            EntityType::Point(point)
        }
        IfccadEntityKind::Circle {
            radius,
            placement,
            thickness,
        } => {
            let (center, normal, _) = placement_in(placement);
            let mut circle = Circle::new();
            circle.center = center;
            circle.normal = normal;
            circle.radius = *radius;
            circle.thickness = *thickness;
            EntityType::Circle(circle)
        }
        IfccadEntityKind::Arc {
            radius,
            start_parameter,
            sweep_parameter,
            placement,
            thickness,
        } => {
            let (center, normal, rotation) = placement_in(placement);
            // A clockwise sweep is the same arc drawn from its other end.
            let start = start_parameter + rotation + sweep_parameter.min(0.0);
            let mut arc = Arc::new();
            arc.center = center;
            arc.normal = normal;
            arc.radius = *radius;
            arc.thickness = *thickness;
            arc.start_angle = start.rem_euclid(TAU);
            arc.end_angle = (start + sweep_parameter.abs()).rem_euclid(TAU);
            EntityType::Arc(arc)
        }
        IfccadEntityKind::Ellipse {
            semi_major_radius,
            semi_minor_radius,
            placement,
        }
        | IfccadEntityKind::EllipseArc {
            semi_major_radius,
            semi_minor_radius,
            placement,
            ..
        } => {
            if semi_minor_radius > semi_major_radius {
                return None;
            }
            let (_, normal, _) = placement_in(placement);
            let mut ellipse = Ellipse::new();
            ellipse.center = vector(placement.origin);
            ellipse.major_axis = vector(placement.x_axis) * *semi_major_radius;
            ellipse.minor_axis_ratio = semi_minor_radius / semi_major_radius;
            ellipse.normal = normal;
            if let IfccadEntityKind::EllipseArc {
                start_parameter,
                sweep_parameter,
                ..
            } = kind
            {
                // A clockwise sweep is the same arc drawn from its other end.
                let start = start_parameter + sweep_parameter.min(0.0);
                ellipse.start_parameter = start;
                ellipse.end_parameter = start + sweep_parameter.abs();
            }
            EntityType::Ellipse(ellipse)
        }
        IfccadEntityKind::PlanarPolyline {
            widths,
            vertices,
            bulges,
            closed,
            placement,
            line_pattern_generation,
            thickness,
        } => {
            let (origin, normal, rotation) = placement_in(placement);
            let mut polyline = LwPolyline::new();
            polyline.normal = normal;
            polyline.thickness = *thickness;
            polyline.elevation = origin.z;
            polyline.is_closed = *closed;
            polyline.plinegen = *line_pattern_generation == IfccadLinePatternGeneration::Continuous;
            for (index, [u, v]) in vertices.iter().enumerate() {
                let mut vertex = LwVertex::new(frame_to_ocs(*u, *v, origin, rotation));
                vertex.bulge = bulges.get(index).copied().unwrap_or(0.0);
                polyline.vertices.push(vertex);
            }
            match widths {
                IfccadPlanarPolylineWidths::Constant { width } => polyline.constant_width = *width,
                IfccadPlanarPolylineWidths::PerVertex { widths } => {
                    for (vertex, [start, end]) in polyline.vertices.iter_mut().zip(widths) {
                        vertex.start_width = *start;
                        vertex.end_width = *end;
                    }
                }
                IfccadPlanarPolylineWidths::Defaulted {
                    default_start_width,
                    default_end_width,
                    overrides,
                } => {
                    losses.retained.push(Loss{handle:None,message:"PlanarPolyline width inheritance materialized: effective widths retained, default/override dependencies lost".into()});
                    for (vertex, width) in polyline.vertices.iter_mut().zip(overrides) {
                        vertex.start_width = width.start.unwrap_or(*default_start_width);
                        vertex.end_width = width.end.unwrap_or(*default_end_width);
                    }
                }
            }
            EntityType::LwPolyline(polyline)
        }
        IfccadEntityKind::SpatialPolyline {
            vertices,
            closed,
            line_pattern_generation,
        } => {
            let mut polyline =
                Polyline3D::from_points(vertices.iter().map(|vertex| vector(*vertex)).collect());
            polyline.flags.closed = *closed;
            polyline.flags.linetype_continuous =
                *line_pattern_generation == IfccadLinePatternGeneration::Continuous;
            EntityType::Polyline3D(polyline)
        }
        IfccadEntityKind::Solid(quadrilateral) | IfccadEntityKind::Trace(quadrilateral) => {
            let (origin, normal, rotation) = placement_in(&quadrilateral.placement);
            let [first, second, third, fourth] = quadrilateral.corners.map(|[u, v]| {
                let corner = frame_to_ocs(u, v, origin, rotation);
                Vector3::new(corner.x, corner.y, origin.z)
            });
            let mut solid = Solid::new(first, second, third, fourth)
                .with_normal(normal)
                .with_thickness(quadrilateral.thickness);
            solid.is_trace = matches!(kind, IfccadEntityKind::Trace(_));
            EntityType::Solid(solid)
        }
        IfccadEntityKind::Text(text) => {
            let style = names.styles.get(&text.style_id)?;
            let (origin, normal, frame) = placement_in(&text.placement);
            let mut converted = Text::new();
            converted.value = text::text_value(&text.content);
            converted.style = style.clone();
            converted.normal = normal;
            converted.thickness = text.thickness;
            converted.oblique_angle = text.oblique_angle;
            converted.generation_flags =
                i16::from(text.backward) * 2 + i16::from(text.upside_down) * 4;
            converted.insertion_point = origin;
            // A frame turned in its plane is a text rotation; written frames
            // are square to the OCS, so read them back exactly that way.
            converted.rotation = text.rotation + frame;
            type H = TextHorizontalAlignment;
            type V = TextVerticalAlignment;
            match text.layout {
                TextLayout::Anchored {
                    horizontal,
                    vertical,
                    height,
                    width_factor,
                } => {
                    converted.height = height;
                    converted.width_factor = width_factor;
                    converted.horizontal_alignment = match horizontal {
                        Horizontal::Left => H::Left,
                        Horizontal::Center => H::Center,
                        Horizontal::Right => H::Right,
                    };
                    converted.vertical_alignment = match vertical {
                        Vertical::Baseline => V::Baseline,
                        Vertical::Bottom => V::Bottom,
                        Vertical::Middle => V::Middle,
                        Vertical::Top => V::Top,
                    };
                    if (horizontal, vertical) != (Horizontal::Left, Vertical::Baseline) {
                        converted.alignment_point = Some(origin);
                    }
                }
                TextLayout::WholeTextMiddle {
                    height,
                    width_factor,
                } => {
                    converted.height = height;
                    converted.width_factor = width_factor;
                    converted.horizontal_alignment = H::Middle;
                    converted.alignment_point = Some(origin);
                }
                TextLayout::Aligned { length, .. } | TextLayout::Fit { length, .. } => {
                    match text.layout {
                        TextLayout::Aligned { width_factor, .. } => {
                            converted.horizontal_alignment = H::Aligned;
                            converted.width_factor = width_factor;
                        }
                        TextLayout::Fit { height, .. } => {
                            converted.horizontal_alignment = H::Fit;
                            converted.height = height;
                        }
                        _ => unreachable!(),
                    }
                    let (sin, cos) = converted.rotation.sin_cos();
                    converted.alignment_point =
                        Some(origin + Vector3::new(length * cos, length * sin, 0.0));
                }
            }
            EntityType::Text(converted)
        }
        IfccadEntityKind::MText(mtext) => return text::mtext_in(mtext, names, losses),
        IfccadEntityKind::Viewport(viewport) => {
            if layout::has_property_overrides(viewport) {
                losses.note("viewport layer property overrides");
            }
            layout::viewport_in(viewport, names)
        }
        IfccadEntityKind::BlockInstance {
            definition_id,
            transform,
            ..
        } => {
            let name = names.blocks.get(definition_id)?;
            let (origin, normal, frame) = placement_in(&transform.placement);
            let mut insert = Insert::new(name.clone(), origin);
            insert.normal = normal;
            insert.rotation = transform.rotation + frame;
            let [x, y, z] = transform.scale;
            insert.set_x_scale(x);
            insert.set_y_scale(y);
            insert.set_z_scale(z);
            if [insert.x_scale(), insert.y_scale(), insert.z_scale()].map(f64::to_bits)
                != transform.scale.map(f64::to_bits)
            {
                losses.note("BlockInstance scale cannot be represented by CAD INSERT setters");
                return None;
            }
            EntityType::Insert(insert)
        }
        _ => return None,
    })
}

/// A frame with origin `origin` in the object coordinate system of `normal`,
/// turned by `rotation` about it.
fn placement_out(origin: Vector3, normal: Vector3, rotation: f64) -> IfccadPlacement {
    // Quantizing the OCS normal can cross an arbitrary-axis branch while
    // retaining the old OCS origin/angle, producing a different world frame.
    let (origin, x, y) = Placement::from_ocs(origin, normal, rotation).to_axes();
    IfccadPlacement {
        origin: array(origin),
        x_axis: array(x),
        y_axis: array(y),
    }
}

/// OCS origin, normal and rotation of an IFCX frame.
fn placement_in(placement: &IfccadPlacement) -> (Vector3, Vector3, f64) {
    Placement::from_axes(
        vector(placement.origin),
        vector(placement.x_axis),
        vector(placement.y_axis),
    )
    .to_ocs()
}

/// Frame coordinates `(u, v)` in the OCS of a frame at `origin` turned by
/// `rotation`.
fn frame_to_ocs(u: f64, v: f64, origin: Vector3, rotation: f64) -> Vector2 {
    let (x, y) = match rotation {
        0.0 => (u, v),
        _ => {
            let (sin, cos) = rotation.sin_cos();
            (u * cos - v * sin, u * sin + v * cos)
        }
    };
    Vector2::new(x + origin.x, y + origin.y)
}

/// A world point or direction in the object coordinate system of `normal`.
fn to_ocs(point: Vector3, normal: Vector3) -> Vector3 {
    let m = Matrix3::arbitrary_axis(normal).m;
    let axis = |i: usize| m[0][i] * point.x + m[1][i] * point.y + m[2][i] * point.z;
    Vector3::new(axis(0), axis(1), axis(2))
}

fn generation(continuous: bool) -> IfccadLinePatternGeneration {
    match continuous {
        true => IfccadLinePatternGeneration::Continuous,
        false => IfccadLinePatternGeneration::PerSegment,
    }
}

fn appearance_out(
    common: &EntityCommon,
    line_patterns: &HashMap<String, IfccadLinePatternId>,
    losses: &mut Losses,
) -> IfccadEntityAppearance {
    let color = match common.color {
        Color::ByLayer => IfccadMode::ByLayer,
        Color::ByBlock => IfccadMode::ByBlock,
        color => match color_out(color) {
            Some(color) => IfccadMode::Explicit(color),
            None => {
                losses.note("an entity colour");
                IfccadMode::ByLayer
            }
        },
    };
    let line_pattern = match name_key(&common.linetype).as_str() {
        "" | "bylayer" => IfccadMode::ByLayer,
        "byblock" => IfccadMode::ByBlock,
        name => match line_patterns.get(name) {
            Some(id) => IfccadMode::Explicit(*id),
            None => {
                losses.note("an entity linetype");
                IfccadMode::ByLayer
            }
        },
    };
    let line_weight = match common.line_weight {
        LineWeight::ByBlock => IfccadMode::ByBlock,
        weight => weight_out(weight).map_or(IfccadMode::ByLayer, IfccadMode::Explicit),
    };
    let opacity = match common.transparency {
        Transparency::ByLayer => IfccadMode::ByLayer,
        Transparency::ByBlock => IfccadMode::ByBlock,
        Transparency::Explicit(amount) => IfccadMode::Explicit(1.0 - f64::from(amount) / 255.0),
    };
    IfccadEntityAppearance {
        color,
        opacity,
        line_pattern,
        line_weight,
    }
}

fn appearance_in(
    appearance: &IfccadEntityAppearance,
    names: &Names,
    common: &mut EntityCommon,
    losses: &mut Losses,
) {
    common.color = match &appearance.color {
        IfccadMode::ByLayer => Color::ByLayer,
        IfccadMode::ByBlock => Color::ByBlock,
        IfccadMode::Explicit(color) => color_in(color),
    };
    common.linetype = match appearance.line_pattern {
        IfccadMode::ByLayer => "ByLayer".to_string(),
        IfccadMode::ByBlock => "ByBlock".to_string(),
        IfccadMode::Explicit(pattern) => match names.line_patterns.get(&pattern) {
            Some(name) => name.clone(),
            None => {
                losses.note("an entity line pattern");
                "ByLayer".to_string()
            }
        },
    };
    common.line_weight = match appearance.line_weight {
        IfccadMode::ByLayer => LineWeight::ByLayer,
        IfccadMode::ByBlock => LineWeight::ByBlock,
        IfccadMode::Explicit(millimetres) => weight_in(millimetres),
    };
    common.transparency = match appearance.opacity {
        IfccadMode::ByLayer => Transparency::ByLayer,
        IfccadMode::ByBlock => Transparency::ByBlock,
        IfccadMode::Explicit(opacity) => transparency_in(opacity),
    };
}

fn transparency_in(opacity: f64) -> Transparency {
    Transparency::Explicit(((1.0 - opacity.clamp(0.0, 1.0)) * 255.0).round() as u8)
}

fn unit_code(name: &str) -> i16 {
    UNITS.iter().position(|unit| *unit == name).unwrap_or(0) as i16
}

fn unit_name(code: i16) -> String {
    UNITS.get(code as usize).unwrap_or(&"unitless").to_string()
}

/// ACI 7 is the foreground colour; other indices keep their index identity.
fn color_out(color: Color) -> Option<IfccadColor> {
    match color {
        Color::Index(7) => Some(IfccadColor::Foreground),
        Color::Index(index) => {
            let (r, g, b) = color.rgb()?;
            Some(IfccadColor::Concrete {
                rgb: [r, g, b],
                indexed: Some(("ACI".to_string(), u64::from(index))),
                named: None,
            })
        }
        Color::Rgb { r, g, b } => Some(IfccadColor::Concrete {
            rgb: [r, g, b],
            indexed: None,
            named: None,
        }),
        _ => None,
    }
}

fn color_in(color: &IfccadColor) -> Color {
    match color {
        IfccadColor::Foreground => Color::Index(7),
        IfccadColor::Concrete { rgb, indexed, .. } => {
            let [r, g, b] = *rgb;
            match indexed {
                Some((system, index))
                    if system.eq_ignore_ascii_case("ACI") && (1..=255).contains(index) =>
                {
                    Color::Index(*index as u8)
                }
                _ => Color::Rgb { r, g, b },
            }
        }
    }
}

fn note_indexed_color_loss(
    losses: &mut Losses,
    source: &IfccadColor,
    converted: Color,
    handle: Handle,
    location: std::fmt::Arguments<'_>,
) {
    let Some((system, index)) = source.indexed_identity() else {
        return;
    };
    match converted {
        Color::Index(aci) if converted.rgb().map(|(r, g, b)| [r, g, b]) != source.concrete_rgb() => {
            losses.located_loss(
                handle,
                format!("{location}: RGB fallback for ACI {aci} omitted because CAD stores the index and uses its palette RGB."),
            );
        }
        Color::Rgb { .. } => losses.located_loss(
            handle,
            format!("{location}: indexed color {system:?} {index} is unavailable in CAD. Exported as True Color."),
        ),
        _ => {}
    }
}

fn plot_style_name(document: &Document, style: Handle) -> Option<&str> {
    use acadrust::objects::ObjectType;

    let dictionary = document.get_subdictionary("ACAD_PLOTSTYLENAME")?;
    let entries = match document.objects.get(&dictionary)? {
        ObjectType::Dictionary(dictionary) => &dictionary.entries,
        ObjectType::DictionaryWithDefault(dictionary) => &dictionary.entries,
        _ => return None,
    };
    entries
        .iter()
        .find_map(|(name, handle)| (*handle == style).then_some(name.as_str()))
}

fn note_plot_style_loss(
    document: &Document,
    losses: &mut Losses,
    style: Handle,
    handle: Handle,
    location: std::fmt::Arguments<'_>,
) {
    let assignment = match plot_style_name(document, style) {
        Some(name) => format!("plot style {name:?}"),
        None => format!("plot style handle {style}"),
    };
    losses.located_loss(
        handle,
        format!("{location}: named {assignment} assignment omitted. IFCCAD has no named plot-style assignment field."),
    );
}

fn note_entity_plot_style_loss(
    document: &Document,
    losses: &mut Losses,
    common: &EntityCommon,
    location: std::fmt::Arguments<'_>,
) {
    if common.plotstyle_flags == 0b11 {
        if let Some(style) = common.plotstyle_handle.filter(|style| !style.is_null()) {
            note_plot_style_loss(document, losses, style, common.handle, location);
        }
    }
}

/// A line weight in millimetres; `None` for the inherited and default weights.
fn weight_out(weight: LineWeight) -> Option<f64> {
    match weight {
        LineWeight::Value(hundredths) => Some(f64::from(hundredths) / 100.0),
        _ => None,
    }
}

fn weight_in(millimetres: f64) -> LineWeight {
    LineWeight::Value((millimetres * 100.0).round() as i16)
}

fn vector([x, y, z]: [f64; 3]) -> Vector3 {
    Vector3::new(x, y, z)
}

fn array(v: Vector3) -> [f64; 3] {
    [v.x, v.y, v.z]
}

fn kind_name(kind: &IfccadEntityKind) -> &'static str {
    match kind {
        IfccadEntityKind::Xref(_) => "XREF",
        IfccadEntityKind::Solid(_) => "Solid",
        IfccadEntityKind::Trace(_) => "Trace",
        IfccadEntityKind::Table(_) => "Table",
        IfccadEntityKind::Dimension(_) => "Dimension",
        IfccadEntityKind::Hatch(_) => "Hatch",
        IfccadEntityKind::Text(_) => "Text",
        IfccadEntityKind::MText(_) => "MText",
        IfccadEntityKind::Viewport(_) => "Viewport",
        IfccadEntityKind::Ellipse { .. } => "Ellipse",
        IfccadEntityKind::EllipseArc { .. } => "EllipseArc",
        IfccadEntityKind::SpatialPolyline { .. } => "SpatialPolyline",
        IfccadEntityKind::BlockInstance { .. } => "BlockInstance",
        _ => "an entity",
    }
}

fn set(properties: &mut Vec<(String, String)>, name: &str, value: String) {
    match properties.iter_mut().find(|(key, _)| key == name) {
        Some(entry) => entry.1 = value,
        None => properties.push((name.to_string(), value)),
    }
}

fn now_seconds() -> u64 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// `seconds` since the Unix epoch as an RFC 3339 UTC timestamp.
fn rfc3339(seconds: u64) -> String {
    // Civil date from a day count (Howard Hinnant's algorithm).
    let days = (seconds / 86_400) as i64 + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    let time = seconds % 86_400;
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        time / 3_600,
        time % 3_600 / 60,
        time % 60
    )
}

fn unit_direction(v: Vector3) -> Result<Vector3, Error> {
    let m = v.x.abs().max(v.y.abs()).max(v.z.abs());
    if ![v.x, v.y, v.z].into_iter().all(f64::is_finite) || m == 0. {
        return Err("extrusion normal must be finite and nonzero".into());
    }
    let a = Vector3::new(v.x / m, v.y / m, v.z / m);
    let n = a.x.hypot(a.y).hypot(a.z);
    Ok(Vector3::new(a.x / n, a.y / n, a.z / n))
}
fn point_placement(origin: Vector3, normal: Vector3, angle: f64) -> IfccadPlacement {
    let mut p = placement_out(Vector3::ZERO, normal, angle);
    p.origin = array(origin);
    p
}

fn lw_polyline_kind(polyline: &LwPolyline) -> Result<IfccadEntityKind, Error> {
    let vertex_widths = polyline
        .vertices
        .iter()
        .any(|vertex| vertex.start_width != 0.0 || vertex.end_width != 0.0);
    Ok(IfccadEntityKind::PlanarPolyline {
        widths: match vertex_widths {
            true => IfccadPlanarPolylineWidths::PerVertex {
                widths: polyline
                    .vertices
                    .iter()
                    .map(|vertex| [vertex.start_width, vertex.end_width])
                    .collect(),
            },
            false => IfccadPlanarPolylineWidths::Constant {
                width: polyline.constant_width,
            },
        },
        vertices: polyline
            .vertices
            .iter()
            .map(|vertex| [vertex.location.x, vertex.location.y])
            .collect(),
        bulges: polyline
            .vertices
            .iter()
            .map(|vertex| vertex.bulge)
            .collect(),
        closed: polyline.is_closed,
        placement: placement_out(
            Vector3::new(0.0, 0.0, polyline.elevation),
            unit_direction(polyline.normal)?,
            0.0,
        ),
        line_pattern_generation: generation(polyline.plinegen),
        thickness: polyline.thickness,
    })
}

fn classic_polyline_kind(
    polyline: &acadrust::entities::Polyline2D,
) -> Result<IfccadEntityKind, Error> {
    Ok(IfccadEntityKind::PlanarPolyline {
        widths: IfccadPlanarPolylineWidths::PerVertex {
            widths: polyline
                .vertices
                .iter()
                .map(|v| [v.start_width, v.end_width])
                .collect(),
        },
        vertices: polyline
            .vertices
            .iter()
            .map(|v| [v.location.x, v.location.y])
            .collect(),
        bulges: polyline.vertices.iter().map(|v| v.bulge).collect(),
        closed: polyline.is_closed(),
        placement: placement_out(
            Vector3::new(0., 0., polyline.elevation),
            unit_direction(polyline.normal)?,
            0.,
        ),
        thickness: polyline.thickness,
        line_pattern_generation: generation(polyline.flags.bits() & 128 != 0),
    })
}

#[cfg(test)]
mod tests {
    use super::{rfc3339, Losses};

    #[test]
    fn retained_notes_do_not_become_content_and_content_counts_add() {
        let mut a = Losses::default();
        a.note("same");
        let mut b = Losses::default();
        b.note("same");
        b.retained_note(crate::Loss {
            handle: None,
            message: "retained".into(),
        });
        a.merge(b);
        assert!(a.has_content_loss());
        assert_eq!(a.content_snapshot()["same"], 2);
        let (losses, remarks) = a.into_parts();
        assert_eq!(losses.len(), 1);
        assert_eq!(losses[0].message, "same: not converted (2×)");
        assert_eq!(remarks[0].message, "retained");
        let mut retained = Losses::default();
        retained.retained_note(crate::Loss {
            handle: None,
            message: "retained".into(),
        });
        assert!(!retained.has_content_loss());
        assert!(retained.content_snapshot().is_empty());
    }

    #[test]
    fn timestamps_are_utc_civil_dates() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(rfc3339(1_793_000_000), "2026-10-26T07:33:20Z");
    }
}
