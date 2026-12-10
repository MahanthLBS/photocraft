//! The colour spaces of OpenEXR files: the one a file's `chromaticities` attribute states, and
//! the ones colour space names stand for, as OpenColorIO configs and PhotoCraft name them.
//!
//! The ICC profiles here are matrix/TRC profiles with a linear curve, built from primaries with
//! craft-cms the way its built-in profiles are.

use std::sync::OnceLock;

use craft_cms::{Builtin, Curve, Profile, math};

/// Rec. 709 / sRGB primaries (xy).
const BT709: [[f64; 2]; 3] = [[0.64, 0.33], [0.30, 0.60], [0.15, 0.06]];
/// P3 primaries (xy).
const P3: [[f64; 2]; 3] = [[0.680, 0.320], [0.265, 0.690], [0.150, 0.060]];
/// Rec. 2020 primaries (xy).
const BT2020: [[f64; 2]; 3] = [[0.708, 0.292], [0.170, 0.797], [0.131, 0.046]];
/// ACES AP1 primaries (xy), ACEScg's (Academy S-2014-004).
const AP1: [[f64; 2]; 3] = [[0.713, 0.293], [0.165, 0.830], [0.128, 0.044]];
/// ACES AP0 primaries (xy), ACES2065-1's (SMPTE ST 2065-1). The blue primary lies outside the
/// spectral locus: AP0 covers every colour.
const AP0: [[f64; 2]; 3] = [[0.7347, 0.2653], [0.0, 1.0], [0.0001, -0.0770]];
/// The ACES white point (xy), close to D60.
const ACES_WHITE: [f64; 2] = [0.32168, 0.33767];

/// Primaries and white as an OpenEXR `chromaticities` attribute lists them: red, green and blue
/// xy, then white xy.
pub type Chromaticities = [f32; 8];

/// A matrix/TRC profile of linear light on `prim` with the white `white` (xy). `None` when they
/// make no RGB space.
fn linear(desc: &str, prim: [[f64; 2]; 3], white: [f64; 2]) -> Option<Profile> {
    let white = math::xy_to_xyz(white);
    let matrix = math::rgb_to_xyz_matrix(prim[0], prim[1], prim[2], white)?;
    let mut p = Profile::from_source_matrix(white, matrix, [Curve::Gamma(1.0), Curve::Gamma(1.0), Curve::Gamma(1.0)]).ok()?;
    p.description = desc.into();
    p.copyright = craft_cms::builtin::COPYRIGHT.into();
    Some(p.with_encoded_bytes())
}

/// A built-in linear space. Its primaries are constants that make a space (the tests check
/// each), so the linear sRGB stand-in is never used.
fn builtin_linear(cell: &'static OnceLock<Profile>, desc: &str, prim: [[f64; 2]; 3], white: [f64; 2]) -> &'static Profile {
    cell.get_or_init(|| linear(desc, prim, white).unwrap_or_else(|| Builtin::LinearSrgb.profile().clone()))
}

/// ACES2065-1: scene-linear light on the AP0 primaries with the ACES white point, the ACES
/// interchange space (an ACES-compliant OpenEXR holds it).
pub fn aces_2065_1() -> &'static Profile {
    static PROFILE: OnceLock<Profile> = OnceLock::new();
    builtin_linear(&PROFILE, "ACES2065-1 (AP0, linear, PhotoCraft)", AP0, ACES_WHITE)
}

/// Scene-linear light on the Rec. 2020 primaries, D65.
pub fn linear_rec2020() -> &'static Profile {
    static PROFILE: OnceLock<Profile> = OnceLock::new();
    builtin_linear(&PROFILE, "Linear Rec. 2020 (PhotoCraft)", BT2020, math::D65_XY)
}

/// Scene-linear light on the P3 primaries, D65.
pub fn linear_p3_d65() -> &'static Profile {
    static PROFILE: OnceLock<Profile> = OnceLock::new();
    builtin_linear(&PROFILE, "Linear P3-D65 (PhotoCraft)", P3, math::D65_XY)
}

