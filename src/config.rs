//! Runtime scene and viewer settings loaded from the requested TOML file.
use std::path::Path;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Deserializer, de::DeserializeOwned};

use crate::world::{MAX_SUNS, Material};

pub(crate) mod observer;
pub(crate) mod physics;
pub(crate) mod stars;
pub(crate) mod vegetation;

use observer::{Observer, View};
use stars::StarField;
use vegetation::{Species, SunVegetation, Vegetation};

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    pub earth: Earth,
    pub suns: Vec<Sun>,
    pub horospheres: Vec<Horosphere>,
    pub ambient: AmbientLight,
    pub atmosphere: Air,
    pub stars: StarField,
    #[serde(deserialize_with = "observer::read_observer")]
    pub observer: Observer,
    #[serde(default)]
    pub physics: physics::Physics,
    pub view: View,
    pub vegetation: Vegetation,
}

pub(crate) fn validate_rgb(rgb: [f32; 3]) -> Result<()> {
    ensure!(
        rgb.iter().all(|&v| v.is_finite() && v >= 0.0),
        "RGB components must be finite and nonnegative"
    );
    Ok(())
}

// A derived struct can also deserialize a sequence by field order. Palette
// entries must be keyed by name so changing the order cannot recolor a part.
fn named_colors<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    toml::Table::deserialize(deserializer)?
        .try_into()
        .map_err(serde::de::Error::custom)
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Earth {
    pub material: Material,
    pub grid: GroundGrid,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GroundGrid {
    pub view_radius: f64,
    pub max_patch_sites: u32,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Sun {
    pub ground_offset: [f64; 2],
    pub night_radius: f64,
    pub glow_switch_distance: Option<f64>,
    #[serde(default = "Sun::default_glow_rect_half_size")]
    pub glow_rect_half_size: [f64; 2],
    pub distance: f64,
    pub disk_radiance: [f32; 3],
    pub surface_radiance: [f32; 3],
    pub scattering_radiance: [f32; 3],
    pub ambient: SunAmbient,
    pub vegetation: SunVegetation,
}

impl Sun {
    fn default_glow_rect_half_size() -> [f64; 2] {
        [4.0, 2.5]
    }

    fn validate(&self, air_height: f64) -> Result<()> {
        ensure!(
            self.night_radius.is_finite() && self.night_radius >= 0.0,
            "night_radius must be finite and nonnegative"
        );
        let origin_w =
            self.distance.cosh() * self.ground_offset[0].cosh() * self.ground_offset[1].cosh();
        ensure!(
            self.distance.cosh() > 1.0 && self.distance > 0.0 && (origin_w as f32).is_finite(),
            "distance must be positive and the ground_offset and distance must be representable"
        );
        if let Some(distance) = self.glow_switch_distance {
            ensure!(
                distance.is_finite() && distance > 0.0,
                "glow_switch_distance must be finite and positive"
            );
        }
        ensure!(
            self.glow_rect_half_size
                .iter()
                .all(|v| v.is_finite() && *v > 0.0),
            "glow_rect_half_size must contain two positive finite values"
        );
        validate_rgb(self.disk_radiance).context("disk_radiance")?;
        validate_rgb(self.surface_radiance).context("surface_radiance")?;
        validate_rgb(self.scattering_radiance).context("scattering_radiance")?;
        ensure!(
            self.scattering_radiance == [0.0; 3] || self.distance.cosh() > air_height.cosh(),
            "a scattering Sun must have distance above atmosphere.height"
        );
        self.ambient.validate().context("ambient")?;
        self.vegetation.validate().context("vegetation")
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Horosphere {
    pub ground_offset: [f64; 2],
    pub distance: f64,
    #[serde(default)]
    pub rotation: [f64; 3],
    pub edge_length: f64,
    /// Maximum approach distance for interior surfaces and fog, in curvature radii.
    pub interior_distance: Option<f64>,
    pub fog: Option<HorosphereFog>,
    pub faces: Option<Faces>,
    pub edges: Option<Edges>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HorosphereFog {
    /// Full extinction coefficient inside the shell, per curvature radius.
    pub density: f32,
    /// Clear distance measured along the view ray from the camera, in curvature radii.
    #[serde(default)]
    pub start_distance: f32,
    /// Distance over which extinction rises smoothly from zero to full density.
    #[serde(default)]
    pub transition_width: f32,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Faces {
    pub collidable: Option<bool>,
    #[serde(default)]
    pub opening_period: u32,
    pub exterior: Option<Material>,
    pub interior: Option<Material>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Edges {
    pub collidable: Option<bool>,
    pub collision_width: Option<f64>,
    pub width: f64,
    pub exterior: Option<Material>,
    pub interior: Option<Material>,
}

/// Diffuse fill on a white receiver, in linear RGB.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AmbientLight {
    pub night: [f32; 3],
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SunAmbient {
    pub color: [f32; 3],
    pub response_factor: f32,
    pub response_exponent: f32,
}

impl SunAmbient {
    fn validate(&self) -> Result<()> {
        validate_rgb(self.color).context("color")?;
        ensure!(
            self.response_factor.is_finite() && self.response_factor >= 0.0,
            "response_factor must be finite and nonnegative"
        );
        ensure!(
            self.response_exponent.is_finite() && self.response_exponent > 0.0,
            "response_exponent must be positive and finite"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Air {
    pub height: f64,
    pub background: [f32; 3],
}

impl Config {
    /// Each independent night or Sun population can round up once per tile.
    pub(crate) fn max_sites_per_tile(&self) -> u64 {
        let sites = |density: f64| (density * std::f64::consts::FRAC_PI_2).ceil() as u64;
        let mut plants = 0;
        for species in Species::ALL {
            if let Some(ecology) = species.ecology(&self.vegetation) {
                plants += sites(ecology.night_density);
            }
            for profile in self
                .suns
                .iter()
                .filter_map(|sun| species.profile(&sun.vegetation))
            {
                plants += sites(profile.peak_density);
            }
        }
        plants + self.stars.mean_per_tile().ceil() as u64
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn load(path: &Path) -> Result<Self> {
        let source = std::fs::read_to_string(path)
            .with_context(|| format!("reading configuration {}", path.display()))?;
        let mut config = Self::parse(&source)
            .with_context(|| format!("invalid configuration {}", path.display()))?;
        if let Some(dir) = &mut config.vegetation.model_dir {
            *dir = path.parent().unwrap_or(Path::new("")).join(&*dir);
        }
        Ok(config)
    }

    #[cfg(target_arch = "wasm32")]
    pub fn load(_path: &Path) -> Result<Self> {
        let mut config = Self::parse(include_str!("../config.toml"))?;
        // The demo's OBJ files are compiled into the browser binary.
        config.vegetation.model_dir = None;
        Ok(config)
    }

    fn parse(source: &str) -> Result<Self> {
        let config: Self = toml::from_str(source)?;
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
        self.earth.material.validate().context("earth.material")?;
        let air_height = self.atmosphere.height.sinh() as f32;
        ensure!(
            air_height > 0.0 && air_height.is_finite(),
            "atmosphere.height must be positive and representable"
        );
        validate_rgb(self.atmosphere.background).context("atmosphere.background")?;
        validate_rgb(self.ambient.night).context("ambient.night")?;
        ensure!(
            self.suns.len() <= MAX_SUNS,
            "suns supports up to {MAX_SUNS} entries"
        );
        for (i, sun) in self.suns.iter().enumerate() {
            sun.validate(self.atmosphere.height)
                .with_context(|| format!("suns[{i}]"))?;
            for species in Species::ALL {
                ensure!(
                    species.profile(&sun.vegetation).is_none()
                        || species.ecology(&self.vegetation).is_some(),
                    "suns[{i}].vegetation.{} requires [vegetation.{}]",
                    species.name(),
                    species.name()
                );
            }
        }
        for (i, horosphere) in self.horospheres.iter().enumerate() {
            horosphere
                .object()
                .with_context(|| format!("horospheres[{i}]"))?;
        }
        self.observer.validate().context("observer")?;
        self.physics.validate().context("physics")?;
        self.view.validate().context("view")?;
        self.vegetation.validate().context("vegetation")?;
        self.stars.validate().context("stars")?;
        Ok(())
    }
}

#[cfg(test)]
pub(crate) fn test_world_path() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/world.toml"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORLD: &str = include_str!("../tests/fixtures/world.toml");

    #[test]
    fn bundled_demo_loads() -> Result<()> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("config.toml");
        crate::load_config(&path)?;
        Ok(())
    }

    #[test]
    fn shared_world_settings_enforce_required_fields() -> Result<()> {
        Config::parse(WORLD)?;
        let table: toml::Table = toml::from_str(WORLD)?;
        fn check_fields(
            table: &toml::Table,
            whole: &toml::Table,
            path: &mut Vec<String>,
        ) -> Result<()> {
            for (key, value) in table {
                let mut incomplete = whole.clone();
                let mut parent = &mut incomplete;
                for component in path.iter() {
                    parent = parent[component].as_table_mut().unwrap();
                }
                parent.remove(key);
                let optional = path.last().is_some_and(|table| table == "material")
                    || (path.as_slice() == ["vegetation"] && key == "model_dir")
                    || (path.as_slice() == ["view"]
                        && matches!(key.as_str(), "show_minimap" | "minimap_scale"));
                path.push(key.clone());
                assert_eq!(
                    Config::parse(&toml::to_string(&incomplete)?).is_ok(),
                    optional,
                    "unexpected result when omitting {}",
                    path.join(".")
                );
                if let Some(children) = value.as_table() {
                    check_fields(children, whole, path)?;
                }
                path.pop();
            }
            Ok(())
        }
        check_fields(&table, &table, &mut Vec::new())
    }

    #[test]
    fn jump_velocity_is_direct_and_legacy_heights_keep_their_takeoff_speed() -> Result<()> {
        let velocity = |setting: &str, drag: f64| -> Result<f64> {
            let mut table: toml::Table = toml::from_str(WORLD)?;
            let observer = table["observer"].as_table_mut().unwrap();
            observer.remove("jump_velocity");
            observer.extend(toml::from_str::<toml::Table>(setting)?);
            observer.insert("gravity".into(), 0.1125.into());
            observer.insert("air_friction".into(), drag.into());
            Ok(Config::parse(&toml::to_string(&table)?)?
                .observer
                .jump_velocity)
        };
        assert_eq!(velocity("jump_velocity = 0.3", 0.1)?, 0.3);
        assert_eq!(velocity("jump_velocity = 0.3", 1.5)?, 0.3);
        assert!((velocity("jump_height = 0.1", 0.1)? - 0.156739435193).abs() < 1e-12);
        assert!((velocity("jump_height = 0.1", 0.0)? - 0.15).abs() < 1e-12);
        assert_eq!(velocity("jump_height = 0.0", 1.5)?, 0.0);
        let conflict = velocity("jump_height = 0.1\njump_velocity = 0.3", 0.1).unwrap_err();
        assert!(
            format!("{conflict:#}").contains("only one of jump_velocity and legacy jump_height")
        );
        for invalid in ["jump_velocity = nan", "jump_velocity = -0.5"] {
            let error = velocity(invalid, 0.1).unwrap_err();
            assert!(format!("{error:#}").contains("observer.jump_velocity"));
        }
        Ok(())
    }

    #[test]
    fn physics_tables_allow_partial_overrides_and_validate_each_field() -> Result<()> {
        let baseline = Config::parse(WORLD)?;
        let custom = Config::parse(&format!(
            "{WORLD}\n[physics]\nground_friction = 0.25\n[physics.ground]\nstiffness = 1225.0\n[physics.solver]\ncontact_margin_fraction = 0.05"
        ))?;
        assert_eq!(baseline.physics.ground_friction, 1.0);
        assert_eq!(custom.physics.ground_friction, 0.25);
        assert_eq!(baseline.physics.ground.stiffness, 6400.);
        assert_eq!(custom.physics.ground.stiffness, 1225.);
        assert_eq!(custom.physics.ground.damping_ratio, 1.);
        assert_eq!(custom.physics.obstacles.stiffness, 6400.);
        assert_eq!(custom.physics.solver.contact_margin_fraction, 0.05);
        let legacy = Config::parse(&format!(
            "{WORLD}\n[physics.obstacles]\nfrequency = 35.0\n[physics.solver]\nstep_fraction = 0.1\ngravity_step_fraction = 0.2\nmax_substeps = 128"
        ))?;
        assert_eq!(legacy.physics.obstacles.stiffness, 1225.);
        assert!(
            Config::parse(&format!(
                "{WORLD}\n[physics.ground]\nstiffness = 1225.0\nfrequency = 35.0"
            ))
            .is_err()
        );
        for (table, field, value) in [
            ("physics", "min_support_normal_z", "1.1"),
            ("physics", "speed_stiffening", "-1"),
            ("physics", "ground_friction", "-1"),
            ("physics", "ground_friction", "nan"),
            ("physics.ground", "stiffness", "0"),
            ("physics.obstacles", "frequency", "-1"),
            ("physics.obstacles", "damping_ratio", "nan"),
            ("physics.solver", "contact_margin_fraction", "-0.1"),
            ("physics.solver", "rest_speed_fraction", "inf"),
            ("physics", "walk_respnse", "1"),
            ("vegetation.pine.collider", "base_fraction", "1.1"),
            ("vegetation.pine.collider", "radius", "-1"),
        ] {
            let error =
                Config::parse(&format!("{WORLD}\n[{table}]\n{field} = {value}")).unwrap_err();
            assert!(format!("{error:#}").contains(field), "{error:#}");
        }
        let mut table: toml::Table = toml::from_str(WORLD)?;
        table["observer"]
            .as_table_mut()
            .unwrap()
            .insert("collider_radius_fraction".into(), 0.51.into());
        assert!(
            format!(
                "{:#}",
                Config::parse(&toml::to_string(&table)?).unwrap_err()
            )
            .contains("collider_radius_fraction")
        );
        Ok(())
    }

    #[test]
    fn minimap_settings_default_and_reject_invalid_scales() -> Result<()> {
        let mut table: toml::Table = toml::from_str(WORLD)?;
        let view = table["view"].as_table_mut().unwrap();
        view.remove("show_minimap");
        view.remove("minimap_scale");
        let defaults = Config::parse(&toml::to_string(&table)?)?.view;
        assert!(defaults.show_minimap);
        assert_eq!(defaults.minimap_scale, 1.0);
        for scale in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            table["view"]
                .as_table_mut()
                .unwrap()
                .insert("minimap_scale".into(), scale.into());
            let error = Config::parse(&toml::to_string(&table)?).unwrap_err();
            assert!(format!("{error:#}").contains("minimap_scale"));
        }
        Ok(())
    }

    #[test]
    fn horospheres_validate_the_opening_period() -> Result<()> {
        let mut world: toml::Value = toml::from_str(WORLD)?;
        world["horospheres"][0]["faces"]
            .as_table_mut()
            .unwrap()
            .insert("opening_period".into(), 1.into());
        let error = Config::parse(&toml::to_string(&world)?).unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("horospheres[0]") && message.contains("opening_period"));
        Ok(())
    }

    #[test]
    fn horosphere_fog_distances_default_to_zero_and_settings_are_nonnegative() -> Result<()> {
        let base = "ground_offset = [0, 0]\ndistance = 0\nedge_length = 0.4";
        let shell = |fog: &str| toml::from_str::<Horosphere>(&format!("{base}\n{fog}"))?.object();
        assert_eq!(shell("")?.fog.density, 0.0);
        let fog = shell("[fog]\ndensity = 0.4")?.fog;
        assert_eq!(
            [fog.density, fog.start_distance, fog.transition_width],
            [0.4, 0., 0.]
        );
        let fog = shell("[fog]\ndensity = 0.4\nstart_distance = 1\ntransition_width = 2")?.fog;
        assert_eq!([fog.start_distance, fog.transition_width], [1., 2.]);
        for field in ["density", "start_distance", "transition_width"] {
            for value in ["-1", "nan", "inf"] {
                let density = if field == "density" {
                    ""
                } else {
                    "density = 0.4\n"
                };
                let error = shell(&format!("[fog]\n{density}{field} = {value}")).unwrap_err();
                assert!(error.to_string().contains(&format!("fog.{field}")));
            }
        }
        Ok(())
    }

    #[test]
    fn palettes_require_named_colors() -> Result<()> {
        let world: toml::Value = toml::from_str(WORLD)?;
        for path in [
            &["vegetation", "pine", "foliage"][..],
            &["vegetation", "grass", "colors"],
            &["stars", "colors"],
        ] {
            let mut document = world.clone();
            let palette = path
                .iter()
                .fold(&mut document, |value, &key| &mut value[key]);
            let positional = palette.as_table().unwrap().values().cloned().collect();
            *palette = toml::Value::Array(positional);
            assert!(
                Config::parse(&toml::to_string(&document)?).is_err(),
                "{} accepted a positional palette",
                path.join(".")
            );
        }
        Ok(())
    }

    #[test]
    fn unknown_settings_and_incompatible_values_report_the_field() -> Result<()> {
        let mut table: toml::Table = toml::from_str(WORLD)?;
        table["suns"][0]
            .as_table_mut()
            .unwrap()
            .insert("distence".into(), 3.0.into());
        let error = Config::parse(&toml::to_string(&table)?).unwrap_err();
        assert!(error.to_string().contains("distence"));

        table["suns"][0].as_table_mut().unwrap().remove("distence");
        table["atmosphere"]["height"] = table["suns"][0]["distance"].clone();
        let error = Config::parse(&toml::to_string(&table)?).unwrap_err();
        assert!(format!("{error:#}").contains("atmosphere.height"));
        Ok(())
    }

    #[test]
    fn sun_list_allows_dark_worlds_and_checks_each_source_independently() -> Result<()> {
        let mut document: toml::Value = toml::from_str(WORLD)?;
        let source = document["suns"][0].clone();
        document["suns"] = toml::Value::Array(Vec::new());
        Config::parse(&toml::to_string(&document)?)?;
        document["suns"] = toml::Value::Array(vec![source; MAX_SUNS + 1]);
        let error = Config::parse(&toml::to_string(&document)?).unwrap_err();
        assert!(format!("{error:#}").contains("up to"));
        document["suns"].as_array_mut().unwrap().pop();
        for field in ["disk_radiance", "surface_radiance", "scattering_radiance"] {
            let mut invalid = document.clone();
            invalid["suns"][1][field][2] = (-1.0).into();
            let error = Config::parse(&toml::to_string(&invalid)?).unwrap_err();
            let message = format!("{error:#}");
            assert!(message.contains("suns[1]") && message.contains(field));
        }
        document["suns"][1]
            .as_table_mut()
            .unwrap()
            .remove("disk_radiance");
        let error = Config::parse(&toml::to_string(&document)?).unwrap_err();
        assert!(error.to_string().contains("disk_radiance"));
        Ok(())
    }

    #[test]
    fn solar_glow_rectangle_settings_are_optional_and_validate_each_dimension() -> Result<()> {
        let mut document: toml::Value = toml::from_str(WORLD)?;
        let sun = document["suns"][0].as_table_mut().unwrap();
        sun.remove("glow_switch_distance");
        sun.remove("glow_rect_half_size");
        let config = Config::parse(&toml::to_string(&document)?)?;
        assert_eq!(config.suns[0].glow_switch_distance, None);
        assert_eq!(config.suns[0].glow_rect_half_size, [4., 2.5]);

        let sun = document["suns"][0].as_table_mut().unwrap();
        sun.insert(
            "glow_rect_half_size".into(),
            toml::Value::try_from([3., 1.])?,
        );
        sun.insert("glow_switch_distance".into(), 8.5.into());
        let config = Config::parse(&toml::to_string(&document)?)?;
        assert_eq!(config.suns[0].glow_switch_distance, Some(8.5));
        assert_eq!(config.suns[0].glow_rect_half_size, [3., 1.]);
        for invalid in [0., -1., f64::INFINITY, f64::NAN] {
            for (key, value) in [
                ("glow_switch_distance", invalid.into()),
                ("glow_rect_half_size", toml::Value::try_from([1., invalid])?),
                ("glow_rect_half_size", toml::Value::try_from([invalid, 1.])?),
            ] {
                let mut bad = document.clone();
                bad["suns"][0][key] = value;
                let err = Config::parse(&toml::to_string(&bad)?).unwrap_err();
                assert!(format!("{err:#}").contains(key));
            }
        }
        Ok(())
    }

    #[test]
    fn suns_require_a_finite_nonnegative_night_radius() -> Result<()> {
        let mut document: toml::Value = toml::from_str(WORLD)?;
        for value in [0.0, -1.0, f64::INFINITY, f64::NAN] {
            document["suns"][0]["night_radius"] = value.into();
            let parsed = Config::parse(&toml::to_string(&document)?);
            if value == 0.0 {
                parsed?;
            } else {
                assert!(format!("{:#}", parsed.unwrap_err()).contains("night_radius"));
            }
        }
        document["suns"][0]
            .as_table_mut()
            .unwrap()
            .remove("night_radius");
        let error = Config::parse(&toml::to_string(&document)?).unwrap_err();
        assert!(error.to_string().contains("night_radius"));
        Ok(())
    }

    #[test]
    fn a_sun_lists_only_the_species_it_supports() -> Result<()> {
        let mut document: toml::Value = toml::from_str(WORLD)?;
        let biome = &mut document["suns"][0]["vegetation"];
        let mut pine = biome["pine"].clone();
        *biome = toml::Value::Table(toml::Table::new());
        let config = Config::parse(&toml::to_string(&document)?)?;
        assert!(config.suns[0].vegetation.pine.is_none());
        pine.as_table_mut().unwrap().remove("peak_size");
        document["suns"][0]["vegetation"]
            .as_table_mut()
            .unwrap()
            .insert("pine".into(), pine);
        let error = Config::parse(&toml::to_string(&document)?).unwrap_err();
        assert!(format!("{error:#}").contains("missing field `peak_size`"));
        Ok(())
    }
}
