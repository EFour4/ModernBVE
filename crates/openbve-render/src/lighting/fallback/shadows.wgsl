// All shadow writers target independent texels through unsigned max.
// Positive IEEE-754 bit patterns order like floats in [0, 1].
@group(0) @binding(0) var<storage, read_write> words: array<atomic<u32>>;
fn load(i:u32)->u32 { return atomicLoad(&words[i]); }
fn frame(i:u32)->u32 { return load(load(0)+i); }
fn light(i:u32)->u32 { return load(frame(16)+i); }
fn column(i:u32)->vec4f {
    return bitcast<vec4f>(vec4u(load(i),load(i+1),load(i+2),load(i+3)));
}
fn matrix(i:u32)->mat4x4f {
    return mat4x4f(column(i),column(i+4),column(i+8),column(i+12));
}
fn det(a:vec2f,b:vec2f)->f32 { return a.x*b.y-b.x*a.y; }

fn mask_alpha(offset:u32, uv:vec2f)->f32 {
    if offset==0 {return 1.;}
    let i=frame(19)+offset-1;
    let size=vec2u(load(i),load(i+1));
    let xy=min(vec2u(uv*vec2f(size)),size-vec2u(1u));
    let pixel=xy.y*size.x+xy.x;
    return f32((load(i+2+pixel/32)>>(pixel%32))&1u);
}

fn cutout_alpha(m:u32, tc:vec2f)->f32 {
    let flags=load(m+2);
    let shifted=tc+bitcast<vec2f>(vec2u(load(m+3),load(m+4)));
    let uv=select(saturate(shifted),fract(shifted),(vec2u(flags)&vec2u(1,2))!=vec2u(0));
    let day=mask_alpha(load(m+8),uv);
    if load(m+1)==0 {return day;}
    let blend=bitcast<f32>(load(m+5));
    let night=mask_alpha(load(m+9),uv)*blend;
    return day*select(1.-night,1.-blend,(flags&16u)!=0)+night;
}

// The atomic storage binding precludes reusing sample.wgsl directly.
// Decode just the mode-6 alpha endpoints, p-bits and selector. BC4
// and BC5 have implicit alpha one.
fn mip_alpha(mip:u32, uv:vec2f)->f32 {
    if mip==0 || load(mip+2)!=7 { return 1.; }
    let size=vec2u(load(mip),load(mip+1));
    let xy=min(vec2u(fract(uv)*vec2f(size)),size-vec2u(1u));
    let block=mip+3+4*((xy.y/4)*((size.x+3)/4)+xy.x/4);
    let packed=load(block+1);
    let a=((packed>>16u)&254u)|(packed>>31u);
    let b=((packed>>23u)&254u)|(load(block+2)&1u);
    let i=(xy.x%4)+4*(xy.y%4);
    var idx=(load(block+2+i/8)>>((i%8)*4u))&15u;
    if i==0 { idx>>=1u; }
    let weights=array<u32,16>(0u,4u,9u,13u,17u,21u,26u,30u,34u,38u,43u,47u,51u,55u,60u,64u);
    let w=weights[idx];
    return f32((a*(64-w)+b*w+32)/64)/255.;
}

@compute @workgroup_size(8,8)
fn clear_shadows(@builtin(global_invocation_id) id:vec3u){
    let res=light(8);
    if id.x<res && id.y<res {
        atomicStore(&words[light(7)+(id.z*res+id.y)*res+id.x],0u);
    }
}

fn paint(record:u32,material:u32,surface:u32,base:u32,va:u32,vb:u32,vc:u32,
    a:vec3f,b:vec3f,c:vec3f,area:f32,lo:vec2u,span:vec2u,first:u32,end:u32,stride:u32){
    let res=light(8);
    for(var pixel=first;pixel<end;pixel+=stride){
        let x=lo.x+pixel%span.x;
        let y=lo.y+pixel/span.x;
        let p=vec2f(f32(x),f32(y))+0.5;
        let u=det(p-a.xy,c.xy-a.xy)/area;
        let v=det(b.xy-a.xy,p-a.xy)/area;
        let w=vec3f(1.-u-v,u,v);
        if any(w<vec3f(0.)) { continue; }
        let z=dot(w,vec3f(a.z,b.z,c.z));
        if z<=0. || z>1. { continue; }
        if surface==1 {
            let uv=mat3x2f(column(va+5).yz,column(vb+5).yz,column(vc+5).yz)*w;
            let alpha=dot(vec3f(f32(load(va+8)>>24u),f32(load(vb+8)>>24u),
                f32(load(vc+8)>>24u)),w)/255.;
            let mask=mip_alpha(load(record+4),uv)*cutout_alpha(material,uv);
            if alpha*unpack4x8unorm(load(record+3)).a*mask<=0.5 {continue;}
        }
        atomicMax(&words[base+y*res+x],bitcast<u32>(z));
    }
}

