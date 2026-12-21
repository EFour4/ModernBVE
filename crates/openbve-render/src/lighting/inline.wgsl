// Two sun samples, a cosine distributed diffuse path and a glossy path.
// Distances are metres. The central sun sample keeps subpixel wire shadows
// stable while the disk sample broadens the penumbra with blocker distance.
fn store4(i:u32,v:vec4f){
    data[i]=bitcast<u32>(v.x);
    data[i+1]=bitcast<u32>(v.y);
    data[i+2]=bitcast<u32>(v.z);
    data[i+3]=bitcast<u32>(v.w);
}
// Match the ray pass exactly. Skipped pixels have no current ray record.
fn valid(i:u32)->bool {
    return data[frame(6)+i]!=0 && light(15)==0 && finish(i)!=7u &&
        ((data[frame(4)+i]&0xffffffu)!=0u || roughness(i)<bitcast<f32>(frame(65)));
}

const MISS=0xffffffffu;

// Denoise irradiance before multiplying by the decal. Texture detail
// must neither gate the noise filter nor smear into the next pixel.
fn irradiance(i:u32)->vec3f {
    if !valid(i){
        if frame(48)==6u {data[frame(56)+i]=0xff000000u;}
        return vec3f(1.);
    }
    let n=normal(i);
    let r=light(17)+6*i;
    let center=select(0.,1.,data[r]==MISS);
    let soft=select(0.,1.,data[r+1]==MISS);
    let visibility=mix(center,soft,0.5);
    let direct=saturate(dot(n,sun()))*visibility;
    if light(22)!=0u {
        // Some routes bake tunnel lamps into diffuse textures. Respect
        // their ambient level as a floor, without double lighting sky hits.
        let bounce=bitcast<vec3f>(vec3u(data[r+2],data[r+3],data[r+4]))*bitcast<f32>(data[frame(66)+i]);
        if frame(48)==6u {data[frame(56)+i]=pack4x8unorm(vec4f(sqrt(max(bounce,vec3f(0.))),1.));}
        let lit=pow(pow(direct_color(),vec3f(2.2))*direct+bounce,vec3f(1./2.2));
        if modern() {
            let fill=sky_light()*0.40;
            return sqrt(fill*fill+bounce*0.87+direct_color()*direct_color()*direct);
        }
        if route_light() {return max(lit,diffuse_light(0.,0.,vec3f(0.)));}
        return lit;
    }
    let ao=bitcast<f32>(data[frame(66)+i]);
    var indirect=vec3f(0.);
    if frame(61)!=0u && data[r+2]!=MISS {
        let lit=bitcast<f32>(data[r+4]);
        // Both bounce and glossy hits carry textured RGB. Their high byte
        // is zero so a white texel remains distinct from MISS.
        var fill=vec3f(0.08);
        if route_light() {fill=0.08*unpack4x8unorm(light(20)).rgb;}
        // Negative direct visibility denotes an emissive bounce.
        let bounced=unpack4x8unorm(data[r+2]).rgb;
        indirect=select(bounced*(fill+0.15*direct_color()*lit),pow(bounced,vec3f(2.2)),lit<0.);
    }
    if frame(48)==6u {data[frame(56)+i]=pack4x8unorm(vec4f(sqrt(max(indirect,vec3f(0.))),1.));}
    if modern() {
        let ao_mix=select(0.40+0.58*ao,0.16+0.84*ao,photorealistic());
        let ambient=sky_light()*ao_mix;
        return sqrt(ambient*ambient+direct_color()*direct_color()*direct+indirect*1.25);
    }
    return diffuse_light(ao,direct,indirect);
}
fn specular(i:u32)->vec3f {
    if !valid(i) {return vec3f(0.);}
    let r=light(17)+6*i;
    let rough=roughness(i);
    if modern() && rough<bitcast<f32>(frame(65)) {
        if data[r+5]==MISS {return environment_light(i);}
        return unpack4x8unorm(data[r+5]).rgb;
    }
    if rough<bitcast<f32>(frame(65)) && data[r+5]!=MISS {
        let fresnel=0.04+0.96*pow(1.-saturate(dot(normal(i),-normalize(position(i)))),5.);
        var reflected=unpack4x8unorm(data[r+5]).rgb;
        if route_light() {reflected*=saturate(unpack4x8unorm(light(20)).rgb+0.25*direct_color());}
        return reflected*fresnel*(1.-rough/max(0.001,bitcast<f32>(frame(65))));
    }
    return vec3f(0.);
}

fn shade_surface(i:u32,base:vec3f,irr:vec3f)->vec3f {
    if finish(i)==7u {return base*authored(i);}
    if finish(i)==8u && physical_sky_enabled() {
        let xy=vec2u(i%data[1],i/data[1]);
        return physical_sky_color(view_ray(xy),true);
    }
    if !modern() || !valid(i) { return irr*base+specular(i); }
    let r=light(17)+6*i;
    let vis=0.5*(select(0.,1.,data[r]==MISS)+select(0.,1.,data[r+1]==MISS));
    return modern_surface(i,base,irr,specular(i),vis);
}

