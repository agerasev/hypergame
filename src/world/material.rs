use anyhow::{Context, Result};
use serde::Deserialize;

use crate::config::validate_rgb;

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Material {
    pub ambient: [f32; 3],
    pub reflection: [f32; 3],
    pub transmission: [f32; 3],
    pub emission: [f32; 3],
}

impl Material {
    pub(crate) fn emissive(emission: [f32; 3]) -> Self {
        Self {
            emission,
            ..Self::default()
        }
    }

    pub(crate) fn validate(&self) -> Result<()> {
        validate_rgb(self.ambient).context("ambient")?;
        validate_rgb(self.reflection).context("reflection")?;
        validate_rgb(self.transmission).context("transmission")?;
        validate_rgb(self.emission).context("emission")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terms_use_independent_linear_colors_and_default_to_black() -> Result<()> {
        let material: Material = toml::from_str("ambient = [0.25,0,0.5]\nreflection = [1,2,3]")?;
        material.validate()?;
        assert_eq!(material.ambient, [0.25, 0.0, 0.5]);
        assert_eq!(material.reflection, [1.0, 2.0, 3.0]);
        assert_eq!(material.emission, [0.0; 3]);
        assert_eq!(material.transmission, [0.0; 3]);
        Ok(())
    }

    #[test]
    fn invalid_runtime_coefficients_identify_the_term() {
        let rgb = Material {
            transmission: [0.0, f32::NAN, 0.0],
            ..Material::default()
        };
        assert_eq!(rgb.validate().unwrap_err().to_string(), "transmission");
    }
}
