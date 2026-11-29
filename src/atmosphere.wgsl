// Additive single scattering by solar disks in a layer of constant density.
// Plane.w is its signed distance coefficient at the camera (-normal.w).
struct AirSun {
    plane: vec4<f32>,
    scattering: vec4<f32>, // effective RGB scattering radiance of this Sun
};
struct AirSprite {
    axis: vec4<f32>, // direction to noon, sinh(distance to noon)
    up: vec4<f32>, // projected Earth normal, first depth slice
    tint: vec4<f32>, // linear radiance scale, exp(-distance to noon)
}
struct AirFrame {
    earth: vec4<f32>,
    sinh_height: f32,
    count: u32,
    fog_count: u32,
    sprite_count: u32,
    suns: array<AirSun, MAX_SUNS>,
    surface_weights: vec4<f32>,
    sprite_min_cos: vec4<f32>,
    sprites: array<AirSprite,MAX_SUNS>,
    tile_real: vec4<f32>,  // tile-to-eye projective quaternion pair
    tile_imag: vec4<f32>,
};
@group(3) @binding(0) var<uniform> air: AirFrame;

@group(3) @binding(2) var sun_sprite: texture_3d<f32>;
@group(3) @binding(3) var sprite_sampler: sampler;

fn sprite_glow(sprite: AirSprite, min_cos: f32, ray: vec3<f32>, z: vec2<f32>) -> vec3<f32> {
    let facing = dot(ray,sprite.axis.xyz);
    if facing < min_cos || facing <= 0.0 { return vec3(0.0); }
    let right = cross(sprite.up.xyz,sprite.axis.xyz);
    let footprint = vec2(abs(dot(ray,right)),max(0.0,dot(ray,sprite.up.xyz))/air.sinh_height)
                  * (sprite.axis.w/facing);
    let dims = vec3<f32>(textureDimensions(sun_sprite));
    let uv = (1.0-1.0/(1.0+footprint))+0.5/dims.xy;
    // h = z * exp(distance to noon) in the distant parallel-ray chart.
    let t = z / (z+sprite.tint.w);
    let slices = (sprite.up.w+0.5+f32(SPRITE_SLICES-1u)*t)/dims.z;
    let before = textureSampleLevel(sun_sprite,sprite_sampler,vec3(uv,slices.x),0.0).r;
    let after = textureSampleLevel(sun_sprite,sprite_sampler,vec3(uv,slices.y),0.0).r;
    return sprite.tint.rgb * max(0.0,after-before);
}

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

fn sun_scattering(plane: vec4<f32>, direction: vec3<f32>, z: vec2<f32>) -> f32 {
    let a = plane.w;
    let b = dot(plane.xyz, direction);
    let scale = 1.0 / max(1.0, max(abs(a), abs(b)));
    let p = 0.5*(a*scale + b*scale);
    let q = 0.5*(a*scale - b*scale);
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
        glow += sun.scattering.rgb * sun_scattering(sun.plane, direction, z);
    }
    for (var i = 0u; i < air.sprite_count; i++) {
        glow += sprite_glow(air.sprites[i],air.sprite_min_cos[i],direction,z);
    }
    return glow;
}

fn exterior_radiance(lit: vec3<f32>, ray: vec3<f32>, end: f32) -> vec3<f32> {
    if air.count + air.sprite_count == 0u { return lit; }
    let direction = normalize(ray);
    return lit + solar_glow(direction, air_interval(direction,end));
}
