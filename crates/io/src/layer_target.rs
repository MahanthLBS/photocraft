//! The layers a PSD was saved with selected ([`photocraft_doc::Metadata::saved_layers`]): image resource 1024
//! (layer state: the target layer's index among the layer records, bottom first) and 1069 (layer
//! selection ids: a count, then the `lyid` of every selected layer).

use std::collections::HashMap;

use photocraft_doc::{Document, LayerId, SavedLayers};
use photocraft_psd::resources::ids;
use photocraft_psd::{LayerRecord, PsdFile, resources::ImageResource};

/// Resource 1069, layer selection ids.
pub(crate) const SELECTION_IDS: u16 = 1069;

/// The resources naming the layers `doc` reopens on; none when it has none. `layer_ids` are the
/// `lyid`s being written, `records` the layer records in file order.
pub(crate) fn resources(doc: &Document, records: &[LayerRecord], layer_ids: &HashMap<LayerId, u32>) -> Vec<ImageResource> {
    let Some((active, selected)) = doc.metadata.saved_layers.in_document(doc) else { return Vec::new() };
    let Some(target) = layer_ids.get(&active).copied() else { return Vec::new() };
    let mut out = Vec::new();
    if let Some(index) = records.iter().position(|r| r.layer_id() == Some(target)).and_then(|i| u16::try_from(i).ok()) {
        out.push(ImageResource::new(ids::LAYER_STATE, index.to_be_bytes().to_vec()));
    }
    let selected: Vec<u32> = selected.iter().filter_map(|id| layer_ids.get(id).copied()).take(usize::from(u16::MAX)).collect();
    let count = u16::try_from(selected.len()).unwrap_or(u16::MAX);
    let data: Vec<u8> = count.to_be_bytes().into_iter().chain(selected.iter().flat_map(|id| id.to_be_bytes())).collect();
    out.push(ImageResource::new(SELECTION_IDS, data));
    out
}

