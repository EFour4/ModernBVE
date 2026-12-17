// Five-word VkDrawIndexedIndirectCommand records, then one GPU counter.
@group(0) @binding(0) var<storage, read_write> batch: array<u32>;

@compute @workgroup_size(64)
fn mask(@builtin(global_invocation_id) id: vec3u, @builtin(num_workgroups) groups: vec3u) {
    let end = arrayLength(&batch) - 1u;
    let count = batch[end];
    for (var i = id.x; i < end / 5u; i += groups.x * 64u) {
        if i >= count {
            batch[5u * i + 1u] = 0u;
        }
    }
}
