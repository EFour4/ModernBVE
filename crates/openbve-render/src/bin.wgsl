// One workgroup per meshlet. Append the late list to the early bins.
// Test homogeneous edges before appending, including eye-plane crossings.
@group(0) @binding(0) var<storage,read_write> words:array<atomic<u32>>;
fn read_word(i:u32)->u32 {return atomicLoad(&words[i]);}
fn column(i:u32)->vec4f {
    return bitcast<vec4f>(vec4u(read_word(i),read_word(i+1),read_word(i+2),read_word(i+3)));
}
fn matrix(i:u32)->mat4x4f {
    return mat4x4f(column(i),column(i+4),column(i+8),column(i+12));
}
fn store_clip(i:u32,v:vec4f) {
    atomicStore(&words[i],bitcast<u32>(v.x));
    atomicStore(&words[i+1],bitcast<u32>(v.y));
    atomicStore(&words[i+2],bitcast<u32>(v.z));
    atomicStore(&words[i+3],bitcast<u32>(v.w));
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
fn bins(id:u32,phase:u32,lane:u32) {
    // Share a single sampled pipeline and image allocation between the
    // visibility prepass and final shading. Dispatch barriers order this flag.
    if id==0 && lane==0 {atomicStore(&words[read_word(0)+18], phase);}
    if id>=read_word(3) {return;}
    let draw=read_word(6+phase)+id*5;
    if read_word(draw+1)==0 || lane>=read_word(draw)/3u {return;}
    let base=read_word(0);
    let records=read_word(base+2);
    let tiles=read_word(base+3);
    let vertices=read_word(base);
    let indices=read_word(base+1)+read_word(draw+2);
    let size=vec2u(read_word(1),read_word(2));
    let model=matrix(read_word(records+5*id));
    let mvp=matrix(select(16u,base+29,id>=read_word(base+28)))*model;
    let count=read_word(draw)/3;
    let columns=(size.x+7)/8;
    let tile_step=vec2f(16.,-16.)/vec2f(size);
    let half_tile=abs(tile_step)*0.501;
    let flags=read_word(read_word(base+17)+10*id+2);
    let winding=sign(dot(cross(model[0].xyz,model[1].xyz),model[2].xyz));
    let glass=select(0u,0x80000000u,read_word(records+5*id+2)==2u);
    let side=select(0u,select(0x40000000u,0x80000000u,winding<0.),
                    (flags&64u)!=0 && winding!=0.);
    // A reconstructed cab will be sampled again between input centres.
    let fine=id>=read_word(base+28) && read_word(base+74)>size.x;
    let inset=select(0.,0.5,read_word(base+22)==1u && !fine);
    let limit=read_word(base+24);
    for(var tri=lane;tri<count;tri+=64u){
        var low=vec2f(size);
        var high=vec2f(0.);
        var outside_near=true;
        var outside_far=true;
        var crosses_near=false;
        var clip:array<vec4f,3>;
        var vertex:array<u32,3>;
        for(var k=0u;k<3;k++){
            let v=vertices+9*read_word(indices+3*tri+k);
            let c=mvp*vec4f(column(v).xyz,1.);
            clip[k]=c;
            vertex[k]=v;
            outside_near=outside_near && c.z>c.w;
            outside_far=outside_far && c.z<0.;
            if c.z>c.w {
                crosses_near=true;
                continue;
            }
            let p=(c.xy/max(c.w,0.000001)*vec2f(0.5,-0.5)+0.5)*vec2f(size);
            low=min(low,p);
            high=max(high,p);
        }
        if outside_near || outside_far {continue;}
        // Bound the clipped polygon instead of scanning every tile for a
        // rail or tunnel segment crossing the eye plane. Reverse Z near is
        // z=w. Keep the original triangle for homogeneous coverage below.
        if crosses_near {
            for(var k=0u;k<3;k++){
                let u=clip[k];
                let v=clip[(k+1u)%3u];
                let du=u.w-u.z;
                let dv=v.w-v.z;
                if (du<0.)==(dv<0.) {continue;}
                let at_near=(u*dv-v*du)/(dv-du);
                let p=(at_near.xy/max(at_near.w,0.000001)*vec2f(0.5,-0.5)+0.5)*vec2f(size);
                // Allow for cancellation on long triangles.
                let guard=vec2f(size)*0.000002*(abs(u.w)+abs(v.w))/max(at_near.w,0.000001);
                low=min(low,p-guard);
                high=max(high,p+guard);
            }
        }
        if any(high+0.01<low) {continue;}
        // For a covered sample, the three edge weights must have the
        // same sign. In homogeneous space each weight is affine in NDC,
        // so its extremum over a tile is at a corner. Include a guard
        // band for rounding and leave final coverage to the rasterizer.
        let a=clip[0].xyw;
        let b=clip[1].xyw;
        let c=clip[2].xyw;
        // Repeated corners have no area. On hardware using fused math,
        // det(v,v) can round to a nonzero residue at every pixel in a tile.
        if all(a==b) || all(b==c) || all(c==a) {continue;}
        let bc=cross(b,c);
        let ca=cross(c,a);
        let ab=cross(a,b);
        let ex=vec3f(bc.x,ca.x,ab.x);
        let ey=vec3f(bc.y,ca.y,ab.y);
        let ez=vec3f(bc.z,ca.z,ab.z);
        let mag=max(abs(a),max(abs(b),abs(c)));
        let largest=max(mag.x,max(mag.y,mag.z));
        let eps=0.000002*largest*largest;
        if (flags&64u)!=0 && dot(a,bc)*winding>eps*largest {continue;}
        let radius=abs(ex)*half_tile.x+abs(ey)*half_tile.y+vec3f(eps);
        // In single-sample mode only pixel centers can be covered. Skip
        // distant slivers that fall entirely between rows or columns.
        let lo=ceil(low+inset-1.01);
        let hi=floor(high-inset+0.01);
        if any(hi<lo) || any(hi<vec2f(0.)) || any(lo>=vec2f(size)) {continue;}
        let first=vec2u(max(lo,vec2f(0.)))/8u;
        let last=min(vec2u(hi),size-vec2u(1))/8u;
        // A key stores the glass bit and either 18-bit clip index + 12-bit local box
        // or bit 30 followed by the original ordered draw/triangle pair.
        let order=(id<<8u)|tri;
        var key=order|0x40000000u;
        if read_word(base+23)<limit {
            let dst=atomicAdd(&words[base+23],16u);
            if dst<limit {
                atomicStore(&words[dst],order|side);
                atomicStore(&words[dst+1],vertex[0]);
                atomicStore(&words[dst+2],vertex[1]);
                atomicStore(&words[dst+3],vertex[2]);
                store_clip(dst+4,clip[0]);
                store_clip(dst+8,clip[1]);
                store_clip(dst+12,clip[2]);
                key=1u+(dst-read_word(base+47))/16u;
            }
        }
        // A wall spanning the viewport can cover tens of thousands of
        // tiles. Queue its exact edge equations for cooperative traversal.
        // A full queue falls back to normal insertion without losing keys.
        let span=last-first+vec2u(1);
        if span.x*span.y>64u {
            let slot=atomicAdd(&words[base+26+phase],1u);
            if slot<4096u {
                let dst=read_word(base+25)+slot*16u;
                store_clip(dst,vec4f(ex,radius.x));
                store_clip(dst+4,vec4f(ey,radius.y));
                store_clip(dst+8,vec4f(ez,radius.z));
                atomicStore(&words[dst+12],first.x|(first.y<<16u));
                atomicStore(&words[dst+13],span.x);
                atomicStore(&words[dst+14],span.x*span.y);
                // Wide keys conservatively cover every pixel in each tile.
                let full=select(0u,0x3f000000u,(key&0x40000000u)==0u);
                atomicStore(&words[dst+15],key|glass|full);
                continue;
            }
        }
        for(var y=first.y;y<=last.y;y++){
            for(var x=first.x;x<=last.x;x++){
                let p=vec2f(-1.,1.)+(vec2f(f32(x),f32(y))+0.5)*tile_step;
                let edge=ex*p.x+ey*p.y+ez;
                if any(edge < -radius) && any(edge > radius) {continue;}
                let bin=tiles+130*(y*columns+x);
                var packed=key|glass;
                if (key&0x40000000u)==0u {
                    let corner=vec2u(x,y)*8u;
                    let lower=max(corner,vec2u(max(lo,vec2f(0.))))-corner;
                    let upper=min(vec2u(hi)-corner,vec2u(7u));
                    packed|=(lower.x<<18u)|(lower.y<<21u)|(upper.x<<24u)|(upper.y<<27u);
                }
                insert_key(base,bin,packed);
            }
        }
    }
}
@compute @workgroup_size(64)
fn early(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_index) lane:u32){bins(id.x+65535u*id.y,0,lane);}
@compute @workgroup_size(64)
fn late(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_index) lane:u32){bins(id.x+65535u*id.y,1,lane);}

