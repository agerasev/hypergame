@group(0) @binding(0) var<uniform> projection: mat4x4f;
@group(1) @binding(0) var scene_color: texture_2d<f32>;
@group(1) @binding(1) var scene_depth: texture_2d<f32>;
override encode_display: bool = false;

struct ScreenVertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    @location(1) ray_near: vec3f,
}

@vertex fn screen_vertex(@builtin(vertex_index) i: u32) -> ScreenVertex {
    let uv = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    let ndc = uv * vec2f(2,-2) + vec2f(-1,1);
    let xy = ndc / vec2f(projection[0].x, projection[1].y);
    return ScreenVertex(vec4f(ndc, 0, 1), uv, vec3f(xy, -projection[3].z));
}

struct ScenePixel {
    @location(0) color: vec4f,
    @builtin(frag_depth) depth: f32,
}

@fragment fn present(input: ScreenVertex) -> ScenePixel {
    let pixel = vec2i(input.uv * vec2f(textureDimensions(scene_color)));
    let color = textureLoad(scene_color, pixel, 0);
    var rgb = color.rgb;
    if encode_display { rgb = encode_srgb(rgb); }
    // Restore the standard perspective depth for subsequent geometry on this target.
    var depth = textureLoad(scene_depth, pixel, 0).r;
    if depth <= 0.5 {
        let end = 1.0 - 2.0 * depth;
        let radius = (1.0 - end*end) / (1.0 + end*end); // tanh(distance)
        let near = input.ray_near.z * length(vec3f(input.ray_near.xy, 1.0));
        depth = max(0.0, 1.0 - near / radius);
    }
    return ScenePixel(vec4f(rgb, color.a), depth);
}
