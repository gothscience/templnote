//! Data-driven theme presets.
//!
//! A preset is pure data: a palette (`Theme` fields) plus a
//! native background (solid or gradient stops). Built-ins ship
//! as embedded JSON (`themes.json`); user presets add/replace
//! entries by dropping a JSON file with the same shape into
//! `<config>/templnote/themes/<name>.json` (a file whose `id`
//! matches a built-in replaces it; new ids are appended to the
//! cycle). Invalid files are skipped with a log line.
//!
//! `default-dark` + `default-light` are the default presets:
//! solid surfaces that follow the resolved Light/Dark appearance
//! mode. Sepia (`sepia` + `sepia-light`) and the gradient families
//! are optional presets in the cycle.

use super::Theme;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::OnceLock;

/// Procedural pattern style for gradient backgrounds.
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum GradientPattern {
    #[default]
    Mesh,
    /// Layered horizontal/warped watercolor strata (Sepia).
    Strata,
    /// Sweeping curved optical ridge splitting cool/warm fields (Dusk).
    Ridge,
    /// Flowing diagonal northern-lights curtains (Aurora).
    Aurora,
    /// Swirling fluid currents and caustic bands (Ocean).
    Waves,
    /// Molten radial bloom and diagonal light-leak sweep (Ember).
    Bloom,
}

impl GradientPattern {
    pub fn as_id(self) -> f32 {
        match self {
            Self::Mesh => 0.0,
            Self::Strata => 1.0,
            Self::Ridge => 2.0,
            Self::Aurora => 3.0,
            Self::Waves => 4.0,
            Self::Bloom => 5.0,
        }
    }
}

/// Native background of a preset.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum BgDef {
    Solid,
    Gradient {
        stops: Vec<[f32; 3]>,
        #[serde(default)]
        band_color: [f32; 3],
        #[serde(default)]
        band_strength: f32,
        #[serde(default)]
        pattern: GradientPattern,
    },
}

impl BgDef {
    /// Expands 1..=6 gradient stops into a full 6-stop mesh palette,
    /// preserving backward compatibility with 3-stop user themes.
    pub fn expand_stops(stops: &[[f32; 3]]) -> [[f32; 3]; 6] {
        if stops.len() >= 6 {
            return [stops[0], stops[1], stops[2], stops[3], stops[4], stops[5]];
        }
        let s = |i: usize| stops.get(i).copied().unwrap_or([0.05, 0.05, 0.08]);
        let mix = |a: [f32; 3], b: [f32; 3], t: f32| {
            [
                a[0] + (b[0] - a[0]) * t,
                a[1] + (b[1] - a[1]) * t,
                a[2] + (b[2] - a[2]) * t,
            ]
        };
        let a = s(0);
        let b = stops.get(1).copied().unwrap_or(a);
        let c = stops.get(2).copied().unwrap_or(b);
        [a, b, c, mix(a, c, 0.55), mix(b, c, 0.45), mix(a, b, 0.65)]
    }
}

/// One theme preset: palette + native background.
#[derive(Debug, Clone, Deserialize)]
pub struct ThemeDef {
    pub id: String,
    pub name: String,
    pub palette: Theme,
    #[serde(default = "default_solid")]
    pub background: BgDef,
}

fn default_solid() -> BgDef {
    BgDef::Solid
}

#[derive(Deserialize)]
struct BuiltinFile {
    presets: Vec<ThemeDef>,
}

const BUILTIN_JSON: &str = include_str!("themes.json");