@compute @workgroup_size(128)
fn wide(@builtin(workgroup_id) group:vec3u,@builtin(local_invocation_index) lane:u32) {
    let base=read_word(0);
    if group.x>=read_word(base+26+read_word(base+18)) {return;}
    let dst=read_word(base+25)+group.x*16u;
    let ex=column(dst);
    let ey=column(dst+4);
    let ez=column(dst+8);
    let radius=vec3f(ex.w,ey.w,ez.w);
    let corner=read_word(dst+12);
    let first=vec2u(corner&65535u,corner>>16u);
    let width=read_word(dst+13);
    let area=read_word(dst+14);
    let key=read_word(dst+15);
    let tiles=read_word(base+3);
    let size=vec2u(read_word(1),read_word(2));
    let columns=(size.x+7u)/8u;
    let tile_step=vec2f(16.,-16.)/vec2f(size);
    for(var i=lane;i<area;i+=128u){
        let tile=first+vec2u(i%width,i/width);
        let p=vec2f(-1.,1.)+(vec2f(tile)+0.5)*tile_step;
        let edge=ex.xyz*p.x+ey.xyz*p.y+ez.xyz;
        if any(edge < -radius) && any(edge > radius) {continue;}
        insert_key(base,tiles+130u*(tile.y*columns+tile.x),key);
    }
}
