enable wgpu_ray_query;

@group(0) @binding(0) var<storage, read_write> results: vec4u;
@group(1) @binding(0) var scene: acceleration_structure;

fn trace(mask: u32, x: f32) -> vec2u {
    var query: ray_query;
    rayQueryInitialize(&query, scene, RayDesc(0u, mask, 0.0, 10.0,
        vec3f(x, 0, 0), vec3f(0, 0, 1)));
    while rayQueryProceed(&query) {}
    let hit = rayQueryGetCommittedIntersection(&query);
    if hit.kind == RAY_QUERY_INTERSECTION_NONE {
        return vec2u(0xffffffffu, 0u);
    }
    return vec2u(hit.instance_custom_data, bitcast<u32>(hit.t));
}

@compute @workgroup_size(1)
fn probe() {
    let nearest = trace(3u, 4.0);
    let far_only = trace(2u, 4.0);
    let miss = trace(3u, 0.0);
    results = vec4u(nearest, far_only.x, miss.x);
}
