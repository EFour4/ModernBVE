// D3D's SV_VertexID and SV_InstanceID omit draw offsets. Prefix each
// ExecuteIndirect record with the two root constants that restore WGSL IDs.
// The public UAV is limited to the five-word input region. Only this shader
// sees the seven-word destination records appended to the same allocation.
@group(0) @binding(0) var<storage, read_write> data: array<u32>;

@compute @workgroup_size(64)
fn repack(@builtin(global_invocation_id) gid: vec3u) {
    let i = gid.x + gid.y * 65535u * 64u;
    let count = arrayLength(&data) / 12u;
    if i >= count { return; }
    let src = i * 5u;
    let dst = count * 5u + i * 7u;
    data[dst] = data[src + 3u];
    data[dst + 1u] = data[src + 4u];
    for (var j = 0u; j < 5u; j++) {
        data[dst + 2u + j] = data[src + j];
    }
}
