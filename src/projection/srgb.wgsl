fn encode_srgb(linear: vec3<f32>) -> vec3<f32> {
    return select(12.92*linear, 1.055*pow(linear,vec3<f32>(1.0/2.4))-0.055, linear > vec3<f32>(0.0031308));
}
