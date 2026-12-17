// The same opaque indexed triangle is instanced at two different distances.
// For DX12, consume the actual descriptor heap slot allocated by the builder.
RWByteAddressBuffer results : register(u0);

uint2 trace(RaytracingAccelerationStructure world, uint mask, float x) {
    RayDesc ray;
    ray.Origin = float3(x, 0, 0);
    ray.Direction = float3(0, 0, 1);
    ray.TMin = 0;
    ray.TMax = 10;
    RayQuery<RAY_FLAG_NONE> query;
    query.TraceRayInline(world, RAY_FLAG_NONE, mask, ray);
    while (query.Proceed()) {}
    if (query.CommittedStatus() == COMMITTED_TRIANGLE_HIT) {
        return uint2(query.CommittedInstanceID(), asuint(query.CommittedRayT()));
    }
    return uint2(0xffffffffu, 0);
}

[numthreads(1, 1, 1)]
void probe() {
    RaytracingAccelerationStructure scene = ResourceDescriptorHeap[results.Load(0)];
    uint2 nearest = trace(scene, 3, 4.0);
    uint2 farOnly = trace(scene, 2, 4.0);
    uint2 miss = trace(scene, 3, 0.0);
    results.Store4(0, uint4(nearest, farOnly.x, miss.x));
}
