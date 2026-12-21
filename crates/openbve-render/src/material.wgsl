// Hardware anisotropy needs explicit perspective gradients in compute.
// Premultiplied storage prevents interpolation of discarded decal colors.
@group(0) @binding(2) var clamp_xy:sampler;
@group(0) @binding(3) var repeat_x:sampler;
@group(0) @binding(4) var repeat_y:sampler;
@group(0) @binding(5) var repeat_xy:sampler;

// groups.rs generates lookup() for the resident arrays in this scene.
fn sample_layer(images:texture_2d_array<f32>, layer:i32, flags:u32, uv:vec2f, dx:vec2f, dy:vec2f)->vec4f {
    switch flags & 3u {
        case 1u: {return textureSampleGrad(images,repeat_x,uv,layer,dx,dy);}
        case 2u: {return textureSampleGrad(images,repeat_y,uv,layer,dx,dy);}
        case 3u: {return textureSampleGrad(images,repeat_xy,uv,layer,dx,dy);}
        default: {return textureSampleGrad(images,clamp_xy,uv,layer,dx,dy);}
    }
}

// Keep the filtering loops outside the texture-array switch. FXC
// expands resource arguments at every call site. Zero gradients force
// the base level for premultiplied instrument glyphs.
fn lookup(id:u32, flags:u32, uv:vec2f, dx:vec2f, dy:vec2f)->vec4f {
    if id==0u {return vec4f(1.);}
    let glyph=(flags&128u)!=0u;
    let level=frame(50);
    let hardware=!glyph && level==0u;
    var taps=1u;
    var span=vec2f(0.);
    var footprint=vec2f(0.);
    if !hardware {
        let extent=resident_size(id);
        let ax=length(dx*extent);
        let ay=length(dy*extent);
        span=select(dy,dx,ax>ay);
        let width=max(max(ax,ay)/f32(max(1u,level)),max(1.,min(ax,ay)));
        taps=select(clamp(u32(ceil(max(ax,ay)/width)),1u,max(1u,level)),
            select(1u,4u,max(ax,ay)>1.),glyph);
        footprint=select(vec2f(width)/extent,vec2f(0.),glyph);
    }
    var sum=vec4f(0.);
    for(var i=0u;i<taps;i++){
        let offset=vec2f(f32(i&1u),f32(i>>1u))*0.5-0.25;
        let delta=select(select(span*((f32(i)+0.5)/f32(taps)-0.5),
            select(vec2f(0.),dx*offset.x+dy*offset.y,taps>1u),glyph),vec2f(0.),hardware);
        let gx=select(vec2f(footprint.x,0.),dx,hardware);
        let gy=select(vec2f(0.,footprint.y),dy,hardware);
        sum+=sample_array(id,flags,uv+delta,gx,gy);
    }
    return sum/f32(taps);
}

struct Paint {
    diffuse:vec4f,
    emission:vec3f,
}

// Glow.GetDistanceFactor evaluates the first transformed face vertex.
fn glow_factor(m:u32, first:vec3f)->f32 {
    let half_distance=bitcast<f32>(data[m+6]);
    if half_distance==0. {return 1.;}
    var t=dot(first,first);
    var h=half_distance*half_distance;
    if half_distance<0. {t*=t; h*=h;}
    return t/(t+h);
}

fn sample_material(m:u32, tint:vec4f, tc:vec2f, dx:vec2f, dy:vec2f, cutout:bool)->Paint {
    let flags=data[m+2];
    let uv=tc+bitcast<vec2f>(vec2u(data[m+3],data[m+4]));
    let blend=bitcast<f32>(data[m+5]);
    let day=data[m];
    let night=data[m+1];
    let has_night=night!=0 && blend>0.;
    let count=select(1u,3u,cutout)*select(1u,2u,has_night);
    var texel=vec4f(0.);
    var emission=vec3f(0.);
    var width=0.;
    var alpha=0.;
    // Keep a single array and sampler switch in the compiled shader, even
    // for day + night coverage samples. Offset samples need only opacity.
    for(var i=0u;i<count;i++) {
        let point=select(i,i>>1u,has_night);
        let is_night=has_night && (i&1u)!=0;
        let coord=uv+select(vec2f(0.),dx,point==1)+select(vec2f(0.),dy,point==2);
        let value=lookup(select(day,night,is_night),flags,coord,dx,dy);
        if !is_night {
            alpha=value.a;
            if point==0 {texel=value;}
            if has_night {continue;}
        } else {
            // BaseRenderer.cs:1695-1814. Night overlays retain daytime
            // color where transparent. Cross-fades attenuate both layers.
            let remain=select(1.-value.a*blend,1.-blend,(flags&16u)!=0);
            alpha=alpha*remain+value.a*blend;
            if point==0 {
                texel=vec4f(texel.rgb*remain,alpha);
                emission=value.rgb*blend;
            }
        }
        if point!=0 {width+=abs(texel.a-alpha);}
    }
    let reciprocal=1./max(texel.a,1.e-6);
    // default.vert:120 and default.frag:260-274. Emission lights the
    // texture itself. Split off the self-lit portion before world lighting.
    let self_lit=select(unpack4x8unorm(data[m+7]).rgb,vec3f(1.),(flags&12u)!=0);
    let brightness=select(1.,1.-0.7*blend,night==0 && all(self_lit==vec3f(0.)));
    let base=tint.rgb*texel.rgb*reciprocal*brightness;
    var color=vec4f(base*(vec3f(1.)-self_lit),tint.a*texel.a);
    emission=tint.rgb*emission*reciprocal+base*self_lit;
    // assets/Shaders/default.frag:292-300. A finite difference replaces
    // fwidth inside compute. Apply the ramp only to binary coverage.
    if cutout {
        color.a=saturate((color.a-0.5)/max(0.0001,width*tint.a)+0.5);
    }
    return Paint(color,emission);
}
