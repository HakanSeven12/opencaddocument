//! One owned SpatialFilter mapper for block and external drawing occurrences.
use super::{Document, Error, Handle, Insert, Losses, Writer};
use acadrust::objects::{
    Dictionary, ObjectType, SpatialFilter, XRecord, XRecordEntry, XRecordValue,
};
use acadrust::types::{Matrix4, Vector2};
use ifccad::*;
use num_rational::BigRational;
use num_traits::{ToPrimitive, Zero};

type Q = BigRational;
fn exact(value: f64) -> Result<Q, Error> {
    Q::from_float(value).ok_or_else(|| "nonfinite clip coefficient".into())
}
fn rounded(value: &Q) -> Result<(f64, bool), Error> {
    let result = value
        .to_f64()
        .filter(|v| v.is_finite())
        .ok_or("clip coefficient outside binary64 range")?;
    if result == 0. && !value.is_zero() {
        return Err("clip coefficient underflows binary64".into());
    }
    Ok((result, exact(result)? != *value))
}
fn cross(a: &[Q; 3], b: &[Q; 3]) -> [Q; 3] {
    std::array::from_fn(|i| {
        let j = (i + 1) % 3;
        let k = (i + 2) % 3;
        &a[j] * &b[k] - &a[k] * &b[j]
    })
}
fn exact_point(v: [f64; 3]) -> Result<[Q; 3], Error> {
    Ok([exact(v[0])?, exact(v[1])?, exact(v[2])?])
}

type ExactMatrix = [[Q; 4]; 4];
fn identity() -> ExactMatrix {
    std::array::from_fn(|i| std::array::from_fn(|j| Q::from_integer(i64::from(i == j).into())))
}
fn inverse(mut matrix: ExactMatrix) -> Result<ExactMatrix, Error> {
    let mut result = identity();
    for column in 0..4 {
        let pivot = (column..4)
            .find(|row| !matrix[*row][column].is_zero())
            .ok_or("singular clip transform")?;
        matrix.swap(column, pivot);
        result.swap(column, pivot);
        let divisor = matrix[column][column].clone();
        for j in 0..4 {
            matrix[column][j] /= &divisor;
            result[column][j] /= &divisor;
        }
        for row in 0..4 {
            if row == column {
                continue;
            }
            let factor = matrix[row][column].clone();
            for j in 0..4 {
                let a = &factor * &matrix[column][j];
                let b = &factor * &result[column][j];
                matrix[row][j] -= a;
                result[row][j] -= b;
            }
        }
    }
    Ok(result)
}

/// A CAD projection may combine factors only when every result is exactly
/// representable. The native session record retains its original factorization.
fn exact_projection(factors: &[IfccadAffineFactor]) -> Result<Matrix4, Error> {
    let mut product = identity();
    for factor in factors {
        let source = matrix(&factor.transform);
        let mut current = identity();
        for (row, values) in current.iter_mut().zip(&source.m) {
            for (cell, value) in row.iter_mut().zip(values) {
                *cell = exact(*value)?;
            }
        }
        if factor.operation == IfccadAffineOperation::Inverse {
            current = inverse(current)?;
        }
        product = std::array::from_fn(|i| {
            std::array::from_fn(|j| (0..4).map(|k| &current[i][k] * &product[k][j]).sum())
        });
    }
    let mut result = Matrix4::identity();
    for (row, exact_row) in result.m.iter_mut().zip(&product) {
        for (cell, exact_value) in row.iter_mut().zip(exact_row) {
            let (value, changed) = rounded(exact_value)?;
            if changed {
                return Err("native clip factor chain has no exact binary64 CAD projection; refusing rounded matrix baking".into());
            }
            *cell = value;
        }
    }
    Ok(result)
}

