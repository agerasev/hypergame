// Local half-space (u,v,h). A face of circumradius r and center c is the
// geodesic plane |uv-c|²+h²=1+r², clipped to the hexagon nearest c.
struct ShellUniform {
    planes: array<vec4<f32>, MAX_SUNS>,
    materials: array<SurfaceMaterial, 4>, // face exterior/interior, edge exterior/interior
    grid: vec4<f32>,
    parts: vec4<f32>,
}
@group(2) @binding(1) var<uniform> shell: ShellUniform;

struct ShellHit {
    part: u32,
    travel: f32, // eye Klein radius tanh(distance); zero is a miss
    rho: f32,    // reciprocal hyperboloid W
    klein: vec3<f32>,
    normal: vec4<f32>,
}

const ROW_PITCH = 0.8660254037844386;
const HEX_NEIGHBORS = array<vec2<f32>, 7>(
    vec2(0.,0.), vec2(1.,0.), vec2(0.,1.), vec2(-1.,1.),
    vec2(-1.,0.), vec2(0.,-1.), vec2(1.,-1.));

fn hex_cell(p: vec2<f32>) -> vec2<f32> {
    // Cube rounding for a point in units of the center-to-center spacing.
    let row = p.y / ROW_PITCH;
    let q = p.x - 0.5*row;
    let cube = vec3(q, row, -q-row);
    var rounded = floor(cube + 0.5);
    let err = abs(rounded-cube);
    if err.x >= max(err.y,err.z) { rounded.x = -rounded.y-rounded.z; }
    else if err.y >= err.z { rounded.y = -rounded.x-rounded.z; }
    return rounded.xy;
}

fn shell_hit(eye_h: f32, direction: vec3<f32>, displacement: vec2<f32>, h: f32,
             eye_from_center: vec2<f32>, sphere_radius: f32, entering: bool) -> ShellHit {
    // Point and unit facet normal in the eye-centered, axis-aligned half-space frame.
    let d2 = dot(displacement,displacement);
    let denom = d2 + h*h + eye_h*eye_h;
    let k = vec3(2.0*eye_h*displacement, d2 + (h-eye_h)*(h+eye_h)) / denom;
    let rho = 2.0*h*eye_h/denom;
    let f = (dot(eye_from_center,eye_from_center) + (eye_h-sphere_radius)*(eye_h+sphere_radius))
          / (2.0*eye_h*sphere_radius);
    let normal = vec4(eye_from_center/sphere_radius, eye_h/sphere_radius-f, -f);
    return ShellHit(select(1u,0u,entering), min(1.0,dot(k,direction)), rho, k, select(normal,-normal,entering));
}

fn trace_horosphere(eye: vec3<f32>, direction: vec3<f32>, near: f32) -> ShellHit {
    var best: ShellHit;
    let grid = shell.grid;
    let exterior_only = shell.parts.y == 0.0 && shell.parts.w == 0.0;
    let width = grid.x;
    let period = i32(grid.y);
    let phase = vec2<i32>(grid.zw);
    let r = width / sqrt(3.0);
    let r2 = r*r;
    let radius = sqrt(1.0+r2);
    let b = length(direction.xy);
    let a = direction.z;
    let discriminant = (eye.z-b)*(eye.z+b);
    if discriminant < 0.0 { return best; }
    let root = sqrt(discriminant);
    var along = vec2(1.0,0.0);
    if b > 0.0 { along = direction.xy/b; }

    // A nonvertical ray is a semicircle, radius eye.z/b. Intersect its complete
    // supporting geodesic with h=1. Every possible face lies within horizontal
    // distance r of one of those two crossings, toward the semicircle's apex.
    for (var side = -1; side <= 1; side += 2) {
        let branch = f32(side)*root;
        if exterior_only && side == 1 && root > b*r { break; } // only exits on this branch
        var base: f32;
        if f32(side)*a < 0.0 {
            base = ((1.0-eye.z)*(1.0+eye.z))*b/(eye.z*a-branch);
        } else if b > 0.0 {
            base = (eye.z*a+branch)/b;
        } else {
            continue; // the other endpoint of a vertical ray is ideal
        }
        if base < -r { continue; }
        let anchor = eye.xy + base*along;
        // Beyond the resolvable lattice use the limiting smooth normal and surface.
        // This also avoids converting unbounded chart coordinates to integer IDs.
        if max(abs(anchor.x),abs(anchor.y)) / width >= 4194304.0 {
            let hit = shell_hit(eye.z,direction,base*along,1.0,-base*along,1.0,side < 0);
            if shell.parts[hit.part] > 0.0 && hit.travel >= near && (best.travel == 0.0 || hit.travel < best.travel) {
                best = hit;
            }
            continue;
        }
        // The possible segment is at most r long. Every intersected cell center
        // is within 1.5r of its midpoint. The midpoint's nearest center (<=r)
        // and its six neighbors suffice: second-ring centers are >=3r away.
        let middle = hex_cell((anchor - f32(side)*0.5*r*along)/width);
        for (var i = 0u; i < 7u; i++) {
            let id = middle + HEX_NEIGHBORS[i];
            let center = width * vec2(id.x + 0.5*id.y, ROW_PITCH*id.y);
            let delta = anchor-center;
            // Subtract the circle equations at the base crossing: the quadratic
            // terms cancel, leaving a linear equation in horizontal displacement.
            let slope = b*dot(delta,along)-branch;
            if slope == 0.0 || (exterior_only && slope < 0.0) { continue; }
            let step = b*(r2-dot(delta,delta))/(2.0*slope);
            if abs(step) > r { continue; }
            let footprint = delta + step*along;
            if any(hex_cell(footprint/width) != vec2(0.0)) { continue; }
            let h = sqrt(1.0 + (r2-dot(footprint,footprint)));
            // Intrinsic distance to the nearest side on this geodesic facet.
            // margin/h is sinh(distance to its vertical plane); the uploaded
            // threshold includes the projection of that plane's normal onto the facet.
            let p = abs(footprint);
            let margin = 0.5*width - max(p.x, 0.5*p.x + ROW_PITCH*p.y);
            let face = select(1u,0u,slope > 0.0);
            let band = shell.parts[face + 2u];
            let edge = band > 0.0 && margin <= h*band;
            let hole = period > 0 && all((vec2<i32>(id) + phase) % vec2<i32>(max(1,period)) == vec2<i32>(0));
            if !edge && (shell.parts[face] == 0.0 || hole) { continue; }
            var hit = shell_hit(eye.z,direction,(base+step)*along,h,
                                delta-base*along,radius,slope > 0.0);
            hit.part = select(face, face+2u, edge);
            if hit.travel >= near && (best.travel == 0.0 || hit.travel < best.travel) {
                best = hit;
            }
        }
        if best.travel > 0.0 && root > b*r { break; }
    }
    return best;
}
