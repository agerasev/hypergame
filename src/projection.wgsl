@group(2) @binding(1) var<uniform> surface_lights: array<array<vec4<f32>, MAX_SUNS>, SURFACES_PER_BATCH>;

// Quaternion components are scalar first. Vertex coordinates are (X,Y,Z,W).
fn quat_mul(a: vec4<f32>, b: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(a.x*b.x - dot(a.yzw, b.yzw),
        a.x*b.yzw + b.x*a.yzw + cross(a.yzw, b.yzw));
}

fn place_vertex(real: vec4<f32>, imag: vec4<f32>, vertex: vec4<f32>) -> vec4<f32> {
    // For e² = -1, sandwich W + e*(0,X,Y,Z) by the camera-relative pair.
    let vector = vec4<f32>(0.0, vertex.xyz);
    let a = vertex.w * real - quat_mul(imag, vector);
    let b = quat_mul(real, vector) + vertex.w * imag;
    let real_conj = vec4<f32>(real.x, -real.yzw);
    let imag_conj = vec4<f32>(imag.x, -imag.yzw);
    let xyz = (quat_mul(b, real_conj) - quat_mul(a, imag_conj)).yzw;
    let w = (quat_mul(a, real_conj) + quat_mul(b, imag_conj)).x;
    return vec4<f32>(xyz, w);
}

// exp(-distance) = sqrt(W²-|P|²)/(W+|P|). Evaluate the Lorentz norm
// before the boost so a distant surface still clips the bright core of a Sun.
fn surface_endpoint(input: VaryingData) -> f32 {
    let k = input.local_klein.xyz;
    let norm = input.local_klein.w * sqrt(max(0.0, 1.0 - dot(k,k)));
    return min(1.0, norm / (input.eye_point.w + length(input.eye_point.xyz)));
}

fn illuminate(input: VaryingData) -> vec3<f32> {
    let k = input.local_klein.xyz;
    // The fragment's visible face points toward the eye; screen Y grows down.
    let face = cross(dpdy(k), dpdx(k));
    let material = SurfaceMaterial(input.ambient, input.reflection, input.transmission, input.emission);
    let planes = array(input.sun_plane_0, input.sun_plane_1, input.sun_plane_2);
    let rho2 = 1.0 - dot(k,k);
    if rho2 <= 0.0 { return input.emission + input.ambient * lighting.night.rgb; }
    if all(input.reflection == vec3<f32>(0.0)) && all(input.transmission == vec3<f32>(0.0)) {
        if all(input.ambient == vec3<f32>(0.0)) { return input.emission; }
        return surface_light(air.surface_enabled.xyz, material, planes, k, sqrt(rho2), vec4<f32>(0.0));
    }

    // Orient the interpolated vertex normal to the visible side of the triangle.
    var n = face;
    let interpolated = input.smooth_normal;
    if dot(interpolated,interpolated) > 0.0 {
        let alignment = dot(face,interpolated) - dot(face,k)*dot(interpolated,k);
        n = select(-interpolated, interpolated, alignment >= 0.0);
    }
    // (n,n·k) is a Lorentz normal to this geodesic triangle. Normalize it
    // in its object frame, where finite meshes and nearby plane patches live.
    let nw = dot(n,k);
    let normal2 = dot(n,n) - nw*nw;
    var normal = vec4<f32>(0.0);
    if normal2 > 0.0 { normal = vec4<f32>(n,nw) / sqrt(normal2); }
    return surface_light(air.surface_enabled.xyz, material, planes, k, sqrt(rho2), normal);
}
