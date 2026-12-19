@group(0) @binding(0) var<storage,read_write> data:array<u32>;
fn frame(i:u32)->u32 {return data[data[0]+i];}
fn light(i:u32)->u32 {return data[frame(16)+i];}
fn column(i:u32)->vec4f {
    return bitcast<vec4f>(vec4u(data[i],data[i+1],data[i+2],data[i+3]));
}
fn matrix(i:u32)->mat4x4f {
    return mat4x4f(column(i),column(i+4),column(i+8),column(i+12));
}
fn sun()->vec3f {return column(frame(16)+2).xyz;}
fn position(i:u32)->vec3f {return column(light(1)+8*i).xyz;}
fn normal(i:u32)->vec3f {return column(light(1)+8*i+4).xyz;}
fn roughness(i:u32)->f32 {return bitcast<f32>(data[light(1)+8*i+7]);}
fn albedo(i:u32)->vec4f {return unpack4x8unorm(data[frame(4)+i]);}

// LibRender2/Lighting/Lighting.cs and assets/Shaders/default.vert:110-122.
// Route ambient already includes baked indirect fill. Restrict modern AO
// to contact contrast so an enclosed platform retains its authored light.
fn route_light()->bool {return light(20)!=0;}
fn direct_color()->vec3f {
    if route_light() {return unpack4x8unorm(light(21)).rgb;}
    return vec3f(0.75);
}
fn diffuse_light(ao:f32, direct:f32, indirect:vec3f)->vec3f {
    var ambient=vec3f(0.25*ao);
    if route_light() {
        ambient=unpack4x8unorm(light(20)).rgb*mix(1.,ao,0.18);
    }
    let value=ambient+direct_color()*direct+indirect;
    return select(value,saturate(value),route_light());
}

