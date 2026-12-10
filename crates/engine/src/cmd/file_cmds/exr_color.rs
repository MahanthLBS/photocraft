//! Which colour space an OpenEXR file's values are in, decided in this order:
//!
//! 1. the colour space a command names (its `colorspace` param: AYON's loaders pass the one
//!    the representation was published in);
//! 2. the pipeline's file rules, then its default ([`RULES_ENV`], [`DEFAULT_ENV`]: AYON's
//!    PhotoCraft integration sets them at launch from the project's OCIO settings, so a file
//!    opened by hand reads as its loaders read it);
//! 3. what the file's `chromaticities` attribute states (io tags the document so);
//! 4. Preferences › File Handling › Open color-less EXR as ACEScg, for a file stating none;
//! 5. linear sRGB, the OpenEXR convention.
//!
//! Names are OpenColorIO colour space names or PhotoCraft profile ids, as
//! [`photocraft_cms::builtin::named_space`] reads them.

use std::cell::RefCell;
use std::sync::{Arc, OnceLock};

use photocraft_cms::builtin::NamedSpace;
use photocraft_color::ColorMode;

use super::{Document, EngineError, Result, Session, Value};

/// Environment variable naming the colour space an OpenEXR without a matching rule is read in,
/// e.g. `ACES - ACEScg`.
pub const DEFAULT_ENV: &str = "PHOTOCRAFT_EXR_COLORSPACE";
/// Environment variable holding file rules as a JSON list of `{"pattern", "ext", "colorspace"}`
/// (AYON's imageio file rules): the first whose `pattern` (a regular expression) is found in the
/// file's path and whose `ext` is the file's extension (any when blank) gives its colour space.
pub const RULES_ENV: &str = "PHOTOCRAFT_COLORSPACE_RULES";
/// Most rules read from [`RULES_ENV`], and the longest pattern.
const MAX_RULES: usize = 256;
const MAX_PATTERN: usize = 1024;

/// The colour space values are read in.
#[derive(Clone, Debug, PartialEq)]
pub enum ExrSpace {
    /// Colour in the space of this ICC profile.
    Profile(Arc<Vec<u8>>),
    /// Data, not colour: kept as stored, untagged.
    Raw,
}

impl ExrSpace {
    /// The colour space `name` stands for, `None` when it is not one PhotoCraft knows.
    pub fn named(name: &str) -> Option<Self> {
        Some(match photocraft_cms::builtin::named_space(name)? {
            NamedSpace::Profile(p) => Self::Profile(p.to_bytes()),
            NamedSpace::Raw => Self::Raw,
        })
    }
}

/// The optional `colorspace` param of a command reading OpenEXR files: the colour space their
/// values are in. Absent, null, blank or `auto`: decided as the module says.
pub(crate) fn colorspace_param(cmd: &str, p: &Value) -> Result<Option<ExrSpace>> {
    let bad = |msg: String| EngineError::BadParams { cmd: cmd.into(), msg };
    match p.get("colorspace") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.trim().is_empty() || s.trim().eq_ignore_ascii_case("auto") => Ok(None),
        Some(Value::String(s)) => ExrSpace::named(s).map(Some).ok_or_else(|| {
            bad(format!(
                "unknown colorspace \"{s}\": name an OpenColorIO colour space (\"ACES - ACEScg\", \"ACES - ACES2065-1\", \"Utility - Linear - sRGB\", \"Utility - Raw\"…), a PhotoCraft profile (\"aces-cg\", \"aces-2065-1\", \"linear-srgb\", \"srgb\"…) or \"auto\""
            ))
        }),
        Some(v) => Err(bad(format!("`colorspace` must be a string, got {v}"))),
    }
}

struct Rule {
    pattern: regex::Regex,
    /// Lowercase, without a dot; empty for any.
    ext: String,
    space: ExrSpace,
}

/// The pipeline's file rules and default colour space (see [`RULES_ENV`], [`DEFAULT_ENV`]).
#[derive(Default)]
pub struct Pipeline {
    rules: Vec<Rule>,
    default: Option<ExrSpace>,
}

