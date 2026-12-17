// Portable decoder for the stream encoder's BC4, BC5 and BC7 mode 6.
// Fields are LSB-first. Only read a second word if the field straddles.
fn bc_field(base: u32, bit: u32, count: u32) -> u32 {
    let word = base + (bit >> 5u);
    let shift = bit & 31u;
    var v = data[word] >> shift;
    if (shift + count > 32u) {
        v |= data[word + 1u] << (32u - shift);
    }
    return v & ((1u << count) - 1u);
}

fn bc_red(base: u32, i: u32) -> f32 {
    let a = f32(data[base] & 255u);
    let b = f32((data[base] >> 8u) & 255u);
    let s = bc_field(base, 16u + 3u*i, 3u);
    if (s == 0u) { return a; }
    if (s == 1u) { return b; }
    return mix(a, b, f32(s-1u)/7.0);
}

fn bc_endpoint(base: u32, side: u32) -> vec4<u32> {
    let p = bc_field(base, 63u + side, 1u);
    let first = 7u + side*7u;
    let rgb = vec4<u32>(
        bc_field(base, first, 7u),
        bc_field(base, first + 14u, 7u),
        bc_field(base, first + 28u, 7u),
        bc_field(base, first + 42u, 7u));
    return rgb*2u + vec4<u32>(p);
}

fn bc_texel(offset: u32, xy: vec2<u32>) -> vec4<f32> {
    let kind = data[offset+2u];
    let block_id = (xy.y/4u)*((data[offset]+3u)/4u) + xy.x/4u;
    let base = offset + 3u + select(4u, 2u, kind==4u)*block_id;
    let i = (xy.y%4u)*4u + xy.x%4u;
    if (kind==7u) {
        let a = bc_endpoint(base, 0u);
        let b = bc_endpoint(base, 1u);
        var idx = bc_field(base, 64u + i*4u, 4u);
        if (i==0u) { idx >>= 1u; }
        let weights = array<u32,16>(0u,4u,9u,13u,17u,21u,26u,30u,34u,38u,43u,47u,51u,55u,60u,64u);
        let w = weights[idx];
        let v = a*(64u-w) + b*w + vec4<u32>(32u);
        return vec4<f32>(v / 64u)/255.0;
    }
    var green = 0.0;
    if (kind==5u) { green = bc_red(base+2u, i); }
    return vec4<f32>(bc_red(base,i), green, 0.0, 255.0)/255.0;
}

// Normalized repeat addressing, with texel centres at half-integers.
fn sample_mip(offset: u32, uv: vec2<f32>) -> vec4<f32> {
    let size = vec2<u32>(data[offset],data[offset+1u]);
    let xy = vec2<u32>(fract(uv)*vec2<f32>(size));
    return bc_texel(offset, min(xy,size-vec2<u32>(1u)));
}

fn filter_mip(offset: u32, uv: vec2<f32>) -> vec4<f32> {
    let size = vec2<u32>(data[offset],data[offset+1u]);
    let xy = fract(uv)*vec2<f32>(size) - 0.5;
    let f = fract(xy);
    let p = vec2<u32>(vec2<i32>(floor(xy))+vec2<i32>(size)) % size;
    let q = (p+vec2<u32>(1u)) % size;
    let a = mix(bc_texel(offset,p), bc_texel(offset,vec2<u32>(q.x,p.y)), f.x);
    let b = mix(bc_texel(offset,vec2<u32>(p.x,q.y)), bc_texel(offset,q), f.x);
    return mix(a,b,f.y);
}
