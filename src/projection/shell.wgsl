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
    let period = u32(shell.grid.y);
    // Divisibility is unchanged by sign. GLSL ES leaves signed remainder
    // undefined for negative cell indices, which are common after rebasing.
    let cell = vec2u(abs(vec2i(id) + vec2i(shell.grid.zw)));
    return period > 0u && all(cell % vec2u(max(1u, period)) == vec2u(0u));
}

fn edge_margin(footprint: vec2<f32>) -> f32 {
    let p = abs(footprint);
    return 0.5*shell.grid.x - max(p.x, 0.5*p.x + ROW_PITCH*p.y);
}
