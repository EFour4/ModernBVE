// Fallback operates on the same geometry and material buffer as the
// inline path. Never sample the output being shaded in this dispatch.
fn occupied(i:u32)->bool { return data[frame(6)+i]!=0u; }
fn view_axis()->vec3f { return column(light(6)).xyz; }
fn perspective_view()->bool { return data[light(6)+3]!=0u; }

// CascadedShadowCaster stores the split in forward distance, not
// radial distance. Four half-texel taps mimic default.frag sharp PCF.
fn shadow_visibility(p:vec3f,n:vec3f)->f32 {
    let depth=dot(p,view_axis());
    let res=light(8);
    for(var i=0u;i<4;i++) {
        let cascade=light(6)+4+18*i;
        if depth>bitcast<f32>(data[cascade+16]) { continue; }
        let uvz=(matrix(cascade)*vec4f(p,1.)).xyz;
        if any(uvz<vec3f(0.)) || any(uvz>vec3f(1.)) { return 1.; }
        let slope=1.-saturate(dot(n,sun()));
        let bias=bitcast<f32>(data[cascade+17])*(1.+1.5*slope);
        // Weight each comparison by sub-texel position. Equal taps jump
        // by 25% whenever the camera crosses a texel on a shadow edge.
        let texel=uvz.xy*f32(res)-0.5;
        let lower=vec2i(floor(texel));
        let fraction=fract(texel);
        var visibility=0.;
        for(var j=0u;j<4;j++){
            let offset=vec2i(i32(j%2),i32(j/2));
            let xy=lower+offset;
            let w=select(1.-fraction,fraction,offset!=vec2i(0));
            let weight=w.x*w.y;
            if any(xy<vec2i(0)) || any(xy>=vec2i(i32(res))) {
                visibility+=weight;
                continue;
            }
            let index=(i*res+u32(xy.y))*res+u32(xy.x);
            let z=bitcast<f32>(data[light(7)+index]);
            if uvz.z+bias>=z { visibility+=weight; }
        }
        return visibility;
    }
    return 1.;
}

// Analytic GTAO inner integral over one side of a slice, integrating
// cos(theta - tilt) * sin(theta) between view direction and horizon.
fn arc(h:f32, tilt:f32)->f32 {
    return 0.25*(cos(tilt)-cos(2.*h-tilt)+2.*h*sin(tilt));
}

fn gtao(xy:vec2u,p:vec3f,v:vec3f,n:vec3f)->f32 {
    let size=vec2u(data[1],data[2]);
    let vp=transpose(matrix(16));
    let forward=view_axis();
    let right=normalize(vp[0].xyz-forward*dot(vp[0].xyz,forward));
    let up=normalize(vp[1].xyz-forward*dot(vp[1].xyz,forward));
    let radius=1.5;
    let span=radius*0.5*f32(size.y)*length(vp[1].xyz)/max(0.001,dot(vp[3],vec4f(p,1.)));
    // Quadratic spacing resolves contact occlusion even when the
    // physical radius projects to many pixels.
    let radius_px=min(span,32.);
    var visible=0.;
    var unoccluded=0.;
    for(var i=0u;i<4;i++) {
        let angle=f32(i)*0.7853981634;
        let dir=vec2f(cos(angle),sin(angle));
        let axis=right*dir.x-up*dir.y;
        let tangent=normalize(axis-dot(axis,v)*v);
        let projection=vec2f(dot(n,v),dot(n,tangent));
        let len=length(projection);
        if len<1e-5 {continue;}
        let tilt=atan2(projection.y,projection.x);
        for(var side=0u;side<2;side++) {
            let s=select(-1.,1.,side==1);
            let a=s*tilt;
            let limit=clamp(1.570796327+a,0.,3.141592654);
            let flat=cos(limit);
            var horizon=flat;
            for(var j=1u;j<=4;j++) {
                let dist=max(f32(j),radius_px*f32(j*j)/16.);
                let q=vec2i(xy)+vec2i(round(s*dir*dist));
                if any(q<vec2i(0)) || any(q>=vec2i(size)) {break;}
                let k=u32(q.y)*size.x+u32(q.x);
                if !occupied(k) {continue;}
                let delta=position(k)-p;
                let r=length(delta);
                if r<0.001 || r>=radius {continue;}
                let elevation=dot(delta,v)/r;
                let weight=1.-smoothstep(0.5*radius,radius,r);
                horizon=max(horizon,mix(flat,elevation,weight));
            }
            visible+=len*arc(acos(clamp(horizon,-1.,1.)),a);
            unoccluded+=len*arc(limit,a);
        }
    }
    if unoccluded<1e-5 {return 1.;}
    return saturate(visible/unoccluded);
}