/// Clamps every float in a (user-supplied) palette/background
/// to a sane finite range so a crafted theme file cannot inject
/// NaN/∞/wild values into the renderer.
fn sanitize_def(def: &mut ThemeDef) {
    fn clamp01(v: &mut [f32]) {
        for x in v.iter_mut() {
            *x = if x.is_finite() {
                x.clamp(0.0, 1.0)
            } else {
                0.0
            };
        }
    }
    let p = &mut def.palette;
    clamp01(&mut p.panel);
    clamp01(&mut p.panel_dark);
    clamp01(&mut p.raised);
    clamp01(&mut p.border);
    clamp01(&mut p.selection);
    clamp01(&mut p.hover);
    clamp01(&mut p.sel_soft);
    clamp01(&mut p.sel_soft_dim);
    clamp01(&mut p.accent);
    if let BgDef::Gradient {
        stops,
        band_color,
        band_strength,
        ..
    } = &mut def.background
    {
        for s in stops.iter_mut() {
            clamp01(s);
        }
        clamp01(band_color);
        *band_strength = if band_strength.is_finite() {
            band_strength.clamp(0.0, 2.0)
        } else {
            0.0
        };
    }
}

fn load_user_themes() -> Vec<ThemeDef> {
    let Some(dir) = crate::settings::settings_path()
        .parent()
        .map(|p| p.join("themes"))
    else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut files: Vec<std::path::PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    let mut out = Vec::new();
    for path in files {
        // Bounded read: a theme file is a few KB by construction;
        // cap it so a stray huge file cannot allocate unboundedly.
        const MAX_THEME_BYTES: u64 = 1024 * 1024;
        let parsed = std::fs::File::open(&path).ok().and_then(|mut f| {
            use std::io::Read;
            let mut buf = Vec::new();
            f.by_ref()
                .take(MAX_THEME_BYTES + 1)
                .read_to_end(&mut buf)
                .ok()?;
            if buf.len() as u64 > MAX_THEME_BYTES {
                return None;
            }
            serde_json::from_slice::<ThemeDef>(&buf).ok()
        });
        match parsed {
            Some(mut def) if !def.id.is_empty() && !def.name.is_empty() => {
                sanitize_def(&mut def);
                out.push(def);
            }
            _ => eprintln!("themes: skipping invalid theme file {}", path.display()),
        }
    }
    out
}

/// The full ordered preset registry: embedded built-ins merged
/// with user themes (same-id user files replace built-ins in
/// place; new ids append in filename order).
pub fn registry() -> &'static [ThemeDef] {
    static REGISTRY: OnceLock<Vec<ThemeDef>> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut defs: Vec<ThemeDef> =
            match serde_json::from_str::<BuiltinFile>(BUILTIN_JSON) {
                Ok(parsed) => parsed.presets,
                Err(e) => {
                    eprintln!("themes: embedded themes.json failed to parse ({e}); falling back to built-in default dark");
                    vec![ThemeDef {
                        id: "default-dark".to_string(),
                        name: "Default Dark".to_string(),
                        palette: Theme::dark(),
                        background: BgDef::Solid,
                    }]
                }
            };
        let mut index: HashMap<String, usize> = defs
            .iter()
            .enumerate()
            .map(|(i, d)| (d.id.clone(), i))
            .collect();
        for def in load_user_themes() {
            match index.get(&def.id) {
                Some(&i) => defs[i] = def,
                None => {
                    index.insert(def.id.clone(), defs.len());
                    defs.push(def);
                }
            }
        }
        defs
    })
}

pub fn find_preset(id: &str) -> &'static ThemeDef {
    let reg = registry();
    reg.iter()
        .find(|d| d.id == id)
        .or_else(|| reg.iter().find(|d| d.id == "default-dark"))
        .unwrap_or(&reg[0])
}

pub fn preset_index(id: &str) -> usize {
    registry().iter().position(|d| d.id == id).unwrap_or(0)
}

/// Presets belonging to one appearance family, in registry
/// order — the Theme row cycles only these for the resolved
/// Light/Dark mode (dark gradients in dark mode, light in light).
pub fn presets_for_light(light: bool) -> Vec<&'static ThemeDef> {
    registry()
        .iter()
        .filter(|d| d.palette.light == light)
        .collect()
}

