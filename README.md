# opencaddocument

The shared drawing model of the OpenCAD projects.

The model is DWG-centred. `Document` holds a drawing the way DWG describes it,
and other formats convert to and from it through the `Format` contract (read,
write, loss report).

Where formats describe the same concept differently, the model keeps one
representation and converts at the edge. `Placement` is the first example:
- It stores the DWG form (OCS origin, normal, rotation), so DWG values pass
  through unchanged.
- Other forms, such as an origin with X and Y axes, are converted.
- The IFCCAD converter writes the directly calculated frame. Explicit
  `Placement::snapped` quantizes OCS parameters and can change world geometry
  substantially near an arbitrary-axis boundary. Repeated conversion does not
  promise byte-identical output; see [placement numerics](docs/ifccad-numerics.md).

With the `ifccad` feature, the `Ifccad` format reads and writes IFCCAD drawings
(IFCX syntax, `.ifcx` files) through
[ifccad](https://github.com/OpenAEC-Foundation/ifccad):
- For .ifccad drawings, use `ifccad::load_ifccad_drawing`, then
  `Ifccad.import_loaded_ifccad` or, for an editing session with mline-pilot,
  `Ifccad.import_loaded_ifccad_preserving`. Enable `ifccad-zstd` to support the
  compressed JSON and CBOR choices. Reuse the immutable reader result when
  extracting XREF metadata with `loaded_ifccad_external_source_content`.
  Bare or edited drawings still require full validation on import.
- ifccad only reads and writes the files; the mapping to `Document` lives here,
  so neither library depends on the other.
- The XREF development mapping pairs with profile 0.12.0 / CBOR 12. It retains
  external DWG sources and Model attachments, with URI/search locations and
  optional FileDepList identity. See [XREF scope and evidence](docs/ifccad-xrefs.md).
- The IFCCAD mapping covers layers, line patterns with their
  SHX and text symbols, text styles, dimension styles, UCSs, the point
  display, block definitions, paper layouts with their sheet and plot
  settings, viewports, model windows and the workspace state, and lines,
  circles, arcs, ellipses, points, 2D and 3D polylines, solids, traces,
  texts, MText, hatches, all nine ordinary dimension kinds and block inserts.
  The development Dimension expansion uses IFCCAD profile 0.2.0/CBOR2; see
  [qualified kinds and limitations](docs/ifccad-dimension-kinds.md).
- Drawing-wide plot-style mode (`PSTYLEMODE`), the layout table name and the
  apply flag are mapped both ways. IFCCAD conversion reports unsupported named
  entity and layer assignments. When the RGB fallback of an ordinary entity or
  layer conflicts with its ACI identity, CAD export keeps the authored RGB as
  True Color and reports the lost index. External CTB/STB contents remain
  application resources.
- Stored dimension graphics transfer in both directions using native CAD
  picture blocks within a supported planar profile. Unsupported pictures are
  omitted as a whole with a loss report; the supported definition is retained
  independently. Retained numerical observations are remarks. No graphics are regenerated. See the
  [picture coverage and preservation limits](docs/ifccad-dimension-graphics.md).
- What IFCCAD has no place for travels beside the drawing under `dwg::`, as the
  DXF groups of that record, or as its DWG bytes when only its own program can
  read it: application data, dictionaries, 3D solids, civil objects and the part
  of an entity IFCCAD does not know. A reader of IFCCAD needs none of it; reading
  the file here brings it back. A value edited in IFCX since stays as edited.
- A conversion reports three levels. `losses`: something is gone. `cad_records`
  (export only): safe, but only a CAD program reads it whole. `remarks`: nothing
  is gone, such as a rounded last digit. `Format::read` and `Format::write`
  return the losses only.
- An object's IFCCAD number is its CAD handle, so it is the same after every save.
- The block-attribute mapping covers ATTDEF and ordered INSERT-owned
  ATTRIB, including active MText, selected fields and annotation contexts; see
  [block-attribute coverage](docs/ifccad-block-attributes.md).
- The development Leader slice covers classic Leader, MultiLeader owned parts,
  styles, labels, scale presentations, saved graphics and supporting Tolerance.
  Physical owned tolerance payloads remain explicitly unqualified; see
  [Leader coverage and boundaries](docs/ifccad-leaders.md).
- An IFCX file's identity (header id, drawing id) rides on custom document
  properties, so a drawing read from IFCX is written back as the same drawing.

DWG and DXF reading and writing come from
[acadrust](https://github.com/hakanaktt/acadrust).

Enable the `selection` Cargo feature to use `selection::DocumentSelection` for
owned capture and reconstruction of explicit Line/MLINE, Point, Circle, Arc,
Ellipse, LwPolyline, Spline, Ray, XLine and ordinary Polyline2D selections in ModelSpace, paper layouts
and existing local block definitions, with
their layers, simple linetypes and MLINESTYLE
dependencies. It keeps separate included, external, missing and contextual
requirements. See [owned selections](docs/selection.md) and the
[field audit](docs/selection-fields.md). The optional `selection-storage` feature
also enables `selection` and provides [versioned storage](docs/selection-storage.md).
The [reconstruction API](docs/selection-reconstruction.md) builds an independent
candidate from an explicit subset and reports the result for each requested root.
The optional [typed preservation adapter](docs/ifccad-mline-preservation.md)
uses these APIs for MLINE, RAY and XLINE in IFCCAD, including PaperSpace and existing local block definitions.
It also carries [guarded classic POLYLINE supplements](docs/ifccad-polyline-preservation.md)
beside native editable polylines. Current geometry stays authoritative; retained
source data requires the context-aware save API.

## Logical IFCCAD conversion

With `ifccad` enabled, `Ifccad::import_ifccad` and `Ifccad::export_ifccad` convert
directly between `ifccad::IfccadDocument` and `Document`. They share the file
adapter's mapping, rounding and loss reporting; no JSON serialization/parsing
is needed between the models. Import validates its input and export validates
its result. The `ifccad` dependency is re-exported so callers can use the exact
same model types without a separate dependency revision.

```rust
use opencaddocument::{ifccad, Document, Ifccad};

let source = Document::new();
let exported = Ifccad.export_ifccad(&source).unwrap();
let imported = Ifccad.import_ifccad(&exported.drawing).unwrap();
// Inspect exported.losses and imported.losses for unsupported content.

// Serialize only when bytes are needed for a file, download or preview.
let encoded = ifccad::encode_ifccad_document(&exported.drawing).unwrap();
```

The outcomes include `entity_ids` (source CAD handle to exported IFCCAD ID)
and `entity_handles` (source IFCCAD ID to imported CAD handle). These cover
converted entity definitions in Model, Paper and shared blocks. Omitted
entities and generated dimension-picture primitives have no separate entry.
The maps describe one conversion, not stable identities across edits or an
expanded list of block occurrences. The typed route converts the logical
drawing only; it does not preserve or audit an enclosing IFCX source graph.

`Format::read` and `Format::write` remain the IFCCAD byte-level entry points and
delegate to these same conversion methods.
