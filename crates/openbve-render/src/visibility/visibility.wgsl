// See visibility::prepare. Depth (including each mip) stores f32 bits.
@group(0) @binding(0) var<storage, read_write> data: array<u32>;

fn viewport() -> vec2u { return vec2u(data[1], data[2]); }
fn ceil_half(size: vec2u) -> vec2u { return (size + vec2u(1u)) / 2u; }
fn index(xy: vec2u, width: u32) -> u32 { return xy.x + xy.y * width; }

fn begin(phase: u32) {
    data[9] = phase;
    data[10] = data[4u + phase]; // source
    data[11] = data[8];          // destination
    data[12] = data[1];          // source width
    data[13] = data[2];          // source height
}

@compute @workgroup_size(1)
fn begin_early() { begin(0u); }

@compute @workgroup_size(1)
fn begin_late() { begin(1u); }

@compute @workgroup_size(1)
fn advance() {
    let size = ceil_half(vec2u(data[12], data[13]));
    data[10] = data[11];
    data[11] += size.x * size.y;
    data[12] = size.x;
    data[13] = size.y;
}

// Ceil dimensions and replicate odd edges so even a single clear border
// texel prevents a false occlusion. Zero is farthest in reverse Z.
@compute @workgroup_size(8, 8)
fn reduce(@builtin(global_invocation_id) id: vec3u) {
    let size = vec2u(data[12], data[13]);
    let next = ceil_half(size);
    if any(id.xy >= next) { return; }
    var farthest = 1.0;
    for (var i = 0u; i < 4u; i++) {
        let xy = min(2u * id.xy + vec2u(i & 1u, i >> 1u), size - vec2u(1u));
        let depth = bitcast<f32>(data[data[10] + index(xy, size.x)]);
        farthest = min(farthest, depth);
    }
    data[data[11] + index(id.xy, next.x)] = bitcast<u32>(farthest);
}

fn load3(base: u32) -> vec3f {
    return bitcast<vec3f>(vec3u(data[base], data[base + 1u], data[base + 2u]));
}

fn load4(base: u32) -> vec4f {
    return vec4f(load3(base), bitcast<f32>(data[base + 3u]));
}

struct Projection {
    outside: bool,
    low: vec2f,
    high: vec2f,
    nearest: f32,
}

fn project(bounds: u32, matrix: u32) -> Projection {
    let vp = mat4x4f(load4(matrix), load4(matrix + 4u), load4(matrix + 8u), load4(matrix + 12u));
    let low = load3(bounds);
    let high = load3(bounds + 3u);
    var lo = vec2f(1.0);
    var hi = vec2f(-1.0);
    var nearest = 0.0;
    var negative = vec3f(-1.0);
    var positive = vec3f(-1.0);
    for (var i = 0u; i < 8u; i++) {
        let xyz = select(low, high, (vec3u(i) & vec3u(1u, 2u, 4u)) != vec3u(0u));
        let p = vp * vec4f(xyz, 1.0);
        // Reject only when all corners miss the same clip half-space.
        let tolerance = vec3f(1e-6 * max(1.0, abs(p.w)));
        negative = max(negative, p.xyz + vec3f(p.w, p.w, 0.0) + tolerance);
        positive = max(positive, vec3f(p.w) - p.xyz + tolerance);
        if p.w <= 1e-6 {
            // An eye-plane crossing has no finite conservative rectangle.
            nearest = 1.0;
        } else {
            let ndc = p.xyz / p.w;
            lo = min(lo, ndc.xy);
            hi = max(hi, ndc.xy);
            nearest = max(nearest, ndc.z);
        }
    }
    return Projection(any(min(negative, positive) < vec3f(0.0)), lo, hi, nearest);
}

fn pixel(ndc: vec2f) -> vec2u {
    let uv = clamp(ndc * vec2f(0.5, -0.5) + vec2f(0.5), vec2f(0.0), vec2f(1.0));
    return min(vec2u(uv * vec2f(viewport())), viewport() - vec2u(1u));
}

fn hidden(box: Projection, phase: u32) -> bool {
    if box.outside || box.nearest >= 1.0 { return false; }
    var size = viewport();
    var lo = pixel(vec2f(box.low.x, box.high.y));
    var hi = pixel(vec2f(box.high.x, box.low.y));
    var base = data[4u + phase];
    var next = data[8];
    // Choose the finest level that covers the inclusive bounds with at
    // most four samples. Testing the center alone would miss depth holes.
    for (var level = 0u; level < 14u; level++) {
        if all(hi - lo <= vec2u(1u)) { break; }
        base = next;
        size = ceil_half(size);
        next += size.x * size.y;
        lo /= 2u;
        hi /= 2u;
    }
    for (var i = 0u; i < 4u; i++) {
        let xy = select(lo, hi, (vec2u(i) & vec2u(1u, 2u)) != vec2u(0u));
        let depth = bitcast<f32>(data[base + index(xy, size.x)]);
        if depth <= box.nearest + 1e-6 { return false; }
    }
    return true;
}

@compute @workgroup_size(64)
fn cull(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= data[3] { return; }
    let phase = data[9];
    let candidate = 48u + 17u * id.x;
    let output = data[6u + phase] + 5u * id.x;
    let draw = candidate + 12u;
    for (var i = 0u; i < 5u; i++) {
        data[output + i] = data[draw + i];
    }
    data[output + 1u] = 0u;
    if phase == 1u && data[data[6] + 5u * id.x + 1u] != 0u { return; }
    let current = project(candidate, 16u);
    if current.outside { return; }
    var bounds = current;
    if phase == 0u { bounds = project(candidate + 6u, 32u); }
    if !hidden(bounds, phase) {
        data[output + 1u] = data[draw + 1u];
    }
}
