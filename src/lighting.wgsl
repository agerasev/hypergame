struct SurfaceSun {
    radiance: vec4<f32>, // surface RGB, ambient response factor
    ambient: vec4<f32>,  // additive fill RGB, ambient response exponent
}
struct Lighting {
    night: vec4<f32>, // shared night fill RGB, number of Suns
    suns: array<SurfaceSun, MAX_SUNS>,
}
@group(2) @binding(0) var<uniform> lighting: Lighting;
struct SurfaceMaterial {
    ambient: vec3<f32>,
    reflection: vec3<f32>,
    transmission: vec3<f32>,
    emission: vec3<f32>,
}

// Integrate max(0, N·direction)/pi over a circular cap of uniform radiance.
// mu is the cosine to its axis; s and c are sin and cos of its angular radius.
fn diffuse_cap(mu: f32, s: f32, c: f32) -> f32 {
    if mu >= s { return mu*s*s; }
    if mu <= -s { return 0.0; }
    // The cap crosses the receiver's horizon. Its projected area is bounded
    // by arcs of the cap and the horizon, with the following half-angles.
    let q = sqrt(max(0.0, (s-mu)*(s+mu)));
    let cap_arc = atan2(q, -c*mu);
    let horizon_arc = atan2(q, c);
    return max(0.0, (cap_arc*s*s*mu + horizon_arc - c*q)/PI);
}

// k is an eye or object frame Klein point, rho its inverse hyperboloid W,
// and normal the unit Lorentz normal toward the visible side in that frame.
fn surface_light(material: SurfaceMaterial, planes: array<vec4<f32>, MAX_SUNS>,
                 k: vec3<f32>, rho: f32, normal: vec4<f32>) -> vec3<f32> {
    var front_light = vec3<f32>(0.0);
    var back_light = vec3<f32>(0.0);
    let receives_ambient = any(material.ambient != vec3<f32>(0.0));
    var fill = lighting.night.rgb;
    for (var i = 0u; i < u32(lighting.night.w); i++) {
        let light = lighting.suns[i];
        let sun = planes[i];
        // For P=(k,1)/rho, the signed distance d satisfies sinh(d)=t/rho.
        let t = dot(k,sun.xyz) - sun.w;
        let denom = length(vec2<f32>(rho, t));
        let s = rho/denom; // sin(angular disk radius) = sech(d)
        if any(normal != vec4<f32>(0.0)) {
            let c = abs(t)/denom;
            let normal_sun = dot(normal.xyz,sun.xyz) - normal.w*sun.w;
            let mu = clamp(select(1.0, -1.0, t >= 0.0)*normal_sun*s, -1.0, 1.0);
            let front = diffuse_cap(mu,s,c);
            // The signed cosine integral over the whole disk is mu*s².
            let back = max(0.0, front - mu*s*s);
            front_light += light.radiance.rgb * front;
            back_light += light.radiance.rgb * back;
        }
        if receives_ambient {
            let peak = max(light.radiance.r, max(light.radiance.g, light.radiance.b));
            let daylight = min((peak*s*s)*light.radiance.w, 1.0);
            fill += light.ambient.rgb * pow(daylight, light.ambient.w);
        }
    }
    return material.emission + material.ambient * fill
        + material.reflection * front_light + material.transmission * back_light;
}

// Fit overbright highlights into the display gamut while preserving their hue.
fn display_linear(linear: vec3<f32>) -> vec3<f32> {
    return linear / max(1.0, max(linear.r, max(linear.g, linear.b)));
}

fn encode_srgb(linear: vec3<f32>) -> vec3<f32> {
    return select(12.92*linear, 1.055*pow(linear,vec3<f32>(1.0/2.4))-0.055, linear > vec3<f32>(0.0031308));
}