/// The layers `file` was saved with selected, as imported into `doc`. A resource naming a layer
/// that isn't there says nothing.
pub(crate) fn import(file: &PsdFile, doc: &Document) -> SavedLayers {
    let data = |id: u16| file.resources.iter().find(|r| r.id == id).map(|r| r.data.as_slice());
    let mut by_id: HashMap<u32, LayerId> = HashMap::new();
    for (_, _, l) in doc.walk() {
        if let Some(id) = l.psd_id {
            by_id.entry(id).or_insert(l.id);
        }
    }
    let target = data(ids::LAYER_STATE).and_then(|d| d.first_chunk::<2>()).and_then(|b| {
        let index = usize::from(u16::from_be_bytes(*b));
        let named = file.layers().get(index).and_then(LayerRecord::layer_id).and_then(|id| by_id.get(&id).copied());
        // Files older than `lyid`: without groups a record is a layer.
        named.or_else(|| doc.layers.get(index).filter(|_| doc.layers.len() == file.layers().len()).map(|l| l.id))
    });
    let mut selected: Vec<LayerId> = Vec::new();
    if let Some((count, ids)) = data(SELECTION_IDS).and_then(|d| d.split_first_chunk::<2>()) {
        for id in ids.chunks_exact(4).take(usize::from(u16::from_be_bytes(*count))) {
            let id = id.first_chunk::<4>().and_then(|b| by_id.get(&u32::from_be_bytes(*b)).copied());
            selected.extend(id.filter(|id| !selected.contains(id)));
        }
    }
    // The target is one of the selected layers; a file that contradicts itself goes by the selection.
    let active = target.filter(|t| selected.is_empty() || selected.contains(t)).or(selected.last().copied());
    if let Some(active) = active.filter(|_| selected.is_empty()) {
        selected.push(active);
    }
    SavedLayers { active, selected }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ExportOptions, export, import as open};
    use photocraft_color::{ColorMode, SampleType};
    use photocraft_doc::Layer;
    use photocraft_geom::Size;

    /// Background, a group holding two layers, and a layer on top.
    fn document() -> Document {
        let mut doc = Document::new("a", Size::new(4, 4), ColorMode::Rgb, SampleType::U8);
        let fmt = doc.pixel_format();
        let inside = vec![Layer::raster("lower", fmt), Layer::raster("upper", fmt)];
        let group = Layer::group("group", inside);
        doc.layers = vec![Layer::raster("back", fmt), group, Layer::raster("top", fmt)];
        doc
    }

    fn id(doc: &Document, name: &str) -> LayerId {
        doc.walk().into_iter().find(|(_, _, l)| l.name == name).map(|(_, _, l)| l.id).unwrap()
    }

    fn names(doc: &Document) -> (Option<String>, Vec<String>) {
        let name = |id: &LayerId| doc.layer(*id).map(|l| l.name.clone()).unwrap_or_default();
        (doc.metadata.saved_layers.active.as_ref().map(name), doc.metadata.saved_layers.selected.iter().map(name).collect())
    }

    fn saved(doc: &Document, file: &str, active: &str, selected: &[&str]) -> Document {
        let layers = SavedLayers { active: Some(id(doc, active)), selected: selected.iter().map(|n| id(doc, n)).collect() };
        let bytes = export(doc, file, &ExportOptions { saved_layers: Some(layers), ..Default::default() }).unwrap().bytes;
        open(file, &bytes).unwrap().document
    }

    #[test]
    fn the_selected_layers_round_trip_through_psd_psb_and_pcraft() {
        let doc = document();
        for file in ["a.psd", "a.psb", "a.pcraft"] {
            for (active, selected) in [("lower", vec!["lower"]), ("group", vec!["group"]), ("back", vec!["back", "upper", "top"])] {
                let back = saved(&doc, file, active, &selected);
                let want = (Some(active.to_string()), selected.iter().map(|s| s.to_string()).collect::<Vec<_>>());
                assert_eq!(names(&back), want, "{file}");
                // Saved again as opened (a headless convert), it still says so.
                let bytes = export(&back, file, &ExportOptions::default()).unwrap().bytes;
                assert_eq!(names(&open(file, &bytes).unwrap().document), want, "{file} again");
            }
            // Nothing said: no resources, nothing to restore.
            let bytes = export(&doc, file, &ExportOptions::default()).unwrap().bytes;
            assert!(open(file, &bytes).unwrap().document.metadata.saved_layers.is_empty(), "{file}");
            // A layer that isn't in the document is no layer to reopen on.
            let gone = SavedLayers { active: Some(LayerId(u64::MAX)), selected: vec![LayerId(u64::MAX), id(&doc, "top")] };
            let bytes = export(&doc, file, &ExportOptions { saved_layers: Some(gone), ..Default::default() }).unwrap().bytes;
            assert_eq!(open(file, &bytes).unwrap().document.metadata.saved_layers.active, None, "{file}");
        }
    }

    /// Photoshop's own layout: 1024 counts the group's divider records, 1069 lists `lyid`s.
    #[test]
    fn the_resources_are_photoshops() {
        let mut doc = document();
        doc.metadata.saved_layers = SavedLayers { active: Some(id(&doc, "upper")), selected: vec![id(&doc, "lower"), id(&doc, "upper")] };
        let bytes = export(&doc, "a.psd", &ExportOptions::default()).unwrap().bytes;
        let file = PsdFile::from_bytes(&bytes).unwrap();
        let data = |id: u16| file.resources.iter().find(|r| r.id == id).map(|r| r.data.to_vec()).unwrap();
        // back, the group's divider, lower, upper, group, top.
        assert_eq!(data(ids::LAYER_STATE), [0, 3]);
        let lyid = |i: usize| file.layers()[i].layer_id().unwrap().to_be_bytes();
        assert_eq!(data(SELECTION_IDS), [&[0, 2][..], &lyid(2), &lyid(3)].concat());
    }

    #[test]
    fn broken_resources_say_nothing() {
        let doc = document();
        let bytes = export(&doc, "a.psd", &ExportOptions::default()).unwrap().bytes;
        let file = PsdFile::from_bytes(&bytes).unwrap();
        let (imported, _) = crate::psd_to_document(&file);
        let with = |resources: &[(u16, Vec<u8>)]| {
            let mut file = PsdFile::from_bytes(&bytes).unwrap();
            file.resources.extend(resources.iter().map(|(id, data)| ImageResource::new(*id, data.clone())));
            import(&file, &imported)
        };
        let nothing = SavedLayers::default();
        assert_eq!(with(&[(ids::LAYER_STATE, vec![7])]), nothing, "cut short");
        assert_eq!(with(&[(ids::LAYER_STATE, vec![0xff, 0xff])]), nothing, "past the records");
        assert_eq!(with(&[(ids::LAYER_STATE, vec![0, 1])]), nothing, "a group's divider");
        assert_eq!(with(&[(SELECTION_IDS, vec![0xff])]), nothing);
        assert_eq!(with(&[(SELECTION_IDS, vec![0xff, 0xff, 0, 0])]), nothing, "a count past the data");
        assert_eq!(with(&[(SELECTION_IDS, vec![0, 1, 0xff, 0xff, 0xff, 0xff])]), nothing, "no such layer");
        // The target outside the selection: the selection decides.
        let lyid = file.layers()[0].layer_id().unwrap().to_be_bytes();
        let r = with(&[(ids::LAYER_STATE, vec![0, 5]), (SELECTION_IDS, [&[0, 1][..], &lyid].concat())]);
        assert_eq!(r.active, Some(id(&imported, "back")));
        // A file with the target only.
        let r = with(&[(ids::LAYER_STATE, vec![0, 2])]);
        assert_eq!((r.active, r.selected), (Some(id(&imported, "lower")), vec![id(&imported, "lower")]));
    }
}
