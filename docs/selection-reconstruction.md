# Reconstructing an owned selection

`DocumentSelection::reconstruct_available` adds explicitly requested
supported roots to a candidate cloned from the current Document, in ModelSpace,
PaperSpace or an existing local block definition.
Enable the `selection` Cargo feature to use this API.
Capture or reopen the selection before calling it. Reopening uses the
optional `selection-storage` feature.

```rust
use std::collections::BTreeMap;
use opencaddocument::{
    Document, EntityType, Line, Vector3,
    selection::{
        CaptureRequest, CoordinatePolicy, DocumentSelection, ReconstructionRequest,
        RootAppearanceOverrides, RootReconstruction, RootReconstructionStatus,
        SelectionDrawOrder, SelectionPlacement, SelectionRecordKey, SelectionRecordKind,
    },
};

let mut source = Document::new();
let line = source.add_entity(EntityType::Line(Line::from_points(
    Vector3::ZERO, Vector3::new(1.0, 0.0, 0.0),
)))?;
let mut capture = CaptureRequest::new("source-drawing", vec![line]);
capture.external.insert(SelectionRecordKey {
    kind: SelectionRecordKind::Layer,
    handle: source.layers.get("0").unwrap().handle,
});
let selection = DocumentSelection::capture(&source, &capture)?.selection;
let target = Document::new();
let layer = target.layers.get("0").unwrap().handle;
let result = selection.reconstruct_available(&target, &ReconstructionRequest {
    model_space: target.header.model_space_block_handle,
    coordinates: CoordinatePolicy::DrawingCoordinates,
    roots: vec![RootReconstruction {
        root: selection.roots()[0],
        transform: SelectionPlacement::Identity,
        order: SelectionDrawOrder::Append,
        layer: Some(layer),
        linetype: None,
        appearance: RootAppearanceOverrides::default(),
    }],
    resources: BTreeMap::new(),
    external: vec![],
})?;
match &result.roots[0].status {
    RootReconstructionStatus::Applied { entity, .. } => {
        assert!(result.document.get_entity(*entity).is_some());
    }
    RootReconstructionStatus::Blocked { reasons } => panic!("{reasons:?}"),
}
assert_eq!(target.entity_count(), 0);
# Ok::<(), Box<dyn std::error::Error>>(())
```

The result contains one status in request order per root, with the new entity
and effective layer handles for Applied roots. The resource map identifies
the included records used by those roots, including explicitly reused
resources. Each included resource is planned once per request. Roots keep
only resource keys for shared dependencies. A blocked root contributes no
records. The caller retains the
selection and decides whether to use the candidate. A request with no applied
roots leaves the allocator floors unchanged. Invalid requests, unsafe target
state, reservation failures and construction failures return an error.

## Current bindings and resources

Per-root layer, linetype, color, line weight, transparency and visibility
choices take precedence when supplied. An external dependency needs a
binding at its source record and slot. A missing source style cannot be
recovered from the target default. For an included named resource supply
an explicit reuse or create action. MLINESTYLE reuse compares the captured
style after mapping the linetypes of its ordered elements. A creation uses
the requested name in the style dictionary and in every rebound MLINE.

The creation check compares case-insensitive names against both occupied
names and existing references. New names must also fit DWG text lengths
in the target version and encoding. The check inspects supported typed roots,
block markers, qualified tables and constructor scaffold, including the
current layer, linetype and multiline style names in the header. A target
with an unqualified name carrier blocks creation. For instance, an existing
entity with a dangling style name reserves that name against new creation.
An independently valid existing-resource binding can still be used. The
numeric allocator separately checks global handle coverage and protects
dangling numeric endpoints.

## Paper layouts

Use `DocumentSelection::reconstruct_paperspace` with
`PaperSpaceReconstructionRequest`. Pass the destination `Layout` object handle
in `layout`. The layout must already exist and its block link and membership
must be consistent. Each call binds roots from one source paper layout to the
chosen destination. A selection can contain roots from any number of source
layouts. For each layout, pass its roots and use the preceding candidate as
the next target. Owner requirements identify the source groups. Resource
bindings can reuse a style or layer created by an earlier call. Mixed source
layouts in one request are invalid. A draw-order anchor from another layout
blocks that root.

## Local block definitions

