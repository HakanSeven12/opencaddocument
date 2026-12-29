#![cfg(feature = "selection")]

#[path = "support/selection_leaf.rs"]
mod support;

use opencaddocument::selection::DocumentSelection;

macro_rules! captures_leaf {
    ($test:ident, $tag:literal) => {
        #[test]
        fn $test() {
            let case = support::leaf_cases()
                .into_iter()
                .find(|(tag, _)| *tag == $tag)
                .unwrap();
            let (source, request) = support::source_with_leaves(vec![case]);
            let captured = DocumentSelection::capture(&source, &request);
            assert!(
                captured.is_ok(),
                "{} capture failed: {:?}",
                $tag,
                captured.err()
            );
            drop(source);
            assert_eq!(captured.unwrap().selection.roots().len(), 1);
        }
    };
}

captures_leaf!(captures_point, "POINT");
captures_leaf!(captures_circle, "CIRCLE");
captures_leaf!(captures_arc, "ARC");
captures_leaf!(captures_ellipse, "ELLIPSE");
captures_leaf!(captures_lwpolyline, "LWPOLYLINE");
captures_leaf!(captures_spline, "SPLINE");
captures_leaf!(captures_ray, "RAY");
captures_leaf!(captures_xline, "XLINE");

#[test]
fn all_leaf_families_share_entity_payload() {
    use opencaddocument::selection::SelectionPayload;
    use std::collections::BTreeSet;
    let (source, request) = support::source_with_leaves(support::leaf_cases());
    let capture = DocumentSelection::capture(&source, &request).unwrap();
    drop(source);
    let kinds: BTreeSet<_> = capture
        .selection
        .records()
        .iter()
        .filter_map(|record| match &record.payload {
            SelectionPayload::Entity(entity) => Some(entity.as_entity().entity_type()),
            _ => None,
        })
        .collect();
    assert_eq!(capture.selection.roots().len(), 8);
    assert_eq!(
        kinds,
        BTreeSet::from([
            "POINT",
            "CIRCLE",
            "ARC",
            "ELLIPSE",
            "LWPOLYLINE",
            "SPLINE",
            "RAY",
            "XLINE"
        ])
    );
}

#[test]
fn unsupported_family_is_located_error() {
    use opencaddocument::selection::SelectionErrorKind;
    use opencaddocument::{entities::Insert, EntityType};
    let (source, request) = support::source_with_leaves(vec![(
        "INSERT",
        EntityType::Insert(Box::new(Insert::new(
            "unused",
            opencaddocument::Vector3::ZERO,
        ))),
    )]);
    let error = DocumentSelection::capture(&source, &request).unwrap_err();
    assert_eq!(error.kind, SelectionErrorKind::UnsupportedContent);
    assert_eq!(error.source.unwrap().handle, request.roots[0]);
}

#[test]
fn point_display_context_is_captured_only_when_needed() {
    let point = support::leaf_cases()
        .into_iter()
        .find(|(tag, _)| *tag == "POINT")
        .unwrap();
    let (mut source, request) = support::source_with_leaves(vec![point]);
    source.header.point_display_mode = 3;
    source.header.point_display_size = -5.0;
    let capture = DocumentSelection::capture(&source, &request).unwrap();
    let context = capture
        .selection
        .context()
        .point_display
        .as_ref()
        .expect("POINT display context");
    assert_eq!(context.mode, 3);
    assert_eq!(context.size.to_bits(), (-5.0_f64).to_bits());
    let circle = support::leaf_cases()
        .into_iter()
        .find(|(tag, _)| *tag == "CIRCLE")
        .unwrap();
    let (source, request) = support::source_with_leaves(vec![circle]);
    assert!(DocumentSelection::capture(&source, &request)
        .unwrap()
        .selection
        .context()
        .point_display
        .is_none());
}

#[test]
fn legacy_line_mline_payloads_unchanged() {
    use opencaddocument::entities::{Line, MLine};
    use opencaddocument::selection::SelectionPayload;
    use opencaddocument::{EntityType, Vector3};
    let (source, request) = support::source_with_leaves(vec![
        (
            "LINE",
            EntityType::Line(Line::from_points(Vector3::ZERO, Vector3::UNIT_X)),
        ),
        (
            "MLINE",
            EntityType::MLine(Box::new(MLine::from_points(&[
                Vector3::ZERO,
                Vector3::UNIT_X,
            ]))),
        ),
    ]);
    let capture = DocumentSelection::capture(&source, &request).unwrap();
    assert!(capture
        .selection
        .records()
        .iter()
        .any(|r| matches!(r.payload, SelectionPayload::Line(_))));
    assert!(capture
        .selection
        .records()
        .iter()
        .any(|r| matches!(r.payload, SelectionPayload::MLine(_))));
}

#[test]
fn attachments_are_not_silently_serialized() {
    use opencaddocument::selection::SelectionErrorKind;
    use opencaddocument::Handle;
    for case in support::leaf_cases() {
        let (mut source, request) = support::source_with_leaves(vec![case]);
        source
            .get_entity_mut(request.roots[0])
            .unwrap()
            .common_mut()
            .reactors
            .push(Handle::new(999));
        let err = DocumentSelection::capture(&source, &request).unwrap_err();
        assert_eq!(err.kind, SelectionErrorKind::UnsupportedContent);
        assert_eq!(err.source.unwrap().handle, request.roots[0]);
    }
}

#[test]
fn graphics_exclusion_is_reported_for_new_roots() {
    use opencaddocument::selection::CaptureEvidenceCode;
    for case in support::leaf_cases() {
        let (mut source, request) = support::source_with_leaves(vec![case]);
        source
            .get_entity_mut(request.roots[0])
            .unwrap()
            .common_mut()
            .graphic_data = Some(vec![1, 2, 3]);
        let capture = DocumentSelection::capture(&source, &request).unwrap();
        assert!(capture
            .selection
            .capture_report()
            .iter()
            .any(|e| e.code == CaptureEvidenceCode::ExcludedGraphics));
    }
}