/// Same-family twin id for a mode switch: `dusk` ↔ `dusk-light`
/// (suffix convention), `default-dark` ↔ `default-light`.
/// Falls back to the Default preset of the target family when
/// the family has no twin (e.g. a user theme).
pub fn twin_id(id: &str, light: bool) -> String {
    let exists = |candidate: &str| registry().iter().any(|d| d.id == candidate);
    if light {
        if id.ends_with("-light") && exists(id) {
            id.to_string()
        } else if exists(&format!("{id}-light")) {
            format!("{id}-light")
        } else {
            "default-light".to_string()
        }
    } else if let Some(base) = id.strip_suffix("-light") {
        if exists(base) {
            base.to_string()
        } else {
            "default-dark".to_string()
        }
    } else if exists(id) {
        id.to_string()
    } else {
        "default-dark".to_string()
    }
}

/// Maps any persisted/legacy theme value to a registry preset id:
/// `"sepia-dawn"` → `"sepia"` (the one Sepia preset now ships
/// with the Dawn gradient), `"gradient:N"` → the named gradient,
/// unknown/absent → `"default-dark"` (the default; System mode's
/// watcher swaps in `"default-light"` on a light OS preference).
/// User theme ids pass through if they exist in the registry.
pub fn normalize_preset_id(raw: Option<&str>) -> String {
    let raw = raw.unwrap_or_default();
    let mapped = match raw {
        // Legacy names: the old solid Dark preset is succeeded
        // by Default Dark; Sepia Dawn folded into Sepia.
        "sepia-dawn" => "sepia",
        "dark" => "default-dark",
        "gradient:0" => "dusk",
        "gradient:1" => "aurora",
        "gradient:2" => "ocean",
        "gradient:3" => "ember",
        "gradient:4" => "sepia",
        other => other,
    };
    if registry().iter().any(|d| d.id == mapped) {
        mapped.to_string()
    } else {
        "default-dark".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_registry_shape() {
        let reg = registry();
        let ids: Vec<&str> = reg.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "default-dark",
                "default-light",
                "sepia",
                "sepia-light",
                "dusk",
                "dusk-light",
                "aurora",
                "aurora-light",
                "ocean",
                "ocean-light",
                "ember",
                "ember-light"
            ]
        );
        // Default pair: editor-palette presets on solid surfaces.
        let dd = find_preset("default-dark");
        assert!(!dd.palette.light && matches!(dd.background, BgDef::Solid));
        // Default Dark uses a uniform AMOLED-black canvas and panels.
        assert_eq!(dd.palette.editor_surface(), [0.0, 0.0, 0.0]);
        assert_eq!(dd.palette.panel_dark, [0.0, 0.0, 0.0]);
        assert_eq!(dd.palette.panel, [0.0, 0.0, 0.0]);
        assert_eq!(dd.palette.raised, [0.0, 0.0, 0.0]);
        let dl = find_preset("default-light");
        assert!(dl.palette.light && matches!(dl.background, BgDef::Solid));
        // Sepia family: the dark-sepia preset + its light twin,
        // both on gradient backgrounds; editor surface is the
        // softened black/white pair.
        let sepias: Vec<_> = reg.iter().filter(|d| d.palette.sepia).collect();
        assert_eq!(sepias.len(), 2);
        assert!(matches!(sepias[0].background, BgDef::Gradient { .. }));
        assert_eq!(sepias[0].id, "sepia");
        assert!(
            sepias[0].palette.text.0 > 200,
            "dark-sepia ink should be light"
        );
        assert!(sepias[1].palette.light);
        assert!(
            sepias[1].palette.text.0 < 120,
            "sepia-light ink should be dark"
        );
        for id in ["dusk", "aurora", "ocean", "ember"] {
            assert!(
                matches!(find_preset(id).background, BgDef::Gradient { .. }),
                "{id} should have a gradient background"
            );
            assert!(!find_preset(id).palette.sepia);
        }
        // Every light twin: light palette, white editor surface,
        // gradient background, dark ink fore chrome text.
        for id in [
            "sepia-light",
            "dusk-light",
            "aurora-light",
            "ocean-light",
            "ember-light",
        ] {
            let def = find_preset(id);
            assert!(def.palette.light, "{id}");
            assert!(def.palette.editor_surface()[0] > 0.9, "{id} surface");
            assert!(def.palette.text.0 < 120, "{id} ink");
            assert!(matches!(def.background, BgDef::Gradient { .. }), "{id} bg");
        }
        // Every dark preset: black editor surface, light ink.
        for def in reg.iter().filter(|d| !d.palette.light) {
            assert!(def.palette.editor_surface()[0] < 0.1, "{} surface", def.id);
            assert!(def.palette.text.0 > 200, "{} ink", def.id);
        }
        // All palettes distinct.
        for i in 0..reg.len() {
            for j in (i + 1)..reg.len() {
                assert_ne!(reg[i].palette, reg[j].palette, "{i} vs {j}");
            }
        }
        // Aurora is the only banded gradient.
        let banded: Vec<&str> = reg
            .iter()
            .filter(|d| match d.background {
                BgDef::Gradient { band_strength, .. } => band_strength > 0.0,
                BgDef::Solid => false,
            })
            .map(|d| d.id.as_str())
            .collect();
        assert_eq!(banded, ["aurora"]);
    }

    #[test]
    fn normalize_migrates_legacy_ids() {
        // Absent/unknown defaults to the Default Dark preset.
        assert_eq!(normalize_preset_id(None), "default-dark");
        assert_eq!(normalize_preset_id(Some("")), "default-dark");
        assert_eq!(normalize_preset_id(Some("bogus")), "default-dark");
        // Explicit presets (including legacy sepia choices) survive.
        assert_eq!(normalize_preset_id(Some("sepia")), "sepia");
        assert_eq!(normalize_preset_id(Some("sepia-dawn")), "sepia");
        assert_eq!(normalize_preset_id(Some("dark")), "default-dark");
        assert_eq!(normalize_preset_id(Some("default-dark")), "default-dark");
        assert_eq!(normalize_preset_id(Some("default-light")), "default-light");
        assert_eq!(normalize_preset_id(Some("gradient:0")), "dusk");
        assert_eq!(normalize_preset_id(Some("gradient:1")), "aurora");
        assert_eq!(normalize_preset_id(Some("gradient:2")), "ocean");
        assert_eq!(normalize_preset_id(Some("gradient:3")), "ember");
        assert_eq!(normalize_preset_id(Some("gradient:4")), "sepia");
        assert_eq!(normalize_preset_id(Some("dusk")), "dusk");
        // Unknown ids fall back to the default preset, not Sepia.
        assert_eq!(find_preset("bogus").id, "default-dark");
    }

    #[test]
    fn twin_and_family_filtering() {
        // Same-family twins both directions.
        assert_eq!(twin_id("dusk", true), "dusk-light");
        assert_eq!(twin_id("dusk-light", false), "dusk");
        assert_eq!(twin_id("sepia", true), "sepia-light");
        assert_eq!(twin_id("default-dark", true), "default-light");
        assert_eq!(twin_id("default-light", false), "default-dark");
        // Already in the target family: unchanged.
        assert_eq!(twin_id("dusk", false), "dusk");
        assert_eq!(twin_id("dusk-light", true), "dusk-light");
        // No twin in the registry: Default of the target family.
        assert_eq!(twin_id("bogus", true), "default-light");
        assert_eq!(twin_id("bogus-light", false), "default-dark");
        // Mode-filtered lists: every entry matches the family,
        // defaults included, registry order preserved.
        for light in [true, false] {
            let list = presets_for_light(light);
            assert!(list.iter().all(|d| d.palette.light == light));
            assert!(list.iter().any(|d| d.id
                == if light {
                    "default-light"
                } else {
                    "default-dark"
                }));
            // Dark list carries only dark gradients (all dark
            // built-ins are gradient presets; defaults solid).
            if !light {
                assert!(
                    list.iter()
                        .filter(|d| d.id.starts_with("gradient") || !d.id.contains("default"))
                        .all(|d| matches!(d.background, BgDef::Gradient { .. }))
                );
            }
        }
    }
}
