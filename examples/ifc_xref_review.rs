//! Write strict-readback IFC-XREF samples from the OCS V3 fixture.

use opencaddocument::{ifccad::*, Dwg, Dxf, Error, Format, Ifccad};
use std::{fs, path::PathBuf};

fn main() -> Result<(), Error> {
    let output = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .ok_or("supply a new output directory")?;
    let source = std::env::args_os()
        .nth(2)
        .map(PathBuf::from)
        .ok_or("supply the IFC source matched to the V3 test fixture")?;
    const V3: &[u8] = include_bytes!("../tests/fixtures/ifc_xref/saved-v3-xref.dxf");
    let (document, _) = Dxf.read(V3)?;
    let native = Ifccad.export_ifccad(&document)?.drawing;
    let ifcx = encode_ifccad_document(&native)?.into_bytes();
    let cbor = encode_ifccad_cbor_document(&native)?.into_bytes();
    let from_ifcx = load_ifccad_bytes(&ifcx, Default::default())?.into_document();
    let from_cbor = load_ifccad_cbor_bytes(&cbor, Default::default())?.into_document();
    if from_ifcx.ifc_xref_definitions != native.ifc_xref_definitions
        || from_cbor.ifc_xref_definitions != native.ifc_xref_definitions
    {
        return Err("native readback changed the IFC XREF definition".into());
    }

    let rebuilt_cad = Ifccad.import_ifccad(&from_cbor)?.document;
    let (dwg, _) = Dwg.write(&rebuilt_cad)?;
    let (dxf, _) = Dxf.write(&rebuilt_cad)?;
    for (codec, bytes) in [(&Dwg as &dyn Format, &dwg), (&Dxf, &dxf)] {
        let (decoded, _) = codec.read(bytes)?;
        let readback = Ifccad.export_ifccad(&decoded)?.drawing;
        if readback.ifc_xref_definitions != native.ifc_xref_definitions {
            return Err(
                format!("{} readback changed the IFC XREF definition", codec.name()).into(),
            );
        }
    }

    fs::create_dir(&output)?;
    fs::copy(source, output.join("building.ifc"))?;
    fs::write(output.join("original-v3.dxf"), V3)?;
    fs::write(output.join("saved-v3.ifcx"), ifcx)?;
    fs::write(output.join("saved-v3.ifccad.cbor"), cbor)?;
    fs::write(output.join("roundtrip-v3.dwg"), dwg)?;
    fs::write(output.join("roundtrip-v3.dxf"), dxf)?;
    Ok(())
}
