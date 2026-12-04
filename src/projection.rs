//! First-person projection for unit-curvature hyperbolic triangle meshes.
use std::rc::Rc;

use anyhow::{Context, Result, ensure};
use ccgeom::Space3;
use wgame::{
    Library,
    gfx::{BakedScene, Camera, DepthMode, Graphics, Scene, Target},
    glam::{Mat4, Vec3, Vec4, camera::rh::proj::directx},
    shader::Attribute,
    shapes::{
        Mesh, Polygon,
        material::{MaterialBinding, MeshShader},
        prelude::ShapeFill,
        shader::{ShaderConfig, Vertex},
    },
};

use crate::pose::Pose;
use crate::{
    atmosphere::{AirBindings, Atmosphere, GlowPatch},
    config::AmbientLight,
    fog::FogUpload,
    world::{
        Global, GroundTile, InfinitePlane, MAX_SUNS, Object, SunLight, WorldView,
        horosphere::PreparedHorosphere,
        scene::{SceneObject, SceneVisitor},
    },
};

mod glow;
mod horospheres;
pub(crate) mod minimap;
mod surfaces;
mod tiles;
use surfaces::{SURFACES_PER_BATCH, SurfaceLights, instance_capacity};
use tiles::{TileCache, TileDrawing};

pub(crate) struct Shader {
    glow: Option<Rc<glow::GlowRenderer>>,
    sky: MeshShader<()>,
    air: AirBindings,
    mesh: MeshShader<Instance>,
    exterior: MeshShader<horospheres::HorosphereInstance>,
    dense_exterior: MeshShader<horospheres::HorosphereInstance>,
    two_sided: MeshShader<horospheres::HorosphereInstance>,
    exterior_meshes: horospheres::ExteriorMeshes,
    tile_mesh: MeshShader<Instance>,
    tile_cache: TileCache,
    plane: MeshShader<Instance>,
    tile_plane: MeshShader<Instance>,
    plane_quad: Polygon,
    light: SurfaceLights,
}

#[derive(Clone, Attribute)]
struct Instance {
    real: Vec4,
    imag: Vec4,
    // xyz is the ambient response, w indexes the object-local Sun planes.
    ambient_index: Vec4,
    reflection_scale: Vec4,
    transmission: Vec3,
}

#[derive(Attribute)]
struct Varyings {
    eye_point: Vec4,
    local_klein: Vec4,
    smooth_normal: Vec3,
    sun_plane: [Vec4; MAX_SUNS],
    ambient: Vec3,
    reflection: Vec3,
    transmission: Vec3,
    emission: Vec3,
}

pub(crate) fn camera_matrix(
    (width, height): (u32, u32),
    tan_half_fov: f64,
    near_distance: f64,
) -> Mat4 {
    // For embedded (W,X,Y,Z), (X,Y,Z,W) is the homogeneous Klein point.
    // Its screen direction is (X,Y)/-Z. Along a ray, Klein radius = tanh(d).
    // An infinite far plane leaves the whole unit Klein ball in range, including
    // when a distant vertex rounds exactly onto the ideal boundary.
    directx::perspective_infinite(
        (2.0 * tan_half_fov.atan()) as f32,
        width as f32 / height as f32,
        near_distance.tanh() as f32,
    )
}

impl Shader {
    pub(crate) fn new(library: &Library, global: &Global) -> Result<Self> {
        shader(
            library,
            &global.lights(),
            global.ambient,
            Some(global.atmosphere),
        )
    }
}