Use `DocumentSelection::reconstruct_in_block_definition` and pass an existing
local block record handle in `BlockDefinitionReconstructionRequest`. All
requested roots must have the same source block definition. This also works
when `INSERT`s reference the definition from another block. Placement is in
definition coordinates. All instances that reference the resulting definition
see the change through their existing transforms. The caller keeps control
over the destination definition, its base point and how it is referenced.

Use an order anchor from the destination definition. Bind compatible existing
resources where the target has `INSERT`s. The current resource name inventory
cannot qualify `INSERT`s for creating new resources.

## Geometry and draw order

`Identity` retains captured
geometry bits. `Translate` changes points while retaining directions, normals,
miter vectors and segment parameters. The source and target must have equal
positive finite global linetype scales. `MatchingUnits` requires equal known
units. `DrawingCoordinates` preserves numeric coordinates across drawing
units. Invalid geometry, unsupported references and stale anchors produce
located root blockers.

Append uses the natural order when the target stores agree. Insertion before
a live entity in the destination block uses its current effective order. Rebuilding the
typed SortEnts order covers existing fallback ranks as well as new entities
so that DXF rank renumbering retains the relative order. DWG and DXF readback
tests exercise a populated ModelSpace target with sparse existing SortEnts and
ordered inserts into two paper layouts and a nested local definition. The allocator
refuses a target containing unqualified raw DXF sort codes. That error leaves
the original data intact.

The candidate has independent drawing content. Its allocator reserves one
batch for the required entities, resources and scaffold. Reserved handles are
local to that candidate. History or preservation retention remains the
responsibility of the caller.

## Additional typed leaves

Point, Circle, Arc, Ellipse, LwPolyline, Spline, Ray and XLine use the same owner,
resource, handle and draw-order planning as Line/MLINE. Identity does not
normalize geometry. Translate delegates to the codec WCS translation, including
OCS centers and polyline elevation; directions, normals and spline tangents
are not translated. Nonfinite geometry or translated results block that root.
Checks also require nonzero normals/directions, positive Circle/Arc radius,
Ellipse ratio in (0,1], two polyline vertices and nonnegative widths. Splines
need a valid control or fit definition: degree/count/domain, monotone knots,
and empty or positive matching weights. Both source definitions remain retained.
These are admission checks, not a second geometry evaluator.

Point display mode and size must match the target bit-for-bit, with finite
sizes. A mismatch yields ContextMismatch only for Point; other roots continue.
The target header is never changed to make a Point qualify.

Handle reservation runs the codec census directly; it covers Spline, Ray and
XLine like the other handle-free geometries. Raw backing, common attachments,
dangling references, other carriers and allocation floors remain subject to it.

The compact physical gallery exercises the supported root kinds plus a fit-only
Spline in ModelSpace, two layouts and Inner nested in Outer. Both current outer
INSERT transforms survive moving/rotating one between capture and restoration.
Sparse SortEnts insertion is checked after DWG/DXF reopening. DWG retains the
fit-only representation; DXF may add derived control data to a fit-only spline.
The tests check the original fit points independently. Combined control/fit and
nondefault Spline metadata have typed-storage evidence, not a claim of exact
preservation of every field by every physical writer.

## Classic 2D POLYLINE reconstruction

For each applied Polyline2D reserve one parent, one handle per vertex and one
SEQEND in the same checked allocation batch as resources/order scaffolding.
Only the parent enters the owner and draw order. Blocked roots allocate no
children; any construction error leaves the input Document unchanged.

Identity preserves numeric bits. WCS Translate maps the displacement to OCS,
adds X/Y to vertex X/Y and Z to parent elevation; child Z remains zero.
No fitted geometry or arbitrary rotation/scale reconstruction is introduced.
Normal must be finite/nonzero, geometry finite, widths nonnegative and at least
two vertices present. Physical CAD writer restrictions are assessed separately.


### Physical classic-polyline representation

On the reviewed codec, DWG keeps ordinary classic POLYLINE and its owned child
records. The modern DXF writer deliberately emits this family as LWPOLYLINE,
retaining ordered vertex IDs and expanding zero vertex widths from parent
width defaults. Selection does not override this codec policy. Direct and
selection-storage/reconstruction readback are compared in the owner gallery;
classic source form is retained in V5, but is not promised in modern DXF.
The gallery covers ModelSpace, two PaperSpace layouts and a nested Inner/Outer
definition, including a current occurrence moved +8X and rotated 30 degrees.
