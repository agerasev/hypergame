//! Rasterized exteriors and two-sided analytic rendering of nearby horospheres.
mod exterior;
use anyhow::{Result, ensure};
pub(super) use exterior::{ExteriorMeshes, config as exterior_config};
use wgame::{
    gfx::{BakedScene, Scene},
    glam::{DMat3, DQuat, DVec3, Vec3, Vec4},
    shader::Attribute,
    shapes::{
        material::MaterialBinding,
        prelude::{Shape, ShapeFill},
        shader::ShaderConfig,
    },
};

use super::{
    Pose, Shader,
    surfaces::{PlaneRecord, material_words},
};
use crate::world::{InfinitePlane, MAX_SUNS, horosphere::PreparedHorosphere};

#[derive(Clone, Attribute)]
pub(super) struct HorosphereInstance {
    eye_to_chart: Vec4,
    chart_eye: Vec3,
}

#[derive(Attribute)]
struct HorosphereVaryings {
    eye_ray: Vec4,
    chart_ray: Vec3,
    chart_eye: Vec3,
}

// WGSL uniform arrays and vec3 fields have 16-byte alignment.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct ShellUniform {
    planes: PlaneRecord,
    materials: [[[f32; 4]; 4]; 4],
    grid: [f32; 4],    // center spacing, opening period, column and row phase
    parts: [f32; 4],   // face presence and edge band thresholds, each exterior then interior
    opening: [f32; 4], // distant opening radiance, enabled in w
}