pub(crate) fn shader(
    library: &Library,
    suns: &[SunLight],
    ambient: AmbientLight,
    atmosphere: Option<Atmosphere>,
) -> Result<Shader> {
    ensure!(
        suns.len() <= MAX_SUNS,
        "too many Suns for the lighting shader"
    );
    let state = library.state();
    let device = state.device();
    let light = SurfaceLights::new(device, suns, ambient)?;
    let glow_format = state
        .adapter()
        .get_texture_format_features(glow::LINEAR_FORMAT);
    let can_blend_glow = glow_format
        .flags
        .contains(wgpu::TextureFormatFeatureFlags::BLENDABLE)
        && glow_format
            .allowed_usages
            .contains(wgpu::TextureUsages::RENDER_ATTACHMENT);
    let air = AirBindings::new(device, atmosphere, suns, can_blend_glow)?;
    let linear_library = air.uses_rectangles().then(|| {
        Library::new(&Graphics::new(
            state.adapter().clone(),
            device.clone(),
            state.queue().clone(),
            glow::LINEAR_FORMAT,
        ))
    });
    let scene_library = linear_library.as_ref().unwrap_or(library);
    let display = if linear_library.is_some() {
        "linear"
    } else {
        display_rgb(state.format())
    };
    let surface_vertex = |eye_point: &str| {
        format!(
            "
            let local = model_matrix * vertex.position;
            let placed = place_vertex(instance.real, instance.imag, local);
            output.eye_point = {eye_point};
            output.position = view_matrix * output.eye_point;
            output.local_klein = vec4f(local.xyz, instance.reflection_scale.w * air.tile_scale);
            // Spatial Lorentz normals are also Klein tangent-plane covectors.
            let a = model_matrix[0].xyz;
            let b = model_matrix[1].xyz;
            let c = model_matrix[2].xyz;
            output.smooth_normal = mat3x3<f32>(cross(b,c), cross(c,a), cross(a,b)) * vertex.normal;
            let base = u32(instance.ambient_index.w) * MAX_SUNS;
            output.ambient = instance.ambient_index.xyz;
            output.sun_plane_0 = surface_lights[base];
            output.sun_plane_1 = surface_lights[base + 1u];
            output.sun_plane_2 = surface_lights[base + 2u];
            output.reflection = instance.reflection_scale.xyz;
            output.transmission = instance.transmission;
            output.emission = instance.tex_color.rgb;
            output.color = view_color * vertex.color;
        "
        )
    };
    let medium_source = format!(
        "const MAX_SUNS: u32 = {MAX_SUNS}u;\nconst MAX_FOG_VOLUMES: u32 = {}u;\n{}\n{}",
        air.fog.capacity(),
        include_str!("atmosphere.wgsl"),
        include_str!("fog.wgsl"),
    );
    let shared_source = format!(
        "const SURFACES_PER_BATCH: u32 = {SURFACES_PER_BATCH}u;\n{medium_source}\n{}\n{}",
        include_str!("lighting.wgsl"),
        include_str!("projection/srgb.wgsl"),
    );
    let glow = linear_library.as_ref().map(|l| {
        Rc::new(glow::GlowRenderer::new(
            l.state(),
            state.format(),
            &air.layout,
            &medium_source,
        ))
    });
    // Retain exp(-distance) for the glow pass. Perspective depth near the
    // ideal boundary loses the foreground endpoint several radii from the eye.
    let opaque = |mut config: ShaderConfig| {
        if linear_library.is_some() {
            config.writes_fragment_depth = true;
            config
                .fragment_color_source
                .push_str("\nfragment_depth = 0.5 * (1.0 - end);");
        }
        config
    };
    let mut config = ShaderConfig::default()
        .module_source(format!("{shared_source}\n{}", include_str!("projection.wgsl")))
        .varying(Varyings::bindings())
        .vertex_source(surface_vertex("placed"))
        .fragment_color_source(format!(
            "let end = surface_endpoint(input); let linear = medium_radiance(color.rgb * illuminate(input), input.eye_point.xyz, end); color = vec4<f32>({display}, color.a);"
        ));
    let layouts = [light.layout.clone(), air.layout.clone()];
    let shapes = scene_library.shapes().state();
    let sky_config = config.clone()
        .vertex_source("
            let ndc = vertex.position.xy;
            output.position = vec4<f32>(ndc, 1.0, 1.0);
            output.eye_point = vec4<f32>(ndc.x/view_matrix[0][0], ndc.y/view_matrix[1][1], -1.0, 0.0);
        ")
        .fragment_color_source(format!(
            "let linear = medium_radiance(color.rgb, input.eye_point.xyz, 0.0); color = vec4<f32>({display}, 1.0);"
        ));
    let sky = MeshShader::new(shapes, sky_config, &layouts)?;
    let shell_shader = |config| {
        MeshShader::new(
            shapes,
            opaque(config),
            &[light.horosphere_layout.clone(), air.layout.clone()],
        )
    };
    let exterior = shell_shader(horospheres::exterior_config(&shared_source, display))?;
    let dense_exterior = shell_shader(horospheres::config(&shared_source, display, true))?;
    let two_sided = shell_shader(horospheres::config(&shared_source, display, false))?;
    let surface_shaders = |mut surface: ShaderConfig| -> Result<_> {
        let global = MeshShader::new(shapes, opaque(surface.clone()), &layouts)?;
        surface.vertex_source =
            surface_vertex("place_vertex(air.tile_real, air.tile_imag, placed)");
        Ok((global, MeshShader::new(shapes, opaque(surface), &layouts)?))
    };
    let (mesh, tile_mesh) = surface_shaders(config.clone())?;
    // The two triangles cover a square. Only its open unit disk is in the plane.
    config
        .fragment_color_source
        .push_str("\nif dot(input.local_klein.xyz, input.local_klein.xyz) >= 1.0 { discard; }");
    let (plane, tile_plane) = surface_shaders(config)?;
    Ok(Shader {
        glow,
        sky,
        exterior,
        dense_exterior,
        two_sided,
        exterior_meshes: Default::default(),
        air,
        mesh,
        tile_mesh,
        tile_cache: TileCache::default(),
        plane,
        tile_plane,
        plane_quad: plane_quad(library)?,
        light,
    })
}

fn display_rgb(format: wgpu::TextureFormat) -> &'static str {
    if format.is_srgb() {
        "linear"
    } else {
        "encode_srgb(linear)"
    }
}

