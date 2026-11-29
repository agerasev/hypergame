struct Ground {
    planes: array<vec4<f32>, MAX_SUNS>,
    material: SurfaceMaterial,
}
@group(2) @binding(1) var<uniform> ground: Ground;

fn ground_color(p: vec2<f32>) -> vec4<f32> {
    let r2 = dot(p, p);
    let edge = (1.0 - r2) / max(fwidth(r2), 1e-6);
    if r2 >= 1.0 { discard; }
    // Inverse Poincaré projection: Klein XY and inverse hyperboloid W.
    let k = vec3<f32>(2.0 * p / (1.0 + r2), 0.0);
    let rho = (1.0 - r2) / (1.0 + r2);
    let linear = surface_light(vec3(1.0), ground.material, ground.planes, k, rho, vec4<f32>(0,0,1,0));
    return map_color(linear, edge);
}

// Marker quad radii in the unit disk.
const ICON_RADIUS: f32 = 0.065;
const SUN_ICON_RADIUS: f32 = 0.08;

fn marker_distance(p: vec2<f32>, kind: u32) -> f32 {
    switch kind {
        case 0u: { return length(p) - 0.85; } // Sun
        case 1u: { // Hollow hexagon for a horosphere.
            let a = abs(p);
            let hex = max(a.y, dot(a, vec2<f32>(0.8660254, 0.5)));
            return abs(hex - 0.56) - 0.13;
        }
        default: { // Observer arrow, pointing along local +Y.
            let flank = 0.92 * abs(p.x) + 0.39 * p.y - 0.30;
            let tail = -p.y - 0.38 - 0.45 * abs(p.x);
            return max(flank, tail);
        }
    }
}

fn marker_color(coord: vec3<f32>, tint: vec3<f32>) -> vec4<f32> {
    let kind = u32(round(coord.z));
    let d = marker_distance(coord.xy, kind);
    let aa = max(fwidth(d), 0.001);
    let fill = clamp(0.5 - d / aa, 0.0, 1.0);
    if kind == 0u { return map_color(tint, fill); }
    let linear = mix(vec3<f32>(0.015), tint, fill);
    return map_color(linear, 0.5 + (0.15 - d) / aa);
}
