// Isotropic scattering of interior emission in each inscribed horoball.
struct FogVolume {
    axis_height: vec4<f32>,      // ideal direction, eye height / boundary height
    emission_density: vec4<f32>, // interior source radiance, full extinction per R
    start_distance: f32,
    transition_width: f32,
}
@group(3) @binding(1) var<uniform> fog_volumes: array<FogVolume, MAX_FOG_VOLUMES>;

// h(s) >= 1 iff (1+a)z² - 2hz + (1-a) <= 0, z = exp(-s/R).
// Rationalize small roots near either vertical direction using sin(angle).
fn fog_interval(volume: FogVolume, ray: vec3<f32>) -> vec2<f32> {
    let axis = volume.axis_height.xyz;
    let h = volume.axis_height.w;
    let a = clamp(dot(axis,ray), -1.0, 1.0);
    let b = length(cross(axis,ray));
    if h <= b { return vec2(0.0); }
    let sum = h + sqrt(h-b)*sqrt(h+b);
    if a >= 0.0 {
        return vec2(min(1.0, sum/(1.0+a)), (b/(1.0+a))*(b/sum));
    }
    let near = select(1.0, min(1.0, sum*(1.0-a)/(b*b)), b > 0.0);
    return vec2(near, (1.0-a)/sum);
}

// Integrate sunlight produced inside a fog segment with its transmission.
// If J is the existing solar integral, integration by parts gives
// T*J(end) + integral_T^1 J(z(t)) dt. Two Gauss points integrate the latter.
fn fogged_sunlight(ray: vec3<f32>, z: vec2<f32>, density: f32) -> vec3<f32> {
    let glow = solar_glow(ray,z);
    if density == 0.0 { return glow; }
    let t = pow(z.y/z.x, density);
    if t >= 0.99999 { return glow; }
    var samples = vec3(0.0);
    for (var i = 0u; i < 2u; i++) {
        let u = select(0.2113248654, 0.7886751346, i == 1u);
        let sample_z = z.x * pow(mix(t,1.0,u), 1.0/density);
        samples += solar_glow(ray,vec2(z.x,sample_z));
    }
    return t*glow + (0.5*(1.0-t))*samples;
}

// Sweep along geodesic distance in curvature radii, including rays to the sky.
const FOG_HORIZON: f32 = 3.402823466e38;

fn ray_distance(z: f32) -> f32 {
    if z <= 0.0 { return FOG_HORIZON; }
    return -log(z);
}

fn fog_span(volume: FogVolume, ray: vec3<f32>) -> vec2<f32> {
    let z = fog_interval(volume,ray);
    if z.x <= z.y { return vec2(0.0); }
    return vec2(max(volume.start_distance,ray_distance(z.x)), ray_distance(z.y));
}

// Mean of the cubic smoothstep over part of its transition. The sweep splits
// at the start and end, so both endpoints lie on the same cubic polynomial.
fn ramp_mean(volume: FogVolume, lo: f32, hi: f32) -> f32 {
    let u = clamp((vec2(lo,hi)-volume.start_distance)/volume.transition_width, vec2(0.0), vec2(1.0));
    let mid = 0.5*(u.x+u.y);
    let width = u.y-u.x;
    return mid*mid*(3.0-2.0*mid) + 0.25*(1.0-2.0*mid)*width*width;
}

// RGB is the extinction-weighted mean source. The last component is total extinction.
fn add_fog(medium: vec4<f32>, volume: FogVolume, fraction: f32) -> vec4<f32> {
    let sigma = volume.emission_density.w * fraction;
    if sigma <= 0.0 { return medium; }
    let density = medium.w + sigma;
    return vec4(mix(medium.rgb,volume.emission_density.rgb,sigma/density), density);
}

fn medium_radiance(surface: vec3<f32>, direction: vec3<f32>, end: f32) -> vec3<f32> {
    if air.fog_count == 0u && air.count + air.sprite_count == 0u { return surface; }
    let ray = normalize(direction);
    var air_z = vec2(0.0);
    if air.count + air.sprite_count > 0u { air_z = air_interval(ray,end); }
    if air.fog_count == 0u { return surface + solar_glow(ray,air_z); }

    let limit = ray_distance(end);
    var near = 0.0;
    var transmission = 1.0;
    var light = vec3(0.0);
    while near < limit {
        var far = limit;
        var uniform_fog = vec4(0.0);
        var ramps = 0u;
        var ramp_index = 0u;
        for (var i = 0u; i < air.fog_count; i++) {
            let volume = fog_volumes[i];
            let span = fog_span(volume,ray);
            if span.x >= span.y || span.y <= near || span.x >= limit { continue; }
            if span.x > near {
                far = min(far,span.x);
            } else {
                far = min(far,span.y);
                let ramp_end = volume.start_distance + volume.transition_width;
                if near < ramp_end {
                    far = min(far,ramp_end);
                    ramps++;
                    ramp_index = i;
                } else {
                    uniform_fog = add_fog(uniform_fog,volume,1.0);
                }
            }
        }

        // A single source color needs only its exact integrated optical depth.
        // Subdivide a transition when different in-scattered colors are mixed so
        // each source receives the transmission to where its light originated.
        let sun_overlaps = min(exp(-near),air_z.x) > max(exp(-far),air_z.y);
        var steps = 1u;
        if ramps > 0u && (ramps > 1u || uniform_fog.w > 0.0 || sun_overlaps) { steps = 8u; }
        var lo = near;
        for (var j = 1u; j <= steps; j++) {
            let hi = select(mix(near,far,f32(j)/f32(steps)), far, j == steps);
            var medium = uniform_fog;
            if ramps == 1u {
                let volume = fog_volumes[ramp_index];
                medium = add_fog(medium,volume,ramp_mean(volume,lo,hi));
            } else if ramps > 1u {
                for (var i = 0u; i < air.fog_count; i++) {
                    let volume = fog_volumes[i];
                    if near >= volume.start_distance + volume.transition_width { continue; }
                    let span = fog_span(volume,ray);
                    if span.x <= near && near < span.y {
                        medium = add_fog(medium,volume,ramp_mean(volume,lo,hi));
                    }
                }
            }
            let sun_z = vec2(min(exp(-lo),air_z.x),max(exp(-hi),air_z.y));
            if sun_z.x > sun_z.y {
                let to_sun = exp(-medium.w * max(0.0,ray_distance(sun_z.x)-lo));
                light += transmission * to_sun * fogged_sunlight(ray,sun_z,medium.w);
            }
            if medium.w > 0.0 {
                let t = select(exp(-medium.w*(hi-lo)), 0.0, hi == FOG_HORIZON);
                light += transmission * (1.0-t) * medium.rgb;
                transmission *= t;
            }
            lo = hi;
        }
        near = far;
    }
    return light + transmission * surface;
}

fn radiance_to_surface(surface: vec3<f32>, point: vec4<f32>) -> vec3<f32> {
    let radius = length(point.xyz);
    let end = sqrt(max(0.0, (point.w-radius)/(point.w+radius)));
    return medium_radiance(surface,point.xyz,end);
}
