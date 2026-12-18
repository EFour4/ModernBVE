// Offsets are in u32 words in the renderer's storage buffer. The SDK
// textures never cross the PCIe bus. The HUD is composited afterwards.
cbuffer Layout : register(b0) {
    uint2 inputSize;
    uint2 displaySize;
    uint colorBase, depthBase, motionBase, outputBase;
    uint rayReconstruction, sdrHudless, sharpness;
};
RWByteAddressBuffer storage : register(u0);
RWTexture2D<float4> color : register(u1);
RWTexture2D<float> depth : register(u2);
RWTexture2D<float2> motion : register(u3);
RWTexture2D<float4> outputImage : register(u4);
RWTexture2D<float4> diffuseGuide : register(u5);
RWTexture2D<float4> specularGuide : register(u6);
RWTexture2D<float4> normalGuide : register(u7);
RWTexture2D<float> distanceGuide : register(u8);
RWTexture2D<float4> hudless : register(u9);
uint word(uint i) {return storage.Load(4*i);}
float3 decode(float3 c) {
    return select(c<=0.04045,c/12.92,pow((c+0.055)/1.055,2.4));
}
[numthreads(8,8,1)]
void unpack(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= inputSize)) return;
    uint i=id.y*inputSize.x+id.x;
    uint rgba=storage.Load(4*(colorBase+i));
    if ((rgba>>24)==0) rgba=0xffedc594;
    float3 rgb=float3((rgba>>uint3(0,8,16))&255)/255.0;
    if(rayReconstruction) {
        // See LightingPlan::pack and the noisy WGSL entry. Only the
        // reconstruction modes preserve the original raster albedo.
        uint light=word(word(0)+16);
        uint g=word(light+1)+8*i;
        uint hdr=word(light+18)+4*i;
        color[id.xy]=float4(asfloat(storage.Load3(4*hdr)),1.);
        float3 p=asfloat(storage.Load3(4*g));
        float3 n=asfloat(storage.Load3(4*(g+4)));
        bool surface=word(depthBase+i)!=0 && dot(n,n)>0.;
        n=surface ? normalize(n):float3(0,0,1);
        float rough=surface?saturate(asfloat(word(g+7))):1.;
        float cosine=saturate(dot(n,-p)*rsqrt(max(1e-12,dot(p,p))));
        // Same dielectric Fresnel and lobe strength as inline.wgsl.
        float spec=(0.04+0.96*pow(1.-cosine,5.))*saturate(1.-rough/0.45);
        diffuseGuide[id.xy]=float4(surface?decode(rgb):float3(0,0,0),1.);
        specularGuide[id.xy]=float4(spec,spec,spec,1.);
        normalGuide[id.xy]=float4(n,rough);
        distanceGuide[id.xy]=asfloat(word(hdr+3));
    } else color[id.xy]=float4(rgb,1.);
    depth[id.xy]=asfloat(storage.Load(4*(depthBase+i)));
    motion[id.xy]=asfloat(storage.Load2(4*(motionBase+2*i)));
}
[numthreads(8,8,1)]
void pack(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= displaySize)) return;
    float3 rgb=saturate(outputImage[id.xy].rgb);
    if (sharpness!=0) {
        int2 p=id.xy, hi=displaySize-1;
        float3 a=outputImage[max(p-int2(1,0),0)].rgb;
        float3 b=outputImage[min(p+int2(1,0),hi)].rgb;
        float3 c=outputImage[max(p-int2(0,1),0)].rgb;
        float3 d=outputImage[min(p+int2(0,1),hi)].rgb;
        rgb=saturate(rgb+clamp(rgb-(a+b+c+d)*0.25,-0.12,0.12)*float(sharpness)*0.01);
    }
    if(rayReconstruction) rgb=select(rgb<=0.0031308,rgb*12.92,1.055*pow(rgb,1./2.4)-0.055);
    if(sdrHudless) hudless[id.xy]=float4(rgb,1.);
    uint3 c=uint3(0.5+255.0*saturate(rgb));
    storage.Store(4*(outputBase+id.y*displaySize.x+id.x),0xff000000|c.x|(c.y<<8)|(c.z<<16));
}