impl Pipeline {
    /// The rules and default from their texts (the environment variables' values), and what was
    /// left out of them: a rule or default naming no colour space PhotoCraft knows, a pattern
    /// that is no regular expression.
    pub fn parse(default: Option<&str>, rules: Option<&str>) -> (Self, Vec<String>) {
        let mut skipped = Vec::new();
        let default = default.map(str::trim).filter(|d| !d.is_empty()).and_then(|d| {
            let space = ExrSpace::named(d);
            if space.is_none() {
                skipped.push(format!("{DEFAULT_ENV}: unknown colour space \"{d}\""));
            }
            space
        });
        let mut out = Vec::new();
        if let Some(text) = rules.map(str::trim).filter(|r| !r.is_empty()) {
            match serde_json::from_str::<Vec<Value>>(text) {
                Ok(list) => {
                    for (i, r) in list.iter().take(MAX_RULES).enumerate() {
                        let field = |k: &str| r.get(k).and_then(Value::as_str).unwrap_or("").trim();
                        let (pattern, ext, name) = (field("pattern"), field("ext"), field("colorspace"));
                        let Some(space) = ExrSpace::named(name) else {
                            skipped.push(format!("{RULES_ENV} rule {}: unknown colour space \"{name}\"", i + 1));
                            continue;
                        };
                        if pattern.len() > MAX_PATTERN {
                            skipped.push(format!("{RULES_ENV} rule {}: pattern longer than {MAX_PATTERN} characters", i + 1));
                            continue;
                        }
                        match regex::RegexBuilder::new(pattern).size_limit(1 << 20).build() {
                            Ok(pattern) => out.push(Rule { pattern, ext: ext.trim_start_matches('.').to_ascii_lowercase(), space }),
                            Err(e) => skipped.push(format!("{RULES_ENV} rule {}: {e}", i + 1)),
                        }
                    }
                }
                Err(e) => skipped.push(format!("{RULES_ENV}: not a JSON list of rules: {e}")),
            }
        }
        (Self { rules: out, default }, skipped)
    }

    /// The pipeline the environment of this launch sets (read once).
    pub fn from_env() -> Arc<Pipeline> {
        static PIPELINE: OnceLock<Arc<Pipeline>> = OnceLock::new();
        PIPELINE
            .get_or_init(|| {
                let (default, rules) = (std::env::var(DEFAULT_ENV).ok(), std::env::var(RULES_ENV).ok());
                let (pipeline, skipped) = Self::parse(default.as_deref(), rules.as_deref());
                for s in skipped {
                    log::warn!("{s}");
                }
                Arc::new(pipeline)
            })
            .clone()
    }

    /// The colour space the pipeline reads the file `name` (a path, or a file name) in.
    pub fn space_for(&self, name: &str) -> Option<&ExrSpace> {
        let ext = std::path::Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        let path = name.replace('\\', "/");
        self.rules
            .iter()
            .find(|r| (r.ext.is_empty() || r.ext == ext) && r.pattern.is_match(&path))
            .map(|r| &r.space)
            .or(self.default.as_ref())
    }
}

thread_local! {
    /// The colour space [`reading_as`] names for the files read meanwhile on this thread.
    static NAMED: RefCell<Option<ExrSpace>> = const { RefCell::new(None) };
}

/// Runs `f` with OpenEXR files read on this thread in `space`, as if each command reading one
/// had named it: for a command that opens a file through the ordinary open path. `None` leaves
/// them as they are.
pub(crate) fn reading_as<T>(space: Option<ExrSpace>, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<ExrSpace>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let before = self.0.take();
            NAMED.with(|n| *n.borrow_mut() = before);
        }
    }
    let Some(space) = space else { return f() };
    let _restore = Restore(NAMED.with(|n| n.borrow_mut().replace(space)));
    f()
}

/// How OpenEXR files read now get their colour space.
#[derive(Clone)]
pub(crate) struct ExrColor {
    explicit: Option<ExrSpace>,
    pipeline: Arc<Pipeline>,
    aces_cg: bool,
}

impl ExrColor {
    /// The session's rules, with the colour space a command names (`explicit`, else one
    /// [`reading_as`] names).
    pub(crate) fn of(s: &Session, explicit: Option<ExrSpace>) -> Self {
        let explicit = explicit.or_else(|| NAMED.with(|n| n.borrow().clone()));
        Self { explicit, pipeline: Pipeline::from_env(), aces_cg: s.prefs().file_handling.exr_aces_cg }
    }

