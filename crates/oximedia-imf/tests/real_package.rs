//! The ASSETMAP, PKL and CPL of a package that was not written by this crate (Netflix Photon,
//! `TestIMP/Application5/PhotonApp5Test`). The expected values were read off the files.

use oximedia_imf::{AssetMap, CompositionPlaylist, HashAlgorithm, PackingList, SequenceType};
use std::io::Cursor;

const ASSETMAP: &str = include_str!("data/photon_ASSETMAP.xml");
const PKL: &str = include_str!("data/photon_PKL.xml");
const CPL: &str = include_str!("data/photon_CPL.xml");

#[test]
fn packing_list_with_base64_digests() {
    let pkl = PackingList::from_xml(Cursor::new(PKL)).expect("the packing list is valid");
    assert_eq!(pkl.id().to_string(), "f45a2034-317d-40fa-b07f-b9c5f3f15cfa");
    assert_eq!(pkl.annotation(), Some("Photon App5 test"));
    assert_eq!(pkl.assets().len(), 4);
    let audio = &pkl.assets()[0];
    assert_eq!(audio.hash_algorithm(), HashAlgorithm::Sha1);
    assert_eq!(audio.size(), 332_454);
    // `base64 -d | xxd -p` of gWT9+xsM9NiSq5oZVfCePT+tnp8=
    assert_eq!(audio.hash(), "8164fdfb1b0cf4d892ab9a1955f09e3d3fad9e9f");
}

#[test]
fn packing_list_survives_writing() {
    let pkl = PackingList::from_xml(Cursor::new(PKL)).expect("the packing list is valid");
    let mut out = Vec::new();
    pkl.to_xml(&mut out).expect("writing to memory");
    let text = String::from_utf8(out).expect("XML in UTF-8");
    assert!(text.contains("<Hash>gWT9+xsM9NiSq5oZVfCePT+tnp8=</Hash>"));
    assert!(text.contains("HashAlgorithm Algorithm=\"http://www.w3.org/2000/09/xmldsig#sha1\""));
    let again = PackingList::from_xml(Cursor::new(text)).expect("own output");
    assert_eq!(again.assets()[3].hash(), pkl.assets()[3].hash());
    assert_eq!(again.annotation(), pkl.annotation());
}

#[test]
fn asset_map_with_and_without_prefixes() {
    let map = AssetMap::from_xml(Cursor::new(ASSETMAP)).expect("the asset map is valid");
    assert_eq!(map.packing_lists().len(), 1);
    // The same document with a prefix on every element, as some tools write it.
    let prefixed = ASSETMAP
        .replace("</", "\u{1}")
        .replace("<?", "\u{2}")
        .replace('<', "<am:")
        .replace('\u{1}', "</am:")
        .replace('\u{2}', "<?")
        .replace("xmlns=", "xmlns:am=");
    let same = AssetMap::from_xml(Cursor::new(prefixed)).expect("prefixes do not matter");
    assert_eq!(same.id(), map.id());
    assert_eq!(same.assets().len(), map.assets().len());
    assert_eq!(
        same.assets()[1].primary_path(),
        map.assets()[1].primary_path()
    );
}

#[test]
fn composition_keeps_its_own_identifier() {
    let cpl = CompositionPlaylist::from_xml(Cursor::new(CPL)).expect("the composition is valid");
    // Not the Id of the last essence descriptor (119c1a43-…).
    assert_eq!(cpl.id().to_string(), "cfad00b4-77b5-4d06-bd9d-48bc21c8fc0e");
    assert_eq!(cpl.edit_rate().to_string(), "24000/1001");
    let sequences = cpl.sequences();
    assert_eq!(sequences.len(), 2, "the sequences carry the prefix cc:");
    assert_eq!(sequences[0].sequence_type(), SequenceType::MainImage);
    // Without an edit rate of its own a resource has that of the composition.
    assert_eq!(sequences[0].resources()[0].edit_rate(), cpl.edit_rate());
    assert_eq!(sequences[0].total_duration(), 8);
    assert_eq!(sequences[1].resources()[0].effective_duration(), 16_016);
}

#[test]
fn references_and_foreign_sequences() {
    let text = CPL
        .replace("cc:MainAudioSequence", "vendor:DataSequence")
        .replace("<ContentTitle", "<ContentTitle data-x=\"\"")
        .replace("</ContentTitle>", " A &amp; B</ContentTitle>");
    let cpl = CompositionPlaylist::from_xml(Cursor::new(text)).expect("the composition is valid");
    assert!(
        cpl.content_title().ends_with(" A & B"),
        "{}",
        cpl.content_title()
    );
    assert_eq!(cpl.sequences()[1].sequence_type(), SequenceType::Unknown);
    assert_eq!(cpl.sequences()[1].resources().len(), 1);
}

/// Markers have no track file; a label and an offset in the resource are all there is.
#[test]
fn markers_are_read() {
    let text = CPL.replace(
        "<SequenceList>",
        "<SequenceList><MarkerSequence><Id>urn:uuid:11111111-2222-3333-4444-555555555555</Id>\
         <TrackId>urn:uuid:11111111-2222-3333-4444-555555555556</TrackId><ResourceList><Resource>\
         <Id>urn:uuid:11111111-2222-3333-4444-555555555557</Id><IntrinsicDuration>8</IntrinsicDuration>\
         <Marker><Label>FFOC</Label><Offset>2</Offset></Marker>\
         </Resource></ResourceList></MarkerSequence>",
    );
    let cpl = CompositionPlaylist::from_xml(Cursor::new(text)).expect("the composition is valid");
    let markers = cpl.sequences()[0];
    assert_eq!(markers.sequence_type(), SequenceType::Marker);
    assert_eq!(markers.total_duration(), 8);
    assert_eq!(markers.markers()[0].label(), "FFOC");
    assert_eq!(markers.markers()[0].offset(), 2);
}
