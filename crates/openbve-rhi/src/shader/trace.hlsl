RWByteAddressBuffer data : register(u0);
cbuffer RayBindings : register(b1) { uint tlasIndex; };

// Identical frame layout and level-zero alpha test to trace.wgsl.
uint word(uint i) { return data.Load(4*i); }
uint frame(uint slot) { return word(word(0)+slot); }
float alpha(uint mask, float2 uv) {
    if (!mask) return 1;
    uint i=frame(19)+mask-1;
    uint2 size=data.Load2(4*i);
    uint2 xy=min(uint2(uv*size),size-1);
    uint p=xy.y*size.x+xy.x;
    return float((word(i+2+p/32)>>(p%32))&1);
}
float3 uva(uint v) {
    uint i=frame(0)+9*v;
    return float3(asfloat(data.Load2(4*(i+6))),float(word(i+8)>>24)/255.);
}
bool covered(uint id,uint primitive,float2 bary) {
    if (id>=word(3) || word(0)==0) return false;
    uint i=frame(1)+word(48+17*id+14)+3*primitive;
    float3 t=uva(word(i))*(1.-bary.x-bary.y)+uva(word(i+1))*bary.x+uva(word(i+2))*bary.y;
    uint m=frame(17)+10*id, flags=word(m+2);
    float2 shifted=t.xy+asfloat(data.Load2(4*(m+3)));
    float2 uv=float2((flags&1)?frac(shifted.x):saturate(shifted.x),
                     (flags&2)?frac(shifted.y):saturate(shifted.y));
    float mask=alpha(word(m+8),uv);
    if (word(m+1)!=0) {
        float blend=asfloat(word(m+5));
        float night=alpha(word(m+9),uv)*blend;
        mask=mask*((flags&16)?1.-blend:1.-night)+night;
    }
    return t.z*(float(word(frame(2)+5*id+3)>>24)/255.)*mask>0.5;
}

uint3 trace(RaytracingAccelerationStructure scene, uint i) {
    float4 a = asfloat(data.Load4(i));
    float4 b = asfloat(data.Load4(i+16));
    if (a.w>=0 && b.w>a.w && b.w<=1e30 && all(abs(a.xyz)<=1e30) && all(abs(b.xyz)<=1e30)) {
        RayDesc ray;
        ray.Origin = a.xyz;
        ray.TMin = a.w;
        ray.Direction = b.xyz;
        ray.TMax = b.w;
        RayQuery<RAY_FLAG_NONE> query;
        query.TraceRayInline(scene, RAY_FLAG_NONE, 255, ray);
        while (query.Proceed()) {
            if (query.CandidateType()==CANDIDATE_NON_OPAQUE_TRIANGLE &&
                covered(query.CandidateInstanceID(),query.CandidatePrimitiveIndex(),query.CandidateTriangleBarycentrics())) {
                query.CommitNonOpaqueTriangleHit();
            }
        }
        if (query.CommittedStatus() == COMMITTED_TRIANGLE_HIT)
            return uint3(query.CommittedInstanceID(), asuint(query.CommittedRayT()), query.CommittedPrimitiveIndex());
    }
    return uint3(0xffffffffu, 0, 0);
}

[numthreads(8,8,1)]
void trace_main(uint3 id : SV_DispatchThreadID) {
    uint bytes;
    data.GetDimensions(bytes);
    if (bytes < 64) return;
    uint w=data.Load(4), h=data.Load(8), count=data.Load(56), start=data.Load(60);
    if (id.x>=w || id.y>=h || count==0 || start<16 || start>=bytes/4) return;
    if ((bytes/4-start)/8/count/w<h) return;
    RaytracingAccelerationStructure scene = ResourceDescriptorHeap[tlasIndex];
    uint base=4*start+32*count*(id.y*w+id.x);
    for (uint k=0; k<count; ++k) {
        uint i=base+k*32;
        data.Store3(i, trace(scene,i));
    }
}