/// The colour space an OpenEXR `chromaticities` attribute states for the file's linear values:
/// a built-in profile when the attribute names its primaries and white (within 0.002, what a
/// file rounds them to), else a linear profile on the stated ones. `None` when they make no RGB
/// space (a white or primary with no luminance, values that aren't finite, or primaries in a
/// line).
pub fn chromaticities_profile(c: Chromaticities) -> Option<Profile> {
    let c = c.map(f64::from);
    if c.iter().any(|v| !v.is_finite() || v.abs() > 10.0) || [c[1], c[3], c[5], c[7]].iter().any(|y| y.abs() < 1e-6) {
        return None;
    }
    let prim = [[c[0], c[1]], [c[2], c[3]], [c[4], c[5]]];
    let white = [c[6], c[7]];
    let near = |p: [[f64; 2]; 3], w: [f64; 2]| prim.iter().flatten().zip(p.iter().flatten()).chain(white.iter().zip(w.iter())).all(|(a, b)| (a - b).abs() < 2e-3);
    let known = if near(BT709, math::D65_XY) {
        Some(Builtin::LinearSrgb.profile())
    } else if near(AP1, ACES_WHITE) {
        Some(Builtin::AcesCg.profile())
    } else if near(AP0, ACES_WHITE) {
        Some(aces_2065_1())
    } else if near(BT2020, math::D65_XY) {
        Some(linear_rec2020())
    } else if near(P3, math::D65_XY) {
        Some(linear_p3_d65())
    } else {
        None
    };
    match known {
        Some(p) => Some(p.clone()),
        None => linear("Linear RGB from OpenEXR chromaticities (PhotoCraft)", prim, white),
    }
}

/// The `chromaticities` attribute of an OpenEXR file's first header (a multi-part file states
/// the same in every part): red, green, blue and white xy. `None` when it states none (Rec. 709
/// primaries, D65, by the OpenEXR convention), when the attribute is malformed, or when the bytes
/// are not an OpenEXR header. Reads the header alone, allocating nothing.
pub fn chromaticities(bytes: &[u8]) -> Option<Chromaticities> {
    // Magic number, then the version and flags.
    if bytes.get(..4)? != [0x76, 0x2f, 0x31, 0x01] {
        return None;
    }
    // Attribute names and type names are at most 255 bytes (31 without the long-names flag).
    let string_end = |from: usize| -> Option<usize> { Some(from + bytes.get(from..)?.iter().take(256).position(|&b| b == 0)?) };
    let mut at = 8;
    loop {
        let name_end = string_end(at)?;
        if name_end == at {
            // The empty name that ends the header: no `chromaticities`.
            return None;
        }
        let kind_end = string_end(name_end + 1)?;
        let size_at = kind_end + 1;
        let size = usize::try_from(i32::from_le_bytes(bytes.get(size_at..size_at + 4)?.try_into().ok()?)).ok()?;
        let value_at = size_at + 4;
        let value = bytes.get(value_at..value_at.checked_add(size)?)?;
        if bytes.get(at..name_end)? == b"chromaticities" {
            if bytes.get(name_end + 1..kind_end)? != b"chromaticities" || size != 32 {
                return None;
            }
            let mut c = [0.0; 8];
            for (v, b) in c.iter_mut().zip(value.chunks_exact(4)) {
                *v = f32::from_le_bytes(b.try_into().ok()?);
            }
            return Some(c);
        }
        at = value_at + size;
    }
}

/// What a colour space name stands for, as OpenColorIO configs (the ACES 1.x configs, the ACES
/// studio configs, Nuke's default) and PhotoCraft name them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NamedSpace {
    /// Values in a colour space with this profile.
    Profile(&'static Profile),
    /// Data, not colour (`Raw`, `Utility - Raw`, `Non-Color`): kept as they are, never converted.
    Raw,
}