fn finish(i:u32)->u32 {return data[light(1)+8*i+3]&255u;}
fn face_normal(i:u32)->vec3f {
    let face=unpack4x8snorm(data[light(1)+8*i+3]>>8u).xyz;
    return select(normal(i),face,dot(face,face)>0.);
}
fn modern()->bool {return light(23)==2u;}
fn authored(i:u32)->vec3f {
    // OpenBVE/Graphics/NewRenderer.cs:320-336, Colors.Color24.cs:128.
    // The cab uses LightGrey ambient and directional illumination even
    // on routes with heavily tinted light. Track.Brightness is applied
    // separately to daytime texels in sample_material().
    if finish(i)==7u {
        let axis=bitcast<vec3f>(vec3u(light(36),light(37),light(38)));
        let direct=saturate(dot(normal(i),axis));
        return vec3f(saturate((178./255.)*(1.+direct)));
    }
    return diffuse_light(1.,saturate(dot(normal(i),sun())),vec3f(0.));
}
fn sky_light()->vec3f {
    return unpack4x8unorm(light(20)).rgb;
}
fn environment_light(i:u32)->vec3f {
    let dir=reflect(normalize(position(i)),normal(i));
    return mix(vec3f(0.16,0.18,0.21),vec3f(0.60,0.79,1.),smoothstep(-0.15,0.45,dir.y))*sky_light();
}
fn surface_f0(i:u32)->f32 {
    let kind=finish(i);
    if kind==2u {return 0.52;}
    if kind==6u {return 0.36;}
    return 0.04;
}
fn reflected_weight(i:u32,v:vec3f)->f32 {
    let f0=surface_f0(i);
    let fresnel=f0+(1.-f0)*pow(1.-saturate(dot(normal(i),v)),5.);
    let limit=bitcast<f32>(frame(65));
    return fresnel*(1.-smoothstep(min(0.10,0.25*limit),max(limit,0.001),roughness(i)));
}
// Trowbridge-Reitz distribution, Schlick Fresnel and Smith masking.
fn highlight(i:u32,v:vec3f,l:vec3f)->f32 {
    let n=normal(i);
    let nl=saturate(dot(n,l));
    let nv=max(0.001,saturate(dot(n,v)));
    let h=(v+l)*inverseSqrt(max(dot(v+l,v+l),0.00001));
    let nh=saturate(dot(n,h));
    let a=max(0.045,roughness(i)*roughness(i));
    let d=nh*nh*(a*a-1.)+1.;
    let k=(roughness(i)+1.)*(roughness(i)+1.)/8.;
    let mask=nl/((nl*(1.-k)+k)*(nv*(1.-k)+k));
    let f0=surface_f0(i);
    let f=f0+(1.-f0)*pow(1.-saturate(dot(h,v)),5.);
    return min(3.,f*a*a*mask/(12.56637*d*d));
}
fn modern_surface(i:u32,base:vec3f,irr:vec3f,reflection:vec3f,visible:f32)->vec3f {
    let kind=finish(i);
    if kind==1u {return base*authored(i);}
    if kind==5u {return base;}
    let n=normal(i);
    let p=position(i);
    let v=-p*inverseSqrt(max(0.00001,dot(p,p)));
    let glossy=roughness(i)<bitcast<f32>(frame(65));
    var albedo_linear=pow(base,vec3f(2.2));
    var energy=irr*irr;
    var spec=vec3f(0.);
    if glossy {
        let w=reflected_weight(i,v);
        albedo_linear*=1.-w*0.75;
        spec=reflection*reflection*w+visible*highlight(i,v,sun())*direct_color();
    }
    // Static fixtures follow visible animated geometry. Use finite-range
    // attenuation and Lambert incidence, with smooth falloff at the radius.
    if light(34)!=0u {
        let cell=bitcast<vec3u>(vec3i(floor(p/16.)));
        let hash=cell.x*73856093u ^ cell.y*19349663u ^ cell.z*83492791u;
        let bucket=light(35)+(hash&(light(34)-1u));
        let end=data[bucket+1];
        for(var j=data[bucket];j<end;j++){
            let lamp=data[j];
            let source=column(lamp);
            var delta=source.xyz-p;
            let axis=column(lamp+8).xyz;
            let strip=(frame(52)&1u)!=0u && dot(axis,axis)>0.;
            if strip {
                delta-=axis*clamp(dot(delta,axis)/max(dot(axis,axis),1.e-6),-1.,1.);
            }
            let d2=dot(delta,delta);
            if d2>=source.w {continue;}
            let l=delta*inverseSqrt(max(0.0001,d2));
            // A horizontal diffuser has an opaque back. A finite emitter
            // broadens the near field and suppresses singular wall highlights.
            let housing=select(1.,smoothstep(-0.10,0.36,l.y),strip && abs(axis.y)<0.25*length(axis));
            let spread=select(1.,4.,strip);
            let flux=column(lamp+4).rgb*(1.-smoothstep(16.,source.w,d2))*housing*7./(spread+d2);
            energy+=flux*saturate(dot(n,l));
            if glossy {spec+=flux*highlight(i,v,l);}
        }
    }
    // A train-relative low beam. Camera look-around must not steer it.
    let beam=p-column(frame(16)+27).xyz;
    let axis=column(frame(16)+30).xyz;
    let along=dot(axis,beam);
    if along>0. && along<90. {
        let d2=dot(beam,beam);
        let l=-beam*inverseSqrt(max(0.001,d2));
        let cone=smoothstep(0.925,0.988,dot(-l,axis));
        let flux=vec3f(1.,0.93,0.78)*cone*(1.-smoothstep(55.,90.,along))*
            (0.2+bitcast<f32>(light(33)))*450./(25.+d2);
        energy+=flux*saturate(dot(n,l));
        if glossy {spec+=flux*highlight(i,v,l);}
    }
    let radiance=(albedo_linear*energy+spec)*bitcast<f32>(light(26));
    // Preserve midtones, roll off the HDR shoulder before SDR packing.
    let peak=max(max(radiance.x,radiance.y),radiance.z);
    let excess=max(0.,peak-0.65);
    let mapped=min(peak,0.65)+0.35*excess/(0.35+excess);
    return pow(max(vec3f(0.),radiance*(mapped/max(peak,0.000001))),vec3f(1./2.2));
}

// default.frag linear fog. Cab faces are drawn without atmospheric fog.
fn route_fog(i:u32,c:vec4f)->vec4f {
    if light(42)==0u || finish(i)==7u || c.a==0. {return c;}
    let start=bitcast<f32>(light(40));
    let end=bitcast<f32>(light(41));
    let visibility=saturate((end-length(position(i)))/(end-start));
    return vec4f(mix(unpack4x8unorm(light(42)).rgb,c.rgb,visibility),c.a);
}

@compute @workgroup_size(8,8)
fn composite(@builtin(global_invocation_id) id:vec3u){
    if id.x>=data[1] || id.y>=data[2] {return;}
    let i=id.y*data[1]+id.x;
    let lit=unpack4x8unorm(data[light(0)+i]);
    let emission=unpack4x8unorm(data[light(19)+i]);
    data[frame(4)+i]=pack4x8unorm(route_fog(i,lit+emission));
}
