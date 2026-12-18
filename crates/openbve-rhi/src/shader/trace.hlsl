RWByteAddressBuffer data : register(u0);
cbuffer RayBindings : register(b1) { uint tlasIndex; };

// Identical frame layout and level-zero alpha test to trace.wgsl.
uint word(uint i) { return data.Load(4*i); }
uint frame(uint slot) { return word(word(0)+slot); }
float alpha(uint mask, float2 uv,bool filtered) {
    if (!mask) return 1;
    uint i=frame(19)+mask-1;
    uint2 size=data.Load2(4*i);
    if(filtered) {
        float2 texel=uv*size-0.5;
        float2 f=frac(texel);
        float coverage=0.;
        [unroll] for(uint j=0;j<4;j++){
            int2 o=int2(j&1,j>>1);
            uint2 q=clamp(int2(floor(texel))+o,0,int2(size)-1);
            uint p=q.y*size.x+q.x;
            float2 w=lerp(1.-f,f,float2(o));
            coverage+=w.x*w.y*float((word(i+2+p/32)>>(p%32))&1);
        }
        return coverage;
    }
    uint2 xy=min(uint2(uv*size),size-1);
    uint p=xy.y*size.x+xy.x;
    return float((word(i+2+p/32)>>(p%32))&1);
}
float3 uva(uint v) {
    uint i=frame(0)+9*v;
    return float3(asfloat(data.Load2(4*(i+6))),float(word(i+8)>>24)/255.);
}
bool covered(uint id,uint primitive,float2 bary,bool filtered) {
    if (id>=word(3) || word(0)==0) return false;
    uint i=frame(1)+word(48+17*id+14)+3*primitive;
    float3 t=uva(word(i))*(1.-bary.x-bary.y)+uva(word(i+1))*bary.x+uva(word(i+2))*bary.y;
    uint m=frame(17)+10*id, flags=word(m+2);
    float2 shifted=t.xy+asfloat(data.Load2(4*(m+3)));
    float2 uv=float2((flags&1)?frac(shifted.x):saturate(shifted.x),
                     (flags&2)?frac(shifted.y):saturate(shifted.y));
    float mask=alpha(word(m+8),uv,filtered);
    if (word(m+1)!=0) {
        float blend=asfloat(word(m+5));
        float night=alpha(word(m+9),uv,filtered)*blend;
        mask=mask*((flags&16)?1.-blend:1.-night)+night;
    }
    return t.z*(float(word(frame(2)+5*id+3)>>24)/255.)*mask>0.5;
}

uint4 trace(RaytracingAccelerationStructure scene, float4 a, float4 b, uint flags) {
    if (a.w>=0 && b.w>a.w && b.w<=1e30 && all(abs(a.xyz)<=1e30) && all(abs(b.xyz)<=1e30)) {
        RayDesc ray;
        ray.Origin = a.xyz;
        ray.TMin = a.w;
        ray.Direction = b.xyz;
        ray.TMax = b.w;
        RayQuery<RAY_FLAG_NONE> query;
        query.TraceRayInline(scene, flags, 255, ray);
        // No traversal-order-dependent budget for rejected alpha texels.
        uint remaining=0;
        if(word(14)==0x80000004u && flags==RAY_FLAG_ACCEPT_FIRST_HIT_AND_END_SEARCH) remaining=frame(59);
        while (query.Proceed()) {
            if (query.CandidateType()==CANDIDATE_NON_OPAQUE_TRIANGLE &&
                covered(query.CandidateInstanceID(),query.CandidatePrimitiveIndex(),query.CandidateTriangleBarycentrics(),remaining>0)) {
                query.CommitNonOpaqueTriangleHit();
            }
            remaining-=min(remaining,1u);
        }
        if (query.CommittedStatus() == COMMITTED_TRIANGLE_HIT) {
            uint2 bary=uint2(saturate(query.CommittedTriangleBarycentrics())*65535.+0.5);
            return uint4(query.CommittedInstanceID(), asuint(query.CommittedRayT()), query.CommittedPrimitiveIndex(),bary.x|(bary.y<<16));
        }
    }
    return uint4(0xffffffffu, 0, 0, 0);
}

