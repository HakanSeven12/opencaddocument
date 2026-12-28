//! The header variables a DXF writer leaves out, though a DXF reader knows
//! nearly all of them. The names that start with `$DWG` are ours: they are for
//! what DXF has no variable for, or one that also says something else.

use acadrust::document::{HeaderVariables, LegacyHeaderState as State};
use acadrust::types::{Handle, Vector2, Vector3};

use super::{handle_text, parse_handle, push, Document, Lines};

const ASPECT: &str = "$DWGVIEWASPECT";
const UNIT_RATIO: &str = "$DWGUNITRATIO";
const UNIT_NAME: &str = "$DWGUNITNAME";
const CODE_PAGE: &str = "$DWGCODEPAGENAME";
const TEMPLATE: &str = "$DWGTEMPLATE";
const FIT: &str = "$DWGDIMFIT";
const SURFACE_SEGMENTS: &str = "$DWGSURFACESEGMENTS";
const MATERIAL: &str = "$DWGMATERIAL";
const PLOT_STYLE: &str = "$DWGPLOTSTYLE";
const UCS_BASE: &str = "$DWGUCSBASE";
const SHEET_UCS_BASE: &str = "$DWGPUCSBASE";
/// What the table of dimension styles refers to besides its styles.
const DIMENSION_STYLE_POINTERS: &str = "$DWGDIMSTYLEPOINTERS";
/// The faces a UCS can look at, in the order of its origins.
const FACES: [&str; 6] = ["TOP", "BOTTOM", "LEFT", "RIGHT", "FRONT", "BACK"];

type Groups = Vec<(i32, String)>;

fn plane(value: Vector2) -> Groups {
    vec![
        (10, format!("{:?}", value.x)),
        (20, format!("{:?}", value.y)),
    ]
}

fn space(value: Vector3) -> Groups {
    let mut groups = plane(Vector2::new(value.x, value.y));
    groups.push((30, format!("{:?}", value.z)));
    groups
}

fn number(value: f64) -> Groups {
    vec![(40, format!("{value:?}"))]
}

fn count(value: i16) -> Groups {
    vec![(70, value.to_string())]
}

fn flag(value: bool) -> Groups {
    vec![(70, i16::from(value).to_string())]
}

fn switch(value: bool) -> Groups {
    vec![(290, i16::from(value).to_string())]
}

fn text(value: &str) -> Groups {
    vec![(1, value.to_owned())]
}

fn reference(value: Handle) -> Groups {
    vec![(340, handle_text(value))]
}

fn spaced(handles: &[Handle]) -> String {
    let handles: Vec<_> = handles.iter().map(|handle| handle_text(*handle)).collect();
    handles.join(" ")
}

