//! Distant views of the scattering layer above each Sun's noon point.
use wgame::half::f16;
use wgpu::util::DeviceExt;

// Mirrored across the vertical axis. Depth slices store cumulative radiance,
// so a foreground surface or a fog segment can clip the sprite.
pub(super) const WIDTH: usize = 48;
pub(super) const HEIGHT: usize = 32;
pub(crate) const SLICES: usize = 32;

pub(super) struct Atlas {
    pub view: wgpu::TextureView,
    pub sampler: wgpu::Sampler,
    pub scales: Vec<f32>,
}

impl Atlas {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        heights: &[f64],
        air_height: f64,
    ) -> Self {
        let mut scales = Vec::new();
        let mut data = Vec::new();
        for gap in heights {
            let (image, scale) = bake(*gap, air_height);
            data.extend(image);
            scales.push(scale);
        }
        let (width, height, depth) = if data.is_empty() {
            data.push(0);
            (1, 1, 1)
        } else {
            (WIDTH, HEIGHT, SLICES * heights.len())
        };
        let texture = device.create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("Depth slices of distant solar atmosphere sprites"),
                size: wgpu::Extent3d {
                    width: width as u32,
                    height: height as u32,
                    depth_or_array_layers: depth as u32,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D3,
                format: wgpu::TextureFormat::R16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            bytemuck::cast_slice(&data),
        );
        Self {
            view: texture.create_view(&Default::default()),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            scales,
        }
    }
}

fn bake(gap: f64, air_height: f64) -> (Vec<u16>, f32) {
    let mut pixels = vec![0.; WIDTH * HEIGHT * SLICES];
    let mut peak = 0.0_f64;
    let (sh, ch) = (gap.sinh(), gap.cosh());
    // Put the ideal observer at infinity in upper half-space. Each limiting
    // ray is a vertical line (u,v,h), Earth is v=0, and noon is (0,0,1).
    // Compress the wings of the glow and leave a black texel at its outer rim.
    for y in 0..HEIGHT - 1 {
        let v = y as f64 / (HEIGHT - y) as f64 * air_height.sinh();
        let exit_h = v / air_height.sinh();
        for x in 0..WIDTH - 1 {
            let u = x as f64 / (WIDTH - x) as f64;
            let b = v * ch - 0.5 * sh * (1. + u * u + v * v);
            let mut column = 0.;
            for slice in (0..SLICES - 1).rev() {
                // t=h/(1+h), ds=|dt|/(t*(1-t)). Integrate the finite
                // solar disk's Rayleigh angular moment along this column.
                let dt = 1. / ((SLICES - 1) * 8) as f64;
                for j in 0..8 {
                    let t = slice as f64 / (SLICES - 1) as f64 + (j as f64 + 0.5) * dt;
                    let h = t / (1. - t);
                    if h < exit_h {
                        continue;
                    }
                    let a = 0.5 * sh * h;
                    let q = b / h - a;
                    let cosh_d = q.hypot(1.);
                    let cos_cap = q.abs() / cosh_d;
                    let mu = (b / h + a) / cosh_d;
                    let phase = (0.5 / (1. + cos_cap) + cos_cap * (3. * mu * mu - 1.) / 16.)
                        / cosh_d.powi(2);
                    column += dt * phase / (t * (1. - t));
                }
                pixels[(slice * HEIGHT + y) * WIDTH + x] = column;
            }
            peak = peak.max(column);
        }
    }
    let image = pixels
        .iter()
        .map(|p| f16::from_f64(if peak > 0. { p / peak } else { 0. }).to_bits())
        .collect();
    (image, peak as f32)
}