/// The colour space a name stands for: an OpenColorIO colour space name (`ACES - ACEScg`,
/// `ACEScg`, `ACES - ACES2065-1`, `Utility - Linear - sRGB`, `lin_rec709`, `sRGB - Texture`,
/// `Raw`…) or a built-in profile's id (`aces-cg`, `linear-srgb`, `srgb`…). Case, spaces and
/// punctuation don't matter. `None` for one it doesn't know, a role (`scene_linear`, whose colour
/// space the config says) or an encoding no profile describes (ACEScct, ACEScc, camera log
/// curves).
pub fn named_space(name: &str) -> Option<NamedSpace> {
    let n: String = name.to_ascii_lowercase().chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    let profile = match n.as_str() {
        "" => return None,
        "raw" | "utilityraw" | "noncolor" | "data" | "rawdata" => return Some(NamedSpace::Raw),
        "aces20651" | "acesaces20651" | "aces2065" | "ap0" | "linap0" | "linearap0" | "acesap0" | "acesinterchange" => aces_2065_1(),
        "acescg" | "acesacescg" | "ap1" | "linap1" | "linearap1" | "acesap1" | "acescgap1linearphotocraft" => Builtin::AcesCg.profile(),
        "linearsrgb" | "linsrgb" | "srgblinear" | "linrec709" | "linearrec709" | "rec709linear" | "linear709" | "utilitylinearsrgb"
        | "utilitylinearrec709" | "linear" | "linearrec709srgb" | "scenelinearrec709srgb" | "lin709" => Builtin::LinearSrgb.profile(),
        "linrec2020" | "linearrec2020" | "rec2020linear" | "utilitylinearrec2020" | "scenelinearrec2020" => linear_rec2020(),
        "linp3d65" | "linearp3d65" | "p3d65linear" | "utilitylinearp3d65" | "scenelinearp3d65" => linear_p3_d65(),
        "srgbtexture" | "utilitysrgbtexture" | "srgbencodedrec709srgb" | "srgbrec709" | "outputsrgb" | "srgbdisplay" | "srgbencoded" => Builtin::Srgb.profile(),
        _ => return Builtin::from_id(name).map(|b| NamedSpace::Profile(b.profile())),
    };
    Some(NamedSpace::Profile(profile))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What Nuke and other OpenEXR writers put in `chromaticities`, as stored (f32, rounded).
    const AP0_EXR: Chromaticities = [0.7347, 0.2653, 0.0, 1.0, 0.0001, -0.077, 0.3217, 0.3377];

    #[test]
    fn chromaticities_name_the_builtin_spaces() {
        let desc = |c: Chromaticities| chromaticities_profile(c).map(|p| p.description);
        assert_eq!(desc(AP0_EXR).as_deref(), Some(aces_2065_1().description.as_str()));
        assert_eq!(desc([0.713, 0.293, 0.165, 0.83, 0.128, 0.044, 0.32168, 0.33767]).as_deref(), Some(Builtin::AcesCg.description()));
        assert_eq!(desc([0.64, 0.33, 0.3, 0.6, 0.15, 0.06, 0.3127, 0.329]).as_deref(), Some(Builtin::LinearSrgb.description()));
        assert_eq!(desc([0.708, 0.292, 0.17, 0.797, 0.131, 0.046, 0.3127, 0.329]).as_deref(), Some(linear_rec2020().description.as_str()));
        assert_eq!(desc([0.68, 0.32, 0.265, 0.69, 0.15, 0.06, 0.3127, 0.329]).as_deref(), Some(linear_p3_d65().description.as_str()));
    }

    #[test]
    fn other_chromaticities_get_a_linear_profile_on_them() {
        // Adobe RGB primaries, D65: no built-in linear one.
        let p = chromaticities_profile([0.64, 0.33, 0.21, 0.71, 0.15, 0.06, 0.3127, 0.329]).unwrap();
        assert_eq!(p.trc, Some([Curve::Gamma(1.0), Curve::Gamma(1.0), Curve::Gamma(1.0)]));
        assert!(p.description.contains("chromaticities"), "{}", p.description);
        assert!(Profile::parse(&p.to_bytes()).is_ok(), "encodes as a valid ICC profile");
        assert!(!p.same_colors(Builtin::LinearSrgb.profile()));
    }

    #[test]
    fn chromaticities_that_make_no_space_are_refused() {
        // A primary or white with no luminance, values that aren't finite, primaries in a line.
        assert!(chromaticities_profile([0.64, 0.33, 0.3, 0.6, 0.15, 0.06, 0.3127, 0.0]).is_none());
        assert!(chromaticities_profile([0.64, 0.0, 0.3, 0.6, 0.15, 0.06, 0.3127, 0.329]).is_none());
        assert!(chromaticities_profile([f32::NAN, 0.33, 0.3, 0.6, 0.15, 0.06, 0.3127, 0.329]).is_none());
        assert!(chromaticities_profile([f32::INFINITY; 8]).is_none());
        assert!(chromaticities_profile([0.2, 0.2, 0.3, 0.3, 0.4, 0.4, 0.3127, 0.329]).is_none());
        assert!(chromaticities_profile([0.0; 8]).is_none());
    }

    #[test]
    fn colour_space_names_of_ocio_configs_and_builtins() {
        let p = |n: &str| match named_space(n) {
            Some(NamedSpace::Profile(p)) => Some(p.description.clone()),
            Some(NamedSpace::Raw) => Some("raw".into()),
            None => None,
        };
        let ap0 = Some(aces_2065_1().description.clone());
        let ap1 = Some(Builtin::AcesCg.description().to_string());
        let lin = Some(Builtin::LinearSrgb.description().to_string());
        for n in ["ACES - ACES2065-1", "ACES2065-1", "aces_interchange", "lin_ap0", "aces-2065-1"] {
            assert_eq!(p(n), ap0, "{n}");
        }
        for n in ["ACES - ACEScg", "ACEScg", "lin_ap1", "aces-cg"] {
            assert_eq!(p(n), ap1, "{n}");
        }
        for n in ["Utility - Linear - sRGB", "lin_rec709", "Linear Rec.709 (sRGB)", "linear", "linear-srgb"] {
            assert_eq!(p(n), lin, "{n}");
        }
        assert_eq!(p("Utility - Linear - Rec.2020"), Some(linear_rec2020().description.clone()));
        assert_eq!(p("lin_p3d65"), Some(linear_p3_d65().description.clone()));
        for n in ["Utility - sRGB - Texture", "sRGB - Texture", "srgb_texture", "sRGB", "Output - sRGB"] {
            assert_eq!(p(n), Some(Builtin::Srgb.description().to_string()), "{n}");
        }
        for n in ["Raw", "Utility - Raw", "Non-Color"] {
            assert_eq!(p(n), Some("raw".into()), "{n}");
        }
        // Roles, log encodings and unknown names are not guessed.
        for n in ["scene_linear", "ACES - ACEScct", "ACEScc", "ARRI LogC4", "", "  "] {
            assert_eq!(p(n), None, "{n}");
        }
    }

    #[test]
    fn the_linear_profiles_are_their_own_spaces_and_round_trip_through_icc() {
        let lin = Builtin::LinearSrgb.profile();
        for p in [aces_2065_1(), linear_rec2020(), linear_p3_d65()] {
            assert!(!p.same_colors(lin), "{} is built, not the stand-in", p.description);
            let parsed = Profile::parse(&p.to_bytes()).unwrap();
            assert!(parsed.same_colors(p), "{}", p.description);
        }
        // AP0 and AP1 are different spaces with the same white.
        assert!(!aces_2065_1().same_colors(Builtin::AcesCg.profile()));
    }

    #[test]
    fn a_header_without_chromaticities_or_cut_short_states_none() {
        // Magic, version 2, one attribute, then the empty name that ends the header.
        let mut header = vec![0x76, 0x2f, 0x31, 0x01, 2, 0, 0, 0];
        header.extend_from_slice(b"compression\0compression\0\x01\0\0\0\x03\0");
        assert_eq!(chromaticities(&header), None);
        let mut tagged = header[..8].to_vec();
        tagged.extend_from_slice(b"chromaticities\0chromaticities\0\x20\0\0\0");
        for v in AP0_EXR {
            tagged.extend_from_slice(&v.to_le_bytes());
        }
        tagged.extend_from_slice(&header[8..]);
        assert_eq!(chromaticities(&tagged), Some(AP0_EXR));
        // The attribute's size is at 38, its value at 42..74: cut before its end, nothing.
        for n in 0..74 {
            assert_eq!(chromaticities(&tagged[..n]), None, "cut at {n}");
        }
        // A negative size, another type, and bytes that aren't an OpenEXR.
        let mut bad = tagged.clone();
        bad[38..42].copy_from_slice(&(-1i32).to_le_bytes());
        assert_eq!(chromaticities(&bad), None);
        let mut kind = tagged.clone();
        kind[36] = b'z';
        assert_eq!(chromaticities(&kind), None);
        assert_eq!(chromaticities(b"not an exr"), None);
    }
}
