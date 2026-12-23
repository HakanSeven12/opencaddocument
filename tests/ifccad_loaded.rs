#![cfg(feature = "ifccad")]
use ifccad::{load_ifccad_drawing, IfccadEncoding, IfccadStorage};
use opencaddocument::{
    ifccad_external_source_content, loaded_ifccad_external_source_content, Ifccad,
};

#[test]
fn loaded_projection_keeps_checks_and_source_metadata() {
    let source = load_ifccad_drawing(include_bytes!("fixtures/hello-cad.ifcx")).unwrap();
    let reference = Ifccad.import_ifccad(source.document()).unwrap();
    for encoding in [IfccadEncoding::Json, IfccadEncoding::Cbor] {
        for compressed in [false, true] {
            if compressed && !cfg!(feature = "ifccad-zstd") {
                continue;
            }
            let bytes = IfccadStorage {
                encoding,
                compressed,
            }
            .encode(source.document())
            .unwrap();
            let loaded = load_ifccad_drawing(&bytes).unwrap();
            let mapped = Ifccad.import_loaded_ifccad(&loaded).unwrap();
            assert_eq!(reference.entity_handles, mapped.entity_handles);
            assert_eq!(reference.losses.len(), mapped.losses.len());
            assert_eq!(
                ifccad_external_source_content(loaded.document()).unwrap(),
                loaded_ifccad_external_source_content(&loaded)
            );
            #[cfg(feature = "mline-pilot")]
            assert_eq!(
                Ifccad
                    .import_loaded_ifccad_preserving(&loaded)
                    .unwrap()
                    .0
                    .entity_handles,
                mapped.entity_handles
            );
        }
    }
    let mut invalid = source.into_document();
    invalid.header.id.clear();
    assert!(Ifccad.import_ifccad(&invalid).is_err());
    #[cfg(feature = "mline-pilot")]
    assert!(Ifccad.import_ifccad_preserving(&invalid).is_err());
    assert!(ifccad_external_source_content(&invalid).is_err());
}