fn plane_quad(library: &Library) -> Result<Polygon> {
    let shapes = library.shapes();
    let vertices = [(-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0), (1.0, 1.0)]
        .map(|(x, y)| Vertex::new(Vec4::new(x, y, 0.0, 1.0), Vec3::Z).with_normal(Vec3::ZERO));
    Ok(shapes.mesh(Mesh::from_arrays(
        shapes.state(),
        &vertices,
        Some(&[0, 1, 2, 0, 2, 3]),
    )?))
}

fn projective_pair(map: Pose) -> Result<([Vec4; 2], f32)> {
    let rows = map.components()?;
    // The sandwich is quadratic in the pair. A common scale on its two
    // quaternions only changes the homogeneous weight of the resulting point.
    // Scaling in f64 before upload keeps the products bounded for distant poses.
    let scale = rows
        .iter()
        .flatten()
        .copied()
        .map(f64::abs)
        .fold(0.0, f64::max);
    Ok((
        rows.map(|row| Vec4::from_array(row.map(|v| (v / scale) as f32))),
        scale.recip().powi(2) as f32,
    ))
}

/// In-plane translation to the perpendicular foot of the reference origin.
/// Its spatial coordinates are (X,Y,0)/sqrt(1+Z²) for an origin at (W,X,Y,Z).
fn plane_foot(relative: Pose) -> Result<Pose> {
    let [_, x, y, z] = relative.inverse()?.apply_vector([1.0, 0.0, 0.0, 0.0]);
    let radial = x.hypot(y);
    if radial == 0.0 {
        return Ok(Pose::identity());
    }
    let distance = (radial / z.hypot(1.0)).asinh();
    let axis = [x / radial, y / radial, 0.0];
    Pose::from_isometry(
        Space3::<f64, -1>::unit()
            .translation(axis.into(), distance)
            .context("invalid plane footprint")?,
    )
}

pub(crate) struct Drawing {
    glow: Option<Rc<glow::GlowRenderer>>,
    patches: Vec<GlowPatch>,
    fog: Option<FogUpload>,
    sky: Option<BakedScene>,
    planes: Vec<BakedScene>,
    meshes: Vec<BakedScene>,
    tiles: TileDrawing,
}

impl Drawing {
    #[cfg(test)]
    pub(crate) fn ground_batch_count(&self) -> usize {
        self.tiles
            .planes()
            .chain(self.tiles.meshes())
            .map(BakedScene::len)
            .sum()
    }

    pub(crate) fn draw(&self, target: &mut impl Target, camera: &Camera) {
        if let Some(fog) = &self.fog {
            fog.upload(target.encoder());
        }
        self.tiles.upload(target.encoder());
        if let Some(glow) = &self.glow {
            glow.draw(target, camera, &self.patches, |target| {
                self.draw_scene(target, camera)
            });
        } else {
            self.draw_scene(target, camera);
        }
    }

