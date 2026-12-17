// Two sun samples, a cosine distributed diffuse path and a glossy path.
// Distances are metres. The central sun sample keeps subpixel wire shadows
// stable while the disk sample broadens the penumbra with blocker distance.
fn store4(i:u32,v:vec4f){
    data[i]=bitcast<u32>(v.x);
    data[i+1]=bitcast<u32>(v.y);
    data[i+2]=bitcast<u32>(v.z);
    data[i+3]=bitcast<u32>(v.w);
}
fn ray(i:u32,p:vec3f,d:vec3f,limit:f32){
    store4(i,vec4f(p,0.0001));
    store4(i+4,vec4f(d,limit));
}
fn random(k:u32)->f32 {
    var v=k*747796405u+2891336453u;
    v=((v>>((v>>28u)+4u))^v)*277803737u;
    return f32((v>>22u)^v)/4294967296.;
}
fn disk(n:vec3f,k:u32)->vec3f {
    let axis=select(vec3f(1,0,0),vec3f(0,1,0),abs(n.x)>0.8);
    let x=normalize(cross(axis,n));
    let angle=6.2831853*random(k);
    return (cos(angle)*x+sin(angle)*cross(n,x))*sqrt(random(k+1));
}
fn origin(i:u32)->vec3f {return position(i)+normal(i)*0.0005;}
fn valid(i:u32)->bool {return data[frame(6)+i]!=0 && light(15)==0;}

@compute @workgroup_size(8,8)
fn generate_rays(@builtin(global_invocation_id) id:vec3u) {
    if id.x>=data[1] || id.y>=data[2] {return;}
    let i=id.x+data[1]*id.y;
    let r=light(17)+32*i;
    if !valid(i) {
        for(var k=0u;k<4;k++){ray(r+8*k,vec3f(0.),vec3f(0.),0.);}
        return;
    }
    let seed=(i*16+light(11))*6;
    let p=origin(i);
    let n=normal(i);
    let s=sun();
    ray(r,p,s,1000.);
    ray(r+8,p,normalize(s+0.00465*disk(s,seed)),1000.);
    let xy=disk(n,seed+2);
    ray(r+16,p,xy+n*sqrt(max(0.,1.-dot(xy,xy))),40.);
    let rough=roughness(i);
    if rough<0.45 {
        let d=reflect(normalize(position(i)),n);
        let glossy=normalize(d+rough*rough*disk(d,seed+4));
        ray(r+24,p,glossy,select(0.,150.,dot(glossy,n)>0.));
    }else{ray(r+24,p,n,0.);}
}

const MISS=0xffffffffu;
fn tint(id:u32)->vec3f {
    return unpack4x8unorm(data[frame(2)+id*5+3]).rgb;
}

// The same meshlet and triangle order are used by the BLAS and rasterizer.
// Reconstruct the diffuse hit normal to test illumination at the bounce.
fn hit_normal(id:u32,primitive:u32,d:vec3f)->vec3f {
    let start=frame(1)+data[48+17*id+14]+primitive*3;
    let a=column(frame(0)+9*data[start]).xyz;
    let b=column(frame(0)+9*data[start+1]).xyz;
    let c=column(frame(0)+9*data[start+2]).xyz;
    let m=matrix(data[frame(2)+5*id]);
    let n=normalize(cross((m*vec4f(b-a,0.)).xyz,(m*vec4f(c-a,0.)).xyz));
    return select(n,-n,dot(n,d)>0.);
}
@compute @workgroup_size(8,8)
fn bounce_rays(@builtin(global_invocation_id) id:vec3u){
    if id.x>=data[1] || id.y>=data[2] {return;}
    let i=id.x+data[1]*id.y;
    // The following native dispatch reads these after a queue barrier.
    if i==0 {data[14]=1u; data[15]=light(18);}
    let r=light(17)+32*i+16;
    let out_ray=light(18)+8*i;
    if !valid(i) || data[r]==MISS {
        ray(out_ray,vec3f(0.),vec3f(0.),0.);
        return;
    }
    let d=column(r+4).xyz;
    let n=hit_normal(data[r],data[r+2],d);
    let hit=origin(i)+d*bitcast<f32>(data[r+1]);
    ray(out_ray,hit+n*0.0005,sun(),1000.);
    data[r+3]=bitcast<u32>(saturate(dot(n,sun())));
}

// Denoise irradiance before multiplying by the decal. Texture detail
// must neither gate the noise filter nor smear into the next pixel.
fn irradiance(i:u32)->vec3f {
    if !valid(i){return vec3f(1.);}
    let n=normal(i);
    let r=light(17)+32*i;
    let center=select(0.,1.,data[r]==MISS);
    let soft=select(0.,1.,data[r+8]==MISS);
    let visibility=mix(center,soft,0.5);
    let direct=saturate(dot(n,sun()))*visibility;
    var ao=1.;
    var indirect=vec3f(0.);
    if data[r+16]!=MISS {
        let t=bitcast<f32>(data[r+17]);
        ao=smoothstep(0.,2.,t);
        let lit=select(0.,bitcast<f32>(data[r+19]),data[light(18)+8*i]==MISS);
        // The one-sample bounce uses material tint, often white for a
        // texture. Limit reflected energy instead of adding another sun.
        var fill=vec3f(0.08);
        if route_light() {fill=0.08*unpack4x8unorm(light(20)).rgb;}
        indirect=tint(data[r+16])*(fill+0.15*direct_color()*lit);
    }
    return diffuse_light(ao,direct,indirect);
}
fn specular(i:u32)->vec3f {
    if !valid(i) {return vec3f(0.);}
    let r=light(17)+32*i;
    let rough=roughness(i);
    if rough<0.45 && data[r+24]!=MISS {
        let fresnel=0.04+0.96*pow(1.-saturate(dot(normal(i),-normalize(position(i)))),5.);
        return tint(data[r+24])*fresnel*(1.-rough/0.45);
    }
    return vec3f(0.);
}