/// Recover redundant plane metadata from K, without modifying K or I0.
fn plane(matrix: &Matrix4) -> Result<([f64; 3], [f64; 3], bool), Error> {
    let m = &matrix.m;
    let a = exact_point([m[0][0], m[1][0], m[2][0]])?;
    let b = exact_point([m[0][1], m[1][1], m[2][1]])?;
    let c = exact_point([m[0][2], m[1][2], m[2][2]])?;
    let bc = cross(&b, &c);
    let determinant: Q = (0..3).map(|i| &a[i] * &bc[i]).sum();
    if determinant.is_zero() {
        return Err("singular clip coordinate matrix".into());
    }
    let rows = [bc, cross(&c, &a), cross(&a, &b)].map(|row| row.map(|v| v / &determinant));
    let translation = exact_point([m[0][3], m[1][3], m[2][3]])?;
    let mut origin = [0.; 3];
    let mut normal = [0.; 3];
    let mut changed = false;
    for i in 0..3 {
        let value: Q = -(0..3).map(|j| &rows[i][j] * &translation[j]).sum::<Q>();
        let (o, oq) = rounded(&value)?;
        let (n, nq) = rounded(&rows[i][2])?;
        origin[i] = o;
        normal[i] = n;
        changed |= oq || nq;
    }
    Ok((origin, normal, changed))
}

const ROUNDTRIP: &str = "ACAD_XREC_ROUNDTRIP";
const USER: &str = "ACAD_INVERTEDCLIP_ROUNDTRIP";
const COMPARE: &str = "ACAD_INVERTEDCLIP_ROUNDTRIP_COMPARE";

pub(super) enum ClipExport {
    Absent,
    Present(Box<IfccadInstanceClip>),
    Unsupported,
}

fn entry(document: &Document, owner: Handle, key: &str) -> Result<Option<Handle>, Error> {
    let entries = match document.objects.get(&owner) {
        Some(ObjectType::Dictionary(d)) => &d.entries,
        Some(ObjectType::DictionaryWithDefault(d)) => &d.entries,
        _ => return Err("clip dictionary link does not resolve to a dictionary".into()),
    };
    Ok(entries
        .iter()
        .find(|(name, _)| name.trim().eq_ignore_ascii_case(key))
        .map(|(_, handle)| *handle))
}

fn spatial<'a>(
    document: &'a Document,
    insert: &Insert,
) -> Result<Option<&'a SpatialFilter>, Error> {
    let Some(dictionary) = insert
        .common
        .xdictionary_handle
        .or_else(|| document.extension_dictionary_handle(insert.common.handle))
    else {
        return Ok(None);
    };
    let Some(owner) = entry(document, dictionary, "ACAD_FILTER")? else {
        return Ok(None);
    };
    let handle =
        entry(document, owner, "SPATIAL")?.ok_or("clip filter dictionary has no SPATIAL entry")?;
    match document.objects.get(&handle) {
        Some(ObjectType::SpatialFilter(filter)) => Ok(Some(filter)),
        _ => Err("clip SPATIAL link does not resolve to a SpatialFilter".into()),
    }
}

fn affine(matrix: &Matrix4) -> Result<IfccadAffineTransform, Error> {
    let m = &matrix.m;
    if m[3] != [0., 0., 0., 1.] {
        return Err("non-affine spatial filter matrix".into());
    }
    Ok(IfccadAffineTransform {
        origin: [m[0][3], m[1][3], m[2][3]],
        u_axis: [m[0][0], m[1][0], m[2][0]],
        v_axis: [m[0][1], m[1][1], m[2][1]],
        w_axis: [m[0][2], m[1][2], m[2][2]],
    })
}

fn matrix(value: &IfccadAffineTransform) -> Matrix4 {
    Matrix4 {
        m: std::array::from_fn(|i| {
            if i == 3 {
                [0., 0., 0., 1.]
            } else {
                [
                    value.u_axis[i],
                    value.v_axis[i],
                    value.w_axis[i],
                    value.origin[i],
                ]
            }
        }),
    }
}

