enable wgpu_ray_query;
@group(0) @binding(0) var<storage,read_write> data:array<u32>;
@group(1) @binding(0) var scene:acceleration_structure;

// Non-opaque route BLAS use the same meshlet ordering, UV transform and
// level-zero coverage as raster shadow_depth.frag. Zero denotes no mask.
fn frame(slot:u32)->u32{return data[data[0]+slot];}
fn alpha(mask:u32,uv:vec2f)->f32{
    if mask==0u{return 1.;}
    let i=frame(19)+mask-1u;
    let size=vec2u(data[i],data[i+1]);
    let xy=min(vec2u(uv*vec2f(size)),size-vec2u(1u));
    let p=xy.y*size.x+xy.x;
    return f32((data[i+2+p/32]>>(p%32))&1u);
}
fn uva(v:u32)->vec3f{
    let i=frame(0)+9*v;
    return vec3f(bitcast<vec2f>(vec2u(data[i+6],data[i+7])),f32(data[i+8]>>24u)/255.);
}
fn covered(id:u32,primitive:u32,bary:vec2f)->bool{
    if id>=data[3] || data[0]==0u{return false;}
    let i=frame(1)+data[48+17*id+14]+3*primitive;
    let t=uva(data[i])*(1.-bary.x-bary.y)+uva(data[i+1])*bary.x+uva(data[i+2])*bary.y;
    let m=frame(17)+10*id;
    let flags=data[m+2];
    let shifted=t.xy+bitcast<vec2f>(vec2u(data[m+3],data[m+4]));
    let uv=select(saturate(shifted),fract(shifted),(vec2u(flags)&vec2u(1,2))!=vec2u(0));
    var mask=alpha(data[m+8],uv);
    if data[m+1]!=0u{
        let blend=bitcast<f32>(data[m+5]);
        let night=alpha(data[m+9],uv)*blend;
        mask=mask*select(1.-night,1.-blend,(flags&16u)!=0u)+night;
    }
    return t.z*unpack4x8unorm(data[frame(2)+5*id+3]).a*mask>0.5;
}

fn trace(i:u32)->vec3u {
    let a=bitcast<vec4f>(vec4u(data[i],data[i+1],data[i+2],data[i+3]));
    let b=bitcast<vec4f>(vec4u(data[i+4],data[i+5],data[i+6],data[i+7]));
    if a.w>=0. && b.w>a.w && b.w<=1e30 && all(abs(a.xyz)<=vec3f(1e30)) && all(abs(b.xyz)<=vec3f(1e30)) {
        var query:ray_query;
        rayQueryInitialize(&query,scene,RayDesc(0u,255u,a.w,b.w,a.xyz,b.xyz));
        while rayQueryProceed(&query) {
            let candidate=rayQueryGetCandidateIntersection(&query);
            if candidate.kind==RAY_QUERY_INTERSECTION_TRIANGLE &&
                covered(candidate.instance_custom_data,candidate.primitive_index,candidate.barycentrics){
                rayQueryConfirmIntersection(&query);
            }
        }
        let hit=rayQueryGetCommittedIntersection(&query);
        if hit.kind!=RAY_QUERY_INTERSECTION_NONE {
            return vec3u(hit.instance_custom_data,bitcast<u32>(hit.t),hit.primitive_index);
        }
    }
    return vec3u(0xffffffffu,0u,0u);
}

@compute @workgroup_size(8,8)
fn trace_main(@builtin(global_invocation_id) id:vec3u) {
    let size=arrayLength(&data);
    if size<16 {return;}
    let w=data[1]; let h=data[2]; let count=data[14]; let start=data[15];
    if id.x>=w || id.y>=h || count==0 || start<16 || start>=size {return;}
    if (size-start)/8/count/w<h {return;}
    let base=start+8*count*(id.y*w+id.x);
    for(var k=0u;k<count;k++){
        let i=base+k*8;
        let result=trace(i);
        data[i]=result.x;
        data[i+1]=result.y; data[i+2]=result.z;
    }
}