pub(super) fn config(shared_source: &str, display: &str, exterior_only: bool) -> ShaderConfig {
    let radiance = if exterior_only {
        "exterior_radiance"
    } else {
        "medium_radiance"
    };
    ShaderConfig::default()
        .module_source(format!("{shared_source}\n{}", concat!(include_str!("shell.wgsl"), "\n", include_str!("horosphere.wgsl"))))
        .varying(HorosphereVaryings::bindings())
        .writes_fragment_depth(true)
        .vertex_source("
            let ndc = vertex.position.xy;
            output.position = vec4<f32>(ndc, 0.5, 1.0);
            let ray = vec3<f32>(ndc.x/view_matrix[0][0], ndc.y/view_matrix[1][1], -1.0);
            output.eye_ray = vec4<f32>(ray, view_matrix[3][2]);
            let q = instance.eye_to_chart;
            output.chart_ray = ray + 2.0*cross(q.xyz, cross(q.xyz,ray) + q.w*ray);
            output.chart_eye = instance.chart_eye;
        ")
        .fragment_color_source(format!("
            let eye_ray = normalize(input.eye_ray.xyz);
            let near = input.eye_ray.w / eye_ray.z;
            let hit = trace_horosphere(input.chart_eye, normalize(input.chart_ray), near, {exterior_only});
            if hit.travel <= 0.0 {{ discard; }}
            fragment_depth = 1.0 - near / hit.travel;
            var lit = shell.opening.rgb;
            if !{exterior_only} || hit.part != DISTANT_OPENING {{
                lit = surface_light(air.surface_weights.xyz, shell.materials[hit.part], shell.planes, hit.klein, hit.rho, hit.normal);
            }}
            let linear = {radiance}(lit, eye_ray, hit.rho / (1.0 + hit.travel));
            color = vec4<f32>({display}, 1.0);
        "))
}

impl Shader {
    pub(super) fn horospheres(
        &self,
        horospheres: &[PreparedHorosphere],
        view: Pose,
        air: &MaterialBinding,
    ) -> Result<BakedScene> {
        let mut scene = Scene::default();
        for prepared in horospheres {
            let horosphere = prepared.shape();
            let materials = [
                horosphere.faces.and_then(|f| f.exterior),
                horosphere.faces.and_then(|f| f.interior),
                horosphere.edges.and_then(|e| e.exterior),
                horosphere.edges.and_then(|e| e.interior),
            ];
            if materials.iter().all(Option::is_none) {
                continue;
            }
            let opening_period = horosphere.faces.map_or(0, |f| f.opening_period);
            let relative = view.chain(&horosphere.pose)?;
            let [w, x, y, z] = relative.inverse()?.apply_vector([1.0, 0.0, 0.0, 0.0]);
            // h=1/(W-Z); rationalize the subtraction on the +Z side.
            let h = if z > 0.0 {
                (w + z) / (1.0 + x * x + y * y)
            } else {
                1.0 / (w - z)
            };
            // Above the highest facet the eye can see only interior surfaces.
            let has_interior = materials[1].is_some() || materials[3].is_some();
            let draw_interior = has_interior && horosphere.interior_visible(h);
            let fill_openings =
                has_interior && horosphere.interior_distance.is_some() && !draw_interior;
            let draw_exterior = (materials[0].is_some() || materials[2].is_some() || fill_openings)
                && h < horosphere.facet_radius();
            if !draw_exterior && !draw_interior {
                continue;
            }
            let u = x * h;
            let v = y * h;
            let spatial = |a: [f64; 4]| DVec3::new(a[1], a[2], a[3]);
            let up = spatial(relative.apply_vector([1.0, 0.0, 0.0, 1.0])).normalize();
            let right = spatial(relative.apply_vector([u, 1.0, 0.0, u]));
            let forward = up.cross(right).normalize();
            let right = forward.cross(up);
            let chart_to_eye = DMat3::from_cols(right, forward, up);
            let eye_to_chart = DQuat::from_mat3(&chart_to_eye).conjugate().as_quat();
            // Rebase by whole cells in f64. Only the integer phase of the
            // removed offset affects windows, even when their period is large.
            let period = f64::from(opening_period.max(1));
            let width = f64::from(horosphere.spacing);
            let row_spacing = 0.5 * 3.0_f64.sqrt() * width;
            let row = v / row_spacing;
            let column = u / width - 0.5 * row;
            let row_origin = row.round();
            let column_origin = column.round();
            let row = row - row_origin;
            let column = column - column_origin;
            let instance = HorosphereInstance {
                eye_to_chart: Vec4::from_array(eye_to_chart.to_array()),
                chart_eye: Vec3::new(
                    ((column + 0.5 * row) * width) as f32,
                    (row * row_spacing) as f32,
                    h as f32,
                ),
            };
            ensure!(
                instance.eye_to_chart.is_finite()
                    && instance.chart_eye.is_finite()
                    && instance.chart_eye.z > 0.0,
                "Horosphere chart exceeds shader range"
            );
            // Express each Sun normal in the same eye-centered basis as the ray.
            let mut record: PlaneRecord = [[0.0; 4]; MAX_SUNS];
            for (slot, sun) in record.iter_mut().zip(self.light.poses()) {
                let normal = view.chain(&sun)?.apply_vector(InfinitePlane::NORMAL);
                let n = spatial(normal);
                *slot = [n.dot(right), n.dot(forward), n.dot(up), normal[0]].map(|t| t as f32);
                ensure!(
                    slot.iter().all(|x| x.is_finite()),
                    "Horosphere light plane exceeds shader range"
                );
            }
            let edge_band = horosphere.edge_band();
            let uniform = ShellUniform {
                planes: record,
                opening: Vec3::from_array(prepared.interior_emission)
                    .extend(f32::from(fill_openings))
                    .to_array(),
                materials: materials.map(|m| material_words(m.unwrap_or_default())),
                grid: [
                    horosphere.spacing,
                    opening_period as f32,
                    column_origin.rem_euclid(period) as f32,
                    row_origin.rem_euclid(period) as f32,
                ],
                parts: [
                    f32::from(materials[0].is_some()),
                    f32::from(materials[1].is_some()),
                    if materials[2].is_some() {
                        edge_band as f32
                    } else {
                        0.0
                    },
                    if materials[3].is_some() {
                        edge_band as f32
                    } else {
                        0.0
                    },
                ],
            };
            let lights = self.light.bind_uniform(
                self.air.device(),
                &self.light.horosphere_layout,
                "Horosphere facets, edges and Sun planes",
                &uniform,
            );
            let (geometry, shader) = if draw_interior {
                (self.plane_quad.clone(), &self.two_sided)
            } else {
                match self
                    .exterior_meshes
                    .patch(self.plane_quad.library(), horosphere.spacing)?
                {
                    Some(mesh) => (mesh, &self.exterior),
                    None => (self.plane_quad.clone(), &self.dense_exterior),
                }
            };
            let material = shader.material(vec![lights, air.clone()], instance)?;
            scene.add(&geometry.fill_color(Vec3::ONE).with_material(&material));
        }
        Ok(scene.bake())
    }
}
