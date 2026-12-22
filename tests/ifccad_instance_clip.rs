#![cfg(feature = "ifccad")]
use ifccad::*;
use opencaddocument::{objects::ObjectType, Ifccad};
use opencaddocument::{Document, DwgReader, DwgWriter, DxfReader, DxfWriter};
use std::io::Cursor;

fn clip() -> IfccadInstanceClip {
    IfccadInstanceClip {
        boundary: IfccadClipBoundary::Regular(IfccadClipOutline::Rectangle {
            corners: [[0., 0.], [2., 1.]],
        }),
        placement: IfccadClipPlacement::Rigid(IfccadPlacement {
            origin: [0.; 3],
            x_axis: [1., 0., 0.],
            y_axis: [0., 1., 0.],
        }),
        enabled: true,
        front_clip: Some(7.),
        back_clip: Some(-3.),
    }
}

#[test]
fn native_block_clip_reaches_owned_spatial_filter_and_exports() {
    let mut native = load_ifccad_bytes(
        include_bytes!("fixtures/hello-nested-blocks.ifcx"),
        Default::default(),
    )
    .unwrap()
    .into_document();
    let mut owners = 0;
    for entity in &mut native.model.entities {
        if let Some(entity) = entity.as_native_mut() {
            if let IfccadEntityKind::BlockInstance { clip: value, .. } = &mut entity.kind {
                *value = Some(Box::new(clip()));
                owners += 1;
            }
        }
    }
    assert!(owners > 0);
    let imported = Ifccad.import_ifccad(&native).unwrap();
    let filters = imported
        .document
        .objects
        .values()
        .filter(|v| matches!(v, ObjectType::SpatialFilter(_)))
        .count();
    assert_eq!(filters, owners);
    let exported = Ifccad.export_ifccad(&imported.document).unwrap();
    let clips: Vec<_> = exported
        .drawing
        .model
        .entities
        .iter()
        .filter_map(IfccadEntity::as_native)
        .filter_map(|e| match &e.kind {
            IfccadEntityKind::BlockInstance { clip, .. } => clip.as_ref(),
            _ => None,
        })
        .collect();
    assert_eq!(clips.len(), owners);
    for value in clips {
        assert_eq!(value.boundary, clip().boundary);
        assert_eq!(value.front_clip, Some(7.));
        assert_eq!(value.back_clip, Some(-3.));
    }
}

fn xref_native() -> IfccadDocument {
    let mut native = load_ifccad_bytes(
        include_bytes!("fixtures/xref/attachment.ifcx"),
        Default::default(),
    )
    .unwrap()
    .into_document();
    let mut found = false;
    for entity in &mut native.model.entities {
        if let Some(entity) = entity.as_native_mut() {
            if let IfccadEntityKind::Xref(xref) = &mut entity.kind {
                xref.clip = Some(Box::new(clip()));
                found = true;
            }
        }
    }
    assert!(found);
    native
}

fn clips(native: &IfccadDocument) -> Vec<&IfccadInstanceClip> {
    native
        .model
        .entities
        .iter()
        .filter_map(IfccadEntity::as_native)
        .filter_map(|e| match &e.kind {
            IfccadEntityKind::Xref(x) => x.clip.as_deref(),
            IfccadEntityKind::BlockInstance { clip, .. } => clip.as_deref(),
            _ => None,
        })
        .collect()
}

fn physical(document: &Document, dwg: bool) -> Document {
    let bytes = if dwg {
        DwgWriter::write_to_vec(document).unwrap()
    } else {
        DxfWriter::new(document).write_to_vec().unwrap()
    };
    let outcome = if dwg {
        DwgReader::from_stream(Cursor::new(bytes))
            .read_with_stats()
            .unwrap()
    } else {
        DxfReader::from_reader(Cursor::new(bytes))
            .unwrap()
            .read_with_stats()
            .unwrap()
    };
    assert!(outcome.stats.stream_completed);
    assert_eq!(outcome.stats.recovered_errors, 0);
    assert_eq!(outcome.stats.skipped_source_records, 0);
    outcome.document
}

