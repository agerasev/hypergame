// Additive single scattering by solar disks in a layer of constant density.
// Earth.w is its signed distance coefficient at the camera (-normal.w).
struct AirSun {
    axis_scale: vec4<f32>, // disk axis, sech(distance to the Sun plane)
    scattering: vec4<f32>, // RGB scattering radiance, 1 - tanh(abs(distance))
};
struct AirFrame {
    earth: vec4<f32>,
    sinh_height: f32,
    count: u32,
    fog_count: u32,
    tile_scale: f32,
    suns: array<AirSun, MAX_SUNS>,
    surface_enabled: vec4<u32>,
    tile_real: vec4<f32>,  // tile-to-eye projective quaternion pair
    tile_imag: vec4<f32>,
};
@group(3) @binding(0) var<uniform> air: AirFrame;

// Along a unit eye ray, z=exp(-distance/R) goes from 1 at the eye to 0 at infinity.
// The signed sinh-distance to a plane is (a+b)/(2z) + (a-b)z/2.
// In this variable both boundaries of the layer are quadratics, even on grazing rays.
fn air_interval(direction: vec3<f32>, end: f32) -> vec2<f32> {
    let a = air.earth.w;
    let b = dot(air.earth.xyz, direction);
    let p = 0.5 * (a+b);
    let q = 0.5 * (a-b);
    var far_z = end;
    var near_z = 1.0;
    // Clip to the half-space above the ground: p + q*z² >= 0.
    if p < 0.0 {
        if q <= 0.0 { return vec2<f32>(0.0); }
        far_z = max(far_z, sqrt(-p/q));
    } else if q < 0.0 {
        near_z = min(near_z, sqrt(-p/q));
    }
    // Clip below the layer top: p - h*z + q*z² <= 0.
    let h = air.sinh_height;
    let disc = h*h - 4.0*p*q;
    if disc <= 0.0 { return vec2<f32>(0.0); }
    let denominator = h + sqrt(disc);
    far_z = max(far_z, 2.0*p/denominator);
    if q > 0.0 { near_z = min(near_z, denominator/(2.0*q)); }
    return vec2<f32>(near_z, far_z);
}

// First component equals z*exp(d/R), with d the unsigned Sun-plane distance.
// The second is d'(s)*sech²(d/R), used by the Rayleigh angular phase integral.
fn sun_endpoint(z: f32, p: f32, q: f32, scale: f32) -> vec2<f32> {
    let w = z*scale;
    let n = p + q*z*z;
    let c = length(vec2<f32>(w, n));
    if c == 0.0 { return vec2<f32>(0.0); }
    return vec2<f32>(abs(n)+c, sign(n)*((p-q*z*z)/c)*(w/c)*(w/c));
}

fn sun_scattering(sun: AirSun, direction: vec3<f32>, z: vec2<f32>) -> f32 {
    // At great distances a dot product rounds to 1 across the bright core.
    // Squared chord lengths retain the per-pixel angular offset in both directions.
    let scale = sun.axis_scale.w;
    let toward = direction - sun.axis_scale.xyz;
    let away = direction + sun.axis_scale.xyz;
    let half_cap = 0.5 * sun.scattering.w;
    let p = 0.25 * dot(toward, toward) - half_cap;
    let q = 0.25 * dot(away, away) - half_cap;
    let entry = sun_endpoint(z.x, p, q, scale);
    let exit = sun_endpoint(z.y, p, q, scale);
    // Integral of the solar sky fraction (1-tanh(d/R))/2. Cancel the exp(length)
    // factors algebraically so even z=0 at the ideal horizon has a finite limit.
    let denominator = entry.x*exit.x + (scale*z.y)*(scale*z.y);
    if denominator <= 0.0 { return 0.0; }
    let ratio = ((z.x-z.y)*scale)*((z.x+z.y)*scale)/denominator;
    let logarithm = select(log(1.0+ratio), ratio*(1.0-0.5*ratio), ratio < 0.001);
    // Integrating 3(1+cos²(theta))/(16*pi) over the Sun disk and along the
    // ray adds this boundary term to the isotropic result.
    return max(0.0, 0.5*logarithm + (entry.y-exit.y)/16.0);
}

fn solar_glow(direction: vec3<f32>, z: vec2<f32>) -> vec3<f32> {
    if z.x <= z.y { return vec3<f32>(0.0); }
    var glow = vec3<f32>(0.0);
    for (var i = 0u; i < air.count; i++) {
        let sun = air.suns[i];
        glow += sun.scattering.rgb * sun_scattering(sun, direction, z);
    }
    return glow;
}

fn exterior_radiance(lit: vec3<f32>, ray: vec3<f32>, end: f32) -> vec3<f32> {
    if air.count == 0u { return lit; }
    let direction = normalize(ray);
    return lit + solar_glow(direction, air_interval(direction,end));
}
