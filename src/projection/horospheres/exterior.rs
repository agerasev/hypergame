//! Finite patch containing every possible exterior-facing geodesic hexagon.
use std::{cell::RefCell, collections::HashMap};

use anyhow::Result;
use wgame::{
    glam::{Vec3, Vec4},
    shader::Attribute,
    shapes::{
        Mesh, Polygon, ShapesLibrary,
        shader::{ShaderConfig, Vertex},
    },
};

#[derive(Default)]
pub(in crate::projection) struct ExteriorMeshes(RefCell<HashMap<u32, Polygon>>);

impl ExteriorMeshes {
    pub(super) fn patch(&self, shapes: &ShapesLibrary, spacing: f32) -> Result<Option<Polygon>> {
        if let Some(mesh) = self.0.borrow().get(&spacing.to_bits()) {
            return Ok(Some(mesh.clone()));
        }
        let w = f64::from(spacing);
        let r = w / 3.0_f64.sqrt();
        // The eye lies within the rebased lattice parallelogram (at most
        // sqrt(3)/2 spacings from its origin). A front-facing facet center
        // lies inside a disk of radius sqrt(1+r²) about the eye's footprint.
        let extent = r.hypot(1.0) / w + 0.5 * 3.0_f64.sqrt();
        // Extremely fine lattices can have trillions of front-facing facets.
        // Keep the exact analytic exterior for patches too large to cache.
        if extent > 64.0 {
            return Ok(None);
        }
        let row_pitch = 0.5 * 3.0_f64.sqrt();
        let rows = (extent / row_pitch).ceil() as i32;
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        for j in -rows..=rows {
            let y = row_pitch * f64::from(j);
            let dx = (extent * extent - y * y).max(0.).sqrt();
            let half_j = 0.5 * f64::from(j);
            for i in (-dx - half_j).ceil() as i32..=(dx - half_j).floor() as i32 {
                let start = vertices.len() as u32;
                for (x, y) in [(0, -2), (1, -1), (1, 1), (0, 2), (-1, 1), (-1, -1)] {
                    // Integer corner coordinates give shared edges identical bits.
                    let p = Vec4::new(
                        (0.5 * w * f64::from(2 * i + j + x)) as f32,
                        (0.5 * r * f64::from(3 * j + y)) as f32,
                        i as f32,
                        j as f32,
                    );
                    let offset = Vec3::new(
                        (0.5 * w * f64::from(x)) as f32,
                        (0.5 * r * f64::from(y)) as f32,
                        1.,
                    );
                    vertices.push(Vertex::new(p, offset));
                }
                indices.extend([0, 1, 2, 0, 2, 3, 0, 3, 4, 0, 4, 5].map(|k| start + k));
            }
        }
        let mesh = shapes.mesh(Mesh::from_arrays(
            shapes.state(),
            &vertices,
            Some(&indices),
        )?);
        self.0.borrow_mut().insert(spacing.to_bits(), mesh.clone());
        Ok(Some(mesh))
    }
}

#[derive(Attribute)]
struct ExteriorVaryings {
    chart_point: Vec4,
    eye_ray: Vec3,
    normal: Vec4,
    facet: Vec4,
}

pub(in crate::projection) fn config(source: &str, display: &str) -> ShaderConfig {
    ShaderConfig::default()
        .module_source(format!("{source}\n{}",include_str!("../shell.wgsl")))
        .varying(ExteriorVaryings::bindings())
        .vertex_source("
            let eye = instance.chart_eye;
            let uv = vertex.position.xy-eye.xy;
            let p = vertex.local_coord.xy;
            let id = vertex.position.zw;
            let center = shell.grid.x*vec2(id.x+0.5*id.y,ROW_PITCH*id.y);
            let offset = eye.xy-center;
            let r = shell.grid.x/sqrt(3.0);
            let radius = sqrt(1.0+r*r);
            let side = dot(offset,offset)+(eye.z-radius)*(eye.z+radius);
            let f = side/(2.0*eye.z*radius);
            output.normal = -vec4(offset/radius,eye.z/radius-f,-f);
            let d2 = dot(uv,uv);
            let point = vec4(2.0*eye.z*uv, d2+(1.0-eye.z)*(1.0+eye.z), d2+1.0+eye.z*eye.z);
            output.chart_point = point;
            let q = instance.eye_to_chart;
            let ray = point.xyz + 2.0*cross(-q.xyz,cross(-q.xyz,point.xyz)+q.w*point.xyz);
            output.eye_ray = ray;
            let solid = shell.parts.x > 0.0 && !missing_face(id);
            output.facet = vec4(p,2.0*eye.z,select(0.0,1.0,solid));
            output.position = view_matrix*vec4(ray,point.w);
            if side >= 0.0 || (!solid && shell.parts.z == 0.0 && shell.opening.w == 0.0) {
                output.position = vec4(0.0,0.0,-1.0,1.0);
            }
        ")
        .fragment_color_source(format!("
            let p = input.facet.xy;
            let r = shell.grid.x/sqrt(3.0);
            let h = sqrt(1.0+(r*r-dot(p,p)));
            let edge = shell.parts.z > 0.0 && edge_margin(p) <= h*shell.parts.z;
            let k = input.chart_point.xyz/input.chart_point.w;
            let rho = h*input.facet.z/input.chart_point.w;
            var lit = shell.opening.rgb;
            if edge || input.facet.w >= 0.5 {{
                lit = surface_light(air.surface_enabled.xyz, shell.materials[select(0u,2u,edge)],shell.planes,k,rho,input.normal);
            }} else if shell.opening.w == 0.0 {{ discard; }}
            let end = rho/(1.0+length(k));
            let linear = exterior_radiance(lit, input.eye_ray, end);
            color = vec4<f32>({display},1.0);
        "))
}