#[test]
fn xref_clip_survives_physical_dwg_and_dxf() {
    let native = xref_native();
    let imported = Ifccad.import_ifccad(&native).unwrap();
    for dwg in [false, true] {
        let document = physical(&imported.document, dwg);
        let exported = Ifccad.export_ifccad(&document).unwrap();
        assert_eq!(clips(&exported.drawing).len(), clips(&native).len());
        for value in clips(&exported.drawing) {
            assert_eq!(value.boundary, clip().boundary);
            assert_eq!(value.front_clip, Some(7.));
            assert_eq!(value.back_clip, Some(-3.));
        }
    }
}

#[test]
fn frame_policy_maps_to_cad_header() {
    let mut native = xref_native();
    native.instance_clip_frame = IfccadClipFrameMode::Hidden;
    let imported = Ifccad.import_ifccad(&native).unwrap();
    assert_eq!(imported.document.header.xclip_frame, 0);
    assert_eq!(
        Ifccad
            .export_ifccad(&imported.document)
            .unwrap()
            .drawing
            .instance_clip_frame,
        IfccadClipFrameMode::Hidden
    );
}

#[cfg(feature = "mline-pilot")]
#[test]
fn unchanged_clip_retains_native_factors() {
    let native = xref_native();
    let (imported, mut context) = Ifccad.import_ifccad_preserving(&native).unwrap();
    let exported = Ifccad
        .export_ifccad_preserving(&imported.document, &mut context)
        .unwrap();
    assert_eq!(clips(&exported.drawing), clips(&native));
}

#[cfg(feature = "mline-pilot")]
#[test]
fn edited_disabled_and_deleted_clip_win_over_retained_context() {
    for action in [0, 1, 2] {
        let native = xref_native();
        let (mut imported, mut context) = Ifccad.import_ifccad_preserving(&native).unwrap();
        if action == 2 {
            let handle = imported
                .document
                .model_space_entities()
                .find_map(|e| match e {
                    opencaddocument::EntityType::Insert(i) => i.common.xdictionary_handle,
                    _ => None,
                })
                .unwrap();
            if let Some(ObjectType::Dictionary(dictionary)) =
                imported.document.objects.get_mut(&handle)
            {
                dictionary.entries.retain(|(name, _)| name != "ACAD_FILTER");
            }
        } else {
            let filter = imported
                .document
                .objects
                .values_mut()
                .find_map(|v| match v {
                    ObjectType::SpatialFilter(f) => Some(f),
                    _ => None,
                })
                .unwrap();
            if action == 0 {
                filter.boundary_points[1].x = 5.;
            } else {
                filter.display_enabled = false;
            }
        }
        let exported = Ifccad
            .export_ifccad_preserving(&imported.document, &mut context)
            .unwrap();
        let clips = clips(&exported.drawing);
        if action == 2 {
            assert!(clips.is_empty());
        } else if action == 1 {
            assert!(!clips[0].enabled);
        } else {
            assert_eq!(
                clips[0].boundary,
                IfccadClipBoundary::Regular(IfccadClipOutline::Rectangle {
                    corners: [[0., 0.], [5., 1.]]
                })
            );
        }
    }
}

#[test]
fn broken_filter_link_is_diagnosed_instead_of_exporting_unclipped() {
    let native = xref_native();
    let mut imported = Ifccad.import_ifccad(&native).unwrap();
    let handle = imported
        .document
        .objects
        .iter()
        .find_map(|(h, o)| matches!(o, ObjectType::SpatialFilter(_)).then_some(*h))
        .unwrap();
    imported.document.objects.remove(&handle);
    let exported = Ifccad.export_ifccad(&imported.document).unwrap();
    assert!(exported
        .losses
        .iter()
        .any(|loss| loss.message.contains("SPATIAL")));
    assert!(exported.drawing.model.entities.is_empty());
}