// SVGF temporal accumulation. Store RGB, effective sample count, luminance
// moments, packed normal and central sun visibility per pixel.
fn luma(c:vec3f)->f32 {return dot(c,vec3f(0.2126,0.7152,0.0722));}
@compute @workgroup_size(8,8)
fn temporal(@builtin(global_invocation_id) id:vec3u) {
    if id.x>=data[1] || id.y>=data[2] {return;}
    let i=id.x+id.y*data[1];
    let dst=light(13)+8*i;
    let c=irradiance(i);
    let y=luma(c);
    let n=normal(i);
    let visibility=select(0u,1u,dot(n,sun())>0. && data[light(17)+32*i]==MISS);
    var moments=vec2f(y,y*y);
    var sum=vec4f(c,1.);
    if light(16)!=0 && valid(i) {
        let m=frame(5)+2*i;
        let mv=bitcast<vec2f>(vec2u(data[m],data[m+1]));
        let delta=bitcast<vec2f>(vec2u(frame(12),frame(13)));
        let prev=round(vec2f(id.xy)+mv+delta);
        let expected=bitcast<f32>(data[frame(7)+i]);
        if expected>0. && all(prev>=vec2f(0.)) && all(prev<vec2f(f32(data[1]),f32(data[2]))) {
            let j=u32(prev.x)+u32(prev.y)*data[1];
            let depth=bitcast<f32>(data[frame(9)+j]);
            let src=light(12)+8*j;
            let old=column(src);
            let old_n=unpack4x8snorm(data[src+6]).xyz;
            if abs(depth-expected)<max(1e-6,0.02*expected) && dot(n,old_n)>0.95 && visibility==data[src+7] {
                let count=min(16.,old.w+1.);
                sum=vec4f(mix(old.rgb,c,1./count),count);
                moments=mix(column(src+4).xy,moments,1./count);
            }
        }
    }
    store4(dst,sum);
    data[dst+4]=bitcast<u32>(moments.x);
    data[dst+5]=bitcast<u32>(moments.y);
    data[dst+6]=pack4x8snorm(vec4f(n,0.));
    data[dst+7]=visibility;
}

// Two à trous scales with a separable [1 2 1] kernel and edge weights.
// Reject across a central shadow edge to avoid losing 1 cm catenaries.
fn filtered(i:u32,step_size:i32)->vec3f {
    if step_size==1 {return column(light(13)+8*i).rgb;}
    return column(light(14)+4*i).rgb;
}
fn wavelet(xy:vec2u,i:u32,step_size:i32)->vec3f{
    let center=filtered(i,step_size);
    if !valid(i) {return center;}
    let h=light(13)+8*i;
    let moments=column(h+4).xy;
    let variance=max(0.,moments.y-moments.x*moments.x);
    let sigma=0.015+3.*sqrt(variance)+0.22/column(h).w;
    let z=bitcast<f32>(data[frame(6)+i]);
    let n=normal(i);
    var total=vec3f(0.);
    var weight=0.;
    for(var y=-1;y<=1;y++){
        for(var x=-1;x<=1;x++){
            let tap=vec2i(xy)+vec2i(x,y)*step_size;
            if any(tap<vec2i(0)) || any(tap>=vec2i(i32(data[1]),i32(data[2]))) {continue;}
            let j=u32(tap.y)*data[1]+u32(tap.x);
            if data[light(13)+8*j+7]!=data[h+7] {continue;}
            let c=filtered(j,step_size);
            let dz=abs(z-bitcast<f32>(data[frame(6)+j]));
            let edge=exp(-abs(luma(c)-luma(center))/sigma-dz/max(1e-6,z*0.02*f32(step_size)));
            let w=f32((2-abs(x))*(2-abs(y)))*edge*pow(saturate(dot(n,normal(j))),32.);
            total+=w*c;
            weight+=w;
        }
    }
    return total/max(weight,1e-6);
}
@compute @workgroup_size(8,8)
fn wavelet_one(@builtin(global_invocation_id) id:vec3u){
    if id.x>=data[1] || id.y>=data[2] {return;}
    let i=id.x+data[1]*id.y;
    store4(light(14)+4*i,vec4f(wavelet(id.xy,i,1),1.));
}
@compute @workgroup_size(8,8)
fn wavelet_two(@builtin(global_invocation_id) id:vec3u){
    if id.x>=data[1] || id.y>=data[2] {return;}
    let i=id.x+data[1]*id.y;
    let base=albedo(i);
    let lit=wavelet(id.xy,i,2)*base.rgb+specular(i);
    data[light(0)+i]=pack4x8unorm(vec4f(lit,base.a));
}
