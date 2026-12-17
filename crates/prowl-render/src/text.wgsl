struct Uniforms { screen: vec4<f32> };
@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var atlas: texture_2d<f32>;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    // A rounded solid rect: the point inside it, and its size and corner radius (zero: none).
    @location(2) local: vec2<f32>,
    @location(3) @interpolate(flat) box: vec3<f32>,
};

// One instanced quad per glyph or solid rect. uv is in atlas texels; solid rects sample the white texel at (0, 0).
// A solid rect with uv.w < 0 has rounded corners of radius -uv.w.
@vertex
fn vs(@builtin(vertex_index) vi: u32, @location(0) rect: vec4<f32>, @location(1) uv: vec4<f32>, @location(2) color: vec4<f32>) -> VOut {
    let corner = vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
    let p = rect.xy + corner * rect.zw;
    var o: VOut;
    o.pos = vec4<f32>(p.x / u.screen.x * 2.0 - 1.0, 1.0 - p.y / u.screen.y * 2.0, 0.0, 1.0);
    o.uv = uv.xy + corner * uv.zw;
    o.color = color;
    o.local = corner * rect.zw;
    o.box = vec3<f32>(rect.zw, max(-uv.w, 0.0));
    if uv.w < 0.0 {
        o.uv = vec2<f32>(0.0, 0.0);
    }
    return o;
}

@fragment
fn fs(in: VOut) -> @location(0) vec4<f32> {
    // Mask glyphs are white texels tinted by the color; emoji texels carry their own color.
    let t = textureLoad(atlas, vec2<i32>(in.uv), 0);
    var a = 1.0;
    if in.box.z > 0.0 {
        // Signed distance to the rounded rect's edge, antialiased over a pixel.
        let half = in.box.xy * 0.5;
        let q = abs(in.local - half) - half + vec2<f32>(in.box.z);
        let d = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - in.box.z;
        a = clamp(0.5 - d, 0.0, 1.0);
    }
    return vec4<f32>(in.color.rgb * t.rgb, in.color.a * t.a * a);
}