    /// Only the ACEScg preference: for tests of footage that never read an EXR's colour.
    #[cfg(test)]
    pub(crate) fn none() -> Self {
        Self { explicit: None, pipeline: Arc::new(Pipeline::default()), aces_cg: false }
    }

    #[cfg(test)]
    pub(crate) fn with(explicit: Option<ExrSpace>, pipeline: Pipeline, aces_cg: bool) -> Self {
        Self { explicit, pipeline: Arc::new(pipeline), aces_cg }
    }

    /// Tag `doc`, decoded from the OpenEXR file `name`, with the colour space its values are in.
    /// Other files and grayscale EXRs (linear luminance) are left as io tagged them.
    pub(crate) fn tag(&self, name: &str, doc: &mut Document) {
        if !name.to_ascii_lowercase().ends_with(".exr") || doc.mode != ColorMode::Rgb {
            return;
        }
        match self.explicit.as_ref().or_else(|| self.pipeline.space_for(name)) {
            Some(ExrSpace::Profile(p)) => doc.icc_profile = Some(p.clone()),
            Some(ExrSpace::Raw) => doc.icc_profile = None,
            None => {
                // Only a file that states no primaries: io tagged it linear sRGB.
                let linear = photocraft_cms::Builtin::LinearSrgb.profile().to_bytes();
                if self.aces_cg && doc.icc_profile.as_ref().map(|v| v.as_slice()) == Some(linear.as_slice()) {
                    doc.icc_profile = Some(photocraft_cms::Builtin::AcesCg.profile().to_bytes());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use photocraft_cms::Builtin;
    use serde_json::json;

    fn rgb() -> Document {
        let mut d = Document::new("x", photocraft_doc::Size::new(4, 4), ColorMode::Rgb, photocraft_color::SampleType::F32);
        d.icc_profile = Some(Builtin::LinearSrgb.profile().to_bytes());
        d
    }

    fn ap0() -> Arc<Vec<u8>> {
        photocraft_cms::builtin::aces_2065_1().to_bytes()
    }

    fn acescg() -> Arc<Vec<u8>> {
        Builtin::AcesCg.profile().to_bytes()
    }

    #[test]
    fn the_colorspace_param_reads_ocio_names_and_refuses_unknown_ones() {
        assert_eq!(colorspace_param("c", &json!({})).unwrap(), None);
        assert_eq!(colorspace_param("c", &json!({"colorspace": null})).unwrap(), None);
        assert_eq!(colorspace_param("c", &json!({"colorspace": "auto"})).unwrap(), None);
        assert_eq!(colorspace_param("c", &json!({"colorspace": " "})).unwrap(), None);
        assert_eq!(colorspace_param("c", &json!({"colorspace": "ACES - ACEScg"})).unwrap(), Some(ExrSpace::Profile(acescg())));
        assert_eq!(colorspace_param("c", &json!({"colorspace": "ACES - ACES2065-1"})).unwrap(), Some(ExrSpace::Profile(ap0())));
        assert_eq!(colorspace_param("c", &json!({"colorspace": "Utility - Raw"})).unwrap(), Some(ExrSpace::Raw));
        for bad in [json!({"colorspace": "scene_linear"}), json!({"colorspace": "ACEScct"}), json!({"colorspace": 3}), json!({"colorspace": ["ACEScg"]})] {
            assert!(matches!(colorspace_param("c", &bad), Err(EngineError::BadParams { .. })), "{bad}");
        }
    }

    #[test]
    fn rules_then_default_and_bad_entries_are_reported() {
        let rules = json!([
            {"name": "renders", "pattern": ".*(usdrender).*", "ext": "exr", "colorspace": "ACES - ACES2065-1"},
            {"pattern": "plates/", "ext": ".EXR", "colorspace": "Utility - Linear - sRGB"},
            {"pattern": "x", "ext": "exr", "colorspace": "ACES - ACEScct"},
            {"pattern": "(", "ext": "exr", "colorspace": "ACEScg"},
        ])
        .to_string();
        let (p, skipped) = Pipeline::parse(Some("ACES - ACEScg"), Some(&rules));
        assert_eq!(skipped.len(), 2, "{skipped:?}");
        assert_eq!(p.space_for("/p/sh010_usdrender_v001.1001.exr"), Some(&ExrSpace::Profile(ap0())));
        assert_eq!(p.space_for("C:\\show\\plates\\a.1001.exr"), Some(&ExrSpace::Profile(Builtin::LinearSrgb.profile().to_bytes())), "Windows paths match / patterns");
        assert_eq!(p.space_for("/p/prerender.1001.exr"), Some(&ExrSpace::Profile(acescg())), "the default");
        let (none, skipped) = Pipeline::parse(None, None);
        assert!(skipped.is_empty() && none.space_for("/a.exr").is_none());
        let (_, skipped) = Pipeline::parse(Some("scene_linear"), Some("{not json"));
        assert_eq!(skipped.len(), 2, "{skipped:?}");
    }

    #[test]
    fn a_named_space_beats_the_pipeline_which_beats_the_file() {
        let (pipeline, _) = Pipeline::parse(Some("ACES - ACEScg"), None);
        // The file stated AP0: the pipeline's default says ACEScg, the command says AP0 again.
        let mut d = rgb();
        d.icc_profile = Some(ap0());
        ExrColor::with(None, pipeline, false).tag("/p/a.1001.exr", &mut d);
        assert_eq!(d.icc_profile, Some(acescg()));
        let (pipeline, _) = Pipeline::parse(Some("ACES - ACEScg"), None);
        ExrColor::with(Some(ExrSpace::Profile(ap0())), pipeline, false).tag("/p/a.1001.exr", &mut d);
        assert_eq!(d.icc_profile, Some(ap0()));
        ExrColor::with(Some(ExrSpace::Raw), Pipeline::default(), false).tag("/p/a.exr", &mut d);
        assert_eq!(d.icc_profile, None, "raw data is untagged");
    }

    #[test]
    fn without_a_pipeline_the_file_and_then_the_preference_decide() {
        // The file's chromaticities (io's tag) stay, with or without the ACEScg preference.
        for aces_cg in [false, true] {
            let mut d = rgb();
            d.icc_profile = Some(ap0());
            ExrColor::with(None, Pipeline::default(), aces_cg).tag("a.exr", &mut d);
            assert_eq!(d.icc_profile, Some(ap0()));
        }
        // A file stating nothing: the preference.
        let mut d = rgb();
        ExrColor::with(None, Pipeline::default(), true).tag("a.EXR", &mut d);
        assert_eq!(d.icc_profile, Some(acescg()));
        let mut d = rgb();
        ExrColor::none().tag("a.exr", &mut d);
        assert_eq!(d.icc_profile, Some(Builtin::LinearSrgb.profile().to_bytes()));
    }

    #[test]
    fn reading_as_names_the_space_for_its_scope_only() {
        let s = Session::new();
        assert_eq!(ExrColor::of(&s, None).explicit, None);
        let inner = reading_as(Some(ExrSpace::Profile(ap0())), || {
            // A command's own colour space still wins.
            assert_eq!(ExrColor::of(&s, Some(ExrSpace::Raw)).explicit, Some(ExrSpace::Raw));
            reading_as(None, || ExrColor::of(&s, None).explicit)
        });
        assert_eq!(inner, Some(ExrSpace::Profile(ap0())));
        assert_eq!(ExrColor::of(&s, None).explicit, None, "restored after the scope");
        // Restored when the scope unwinds too.
        let _ = std::panic::catch_unwind(|| reading_as(Some(ExrSpace::Raw), || panic!("unwinds")));
        assert_eq!(ExrColor::of(&s, None).explicit, None);
    }

    #[test]
    fn other_files_and_gray_exrs_are_left_alone() {
        let (pipeline, _) = Pipeline::parse(Some("ACES - ACEScg"), None);
        let color = ExrColor::with(Some(ExrSpace::Profile(ap0())), pipeline, true);
        let mut png = rgb();
        color.tag("a.png", &mut png);
        assert_eq!(png.icc_profile, Some(Builtin::LinearSrgb.profile().to_bytes()));
        let mut gray = Document::new("g", photocraft_doc::Size::new(2, 2), ColorMode::Grayscale, photocraft_color::SampleType::F32);
        gray.icc_profile = Some(photocraft_cms::builtin::linear_gray().to_bytes());
        color.tag("a.exr", &mut gray);
        assert_eq!(gray.icc_profile, Some(photocraft_cms::builtin::linear_gray().to_bytes()));
    }
}