fn drawing(header: &HeaderVariables) -> Vec<(String, Groups)> {
    let named = [
        (
            "$REQUIREDVERSIONS",
            vec![(160, header.required_versions.to_string())],
        ),
        (
            "$ACADMAINTVER",
            vec![(70, header.acad_maintenance_version.to_string())],
        ),
        ("$DIMASO", flag(header.associate_dimensions)),
        ("$DIMSHO", flag(header.update_dimensions_while_dragging)),
        ("$USRTIMER", flag(header.user_timer)),
        ("$PELLIPSE", flag(header.create_ellipse_as_polyline)),
        ("$DELOBJ", flag(header.delete_objects)),
        ("$DRAGMODE", count(header.drag_mode)),
        ("$BLIPMODE", flag(header.blip_mode)),
        ("$ATTREQ", flag(header.attribute_request)),
        ("$ATTDIA", flag(header.attribute_dialog)),
        ("$COORDS", count(header.coords_mode)),
        ("$PICKSTYLE", count(header.pick_style)),
        ("$SHADEDGE", count(header.shade_edge)),
        ("$SHADEDIF", count(header.shade_diffuse)),
        ("$ISOLINES", count(header.isolines)),
        ("$TEXTQLTY", count(header.text_quality)),
        ("$SORTENTS", count(header.sort_entities)),
        ("$INDEXCTL", count(header.index_control)),
        ("$HIDETEXT", count(header.hide_text)),
        ("$HALOGAP", count(header.halo_gap)),
        ("$OBSCOLOR", count(header.obscured_color)),
        ("$OBSLTYPE", count(header.obscured_linetype)),
        ("$INTERSECTIONDISPLAY", count(header.intersection_display)),
        ("$INTERSECTIONCOLOR", count(header.intersection_color)),
        ("$CSHADOW", count(header.cast_shadow)),
        ("$DIMASSOC", count(header.dimension_associativity)),
        ("$PROJECTNAME", text(&header.project_name)),
        ("$SKTOLERANCE", number(header.sketch_tolerance)),
        ("$VIEWTWIST", number(header.view_twist)),
        ("$FACETRES", number(header.facet_resolution)),
        ("$PSVPSCALE", number(header.viewport_scale_factor)),
        ("$CANNOSCALE", text(&header.current_annotation_scale)),
        ("$CANNOSCALEVALUE", number(header.annotation_scale_value)),
        ("$SHADOWPLANELOCATION", number(header.shadow_plane_location)),
        ("$LOFTANG1", number(header.loft_angle1)),
        ("$LOFTANG2", number(header.loft_angle2)),
        ("$LOFTMAG1", number(header.loft_magnitude1)),
        ("$LOFTMAG2", number(header.loft_magnitude2)),
        ("$LOFTPARAM", count(header.loft_param)),
        ("$LOFTNORMALS", count(header.loft_normals)),
        ("$LATITUDE", number(header.latitude)),
        ("$LONGITUDE", number(header.longitude)),
        ("$NORTHDIRECTION", number(header.north_direction)),
        ("$TIMEZONE", vec![(70, header.timezone.to_string())]),
        ("$LENSLENGTH", number(header.lens_length)),
        ("$CAMERAHEIGHT", number(header.camera_height)),
        ("$CAMERADISPLAY", switch(header.camera_display)),
        ("$ENDCAPS", count(header.end_caps)),
        ("$JOINSTYLE", count(header.join_style)),
        ("$XEDIT", switch(header.xedit)),
        ("$EXTNAMES", switch(header.extended_names)),
        ("$OLESTARTUP", switch(header.ole_startup)),
        ("$DIMUNIT", count(header.dim_unit)),
        ("$UCSBASE", text(&header.ucs_base)),
        ("$UCSORTHOVIEW", count(header.ucs_ortho_view)),
        ("$PUCSBASE", text(&header.paper_ucs_base)),
        ("$PUCSORTHOVIEW", count(header.paper_ucs_ortho_view)),
        ("$TDUSRTIMER", number(header.user_elapsed_time)),
        ("$STYLESHEET", text(&header.stylesheet)),
        ("$PROXYGRAPHICS", count(header.proxy_graphics)),
        ("$TREEDEPTH", count(header.tree_depth)),
        (CODE_PAGE, text(&header.code_page)),
        (TEMPLATE, text(&header.template_description)),
        (FIT, count(header.dim_fit_r13)),
        (SURFACE_SEGMENTS, count(header.spline_segs_surface)),
        (MATERIAL, reference(header.current_material_handle)),
        (PLOT_STYLE, reference(header.current_plotstyle_handle)),
        (UCS_BASE, reference(header.ucs_ortho_ref)),
        (SHEET_UCS_BASE, reference(header.paper_ucs_ortho_ref)),
        (
            DIMENSION_STYLE_POINTERS,
            text(&spaced(&header.dimstyle_control_pointers)),
        ),
    ];
    let origins = |sheet: &'static str, origins: &[Vector3; 6]| {
        (FACES.iter().zip(*origins))
            .map(|(face, origin)| (format!("${sheet}UCSORG{face}"), space(origin)))
            .collect::<Vec<_>>()
    };
    (named.into_iter())
        .map(|(name, groups)| (name.to_owned(), groups))
        .chain(origins("", &header.ucs_ortho_origins))
        .chain(origins("P", &header.paper_ucs_ortho_origins))
        .collect()
}