fn outline(points: Vec<[f64; 2]>) -> Result<IfccadClipOutline, Error> {
    if points.len() == 2 {
        Ok(IfccadClipOutline::Rectangle {
            corners: [points[0], points[1]],
        })
    } else if points.len() >= 3 {
        Ok(IfccadClipOutline::Polygon { vertices: points })
    } else {
        Err("spatial filter boundary has fewer than two points".into())
    }
}

fn decode(document: &Document, filter: &SpatialFilter) -> Result<IfccadInstanceClip, Error> {
    let raw_origin = [filter.origin.x, filter.origin.y, filter.origin.z];
    let raw_normal = [filter.normal.x, filter.normal.y, filter.normal.z];
    if !raw_origin.into_iter().chain(raw_normal).all(f64::is_finite) || raw_normal == [0.; 3] {
        return Err("invalid clip plane metadata".into());
    }
    let (origin, normal, _) = plane(&filter.clip_bound_transform)?;
    let alignment = cross(&exact_point(normal)?, &exact_point(raw_normal)?);
    let positive: Q = exact_point(normal)?
        .iter()
        .zip(exact_point(raw_normal)?)
        .map(|(a, b)| a * b)
        .sum();
    if origin != raw_origin || !alignment.iter().all(Zero::is_zero) || positive <= Q::zero() {
        return Err("clip plane metadata conflicts with the stored coordinate matrix; matrix-driven conversion cannot retain both definitions".into());
    }
    let points: Vec<_> = filter.boundary_points.iter().map(|p| [p.x, p.y]).collect();
    let boundary = if let Some(record) = document.xrecord(filter.handle, ROUNDTRIP) {
        if !record.entries_complete {
            return Err(
                "incomplete clip roundtrip payload cannot be represented without truncation".into(),
            );
        }
        let mut user = Vec::new();
        let mut compare = Vec::new();
        let mut section = None;
        for item in &record.entries {
            match (&item.value, item.code) {
                (XRecordValue::String(name), 102) if name == USER => section = Some(false),
                (XRecordValue::String(name), 102) if name == COMPARE => section = Some(true),
                (XRecordValue::Point3D(x, y, z), 10) => match section {
                    Some(false) => user.push([*x, *y, *z]),
                    Some(true) => compare.push([*x, *y, *z]),
                    None => return Err("unrecognized clip roundtrip section".into()),
                },
                _ => return Err("unsupported clip roundtrip record data".into()),
            }
        }
        IfccadClipBoundary::Inverted(IfccadInvertedClipBoundary {
            outline: outline(user.iter().map(|p| [p[0], p[1]]).collect())?,
            filter_ring: points,
            cad_user_boundary: user,
            cad_comparison_boundary: compare,
        })
    } else {
        IfccadClipBoundary::Regular(outline(points)?)
    };
    let clip = IfccadInstanceClip {
        boundary,
        placement: IfccadClipPlacement::Affine(IfccadAffinePlacement {
            factors: vec![
                IfccadAffineFactor {
                    transform: affine(&filter.clip_bound_transform)?,
                    operation: IfccadAffineOperation::Inverse,
                },
                IfccadAffineFactor {
                    transform: affine(&filter.inverse_block_transform)?,
                    operation: IfccadAffineOperation::Forward,
                },
            ],
        }),
        enabled: filter.display_enabled,
        front_clip: filter.front_clip,
        back_clip: filter.back_clip.map(|v| -v),
    };
    clip.validate()?;
    Ok(clip)
}

pub(super) fn out(writer: &mut Writer<'_>, insert: &Insert) -> Result<ClipExport, Error> {
    let resolved = match spatial(writer.document, insert) {
        Ok(value) => value,
        Err(error) => {
            writer.losses.located_loss(
                insert.common.handle,
                format!("instance clip unsupported; occurrence omitted: {error}"),
            );
            return Ok(ClipExport::Unsupported);
        }
    };
    let Some(filter) = resolved else {
        return Ok(ClipExport::Absent);
    };
    match decode(writer.document, filter) {
        Ok(clip) => {
            #[cfg(feature = "mline-pilot")]
            if let Some(context) = writer.roundtrip {
                if let Some(retained) = context.retained_instance_clip(writer.document, insert)? {
                    return Ok(ClipExport::Present(retained));
                }
            }
            Ok(ClipExport::Present(Box::new(clip)))
        }
        Err(error) => {
            writer.losses.located_loss(
                insert.common.handle,
                format!("instance clip unsupported; occurrence omitted: {error}"),
            );
            Ok(ClipExport::Unsupported)
        }
    }
}

