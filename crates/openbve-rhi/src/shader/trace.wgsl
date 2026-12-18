enable wgpu_ray_query;
@group(0) @binding(0) var<storage,read_write> data:array<u32>;
@group(1) @binding(0) var scene:acceleration_structure;

// Non-opaque route BLAS use the same meshlet ordering, UV transform and
// level-zero coverage as raster shadow_depth.frag. Zero denotes no mask.
fn frame(slot:u32)->u32{return data[data[0]+slot];}
fn alpha(mask:u32,uv:vec2f,filtered:bool)->f32{
    if mask==0u{return 1.;}
    let i=frame(19)+mask-1u;
    let size=vec2u(data[i],data[i+1]);
    if filtered {
        let texel=uv*vec2f(size)-0.5;
        let frac=fract(texel);
        var coverage=0.;
        for(var j=0u;j<4u;j++){
            let o=vec2i(i32(j&1u),i32(j>>1u));
            let q=vec2u(clamp(vec2i(floor(texel))+o,vec2i(0),vec2i(size)-1));
            let p=q.y*size.x+q.x;
            let w=select(1.-frac,frac,o!=vec2i(0));
            coverage+=w.x*w.y*f32((data[i+2+p/32]>>(p%32))&1u);
        }
        return coverage;
    }
    let xy=min(vec2u(uv*vec2f(size)),size-vec2u(1u));
    let p=xy.y*size.x+xy.x;
    return f32((data[i+2+p/32]>>(p%32))&1u);
}
fn uva(v:u32)->vec3f{
    let i=frame(0)+9*v;
    return vec3f(bitcast<vec2f>(vec2u(data[i+6],data[i+7])),f32(data[i+8]>>24u)/255.);
}
fn covered(id:u32,primitive:u32,bary:vec2f,filtered:bool)->bool{
    if id>=data[3] || data[0]==0u{return false;}
    let i=frame(1)+data[48+17*id+14]+3*primitive;
    let t=uva(data[i])*(1.-bary.x-bary.y)+uva(data[i+1])*bary.x+uva(data[i+2])*bary.y;
    let m=frame(17)+10*id;
    let flags=data[m+2];
    let shifted=t.xy+bitcast<vec2f>(vec2u(data[m+3],data[m+4]));
    let uv=select(saturate(shifted),fract(shifted),(vec2u(flags)&vec2u(1,2))!=vec2u(0));
    var mask=alpha(data[m+8],uv,filtered);
    if data[m+1]!=0u{
        let blend=bitcast<f32>(data[m+5]);
        let night=alpha(data[m+9],uv,filtered)*blend;
        mask=mask*select(1.-night,1.-blend,(flags&16u)!=0u)+night;
    }
    return t.z*unpack4x8unorm(data[frame(2)+5*id+3]).a*mask>0.5;
}

fn trace(a:vec4f,b:vec4f,flags:u32)->vec4u {
    if a.w>=0. && b.w>a.w && b.w<=1e30 && all(abs(a.xyz)<=vec3f(1e30)) && all(abs(b.xyz)<=vec3f(1e30)) {
        var query:ray_query;
        rayQueryInitialize(&query,scene,RayDesc(flags,255u,a.w,b.w,a.xyz,b.xyz));
        // Reject transparent texels until a real intersection or BVH
        // exhaustion. First-hit sun queries terminate on acceptance only.
        // Budget filtered layers only. Continue exact binary tests beyond
        // the budget so transparent texels never terminate the ray.
        var remaining=0u;
        if data[14]==0x80000004u && flags==4u {remaining=frame(59);}
        while rayQueryProceed(&query) {
            let candidate=rayQueryGetCandidateIntersection(&query);
            if candidate.kind==RAY_QUERY_INTERSECTION_TRIANGLE &&
                covered(candidate.instance_custom_data,candidate.primitive_index,candidate.barycentrics,remaining>0u){
                rayQueryConfirmIntersection(&query);
            }
            remaining-=min(remaining,1u);
        }
        let hit=rayQueryGetCommittedIntersection(&query);
        if hit.kind!=RAY_QUERY_INTERSECTION_NONE {
            return vec4u(hit.instance_custom_data,bitcast<u32>(hit.t),hit.primitive_index,pack2x16unorm(hit.barycentrics));
        }
    }
    return vec4u(0xffffffffu,0u,0u,0u);
}

