// Local half-space (u,v,h). A face of circumradius r and center c is the
// geodesic plane |uv-c|²+h²=1+r², clipped to the hexagon nearest c.
struct ShellUniform {
    planes: array<vec4<f32>, MAX_SUNS>,
    materials: array<SurfaceMaterial, 4>, // face exterior/interior, edge exterior/interior
    grid: vec4<f32>,
    parts: vec4<f32>,
    opening: vec4<f32>,
}
@group(2) @binding(1) var<uniform> shell: ShellUniform;

const ROW_PITCH = 0.8660254037844386;

fn missing_face(id: vec2<f32>) -> bool {
    let period = i32(shell.grid.y);
    return period > 0 && all((vec2<i32>(id)+vec2<i32>(shell.grid.zw)) % vec2<i32>(max(1,period)) == vec2<i32>(0));
}

fn edge_margin(footprint: vec2<f32>) -> f32 {
    let p = abs(footprint);
    return 0.5*shell.grid.x - max(p.x, 0.5*p.x + ROW_PITCH*p.y);
}
