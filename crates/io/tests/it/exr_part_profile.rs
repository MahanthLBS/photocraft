//! Selecting an EXR part must interpret its linear samples like ordinary File > Open.

use craft_cms::{Builtin, ColorSpace, Intent, Profile, Transform};
use photocraft_codecs::{self as codecs, ChannelLayout, Format, Image, SampleType as CodecSample};
use photocraft_color::{ColorMode, SampleType};
use photocraft_doc::Document;
use photocraft_io::{ExportOptions, ImportOptions, ImportResult, export, exr_parts, import, import_file};
use photocraft_raster::Interrupt;

fn exr(layout: ChannelLayout, depth: CodecSample) -> Vec<u8> {
    // Exactly representable in half precision, including negative and HDR luminance.
    let samples: Vec<f32> = [-0.25, 0.25, 0.5, 2.0]
        .into_iter()
        .zip([1.0, 0.5, 0.25, 0.0])
        .flat_map(|(v, a)| match layout {
            ChannelLayout::Gray => vec![v],
            ChannelLayout::GrayA => vec![v, a],
            ChannelLayout::Rgb => vec![v, 0.125, 0.75],
            ChannelLayout::Rgba => vec![v, 0.125, 0.75, a],
            _ => panic!("not an EXR layout"),
        })
        .collect();
    let image = Image::from_f32(4, 1, layout, &samples).unwrap().convert(layout, depth);
    codecs::encode(&image, Format::OpenExr, &Default::default()).unwrap()
}

fn selected_part(bytes: &[u8]) -> ImportResult {
    let entries = exr_parts::entries(bytes).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].kind, exr_parts::EntryKind::Part);
    let selection = exr_parts::Selection { parts: vec![entries[0].name.clone()], groups: vec![], view: "both".into(), precomp: false };
    exr_parts::import("selected", bytes, &selection).unwrap()
}

fn samples(doc: &Document) -> Vec<f32> {
    assert_eq!(doc.layers.len(), 1);
    doc.layers[0].surface().unwrap().read_region(doc.bounds())
}

/// File > Open of the file from disk (the band decoder).
fn opened(bytes: &[u8]) -> ImportResult {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("photocraft-exr-part-profile-{}-{n}.exr", std::process::id()));
    std::fs::write(&path, bytes).unwrap();
    let result = import_file("ordinary.exr", &path, &ImportOptions::default(), &Interrupt::NONE);
    let _ = std::fs::remove_file(&path);
    result.unwrap()
}

/// A gray part opens as RGB 32-bit linear sRGB like File > Open (#14069).
#[test]
fn selected_gray_exr_part_keeps_linear_profile_and_float_samples() {
    for depth in [CodecSample::F16, CodecSample::F32] {
        for layout in [ChannelLayout::Gray, ChannelLayout::GrayA] {
            let bytes = exr(layout, depth);
            let selected = selected_part(&bytes);
            let ordinary = opened(&bytes);
            let doc = &selected.document;
            assert_eq!((doc.mode, doc.depth), (ColorMode::Rgb, SampleType::F32));
            assert_eq!(doc.size, ordinary.document.size);
            assert_eq!(selected.warnings, ordinary.warnings);
            assert_eq!(selected.warnings.len(), usize::from(depth == CodecSample::F16));
            let expected = codecs::decode(&bytes).unwrap().convert(ChannelLayout::Rgba, CodecSample::F32).to_f32_samples().unwrap();
            assert_eq!(samples(doc), expected, "{layout:?} {depth:?}: gray in R, G and B; alpha unchanged");
            assert_eq!(samples(doc), samples(&ordinary.document));
            assert_eq!(doc.icc_profile, Some(Builtin::LinearSrgb.profile().to_bytes()), "{layout:?} {depth:?}: linear light");
            assert_eq!(doc.icc_profile, ordinary.document.icc_profile);

            // The tagged samples convert to display sRGB, rather than being interpreted as sRGB.
            let profile = Profile::parse(doc.icc_profile.as_deref().unwrap()).unwrap();
            assert_eq!(profile.color_space, ColorSpace::Rgb);
            let transform = Transform::new(&profile, Builtin::Srgb.profile(), Intent::RelativeColorimetric, false).unwrap();
            let mut display = samples(doc);
            transform.apply(&mut display, 4).unwrap();
            for i in [1, 2] {
                let expected_gray = photocraft_color::convert::linear_to_srgb(expected[i * 4]);
                for c in 0..3 {
                    assert!((display[i * 4 + c] - expected_gray).abs() < 1e-4, "{layout:?} {depth:?}: display gray");
                }
                assert_eq!(display[i * 4 + 3], expected[i * 4 + 3], "alpha is not gamma encoded");
            }
        }
    }
}