fn reflected(hit:vec4u)->u32 {
    let id=hit.x;
    if id>=data[3] {return 0xffffffffu;}
    let color=data[frame(2)+5*id+3]&0xffffffu;
    let m=frame(17)+10*id;
    let flags=data[m+2];
    let tile=flags>>8u;
    if tile==0u {return color;}
    let bary=unpack2x16unorm(hit.w);
    let i=frame(1)+data[48+17*id+14]+3*hit.z;
    let tc=uva(data[i]).xy*(1.-bary.x-bary.y)+uva(data[i+1]).xy*bary.x+uva(data[i+2]).xy*bary.y+bitcast<vec2f>(vec2u(data[m+3],data[m+4]));
    let xy=min(vec2u(16.*select(saturate(tc),fract(tc),(vec2u(flags)&vec2u(1,2))!=vec2u(0))),vec2u(15));
    let texel=data[frame(19)+(tile-1)*256+16*xy.y+xy.x];
    let shift=vec3u(0,8,16);
    let rgb=(((vec3u(color)>>shift)&vec3u(255))*((vec3u(texel)>>shift)&vec3u(255)))/255u;
    return rgb.x|(rgb.y<<8u)|(rgb.z<<16u);
}

// Match trace.hlsl. Direction sampling uses exactly the same seeds for
// primary lighting and GI regardless of whether the surface sees the sun.
fn random01(k:u32)->f32 {
    var v=k*747796405u+2891336453u;
    v=((v>>((v>>28u)+4u))^v)*277803737u;
    return f32((v>>22u)^v)/4294967296.;
}
fn disk(n:vec3f,k:u32)->vec3f {
    let axis=select(vec3f(1,0,0),vec3f(0,1,0),abs(n.x)>0.8);
    let x=normalize(cross(axis,n));
    let angle=6.2831853*random01(k);
    return (cos(angle)*x+sin(angle)*cross(n,x))*sqrt(random01(k+1));
}
fn load3f(i:u32)->vec3f {
    return bitcast<vec3f>(vec3u(data[i],data[i+1],data[i+2]));
}
fn hit_normal(id:u32,primitive:u32,d:vec3f)->vec3f {
    let i=frame(1)+data[48+17*id+14]+3*primitive;
    let v=frame(0);
    let a=load3f(v+9*data[i]);
    let b=load3f(v+9*data[i+1]);
    let c=load3f(v+9*data[i+2]);
    let m=data[frame(2)+5*id];
    let axes=mat3x3f(load3f(m),load3f(m+4),load3f(m+8));
    let n=normalize(cross(axes*(b-a),axes*(c-a)));
    return select(n,-n,dot(n,d)>0.);
}
fn shadow(p:vec3f,sun:vec3f)->u32 {
    // RayFlagsTerminateOnFirstHitKHR still visits non-opaque candidates.
    return trace(vec4f(p,0.0001),vec4f(sun,1000.),4u).x;
}
// Match diffusePath in trace.hlsl. Sample a cosine hemisphere and the
// solar disk separately at each of three textured diffuse intersections.
fn diffuse_path(origin:vec3f,direction:vec3f,sun:vec3f,seed:u32,light:u32)->vec3f {
    var p=origin;
    var d=direction;
    let ambient=data[light+20];
    let sky=select(vec3f(0.5,0.6,0.75),unpack4x8unorm(ambient).rgb,ambient!=0u);
    let sunlight=select(vec3f(0.75),unpack4x8unorm(data[light+21]).rgb,ambient!=0u);
    var throughput=vec3f(1.);
    var radiance=vec3f(0.);
    for(var j=0u;j<frame(62);j++) {
        let h=trace(vec4f(p,0.0001),vec4f(d,min(bitcast<f32>(data[light+39]),bitcast<f32>(frame(64)))),0u);
        if h.x>=data[3] {
            radiance+=throughput*pow(sky,vec3f(2.2));
            break;
        }
        let n=hit_normal(h.x,h.z,d);
        p+=d*bitcast<f32>(h.y)+n*0.0005;
        let m=frame(17)+10*h.x;
        var emit=select(unpack4x8unorm(data[m+7]).rgb,vec3f(1.),(data[m+2]&4u)!=0u);
        if data[light+23]==2u && data[data[light+24]+h.x]==5u {emit=vec3f(1.);}
        throughput*=pow(unpack4x8unorm(reflected(h)).rgb,vec3f(2.2));
        radiance+=throughput*emit;
        throughput*=vec3f(1.)-emit;
        if !any(throughput>vec3f(0.)) {break;}
        let k=seed+6u+j*4u;
        let l=normalize(sun+0.00465*disk(sun,k));
        let cosine=saturate(dot(n,l));
        if cosine>0. && shadow(p,l)==0xffffffffu {
            radiance+=throughput*pow(sunlight,vec3f(2.2))*cosine;
        }
        let xy=disk(n,k+2u);
        d=xy+n*sqrt(max(0.,1.-dot(xy,xy)));
    }
    return radiance;
}
fn lighting(pixel:u32,dst:u32) {
    let miss=0xffffffffu;
    if data[frame(6)+pixel]==0u {return;}
    let light=frame(16);
    let g=data[light+1]+8*pixel;
    if (data[g+3]&255u)==7u {return;} // Interior uses its own lighting, no world rays.
    let rough=bitcast<f32>(data[g+7]);
    if (data[frame(4)+pixel]&0xffffffu)==0u && rough>=bitcast<f32>(frame(65)) {return;}
    let path=data[light+22]!=0u;
    let seed=(pixel*16+data[light+11])*select(6u,18u,path);
    let pos=load3f(g);
    let n=load3f(g+4);
    let sun=load3f(light+2);
    let face=unpack4x8snorm(data[g+3]>>8u).xyz;
    let scale=min(0.002,0.000004*length(pos));
    let p=pos+select(face,-face,dot(face,n)<0.)*(0.00225+scale);
    var center=miss;
    var soft=miss;
    if frame(58)!=0u && dot(n,sun)>0. {
        // A two-sided sheet can be wound either way. Bias into the
        // light-facing half-space, independently of its painted normals.
        let cosine=dot(face,sun);
        let grazing=1.-saturate(abs(cosine));
        let origin=pos+select(face,-face,cosine<0.)*(0.00225+scale+0.00075*grazing);
        let ray=vec4f(origin,0.0001+scale+0.0005*grazing);
        center=trace(ray,vec4f(sun,1000.),4u).x;
        soft=trace(ray,vec4f(normalize(sun+0.00465*disk(sun,seed)),1000.),4u).x;
    }
    data[dst]=center;
    data[dst+1]=soft;
    let xy=disk(n,seed+2);
    let d=xy+n*sqrt(max(0.,1.-dot(xy,xy)));
    var occlusion=0.;
    let rays=frame(60);
    var samples=0u;
    if path {
        var sum=vec3f(0.);
        for(var j=0u;j<frame(63);j++){
            let k=seed+j*73u;
            let q=disk(n,k+2u);
            sum+=diffuse_path(p,q+n*sqrt(max(0.,1.-dot(q,q))),sun,k,light);
        }
        let value=bitcast<vec3u>(sum/f32(frame(63)));
        data[dst+2]=value.x;
        data[dst+3]=value.y;
        data[dst+4]=value.z;
    } else {
        let hit=trace(vec4f(p,0.0001),vec4f(d,min(bitcast<f32>(data[light+39]),bitcast<f32>(frame(64)))),0u);
        if rays>0u {
            samples=1u;
            if hit.x!=miss {occlusion=1.-smoothstep(0.,2.,bitcast<f32>(hit.y));}
        }
        var lit=0.;
        if hit.x<data[3] {
            let normal=hit_normal(hit.x,hit.z,d);
            let cosine=saturate(dot(normal,sun));
            if data[light+23]==2u && data[data[light+24]+hit.x]==5u {lit=-1.;}
            else if cosine>0. {
                let bounce=p+d*bitcast<f32>(hit.y)+normal*0.0005;
                if shadow(bounce,sun)==miss {lit=cosine;}
            }
        }
        data[dst+2]=reflected(hit);
        data[dst+3]=hit.y;
        data[dst+4]=bitcast<u32>(lit);
    }
    for(var j=samples;j<rays;j++){
        let q=disk(n,seed+37u+j*17u);
        let h=trace(vec4f(p,0.0001),vec4f(q+n*sqrt(max(0.,1.-dot(q,q))),2.),0u);
        if h.x!=miss {occlusion+=1.-smoothstep(0.,2.,bitcast<f32>(h.y));}
    }
    data[frame(66)+pixel]=bitcast<u32>(1.-occlusion/f32(max(rays,1u)));
    var glossy=miss;
    var distance_bits=0u;
    if rough<bitcast<f32>(frame(65)) {
        let r=reflect(normalize(pos),n);
        let lobe=normalize(r+rough*rough*disk(r,seed+4));
        if dot(lobe,n)>0. {
            let h=trace(vec4f(p,0.0001),vec4f(lobe,bitcast<f32>(data[light+39])),0u);
            glossy=reflected(h);
            if data[light+23]==2u && h.x<data[3] {
                let mat=frame(17)+10*h.x;
                let normal=hit_normal(h.x,h.z,lobe);
                let hit=p+lobe*bitcast<f32>(h.y)+0.0005*normal;
                var lit=saturate(dot(normal,sun));
                if lit>0. && shadow(hit,sun)!=miss {lit=0.;}
                let fill=unpack4x8unorm(data[light+20]).rgb*0.66;
                var lamp=unpack4x8unorm(data[mat+7]).rgb;
                if (data[mat+2]&4u)!=0u || data[data[light+24]+h.x]==5u {lamp=vec3f(1.);}
                let shade=saturate(sqrt(fill*fill+lit*pow(unpack4x8unorm(data[light+21]).rgb,vec3f(2.2)))+lamp);
                glossy=pack4x8unorm(vec4f(unpack4x8unorm(glossy).rgb*shade,0.));
            }
            distance_bits=h.y;
        }
    }
    let rr=data[light+18];
    if rr!=0u {data[rr+4*pixel+3]=distance_bits;}
    data[dst+5]=glossy;
}

@compute @workgroup_size(8,8)
fn trace_main(@builtin(global_invocation_id) id:vec3u) {
    let size=arrayLength(&data);
    if size<16 {return;}
    let w=data[1]; let h=data[2]; let count=data[14]; let start=data[15];
    if id.x>=w || id.y>=h || count==0 || start<16 || start>=size {return;}
    if count==0x80000004u {
        if (size-start)/6/w>=h && data[0]!=0 && frame(16)!=0 {
            lighting(id.y*w+id.x,start+6*(id.y*w+id.x));
        }
        return;
    }
    if (size-start)/8/count/w<h {return;}
    let base=start+8*count*(id.y*w+id.x);
    for(var k=0u;k<count;k++){
        let i=base+k*8;
        let result=trace(vec4f(load3f(i),bitcast<f32>(data[i+3])),
                         vec4f(load3f(i+4),bitcast<f32>(data[i+7])),0u);
        data[i]=result.x;
        data[i+1]=result.y; data[i+2]=result.z;
    }
}