// Irradiance probes use camera-relative centres, RGB irradiance and
// compact radial support to avoid lighting outside tunnel portals.
fn irradiance(p:vec3f)->vec3f {
    var total=vec3f(0.);
    var weight=0.;
    for(var i=0u;i<light(10);i++) {
        let offset=light(9)+8*i;
        let probe=column(offset);
        let r=length(p-probe.xyz)/probe.w;
        let w=1.-smoothstep(0.,1.,r);
        total+=column(offset+4).rgb*w;
        weight+=w;
    }
    return total/max(1.,weight);
}

// Screen-space ray march in camera-relative metres. Reject samples
// far behind the visible surface to avoid reflecting through walls.
fn ssr(pixel:u32,p:vec3f,v:vec3f,n:vec3f,rough:f32)->vec3f {
    if rough>=0.45 {return vec3f(0.);}
    let direction=reflect(-v,n);
    let start=p+0.005*n;
    let vp=matrix(16);
    let size=vec2u(data[1],data[2]);
    var distance_along=0.;
    var step_size=0.015;
    for(var i=0u;i<48;i++){
        distance_along+=step_size;
        let hit=start+direction*distance_along;
        let clip=vp*vec4f(hit,1.);
        if clip.w<=0. || clip.z<0. || clip.z>clip.w {break;}
        let uv=clip.xy/clip.w*vec2f(0.5,-0.5)+0.5;
        if any(uv<vec2f(0.)) || any(uv>=vec2f(1.)) {break;}
        let xy=vec2u(uv*vec2f(size));
        let k=xy.x+size.x*xy.y;
        let thickness=min(0.25,0.02+step_size);
        step_size*=1.1;
        if k==pixel || !occupied(k) {continue;}
        let d=dot(hit-position(k),view_axis());
        if d<0. || d>thickness {continue;}
        let fresnel=0.04+0.96*pow(1.-saturate(dot(n,v)),5.);
        let fade=smoothstep(0.,0.08,min(min(uv.x,uv.y),min(1.-uv.x,1.-uv.y)));
        if modern(){return mix(environment_light(pixel),albedo(k).rgb,fade);}
        return albedo(k).rgb*fresnel*(1.-rough/0.45)*fade;
    }
    if modern(){return environment_light(pixel);}
    return vec3f(0.);
}

@compute @workgroup_size(8,8)
fn fallback(@builtin(global_invocation_id) id:vec3u){
    if id.x>=data[1] || id.y>=data[2] {return;}
    let pixel=id.x+id.y*data[1];
    let base=albedo(pixel);
    if !occupied(pixel) {
        data[light(0)+pixel]=pack4x8unorm(base);
        return;
    }
    if light(23)==1u || (modern() && (finish(pixel)==1u || finish(pixel)==7u)) {
        data[light(0)+pixel]=pack4x8unorm(vec4f(base.rgb*authored(pixel),base.a));
        return;
    }
    let p=position(pixel);
    let n=normal(pixel);
    var v=-view_axis();
    if perspective_view() && dot(p,p)>1e-10 {v=normalize(-p);}
    let ao=gtao(id.xy,p,v,n);
    let visibility=shadow_visibility(p,n);
    let direct=visibility*saturate(dot(n,sun()));
    let diffuse=base.rgb*diffuse_light(ao,direct,irradiance(p));
    let specular=ssr(pixel,p,v,n,roughness(pixel));
    var lit=diffuse+specular;
    if modern() {
        let fill=sky_light()*(0.45+0.47*ao)+irradiance(p);
        let energy=fill*fill+direct_color()*direct_color()*direct;
        lit=modern_surface(pixel,base.rgb,sqrt(energy),specular,visibility);
    }
    data[light(0)+pixel]=pack4x8unorm(vec4f(lit,base.a));
}