// One wave cooperatively rasterizes a meshlet. A nearby wall can
// cover a whole cascade and must not serialize a wave of tiny casters.
@compute @workgroup_size(32)
fn shadows(@builtin(workgroup_id) group:vec3u, @builtin(local_invocation_index) lane:u32){
    let id=vec3u(group.x+65535u*group.z,group.y,0u);
    if id.x>=load(3) { return; }
    let record=frame(2)+5*id.x;
    let surface=load(record+2);
    let material=frame(17)+10*id.x;
    if surface==2 || (load(material+2)&32u)!=0 { return; }
    // Use candidates, including offscreen and camera-occluded casters.
    let bounds=48+17*id.x;
    let sun=matrix(light(6)+4+18*id.y);
    let low=column(bounds).xyz;
    let high=column(bounds+3).xyz;
    let center=(sun*vec4f(0.5*(low+high),1.)).xyz;
    let extent=0.5*(high-low);
    let radius=abs(sun[0].xyz)*extent.x+abs(sun[1].xyz)*extent.y+abs(sun[2].xyz)*extent.z;
    if any(center.xy+radius.xy<vec2f(-0.0001)) || any(center.xy-radius.xy>vec2f(1.0001)) ||
        (frame(73)!=0u && (center.z+radius.z< -0.0001 || center.z-radius.z>1.0001)) {return;}
    let draw=bounds+12;
    let indices=frame(1)+load(draw+2);
    let vertices=frame(0);
    let count=load(draw);
    let mvp=sun*matrix(load(record));
    let res=light(8);
    // Keep the vehicle silhouette. Omit sub-texel fittings only in the
    // outer cascades, including the interior of scripted consists.
    if id.y>=2u && id.x>=frame(78) && max(radius.x,radius.y)*2.*f32(res)<1. {return;}
    let base=light(7)+id.y*res*res;
    let scale=vec3f(f32(res),f32(res),1.);
    // Distant small meshlets often have more triangles than covered
    // samples. Give each lane its own triangle there, keeping the full
    // wave on a single wall triangle for large projections.
    let tiny=max(radius.x,radius.y)*f32(res)<12. && count>=12u;
    let lanes=select(32u,1u,tiny);
    for(var i=select(0u,lane*3u,tiny);i<count;i+=select(3u,96u,tiny)){
        let va=vertices+9*load(indices+i);
        let vb=vertices+9*load(indices+i+1);
        let vc=vertices+9*load(indices+i+2);
        let a=(mvp*vec4f(column(va).xyz,1.)).xyz*scale;
        let b=(mvp*vec4f(column(vb).xyz,1.)).xyz*scale;
        let c=(mvp*vec4f(column(vc).xyz,1.)).xyz*scale;
        let area=det(b.xy-a.xy,c.xy-a.xy);
        // Both windings cast (AddFace2 sheets). Reject only degenerate area.
        if abs(area)<1e-9 { continue; }
        let lo=vec2u(clamp(floor(min(a.xy,min(b.xy,c.xy))),vec2f(0.),scale.xy));
        let hi=vec2u(clamp(ceil(max(a.xy,max(b.xy,c.xy))),vec2f(0.),scale.xy));
        let span=hi-lo;
        let pixels=span.x*span.y;
        if !tiny && pixels>8192u && res>=1024u {
            // Distribute a wall or roof across independent workgroups. A
            // full list falls back to exact inline coverage for that strip.
            for(var first=lane*1024u;first<pixels;first+=32768u){
                let slot=atomicAdd(&words[load(0)+80],1u);
                if slot<65536u {
                    let entry=frame(79)+4u*slot;
                    atomicStore(&words[entry],id.x);
                    atomicStore(&words[entry+1],id.y);
                    atomicStore(&words[entry+2],indices+i);
                    atomicStore(&words[entry+3],first);
                } else {
                    paint(record,material,surface,base,va,vb,vc,a,b,c,area,lo,span,first,min(first+1024u,pixels),1u);
                }
            }
        } else {
            paint(record,material,surface,base,va,vb,vc,a,b,c,area,lo,span,lane%lanes,pixels,lanes);
        }
    }
}

@compute @workgroup_size(128)
fn shadow_strips(@builtin(workgroup_id) group:vec3u, @builtin(local_invocation_index) lane:u32){
    let count=min(frame(80),65536u);
    for(var slot=group.x;slot<count;slot+=4096u) {
        let entry=frame(79)+4u*slot;
        let draw=load(entry);
        let cascade=load(entry+1);
        let indices=load(entry+2);
        let first=load(entry+3);
        let record=frame(2)+5u*draw;
        let mvp=matrix(light(6)+4+18*cascade)*matrix(load(record));
        let vertices=frame(0);
        let res=light(8);
        let scale=vec3f(f32(res),f32(res),1.);
        let va=vertices+9*load(indices);
        let vb=vertices+9*load(indices+1);
        let vc=vertices+9*load(indices+2);
        let a=(mvp*vec4f(column(va).xyz,1.)).xyz*scale;
        let b=(mvp*vec4f(column(vb).xyz,1.)).xyz*scale;
        let c=(mvp*vec4f(column(vc).xyz,1.)).xyz*scale;
        let area=det(b.xy-a.xy,c.xy-a.xy);
        let lo=vec2u(clamp(floor(min(a.xy,min(b.xy,c.xy))),vec2f(0.),scale.xy));
        let hi=vec2u(clamp(ceil(max(a.xy,max(b.xy,c.xy))),vec2f(0.),scale.xy));
        let span=hi-lo;
        paint(record,frame(17)+10u*draw,load(record+2),light(7)+cascade*res*res,va,vb,vc,a,b,c,area,lo,span,
            first+lane,min(first+1024u,span.x*span.y),128u);
    }
}