/// The view and drafting settings an AC1009 header holds; later versions keep
/// them with their viewports.
fn drafting(state: &State) -> Vec<(String, Groups)> {
    let named = [
        ("$VIEWCTR", space(state.view_center)),
        ("$VIEWDIR", space(state.view_direction)),
        ("$TARGET", space(state.view_target)),
        ("$VIEWSIZE", number(state.view_height)),
        (ASPECT, number(state.view_aspect_ratio)),
        ("$SNAPMODE", count(state.snap_mode)),
        ("$SNAPUNIT", plane(state.snap_spacing)),
        ("$SNAPBASE", plane(state.snap_base)),
        (
            "$SNAPANG",
            vec![(50, state.snap_angle.to_degrees().to_string())],
        ),
        ("$SNAPSTYLE", count(state.snap_style)),
        ("$SNAPISOPAIR", count(state.snap_isopair)),
        ("$GRIDMODE", count(state.grid_mode)),
        ("$GRIDUNIT", plane(state.grid_spacing)),
        ("$AXISMODE", count(state.axis_mode)),
        ("$AXISUNIT", plane(state.axis_spacing)),
        ("$VIEWRES", count(state.circle_zoom)),
        ("$FASTZOOM", count(state.fast_zoom)),
        ("$FRONTZ", number(state.front_clip)),
        ("$BACKZ", number(state.back_clip)),
        ("$VIEWMODE", count(state.view_mode)),
        ("$FLATLAND", count(state.flatland)),
        ("$UCSICON", count(state.ucs_icon)),
    ];
    let ratios = (state.user_unit_ratios.iter().enumerate())
        .map(|(index, ratio)| (format!("{UNIT_RATIO}{index}"), number(*ratio)));
    let names = (state.user_unit_names.iter().enumerate())
        .map(|(index, name)| (format!("{UNIT_NAME}{index}"), vec![(1, name.clone())]));
    (named.into_iter())
        .map(|(name, groups)| (name.to_owned(), groups))
        .chain(ratios)
        .chain(names)
        .collect()
}

/// Add what differs from a new drawing to the header variables.
pub(super) fn write(header: &HeaderVariables, lines: &mut Lines) {
    let new = Document::new();
    let mut variables = drawing(header);
    let mut standard = drawing(&new.header);
    if let Some(state) = &header.legacy {
        variables.extend(drafting(state));
        standard.extend(drafting(&State::default()));
    }
    for (variable, standard) in variables.iter().zip(&standard) {
        if variable != standard {
            put(lines, variable);
        }
    }
    // A writer gives the local time for a universal time the drawing lacks.
    for (name, universal, local) in [
        (
            "$TDUCREATE",
            header.universal_create_date_julian,
            header.create_date_julian,
        ),
        (
            "$TDUUPDATE",
            header.universal_update_date_julian,
            header.update_date_julian,
        ),
    ] {
        if universal == 0.0 && local != 0.0 {
            put(lines, &(name.to_owned(), number(universal)));
        }
    }
}

fn put(lines: &mut Lines, (name, groups): &(String, Groups)) {
    push(lines, 9, name);
    for (code, value) in groups {
        push(lines, *code, value);
    }
}

/// Read the variables that are ours; a DXF reader has read the others.
pub(super) fn read(lines: &[(i32, &str)], header: &mut HeaderVariables) {
    fn take<T: std::str::FromStr>(place: Option<&mut T>, value: &str) {
        if let (Some(place), Ok(value)) = (place, value.parse()) {
            *place = value;
        }
    }
    let refer = |value| parse_handle(value).unwrap_or(Handle::NULL);
    for variable in lines.windows(2) {
        let [(9, name), (_, value)] = *variable else {
            continue;
        };
        let state = &mut header.legacy;
        match name {
            CODE_PAGE => take(Some(&mut header.code_page), value),
            TEMPLATE => take(Some(&mut header.template_description), value),
            FIT => take(Some(&mut header.dim_fit_r13), value),
            SURFACE_SEGMENTS => take(Some(&mut header.spline_segs_surface), value),
            MATERIAL => header.current_material_handle = refer(value),
            PLOT_STYLE => header.current_plotstyle_handle = refer(value),
            UCS_BASE => header.ucs_ortho_ref = refer(value),
            SHEET_UCS_BASE => header.paper_ucs_ortho_ref = refer(value),
            DIMENSION_STYLE_POINTERS => {
                header.dimstyle_control_pointers = value.split(' ').map(refer).collect();
            }
            ASPECT => take(
                Some(&mut state.get_or_insert_default().view_aspect_ratio),
                value,
            ),
            name => {
                let index = |prefix| name.strip_prefix(prefix)?.parse::<usize>().ok();
                if let Some(index) = index(UNIT_RATIO) {
                    take(
                        state
                            .get_or_insert_default()
                            .user_unit_ratios
                            .get_mut(index),
                        value,
                    );
                } else if let Some(index) = index(UNIT_NAME) {
                    take(
                        state.get_or_insert_default().user_unit_names.get_mut(index),
                        value,
                    );
                }
            }
        }
    }
}