    fn draw_scene(&self, target: &mut impl Target, camera: &Camera) {
        if let Some(sky) = &self.sky {
            target.render(camera, sky);
        }
        // Both passes use the target's depth buffer so a plane can occlude a mesh.
        target.render_iter(camera, self.planes.iter().chain(self.tiles.planes()));
        target.render_iter(camera, self.meshes.iter().chain(self.tiles.meshes()));
    }
}

#[derive(Default)]
struct DrawSurfaces {
    planes: Vec<Object<InfinitePlane>>,
    meshes: Vec<Object<Polygon>>,
    shells: Vec<PreparedHorosphere>,
}

impl SceneVisitor for DrawSurfaces {
    fn meshes(&mut self, frame: Pose, objects: &[Object<Polygon>]) -> Result<()> {
        for object in objects {
            self.meshes.push(Object {
                pose: frame.chain(&object.pose)?,
                ..object.clone()
            });
        }
        Ok(())
    }

    fn planes(&mut self, frame: Pose, objects: &[Object<InfinitePlane>]) -> Result<()> {
        for object in objects {
            self.planes.push(Object {
                pose: frame.chain(&object.pose)?,
                ..*object
            });
        }
        Ok(())
    }

    fn shell(&mut self, frame: Pose, shell: &PreparedHorosphere) -> Result<()> {
        self.shells.push(shell.in_frame(frame)?);
        Ok(())
    }
}

pub(crate) fn prepare(world: WorldView<'_>, camera: Pose, shader: &Shader) -> Result<Drawing> {
    let mut surfaces = DrawSurfaces::default();
    world.global.visit(Pose::identity(), &mut surfaces)?;
    prepare_surfaces(
        &surfaces.planes,
        &surfaces.meshes,
        &surfaces.shells,
        world.tiles,
        camera,
        shader,
    )
}