#[cfg(feature = "mline-pilot")]
#[derive(Clone, Debug)]
pub(super) struct Snapshot {
    original: Box<IfccadInstanceClip>,
    signature: Vec<u64>,
}

#[cfg(feature = "mline-pilot")]
fn signature(document: &Document, insert: &Insert) -> Result<Option<Vec<u64>>, Error> {
    let Some(filter) = spatial(document, insert)? else {
        return Ok(None);
    };
    let clip = decode(document, filter)?;
    let mut bits = vec![
        filter.boundary_points.len() as u64,
        filter.display_enabled as u64,
    ];
    for point in &filter.boundary_points {
        bits.extend([point.x.to_bits(), point.y.to_bits()]);
    }
    bits.extend(
        [
            filter.normal.x,
            filter.normal.y,
            filter.normal.z,
            filter.origin.x,
            filter.origin.y,
            filter.origin.z,
        ]
        .map(f64::to_bits),
    );
    for depth in [filter.front_clip, filter.back_clip] {
        match depth {
            None => bits.push(0),
            Some(v) => bits.extend([1, v.to_bits()]),
        }
    }
    for matrix in [
        &filter.inverse_block_transform,
        &filter.clip_bound_transform,
    ] {
        bits.extend(matrix.m.iter().flatten().map(|v| v.to_bits()));
    }
    match clip.boundary {
        IfccadClipBoundary::Regular(_) => bits.push(0),
        IfccadClipBoundary::Inverted(value) => {
            bits.push(1);
            for points in [&value.cad_user_boundary, &value.cad_comparison_boundary] {
                bits.push(points.len() as u64);
                bits.extend(points.iter().flatten().map(|v| v.to_bits()));
            }
        }
    }
    Ok(Some(bits))
}

#[cfg(feature = "mline-pilot")]
impl Snapshot {
    pub(super) fn capture(
        document: &Document,
        handle: Handle,
        original: Box<IfccadInstanceClip>,
    ) -> Result<Option<Self>, Error> {
        let Some(acadrust::EntityType::Insert(insert)) = document.get_entity(handle) else {
            return Ok(None);
        };
        Ok(signature(document, insert)?.map(|signature| Self {
            original,
            signature,
        }))
    }
    pub(super) fn current_native(
        &self,
        document: &Document,
        insert: &Insert,
    ) -> Result<Option<Box<IfccadInstanceClip>>, Error> {
        Ok(
            (signature(document, insert)?.as_ref() == Some(&self.signature))
                .then(|| self.original.clone()),
        )
    }
}

fn matrices(placement: &IfccadClipPlacement) -> Result<(Matrix4, Matrix4, bool), Error> {
    let mut inverse = Matrix4::identity();
    let mut boundary = Matrix4::identity();
    let mut quantized = false;
    match placement {
        IfccadClipPlacement::Rigid(p) => {
            let x = p.x_axis;
            let y = p.y_axis;
            let exact_z = cross(&exact_point(x)?, &exact_point(y)?);
            let mut z = [0.; 3];
            for i in 0..3 {
                let (value, changed) = rounded(&exact_z[i])?;
                z[i] = value;
                quantized |= changed;
            }
            inverse = matrix(&IfccadAffineTransform {
                origin: p.origin,
                u_axis: x,
                v_axis: y,
                w_axis: z,
            });
        }
        IfccadClipPlacement::Affine(p) => match p.factors.as_slice() {
            [IfccadAffineFactor {
                transform,
                operation: IfccadAffineOperation::Forward,
            }] => inverse = matrix(transform),
            [IfccadAffineFactor {
                transform,
                operation: IfccadAffineOperation::Inverse,
            }] => boundary = matrix(transform),
            [IfccadAffineFactor {
                transform: k,
                operation: IfccadAffineOperation::Inverse,
            }, IfccadAffineFactor {
                transform: i,
                operation: IfccadAffineOperation::Forward,
            }] => {
                boundary = matrix(k);
                inverse = matrix(i)
            }
            _ => inverse = exact_projection(&p.factors)?,
        },
    }
    Ok((inverse, boundary, quantized))
}

