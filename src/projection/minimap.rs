//! Heading-up Poincaré disk of the Earth plane.
use anyhow::Result;
use wgame::{
    Library,
    gfx::{BakedScene, Camera, DepthMode, Scene, Target},
    glam::{Vec2, Vec3},
    shader::Attribute,
    shapes::{material::MeshShader, prelude::ShapeFill, shader::ShaderConfig},
};

use super::{
    Shader, display_rgb,
    surfaces::{PlaneRecord, SurfaceLights, material_words, plane_record},
};
use crate::{
    pose::Pose,
    world::{Global, MAX_SUNS},
};

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Zeroable, bytemuck::Pod)]
struct GroundUniform {
    planes: PlaneRecord,
    material: [[f32; 4]; 4],
}

#[derive(Clone, Attribute)]
struct Marker {
    position: Vec2,
    kind: f32,
}

#[repr(u8)]
#[derive(Clone, Copy)]
enum Symbol {
    Sun,
    Horosphere,
    Observer,
}

struct Landmark {
    anchor: Pose,
    symbol: Symbol,
    color: Vec3,
}

pub(crate) struct Minimap {
    ground: MeshShader<()>,
    layout: wgpu::BindGroupLayout,
    markers: MeshShader<Marker>,
    earth: [[f32; 4]; 4],
    landmarks: Vec<Landmark>,
}

impl Minimap {
    pub(crate) fn new(library: &Library, global: &Global) -> Result<Self> {
        let state = library.state();
        let layout = SurfaceLights::layout_for(
            state.device(),
            "Mini-map ground lighting",
            wgpu::ShaderStages::FRAGMENT,
            size_of::<GroundUniform>() as u64,
        );
        let shapes = library.shapes().state();
        let display = display_rgb(state.format());
        let base = ShaderConfig::default().module_source(format!(
            "const MAX_SUNS: u32 = {MAX_SUNS}u;\n{}\n{}\n
             fn map_color(linear: vec3<f32>, alpha: f32) -> vec4<f32> {{
                 return vec4<f32>({display}, clamp(alpha, 0.0, 1.0));
             }}",
            concat!(
                include_str!("../lighting.wgsl"),
                "\n",
                include_str!("srgb.wgsl")
            ),
            include_str!("minimap.wgsl"),
        ));
        let ground = MeshShader::new(
            shapes,
            base.clone()
                .vertex_source(
                    "output.position = vertex.position; output.local_coord = vertex.position.xyz;",
                )
                .fragment_color_source("color = ground_color(input.local_coord.xy);"),
            std::slice::from_ref(&layout),
        )?;
        let markers = MeshShader::new(
            shapes,
            base.vertex_source(
                "
                let p = instance.position;
                let radius = select(ICON_RADIUS, SUN_ICON_RADIUS, instance.kind == 0.0);
                let center = p / max(1.0, length(p) / (1.0 - radius));
                output.position = vec4<f32>(center + radius * vertex.position.xy, 0.0, 1.0);
                output.local_coord = vec3<f32>(vertex.position.xy, instance.kind);
            ",
            )
            .fragment_color_source("color = marker_color(input.local_coord, color.rgb);"),
            &[],
        )?;

        let suns = global.suns.iter().map(|sun| {
            let rgb = Vec3::from_array(sun.disk_radiance);
            let peak = rgb.max_element();
            Landmark {
                anchor: sun.light.pose,
                symbol: Symbol::Sun,
                color: if peak > 0.0 { rgb / peak } else { Vec3::ZERO },
            }
        });
        let shells = global.horospheres.iter().map(|shell| Landmark {
            anchor: shell.pose(),
            symbol: Symbol::Horosphere,
            color: Vec3::ONE,
        });
        let landmarks = shells.chain(suns).collect();
        Ok(Self {
            ground,
            layout,
            markers,
            earth: material_words(global.earth.material),
            landmarks,
        })
    }

    pub(crate) fn prepare(&self, ground_pose: Pose, shader: &Shader) -> Result<BakedScene> {
        let view = ground_pose.inverse()?;
        let uniform = GroundUniform {
            planes: plane_record(view, shader.light.poses())?,
            material: self.earth,
        };
        let binding = shader.light.bind_uniform(
            shader.air.device(),
            &self.layout,
            "Mini-map Earth",
            &uniform,
        );
        let ground = self.ground.material(vec![binding], ())?;
        let mut scene = Scene::default();
        scene.add(
            &shader
                .plane_quad
                .fill_color(Vec3::ONE)
                .with_material(&ground)
                .depth(DepthMode::Overlay),
        );
        let mut mark = |position, symbol: Symbol, color| -> Result<()> {
            let material = self.markers.material(
                vec![],
                Marker {
                    position,
                    kind: symbol as u8 as f32,
                },
            )?;
            scene.add(
                &shader
                    .plane_quad
                    .fill_color(color)
                    .with_material(&material)
                    .depth(DepthMode::Overlay),
            );
            Ok(())
        };
        for landmark in &self.landmarks {
            let [w, x, y, z] = view
                .chain(&landmark.anchor)?
                .apply_vector([1.0, 0.0, 0.0, 0.0]);
            // Project the landmark onto Earth before mapping its foot to the disk.
            let denominator = z.hypot(1.0) + w;
            let position = Vec2::new((x / denominator) as f32, (y / denominator) as f32);
            mark(position, landmark.symbol, landmark.color)?;
        }
        mark(Vec2::ZERO, Symbol::Observer, Vec3::ONE)?;
        Ok(scene.bake())
    }
}

pub(crate) fn draw(
    target: &mut impl Target,
    camera: &Camera,
    scene: &BakedScene,
    scale: f64,
) -> Result<()> {
    let (width, height) = target.size();
    let side = width.min(height);
    let base = (side / 4).clamp(96, 320).min((side / 2).max(1));
    let diameter = (f64::from(base) * scale)
        .round()
        .clamp(1.0, f64::from(side)) as u32;
    let margin = (diameter / 16).min(side - diameter);
    let mut viewport =
        target.viewport((width - diameter - margin, margin), (diameter, diameter))?;
    viewport.render(camera, scene);
    Ok(())
}
