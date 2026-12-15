struct Uniforms { screen: vec4<f32> };
@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var atlas: texture_2d<f32>;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

// One instanced quad per glyph or solid rect. uv is in atlas texels; solid rects sample the white texel at (0, 0).
@vertex
fn vs(@builtin(vertex_index) vi: u32, @location(0) rect: vec4<f32>, @location(1) uv: vec4<f32>, @location(2) color: vec4<f32>) -> VOut {
    let corner = vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
    let p = rect.xy + corner * rect.zw;
    var o: VOut;
    o.pos = vec4<f32>(p.x / u.screen.x * 2.0 - 1.0, 1.0 - p.y / u.screen.y * 2.0, 0.0, 1.0);
    o.uv = uv.xy + corner * uv.zw;
    o.color = color;
    return o;
}

@fragment
fn fs(in: VOut) -> @location(0) vec4<f32> {
    // Mask glyphs are white texels tinted by the color; emoji texels carry their own color.
    let t = textureLoad(atlas, vec2<i32>(in.uv), 0);
    return vec4<f32>(in.color.rgb * t.rgb, in.color.a * t.a);
}
