@group(0) @binding(0) var<uniform> projection: mat4x4<f32>;
@group(1) @binding(0) var scene_depth: texture_2d<f32>;

struct PatchVertex {
    @builtin(position) position: vec4f,
    @location(0) ray: vec3f,
}

@vertex fn patch_vertex(@location(0) corner: vec3f) -> PatchVertex {
    let clip = projection * vec4f(corner, 0.0);
    return PatchVertex(vec4f(clip.xy, 0.5 * clip.w, clip.w), corner);
}

@fragment fn patch_fragment(input: PatchVertex) -> @location(0) vec4f {
    let depth = textureLoad(scene_depth, vec2i(input.position.xy), 0).r;
    let end = max(0.0, 1.0 - 2.0 * depth);
    // Fog attenuates this Sun along the ray; its own emission is already in the scene.
    return vec4f(integrate_medium(vec3f(0.0), input.ray, end, false), 0.0);
}