pub(super) fn attach(
    document: &mut Document,
    owner: Handle,
    clip: &IfccadInstanceClip,
    losses: &mut Losses,
) -> Result<(), Error> {
    clip.validate()?;
    let (inverse, boundary, quantized) = matrices(&clip.placement)?;
    let (origin, normal, plane_quantized) = plane(&boundary)?;
    if quantized || plane_quantized {
        losses.located_loss(owner,"instance clip CAD coefficients require rounding; exact native parameters remain session-retainable, no world error bound is asserted".into());
    }
    let points = match &clip.boundary {
        IfccadClipBoundary::Regular(IfccadClipOutline::Rectangle { corners }) => corners.to_vec(),
        IfccadClipBoundary::Regular(IfccadClipOutline::Polygon { vertices }) => vertices.clone(),
        IfccadClipBoundary::Inverted(v) => v.filter_ring.clone(),
    };
    let dictionary = document.ensure_extension_dictionary(owner);
    let filter_owner = document.allocate_handle();
    let handle = document.allocate_handle();
    let mut filter_dict = Dictionary::new();
    filter_dict.handle = filter_owner;
    filter_dict.owner = dictionary;
    filter_dict.add_entry("SPATIAL", handle);
    document
        .objects
        .insert(filter_owner, ObjectType::Dictionary(filter_dict));
    match document.objects.get_mut(&dictionary) {
        Some(ObjectType::Dictionary(d)) => d.add_entry("ACAD_FILTER", filter_owner),
        _ => return Err("clip owner extension dictionary unavailable".into()),
    }
    let mut filter = SpatialFilter::new();
    filter.normal = acadrust::types::Vector3::new(normal[0], normal[1], normal[2]);
    filter.origin = acadrust::types::Vector3::new(origin[0], origin[1], origin[2]);
    filter.handle = handle;
    filter.owner = filter_owner;
    filter.boundary_points = points.iter().map(|p| Vector2::new(p[0], p[1])).collect();
    filter.display_enabled = clip.enabled;
    filter.front_clip = clip.front_clip;
    filter.back_clip = clip.back_clip.map(|v| -v);
    filter.inverse_block_transform = inverse;
    filter.clip_bound_transform = boundary;
    document
        .objects
        .insert(handle, ObjectType::SpatialFilter(Box::new(filter)));
    if let IfccadClipBoundary::Inverted(v) = &clip.boundary {
        let dictionary = document.ensure_extension_dictionary(handle);
        let record_handle = document.allocate_handle();
        let mut record = XRecord::new();
        record.cloning_flags = acadrust::objects::DictionaryCloningFlags::KeepExisting;
        record.handle = record_handle;
        record.owner = dictionary;
        for (name, points) in [
            (USER, &v.cad_user_boundary),
            (COMPARE, &v.cad_comparison_boundary),
        ] {
            record.entries.push(XRecordEntry::string(102, name));
            record.entries.extend(
                points
                    .iter()
                    .map(|p| XRecordEntry::new(10, XRecordValue::Point3D(p[0], p[1], p[2]))),
            );
        }
        document
            .objects
            .insert(record_handle, ObjectType::XRecord(record));
        match document.objects.get_mut(&dictionary) {
            Some(ObjectType::Dictionary(d)) => d.add_entry(ROUNDTRIP, record_handle),
            _ => return Err("clip record dictionary unavailable".into()),
        }
    }
    Ok(())
}
