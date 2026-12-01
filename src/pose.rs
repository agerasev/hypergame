//! Checked hyperbolic poses for world placement and camera-relative projection.
use anyhow::{Context, Result, ensure};
use ccgeom::{EmbeddedIsometry, Space3};

type Isometry = EmbeddedIsometry<f64, -1>;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Pose(Isometry);

impl Pose {
    pub(crate) fn identity() -> Self {
        Self(Isometry::identity())
    }

    /// Place a frame at Fermi coordinates in curvature radii by walking along X
    /// and then along the transported Y axis. Local +Z stays upright.
    pub(crate) fn at_ground([x, y]: [f64; 2]) -> Result<Self> {
        Self::identity().move_local([x, y, 0.0], [0.0; 3], 1.0)
    }

    fn checked(map: Isometry) -> Result<Self> {
        let origin = map.apply_vector([1.0, 0.0, 0.0, 0.0].into());
        ensure!(
            origin.into_iter().all(f64::is_finite),
            "isometry point action exceeds numerical range"
        );
        Ok(Self(map))
    }

    pub(crate) fn from_isometry(map: Isometry) -> Result<Self> {
        Self::checked(Isometry::from_pair(map.pair()).context("invalid hyperbolic isometry")?)
    }

    /// Apply the inner pose first, then this pose.
    pub(crate) fn chain(&self, inner: &Self) -> Result<Self> {
        let pair = self.0.pair() * inner.0.pair();
        Self::checked(
            Isometry::from_pair(pair).context("isometry composition exceeds numerical range")?,
        )
    }

    pub(crate) fn inverse(self) -> Result<Self> {
        Self::checked(self.0.inv())
    }

    pub(crate) fn components(self) -> Result<[[f64; 4]; 2]> {
        let pair = self.0.pair();
        ensure!(pair.is_finite(), "non-finite isometry");
        Ok([pair.real().into_array(), pair.unreal().into_array()])
    }

    /// Translate along local X, Y, Z in physical units, then rotate in the same axis order.
    pub(crate) fn move_local(
        mut self,
        translation: [f64; 3],
        rotation: [f64; 3],
        radius: f64,
    ) -> Result<Self> {
        let space = Space3::<f64, -1>::new(radius).context("invalid curvature radius")?;
        for (axis, distance) in translation.into_iter().enumerate() {
            let mut direction = [0.0; 3];
            direction[axis] = 1.0;
            let step = space
                .translation(direction.into(), distance)
                .context("invalid local translation")?;
            self = self.chain(&Self(step))?;
        }
        for (axis, angle) in rotation.into_iter().enumerate() {
            let mut direction = [0.0; 3];
            direction[axis] = 1.0;
            let turn =
                Isometry::rotation(direction.into(), angle).context("invalid local rotation")?;
            self = self.chain(&Self(turn))?;
        }
        Ok(self)
    }

    pub(crate) fn apply_vector(self, vector: [f64; 4]) -> [f64; 4] {
        self.0.apply_vector(vector.into()).into()
    }

    /// Exact spatial half-turn about a ground tile axis.
    pub(crate) fn half_turn([x, y, z]: [f64; 3]) -> Result<Self> {
        let pair = vecmat::QuaternionPair::from_array([0.0, x, y, z, 0.0, 0.0, 0.0, 0.0]);
        Self::checked(Isometry::from_pair(pair).context("invalid half-turn axis")?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_motion_composes_in_physical_units_and_inverts() -> Result<()> {
        let pose = Pose::identity().move_local(
            [0.8, 0.0, 0.0],
            [0.0, 0.0, std::f64::consts::FRAC_PI_2],
            2.0,
        )?;
        let image = pose.0.apply_vector([0.0, 1.0, 0.0, 0.0].into());
        for (value, expected) in image.into_iter().zip([0.0, 0.0, 1.0, 0.0]) {
            assert!((value - expected).abs() < 1e-14);
        }
        let origin = [1.0, 0.0, 0.0, 0.0];
        let moved = pose.0.apply_vector(origin.into());
        assert!((moved[0] - 0.4_f64.cosh()).abs() < 1e-14);
        assert!((moved[1] - 0.4_f64.sinh()).abs() < 1e-14);
        for (value, expected) in pose
            .inverse()?
            .0
            .apply_vector(moved)
            .into_iter()
            .zip(origin)
        {
            assert!((value - expected).abs() < 1e-14);
        }
        Ok(())
    }

    #[test]
    fn rejects_invalid_motion_and_unrepresentable_composition() -> Result<()> {
        assert!(
            Pose::identity()
                .move_local([0.0; 3], [0.0; 3], 0.0)
                .is_err()
        );
        assert!(
            Pose::identity()
                .move_local([f64::NAN; 3], [0.0; 3], 1.0)
                .is_err()
        );
        let boost = Pose::identity().move_local([16.0, 0.0, 0.0], [0.0; 3], 1.0)?;
        let mut accumulated = boost;
        // Repeated squaring eventually exceeds the representable hyperbolic range.
        for _ in 0..10 {
            match accumulated.chain(&accumulated) {
                Ok(next) => accumulated = next,
                Err(_) => return Ok(()),
            }
        }
        panic!("unrepresentable composition succeeded");
    }
}