// Input to Streamline. Leave albedo in frame(4) for the material guides.
// Legacy route colours are display-referred. Convert to linear scRGB
// before FP16 storage, without saturating bright reflections or emission.
@compute @workgroup_size(8,8)
fn noisy(@builtin(global_invocation_id) id:vec3u) {
    if id.x>=data[1] || id.y>=data[2] {return;}
    let i=id.x+id.y*data[1];
    let dst=light(18)+4*i;
    let base=albedo(i);
    let lit=shade_surface(i,base.rgb,irradiance(i))+unpack4x8unorm(data[light(19)+i]).rgb;
    let empty_sky=select(vec3f(148.,197.,237.)/255.,physical_sky_color(view_ray(id.xy),true),physical_sky_enabled());
    let fogged=select(vec4f(empty_sky,1.),route_fog(i,vec4f(lit,base.a)),base.a>0.);
    var c=apply_windscreen_rain(id.xy,i,fogged).rgb;
    if frame(57)!=0u {c=unpack4x8unorm(data[frame(56)+i]).rgb;}
    if frame(67)!=0u {data[frame(4)+i]=pack4x8unorm(vec4f(c,base.a));}
    let linear=select(pow((c+0.055)/1.055,vec3f(2.4)),c/12.92,c<=vec3f(0.04045));
    data[dst]=bitcast<u32>(linear.x);
    data[dst+1]=bitcast<u32>(linear.y);
    data[dst+2]=bitcast<u32>(linear.z);
    if !valid(i) {data[dst+3]=0u;}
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
    let visibility=select(0u,1u,valid(i) && dot(n,sun())>0. && data[light(17)+6*i]==MISS);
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
            if abs(depth-expected)<max(1e-6,0.006*expected) && dot(n,old_n)>0.985 && visibility==data[src+7] {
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
// Load each normal, depth and irradiance once per 8x8 tile plus its
// halo. The widest kernel needs two extra pixels on all four sides.
struct Tap {
    color:vec3f,
    visibility:u32,
    n:vec3f,
    depth:f32,
}
var<workgroup> taps:array<Tap,144>;
fn cache_tile(xy:vec2u,step_size:i32) {
    let pitch=8+2*step_size;
    let lane=vec2i(xy%8u);
    let start=vec2i(xy)-lane-vec2i(step_size);
    let extent=vec2i(i32(data[1]),i32(data[2]));
    for(var k=lane.x+8*lane.y;k<pitch*pitch;k+=64) {
        let pos=start+vec2i(k%pitch,k/pitch);
        if any(pos<vec2i(0)) || any(pos>=extent) {
            // A real tap has binary visibility, so this excludes offscreen taps.
            taps[k].visibility=2u;
            taps[k].depth=0.;
            continue;
        }
        let j=u32(pos.y)*data[1]+u32(pos.x);
        taps[k]=Tap(filtered(j,step_size),data[light(13)+8*j+7],normal(j),bitcast<f32>(data[frame(6)+j]));
    }
    workgroupBarrier();
}
fn wavelet(xy:vec2u,i:u32,step_size:i32)->vec3f{
    let pitch=8+2*step_size;
    let lane=vec2i(xy%8u)+vec2i(step_size);
    let index=lane.y*pitch+lane.x;
    let center=taps[index];
    if !valid(i) {return center.color;}
    let h=light(13)+8*i;
    let moments=column(h+4).xy;
    let variance=max(0.,moments.y-moments.x*moments.x);
    let sigma=0.015+3.*sqrt(variance)+0.22/column(h).w;
    // Reverse Z is affine on a projected triangle. Estimate its local slope
    // from the shallower of each pair of one-sided differences, so a pole
    // at the edge cannot tilt the track plane towards the background.
    let sx=vec2f(center.depth-taps[index-step_size].depth,taps[index+step_size].depth-center.depth);
    let sy=vec2f(center.depth-taps[index-pitch*step_size].depth,taps[index+pitch*step_size].depth-center.depth);
    let gradient=vec2f(select(sx.x,sx.y,abs(sx.y)<abs(sx.x)),select(sy.x,sy.y,abs(sy.y)<abs(sy.x)));
    let depth_scale=max(1e-7,center.depth*0.005*f32(step_size));
    let center_luma=luma(center.color);
    var total=vec3f(0.);
    var weight=0.;
    for(var y=-1;y<=1;y++){
        for(var x=-1;x<=1;x++){
            let tap=taps[index+(y*pitch+x)*step_size];
            if tap.visibility!=center.visibility {continue;}
            let dz=abs(center.depth+dot(gradient,vec2f(f32(x),f32(y)))-tap.depth);
            let edge=exp(-abs(luma(tap.color)-center_luma)/sigma-dz/depth_scale);
            let w=f32((2-abs(x))*(2-abs(y)))*edge*pow(saturate(dot(center.n,tap.n)),64.);
            total+=w*tap.color;
            weight+=w;
        }
    }
    return total/max(weight,1e-6);
}
@compute @workgroup_size(8,8)
fn wavelet_one(@builtin(global_invocation_id) id:vec3u){
    cache_tile(id.xy,1);
    if id.x>=data[1] || id.y>=data[2] {return;}
    let i=id.x+data[1]*id.y;
    store4(light(14)+4*i,vec4f(wavelet(id.xy,i,1),1.));
}
@compute @workgroup_size(8,8)
fn wavelet_two(@builtin(global_invocation_id) id:vec3u){
    cache_tile(id.xy,2);
    if id.x>=data[1] || id.y>=data[2] {return;}
    let i=id.x+data[1]*id.y;
    let base=albedo(i);
    if data[frame(6)+i]==0u && physical_sky_enabled() {
        let sky=vec4f(physical_sky_color(view_ray(id.xy),true),1.);
        data[frame(4)+i]=pack4x8unorm(apply_windscreen_rain(id.xy,i,sky));
        return;
    }
    let lit=shade_surface(i,base.rgb,wavelet(id.xy,i,2));
    // No later pass needs the albedo. Keep the original quantization
    // boundary for the final additive emission composite.
    let shaded=unpack4x8unorm(pack4x8unorm(vec4f(lit,base.a)));
    let emission=unpack4x8unorm(data[light(19)+i]);
    data[frame(4)+i]=pack4x8unorm(apply_windscreen_rain(id.xy,i,route_fog(i,shaded+emission)));
}