#[test]
fn selected_gray_exr_part_exports_like_ordinary_import() {
    for depth in [CodecSample::F16, CodecSample::F32] {
        for layout in [ChannelLayout::Gray, ChannelLayout::GrayA] {
            let bytes = exr(layout, depth);
            let selected = selected_part(&bytes).document;
            let ordinary = opened(&bytes).document;
            for ext in ["exr", "tga"] {
                let output = export(&selected, ext, &ExportOptions::default()).unwrap();
                let control = export(&ordinary, ext, &ExportOptions::default()).unwrap();
                let output = codecs::decode(&output.bytes).unwrap();
                let control = codecs::decode(&control.bytes).unwrap();
                assert_eq!(output.layout(), control.layout());
                assert_eq!(output.to_normalized(), control.to_normalized(), "{layout:?} {depth:?} {ext}: same colours as File > Open");
                let output = output.convert(ChannelLayout::Rgba, CodecSample::F32).to_f32_samples().unwrap();
                let original = samples(&selected);
                if ext == "exr" {
                    assert_eq!(output, original, "linear EXR samples, including negative/HDR and alpha, survive re-export");
                } else {
                    for i in [1, 2] {
                        let expected = photocraft_color::convert::linear_to_srgb(original[i * 4]);
                        assert!((output[i * 4] - expected).abs() <= 1.0 / 255.0, "TGA uses display-encoded values");
                        assert!((output[i * 4 + 3] - original[i * 4 + 3]).abs() <= 1.0 / 255.0, "TGA preserves alpha");
                    }
                }
            }
        }
    }
}

/// `bytes`, a single-part scan line OpenEXR, with a `chromaticities` attribute of `values` first in
/// its header and its chunk offsets moved along.
fn with_chromaticities(bytes: &[u8], values: [f32; 8]) -> Vec<u8> {
    let mut attribute = b"chromaticities\0chromaticities\0\x20\0\0\0".to_vec();
    for v in values {
        attribute.extend_from_slice(&v.to_le_bytes());
    }
    let u64_at = |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
    // The header ends with an empty attribute name; the offset table follows, up to the first chunk.
    let mut at = 8;
    while bytes[at] != 0 {
        let name = at + bytes[at..].iter().position(|&b| b == 0).unwrap() + 1;
        let kind = name + bytes[name..].iter().position(|&b| b == 0).unwrap() + 1;
        at = kind + 4 + u32::from_le_bytes(bytes[kind..kind + 4].try_into().unwrap()) as usize;
    }
    let table = at + 1;
    let (mut entries, mut first_chunk) = (0, usize::MAX);
    while table + 8 * entries < first_chunk {
        first_chunk = first_chunk.min(u64_at(table + 8 * entries) as usize);
        entries += 1;
    }
    let mut out = bytes[..8].to_vec();
    out.extend_from_slice(&attribute);
    out.extend_from_slice(&bytes[8..table]);
    for i in 0..entries {
        out.extend_from_slice(&(u64_at(table + 8 * i) + attribute.len() as u64).to_le_bytes());
    }
    out.extend_from_slice(&bytes[table + 8 * entries..]);
    out
}

/// An EXR stating its primaries (Nuke writes ACES2065-1's) opens on them, by File › Open and by
/// part, with its samples unchanged; one stating Rec. 709 stays linear sRGB.
#[test]
fn exr_chromaticities_pick_the_profile() {
    let ap0 = [0.7347_f32, 0.2653, 0.0, 1.0, 0.0001, -0.077, 0.3217, 0.3377];
    let rec709 = [0.64_f32, 0.33, 0.3, 0.6, 0.15, 0.06, 0.3127, 0.329];
    for layout in [ChannelLayout::Rgb, ChannelLayout::Rgba] {
        let plain = exr(layout, CodecSample::F16);
        let tagged = with_chromaticities(&plain, ap0);
        assert_eq!(photocraft_io::exr_color::chromaticities(&plain), None, "{layout:?}: none stated");
        assert_eq!(photocraft_io::exr_color::chromaticities(&tagged), Some(ap0), "{layout:?}: read from the header");
        let opened = import("ap0.exr", &tagged).unwrap().document;
        assert_eq!(opened.icc_profile, Some(photocraft_io::exr_color::aces_2065_1().to_bytes()), "{layout:?}");
        assert_eq!(selected_part(&tagged).document.icc_profile, opened.icc_profile, "{layout:?}: part import agrees");
        assert_eq!(samples(&opened), samples(&import("plain.exr", &plain).unwrap().document), "{layout:?}: values kept");
        let opened = import("709.exr", &with_chromaticities(&plain, rec709)).unwrap().document;
        assert_eq!(opened.icc_profile, Some(Builtin::LinearSrgb.profile().to_bytes()), "{layout:?}");
    }
}

#[test]
fn selected_rgb_exr_part_keeps_linear_srgb() {
    for depth in [CodecSample::F16, CodecSample::F32] {
        for layout in [ChannelLayout::Rgb, ChannelLayout::Rgba] {
            let bytes = exr(layout, depth);
            let doc = selected_part(&bytes).document;
            let ordinary = import("ordinary.exr", &bytes).unwrap().document;
            assert_eq!((doc.mode, doc.depth), (ColorMode::Rgb, SampleType::F32));
            assert_eq!(doc.icc_profile, Some(Builtin::LinearSrgb.profile().to_bytes()));
            assert_eq!(doc.icc_profile, ordinary.icc_profile);
            let expected = codecs::decode(&bytes).unwrap().convert(ChannelLayout::Rgba, CodecSample::F32).to_f32_samples().unwrap();
            assert_eq!(samples(&doc), expected, "{layout:?} {depth:?}: RGB and alpha stay unchanged");
            assert_eq!(samples(&doc), samples(&ordinary));
        }
    }
}
