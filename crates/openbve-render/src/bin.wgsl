// One lane per visible meshlet. Append the late list to the early bins.
// Bounds crossing the eye plane take the conservative full-screen path.
@group(0) @binding(0) var<storage,read_write> words:array<atomic<u32>>;
fn read_word(i:u32)->u32 {return atomicLoad(&words[i]);}
fn column(i:u32)->vec4f {
    return bitcast<vec4f>(vec4u(read_word(i),read_word(i+1),read_word(i+2),read_word(i+3)));
}
fn matrix(i:u32)->mat4x4f {
    return mat4x4f(column(i),column(i+4),column(i+8),column(i+12));
}
// Each overflow node belongs to one writer. The raster dispatch starts
// after the UAV barrier, so it sees both the final head and every link.
fn insert_key(base:u32,bin:u32,key:u32) {
    let slot=atomicAdd(&words[bin],1u);
    if slot<128 {
        atomicStore(&words[bin+2+slot],key);
        return;
    }
    if slot>=0x80000000u {return;}
    let limit=read_word(base+21);
    if read_word(base+20)<limit {
        let node=atomicAdd(&words[base+20],2u);
        if node<limit {
            let previous=atomicExchange(&words[bin+1],node);
            atomicStore(&words[node],key);
            atomicStore(&words[node+1],previous);
            return;
        }
    }
    // An exhausted pool affects only tiles that actually lost entries.
    atomicOr(&words[bin],0x80000000u);
}
fn bins(id:u32,phase:u32) {
    // Share a single sampled pipeline and image allocation between the
    // visibility prepass and final shading. Dispatch barriers order this flag.
    if id==0 {atomicStore(&words[read_word(0)+18], phase);}
    if id>=read_word(3) {return;}
    let draw=read_word(6+phase)+id*5;
    if read_word(draw+1)==0 {return;}
    let base=read_word(0);
    let records=read_word(base+2);
    let tiles=read_word(base+3);
    let vertices=read_word(base);
    let indices=read_word(base+1)+read_word(draw+2);
    let size=vec2u(read_word(1),read_word(2));
    let mvp=matrix(16)*matrix(read_word(records+5*id));
    let count=read_word(draw)/3;
    let columns=(size.x+15)/16;
    for(var tri=0u;tri<count;tri++){
        var low=vec2f(size);
        var high=vec2f(0.);
        var outside_near=true;
        var outside_far=true;
        for(var k=0u;k<3;k++){
            let v=vertices+9*read_word(indices+3*tri+k);
            let c=mvp*vec4f(column(v).xyz,1.);
            outside_near=outside_near && c.z>c.w;
            outside_far=outside_far && c.z<0.;
            if c.w<=0.000001 {
                low=vec2f(0.);
                high=vec2f(size);
                continue;
            }
            let p=(c.xy/c.w*vec2f(0.5,-0.5)+0.5)*vec2f(size);
            low=min(low,p);
            high=max(high,p);
        }
        if outside_near || outside_far {continue;}
        let first=vec2u(max(low-0.01,vec2f(0.)))/16u;
        let last=min(vec2u(high+0.01),size-vec2u(1))/16u;
        for(var y=first.y;y<=last.y;y++){
            for(var x=first.x;x<=last.x;x++){
                let bin=tiles+130*(y*columns+x);
                insert_key(base,bin,(id<<8u)|tri);
            }
        }
    }
}
@compute @workgroup_size(64)
fn early(@builtin(global_invocation_id) id:vec3u){bins(id.x,0);}
@compute @workgroup_size(64)
fn late(@builtin(global_invocation_id) id:vec3u){bins(id.x,1);}