#[test]
fn nondefault_clip_plane_survives_native_and_physical_exchange() {
    let mut document = Ifccad.import_ifccad(&xref_native()).unwrap().document;
    let filter = document
        .objects
        .values_mut()
        .find_map(|o| match o {
            ObjectType::SpatialFilter(f) => Some(f),
            _ => None,
        })
        .unwrap();
    filter.normal = opencaddocument::types::Vector3::new(0., 1., 0.);
    filter.origin = opencaddocument::types::Vector3::new(11., 13., 17.);
    filter.clip_bound_transform = opencaddocument::types::Matrix4 {
        m: [
            [-1., 0., 0., 11.],
            [0., 0., 1., -17.],
            [0., 1., 0., -13.],
            [0., 0., 0., 1.],
        ],
    };
    let native = Ifccad
        .export_ifccad(&physical(&document, true))
        .unwrap()
        .drawing;
    assert_eq!(
        clips(&native)[0]
            .placement
            .transform_point([2., 3., 7.])
            .unwrap(),
        [9., 20., 20.]
    );
    let restored = Ifccad.import_ifccad(&native).unwrap().document;
    let restored = physical(&restored, false);
    let filter = restored
        .objects
        .values()
        .find_map(|o| match o {
            ObjectType::SpatialFilter(f) => Some(f),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        filter.normal,
        opencaddocument::types::Vector3::new(0., 1., 0.)
    );
    assert_eq!(
        filter.origin,
        opencaddocument::types::Vector3::new(11., 13., 17.)
    );
}

#[test]
fn inexact_rigid_z_conversion_is_diagnosed() {
    let mut native = xref_native();
    for entity in &mut native.model.entities {
        if let Some(entity) = entity.as_native_mut() {
            if let IfccadEntityKind::Xref(xref) = &mut entity.kind {
                xref.clip.as_mut().unwrap().placement =
                    IfccadClipPlacement::Rigid(IfccadPlacement {
                        origin: [0.; 3],
                        x_axis: [0.6, 0.8, 0.],
                        y_axis: [-0.8, 0.6, 0.],
                    });
            }
        }
    }
    let imported = Ifccad.import_ifccad(&native).unwrap();
    assert!(imported
        .losses
        .iter()
        .any(|loss| loss.message.contains("clip") && loss.message.contains("round")));
}

#[test]
fn a_clip_whose_plane_contradicts_itself_comes_back_as_it_was() {
    let mut document = Ifccad.import_ifccad(&xref_native()).unwrap().document;
    let filter = document
        .objects
        .values_mut()
        .find_map(|o| match o {
            ObjectType::SpatialFilter(f) => Some(f),
            _ => None,
        })
        .unwrap();
    filter.origin.x = 42.; // K remains identity: the redundant tuple now disagrees.
    let exported = Ifccad.export_ifccad(&document).unwrap();
    let back = Ifccad.import_ifccad(&exported.drawing).unwrap().document;
    let filters = |document: &Document| -> Vec<_> {
        (document.objects.values())
            .filter_map(|object| match object {
                ObjectType::SpatialFilter(filter) => Some(filter.clone()),
                _ => None,
            })
            .collect()
    };
    assert_eq!(filters(&back), filters(&document));
}

#[cfg(feature = "mline-pilot")]
#[test]
fn four_exact_factors_project_to_cad_and_retain_native_parameterization() {
    let mut native = xref_native();
    let transform = |origin, u_axis| IfccadAffineTransform {
        origin,
        u_axis,
        v_axis: [0., 1., 0.],
        w_axis: [0., 0., 1.],
    };
    let factors = vec![
        IfccadAffineFactor {
            transform: transform([11., 0., 0.], [1., 0., 0.]),
            operation: IfccadAffineOperation::Forward,
        },
        IfccadAffineFactor {
            transform: transform([0.; 3], [2., 0., 0.]),
            operation: IfccadAffineOperation::Forward,
        },
        IfccadAffineFactor {
            transform: transform([0.; 3], [1., 0., 0.]),
            operation: IfccadAffineOperation::Inverse,
        },
        IfccadAffineFactor {
            transform: transform([-3., 1., 0.], [1., 0., 0.]),
            operation: IfccadAffineOperation::Forward,
        },
    ];
    for entity in &mut native.model.entities {
        if let Some(entity) = entity.as_native_mut() {
            if let IfccadEntityKind::Xref(xref) = &mut entity.kind {
                xref.clip.as_mut().unwrap().placement =
                    IfccadClipPlacement::Affine(IfccadAffinePlacement {
                        factors: factors.clone(),
                    });
            }
        }
    }
    let (imported, mut context) = Ifccad.import_ifccad_preserving(&native).unwrap();
    let exported = Ifccad.export_ifccad(&imported.document).unwrap();
    assert_eq!(
        clips(&exported.drawing)[0]
            .placement
            .transform_point([0.; 3])
            .unwrap(),
        [19., 1., 0.]
    );
    let retained = Ifccad
        .export_ifccad_preserving(&imported.document, &mut context)
        .unwrap();
    assert_eq!(clips(&retained.drawing), clips(&native));
}

fn inverted() -> IfccadInstanceClip {
    let mut value = clip();
    let ring = vec![
        [1., 1.],
        [3., 1.],
        [3., 3.],
        [1., 3.],
        [0., 3.],
        [0., 5.],
        [5., 5.],
        [5., 0.],
        [0., 0.],
        [0., 2.999],
        [1., 2.999],
    ];
    value.boundary = IfccadClipBoundary::Inverted(IfccadInvertedClipBoundary {
        outline: IfccadClipOutline::Rectangle {
            corners: [[1., 1.], [3., 3.]],
        },
        cad_user_boundary: vec![[1., 1., 0.], [3., 3., 0.]],
        cad_comparison_boundary: ring.iter().map(|p| [p[0], p[1], 0.]).collect(),
        filter_ring: ring,
    });
    value
}

#[test]
fn inverted_known_records_survive_physical_cad_with_clone_policy() {
    let mut native = xref_native();
    for entity in &mut native.model.entities {
        if let Some(entity) = entity.as_native_mut() {
            if let IfccadEntityKind::Xref(xref) = &mut entity.kind {
                xref.clip = Some(Box::new(inverted()));
            }
        }
    }
    let imported = Ifccad.import_ifccad(&native).unwrap();
    for dwg in [false, true] {
        let document = physical(&imported.document, dwg);
        let record = document
            .objects
            .values()
            .find_map(|o| match o {
                ObjectType::XRecord(record) => Some(record),
                _ => None,
            })
            .unwrap();
        assert_eq!(
            record.cloning_flags,
            opencaddocument::objects::DictionaryCloningFlags::KeepExisting
        );
        let exported = Ifccad.export_ifccad(&document).unwrap();
        assert_eq!(clips(&exported.drawing)[0].boundary, inverted().boundary);
    }
}

#[test]
fn independent_occurrences_keep_different_clips_on_one_source() {
    let mut native = xref_native();
    let mut entity = native.model.entities[0].clone();
    let duplicate = entity.as_native_mut().unwrap();
    duplicate.id = native.id_counters.allocate_entity_id().unwrap();
    let IfccadEntityKind::Xref(xref) = &mut duplicate.kind else {
        panic!("fixture XREF")
    };
    xref.clip.as_mut().unwrap().boundary =
        IfccadClipBoundary::Regular(IfccadClipOutline::Rectangle {
            corners: [[0., 0.], [5., 4.]],
        });
    native.model.entities.push(entity);
    let imported = Ifccad.import_ifccad(&native).unwrap();
    let exported = Ifccad
        .export_ifccad(&physical(&imported.document, true))
        .unwrap();
    let mut outlines: Vec<_> = clips(&exported.drawing)
        .iter()
        .map(|c| match &c.boundary {
            IfccadClipBoundary::Regular(IfccadClipOutline::Rectangle { corners }) => {
                corners[1][0] as i32
            }
            _ => panic!(),
        })
        .collect();
    outlines.sort();
    assert_eq!(outlines, [2, 5]);
    assert_eq!(
        exported.drawing.external_sources.len(),
        native.external_sources.len()
    );
}

#[test]
fn a_record_that_is_only_partly_read_keeps_all_its_bytes() {
    let mut native = xref_native();
    for entity in &mut native.model.entities {
        if let Some(entity) = entity.as_native_mut() {
            if let IfccadEntityKind::Xref(xref) = &mut entity.kind {
                xref.clip = Some(Box::new(inverted()));
            }
        }
    }
    let mut document = Ifccad.import_ifccad(&native).unwrap().document;
    let record = document
        .objects
        .values_mut()
        .find_map(|o| match o {
            ObjectType::XRecord(r) => Some(r),
            _ => None,
        })
        .unwrap();
    record.entries_complete = false;
    record.raw_data = vec![255];
    let exported = Ifccad.export_ifccad(&document).unwrap();
    let back = Ifccad.import_ifccad(&exported.drawing).unwrap().document;
    assert!(back.objects.values().any(|object| {
        matches!(object, ObjectType::XRecord(r) if !r.entries_complete && r.raw_data == [255])
    }));
}