uint reflected(uint4 hit) {
    uint id=hit.x;
    if(id>=word(3)) return 0xffffffffu;
    uint color=word(frame(2)+5*id+3)&0xffffffu;
    uint m=frame(17)+10*id,flags=word(m+2),tile=flags>>8;
    if(tile==0) return color;
    float2 bary=float2(hit.w&65535,hit.w>>16)/65535.;
    uint i=frame(1)+word(48+17*id+14)+3*hit.z;
    float2 tc=uva(word(i)).xy*(1.-bary.x-bary.y)+uva(word(i+1)).xy*bary.x+uva(word(i+2)).xy*bary.y+asfloat(data.Load2(4*(m+3)));
    uint2 xy=min(uint2(16.*float2((flags&1)?frac(tc.x):saturate(tc.x),(flags&2)?frac(tc.y):saturate(tc.y))),15u);
    uint texel=word(frame(19)+(tile-1)*256+16*xy.y+xy.x);
    uint3 shift=uint3(0,8,16);
    uint3 rgb=(((color>>shift)&255)*((texel>>shift)&255))/255;
    return rgb.x|(rgb.y<<8)|(rgb.z<<16);
}

// Match trace.wgsl. Generate the same two solar samples, cosine hemisphere
// and glossy lobe at the point of use, so origins and directions stay local.
float random01(uint k) {
    uint v=k*747796405u+2891336453u;
    v=((v>>((v>>28u)+4u))^v)*277803737u;
    return float((v>>22u)^v)/4294967296.;
}
float3 disk(float3 n,uint k) {
    float3 axis=abs(n.x)>0.8 ? float3(0,1,0) : float3(1,0,0);
    float3 x=normalize(cross(axis,n));
    float angle=6.2831853*random01(k);
    return (cos(angle)*x+sin(angle)*cross(n,x))*sqrt(random01(k+1));
}
float3 load3f(uint i) {return asfloat(data.Load3(4*i));}
float3 hitNormal(uint id,uint primitive,float3 d) {
    uint i=frame(1)+word(48+17*id+14)+3*primitive;
    uint v=frame(0);
    float3 a=load3f(v+9*word(i)), b=load3f(v+9*word(i+1)), c=load3f(v+9*word(i+2));
    uint m=word(frame(2)+5*id);
    float3x3 axes=float3x3(load3f(m),load3f(m+4),load3f(m+8));
    float3 n=normalize(cross(mul(b-a,axes),mul(c-a,axes)));
    return dot(n,d)>0 ? -n : n;
}
uint shadow(RaytracingAccelerationStructure scene,float3 p,float3 sun) {
    return trace(scene,float4(p,0.0001),float4(sun,1000.),RAY_FLAG_ACCEPT_FIRST_HIT_AND_END_SEARCH).x;
}
float3 rgb(uint c) {return float3((c>>uint3(0,8,16))&255u)/255.;}
// Cosine-weighted Lambertian sampling cancels cos(theta)/pi against
// its PDF. Accumulate scene-linear radiance, including sun visibility
// at each intersection. The environment excludes the explicit solar disk.
float3 diffusePath(RaytracingAccelerationStructure scene,float3 p,float3 d,float3 sun,uint seed,uint light) {
    uint ambient=word(light+20);
    float3 sky=ambient?rgb(ambient):float3(0.5,0.6,0.75);
    float3 sunlight=ambient?rgb(word(light+21)):float3(0.75,0.75,0.75);
    float3 throughput=1., radiance=0.;
    [loop] for(uint j=0;j<frame(62);j++) {
        uint4 h=trace(scene,float4(p,0.0001),float4(d,min(asfloat(word(light+39)),asfloat(frame(64)))),RAY_FLAG_NONE);
        if(h.x>=word(3)) {
            radiance+=throughput*pow(sky,2.2);
            break;
        }
        float3 n=hitNormal(h.x,h.z,d);
        p+=d*asfloat(h.y)+n*0.0005;
        uint m=frame(17)+10*h.x;
        float3 emit=(word(m+2)&4u)?float3(1,1,1):rgb(word(m+7));
        if(word(light+23)==2 && word(word(light+24)+h.x)==5) emit=1.;
        throughput*=pow(rgb(reflected(h)),2.2);
        radiance+=throughput*emit;
        throughput*=1.-emit;
        if(!any(throughput>0.)) break;
        uint k=seed+6+j*4;
        float3 l=normalize(sun+0.00465*disk(sun,k));
        float cosine=saturate(dot(n,l));
        if(cosine>0. && shadow(scene,p,l)==0xffffffffu)
            radiance+=throughput*pow(sunlight,2.2)*cosine;
        float3 xy=disk(n,k+2);
        d=xy+n*sqrt(max(0.,1.-dot(xy,xy)));
    }
    return radiance;
}
void lighting(RaytracingAccelerationStructure scene,uint pixel,uint dst) {
    const uint miss=0xffffffffu;
    if (!word(frame(6)+pixel)) return;
    uint light=frame(16), g=word(light+1)+8*pixel;
    if ((word(g+3)&255u)==7u) return; // Interior uses its own lighting, no world rays.
    // The sky and fully emissive pixels have no diffuse response. Keep
    // tracing black glossy surfaces, which can still reflect their surroundings.
    float rough=asfloat(word(g+7));
    if ((word(frame(4)+pixel)&0xffffffu)==0 && rough>=asfloat(frame(65))) return;
    bool path=word(light+22)!=0;
    uint seed=(pixel*16+word(light+11))*(path?18:6);
    float3 pos=load3f(g), n=load3f(g+4), sun=load3f(light+2);
    // Match unpack4x8snorm in trace.wgsl, including signed byte extension.
    int3 packedFace=int3(word(g+3)<<16,word(g+3)<<8,word(g+3));
    float3 face=float3(packedFace>>24)/127.;
    float scale=min(0.002,0.000004*length(pos));
    float3 p=pos+(dot(face,n)<0.?-face:face)*(0.00225+scale);
    uint center=miss, soft=miss;
    if (frame(58) && dot(n,sun)>0.) {
        float cosine=dot(face,sun);
        float grazing=1.-saturate(abs(cosine));
        float3 origin=pos+(cosine<0.?-face:face)*(0.00225+scale+0.00075*grazing);
        float4 ray=float4(origin,0.0001+scale+0.0005*grazing);
        center=trace(scene,ray,float4(sun,1000.),RAY_FLAG_ACCEPT_FIRST_HIT_AND_END_SEARCH).x;
        soft=trace(scene,ray,float4(normalize(sun+0.00465*disk(sun,seed)),1000.),RAY_FLAG_ACCEPT_FIRST_HIT_AND_END_SEARCH).x;
    }
    data.Store2(dst,uint2(center,soft));
    float3 xy=disk(n,seed+2);
    float3 d=xy+n*sqrt(max(0.,1.-dot(xy,xy)));
    float occlusion=0.;
    uint rays=frame(60), samples=0;
    if(path) {
        float3 sum=0.;
        [loop] for(uint j=0;j<frame(63);j++){
            uint k=seed+j*73;
            float3 q=disk(n,k+2);
            sum+=diffusePath(scene,p,q+n*sqrt(max(0.,1.-dot(q,q))),sun,k,light);
        }
        data.Store3(dst+8,asuint(sum/float(frame(63))));
    } else {
        uint4 hit=trace(scene,float4(p,0.0001),float4(d,min(asfloat(word(light+39)),asfloat(frame(64)))),RAY_FLAG_NONE);
        if(rays) {
            samples=1;
            if(hit.x!=miss) occlusion=1.-smoothstep(0.,2.,asfloat(hit.y));
        }
        float lit=0.;
        if (hit.x < word(3)) {
            float3 normal=hitNormal(hit.x,hit.z,d);
            float cosine=saturate(dot(normal,sun));
            if(word(light+23)==2 && word(word(light+24)+hit.x)==5) lit=-1.;
            else if (cosine>0.) {
                float3 bounce=p+d*asfloat(hit.y)+normal*0.0005;
                if (shadow(scene,bounce,sun)==miss) lit=cosine;
            }
        }
        data.Store3(dst+8,uint3(reflected(hit),hit.y,asuint(lit)));
    }
    [loop] for(uint j=samples;j<rays;j++){
        float3 q=disk(n,seed+37+j*17);
        uint4 h=trace(scene,float4(p,0.0001),float4(q+n*sqrt(max(0.,1.-dot(q,q))),2.),RAY_FLAG_NONE);
        if(h.x!=miss) occlusion+=1.-smoothstep(0.,2.,asfloat(h.y));
    }
    data.Store((frame(66)+pixel)*4,asuint(1.-occlusion/float(max(rays,1u))));
    uint glossy=miss, distanceBits=0;
    if (rough<asfloat(frame(65))) {
        float3 r=reflect(normalize(pos),n);
        float3 lobe=normalize(r+rough*rough*disk(r,seed+4));
        if (dot(lobe,n)>0.) {
            uint4 h=trace(scene,float4(p,0.0001),float4(lobe,asfloat(word(light+39))),RAY_FLAG_NONE);
            glossy=reflected(h);
            // Shade the reflected surface with its own normal and visibility.
            if (word(light+23)==2 && h.x<word(3)) {
                uint mat=frame(17)+10*h.x;
                float3 normal=hitNormal(h.x,h.z,lobe);
                float3 hit=p+lobe*asfloat(h.y)+0.0005*normal;
                float lit=saturate(dot(normal,sun));
                if (lit>0. && shadow(scene,hit,sun)!=miss) lit=0.;
                float3 fill=rgb(word(light+20))*0.66;
                float3 lamp=rgb(word(mat+7));
                if ((word(mat+2)&4u) || word(word(light+24)+h.x)==5) lamp=1.;
                float3 shade=saturate(sqrt(fill*fill+lit*pow(rgb(word(light+21)),2.2))+lamp);
                uint3 c=uint3(round(rgb(glossy)*shade*255.));
                glossy=c.x|(c.y<<8)|(c.z<<16);
            }
            distanceBits=h.y;
        }
    }
    data.Store(dst+20,glossy);
    uint rr=word(light+18);
    if(rr) data.Store(4*(rr+4*pixel+3),distanceBits);
}

[numthreads(8,8,1)]
void trace_main(uint3 id : SV_DispatchThreadID) {
    uint bytes;
    data.GetDimensions(bytes);
    if (bytes < 64) return;
    uint w=data.Load(4), h=data.Load(8), count=data.Load(56), start=data.Load(60);
    if (id.x>=w || id.y>=h || count==0 || start<16 || start>=bytes/4) return;
    RaytracingAccelerationStructure scene = ResourceDescriptorHeap[tlasIndex];
    if (count==0x80000004u) {
        if ((bytes/4-start)/6/w>=h && word(0)!=0 && frame(16)!=0)
            lighting(scene,id.y*w+id.x,4*start+24*(id.y*w+id.x));
        return;
    }
    if ((bytes/4-start)/8/count/w<h) return;
    uint base=4*start+32*count*(id.y*w+id.x);
    for (uint k=0; k<count; ++k) {
        uint i=base+k*32;
        data.Store3(i, trace(scene,asfloat(data.Load4(i)),asfloat(data.Load4(i+16)),RAY_FLAG_NONE).xyz);
    }
}