pub(crate) fn prepare_surfaces(
    global_planes: &[Object<InfinitePlane>],
    global_meshes: &[Object<Polygon>],
    horospheres: &[PreparedHorosphere],
    tiles: &[Rc<GroundTile>],
    camera: Pose,
    shader: &Shader,
) -> Result<Drawing> {
    let view = camera.inverse()?;
    let shells = horospheres
        .iter()
        .filter_map(|shell| shell.in_view(view).transpose())
        .collect::<Result<Vec<_>>>()?;
    let fog = shader.air.fog.prepare(&shells)?;
    let (atmosphere, patches) = shader.air.words(
        view,
        fog.as_ref().map_or(0, FogUpload::count),
        shader.light.enabled(view)?,
    )?;
    let air = MaterialBinding::Uniforms(shader.air.binding(&atmosphere));
    let background = shader
        .air
        .sky_background()
        .or_else(|| fog.as_ref().map(|_| Vec3::ZERO));
    let sky = if let Some(background) = background {
        let material = shader
            .sky
            .material(vec![shader.light.unlit.clone(), air.clone()], ())?;
        let mut sky = Scene::default();
        sky.add(
            &shader
                .plane_quad
                .fill_color(background)
                .with_material(&material)
                .depth(DepthMode::Overlay),
        );
        Some(sky.bake())
    } else {
        None
    };
    let capacity = instance_capacity(shader.air.device()) as usize;
    let mut planes = Vec::new();
    for chunk in global_planes.chunks(capacity) {
        let mut scene = Scene::default();
        for plane in shader.plane_batch(chunk, view, shader.light.poses(), &shader.plane, &air)? {
            scene.add(&plane);
        }
        planes.push(scene.bake());
    }
    let mut meshes = Vec::new();
    for chunk in global_meshes.chunks(capacity) {
        let mut scene = Scene::default();
        for mesh in shader.mesh_batch(chunk, view, shader.light.poses(), &shader.mesh, &air)? {
            scene.add(&mesh);
        }
        meshes.push(scene.bake());
    }
    if !shells.is_empty() {
        meshes.push(shader.horospheres(&shells, view, &air)?);
    }
    Ok(Drawing {
        glow: shader.glow.clone(),
        patches,
        fog,
        sky,
        planes,
        meshes,
        tiles: shader.tile_cache.prepare(shader, tiles, view, atmosphere)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ccgeom::{Geometry3, Hyperboloid3};

    #[test]
    fn mixed_objects_in_nested_groups_draw_in_their_composed_frame() -> Result<()> {
        use crate::world::{Material, scene::Group};
        let config = crate::config::Config::load(crate::config::test_world_path())?;
        let shell = config.horospheres[0].object()?.prepare();
        let parent = Pose::at_ground([0.75, -0.5])?;
        let local = Pose::at_ground([0.1, 0.3])?;
        let leaves: Vec<Box<dyn SceneObject>> = vec![
            Box::new(shell),
            Box::new(Object {
                shape: InfinitePlane,
                pose: Pose::identity(),
                material: Material::default(),
            }),
        ];
        let group = Group {
            pose: parent,
            interaction_radius: f64::INFINITY,
            children: Group {
                pose: local,
                interaction_radius: f64::INFINITY,
                children: leaves,
            },
        };
        let mut surfaces = DrawSurfaces::default();
        group.visit(Pose::identity(), &mut surfaces)?;
        let frame = parent.chain(&local)?;
        for (pose, expected) in [
            (surfaces.planes[0].pose, frame),
            (surfaces.shells[0].pose(), frame.chain(&shell.pose())?),
        ] {
            let relative = expected.inverse()?.chain(&pose)?;
            let p = relative.apply_vector([1., 0., 0., 0.]);
            assert!(p[1..].iter().all(|v| v.abs() < 1e-12));
        }
        Ok(())
    }

    #[test]
    fn upload_removes_large_shared_world_motion_before_rounding() -> Result<()> {
        let camera = Pose::from_isometry(Hyperboloid3::shift_y(12.0))?;
        let offset = Pose::identity().move_local([0.15, 0.04, -0.7], [0.2, 0.1, -0.3], 1.0)?;
        let (relative, _) = projective_pair(camera.inverse()?.chain(&camera.chain(&offset)?)?)?;
        let (local, _) = projective_pair(offset)?;
        assert!(relative[0].abs_diff_eq(local[0], 1e-6));
        assert!(relative[1].abs_diff_eq(local[1], 1e-6));
        Ok(())
    }

    #[test]
    fn distant_boost_stays_bounded_and_projects_toward_the_ideal_point() -> Result<()> {
        let distance: f64 = 14.0;
        let ([real, imag], _) =
            projective_pair(Pose::from_isometry(Hyperboloid3::shift_z(-distance))?)?;
        // A pure Z boost has a scalar real quaternion and a single imaginary
        // imag component. Its point action on the origin gives (W,0,0,Z).
        let a = real.x;
        let b = imag.w;
        let point = Vec4::new(0.0, 0.0, 2.0 * a * b, a * a + b * b);
        assert_eq!(a, 1.0);
        assert!(b.abs() <= 1.0);
        assert!((point.z / point.w + distance.tanh() as f32).abs() < 1e-6);
        let clip = camera_matrix((640, 480), 1.0, 0.01) * point;
        assert!(clip.z > 0.0 && clip.z < clip.w);
        Ok(())
    }

    #[test]
    fn pinhole_matches_intrinsic_angles_and_depth_orders_forward_rays() {
        let near_distance = 0.02;
        let projection = camera_matrix((800, 400), 0.5, near_distance);
        // Unit-speed origin rays have P(d) = (cosh(d), sinh(d) * unit_direction).
        let forward = |d: f64| projection * Vec4::new(0.0, 0.0, -d.sinh() as f32, d.cosh() as f32);
        assert!(forward(-0.5).w < 0.0);
        assert!(forward(near_distance / 2.0).z < 0.0);
        assert!(forward(near_distance).z.abs() < 1e-7);
        let mut previous_depth = 0.0;
        for distance in [0.1_f64, 1.0, 3.0, 7.0] {
            let clip = forward(distance);
            let depth = clip.z / clip.w;
            assert!(previous_depth < depth && depth < 1.0);
            previous_depth = depth;
            let radial = distance.sinh() as f32 / 1.5_f32.sqrt();
            let p = Vec4::new(0.5 * radial, -0.5 * radial, -radial, distance.cosh() as f32);
            let clip = projection * p;
            assert!((clip.x / clip.w - 0.5).abs() < 1e-6);
            assert!((clip.y / clip.w + 1.0).abs() < 1e-6);
        }
    }
}
