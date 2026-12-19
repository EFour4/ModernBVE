// Use jittered source samples directly for temporal upscaling. Resolving
// TAA to the smaller grid first permanently loses subpixel lettering.
// Fall back to the conventional resolve on camera cuts and unstable edges.
@group(0) @binding(0) var<storage,read_write> data:array<u32>;
fn frame(i:u32)->u32 {return data[data[0]+i];}
fn cubic(t:f32)->vec4f {
    let s=t*t;
    return vec4f(t*(-0.5+t-0.5*s),1.+s*(-2.5+1.5*t),
                 t*(0.5+2.*t-1.5*s),0.5*s*(t-1.));
}
@compute @workgroup_size(8,8)
fn upscale(@builtin(global_invocation_id) id:vec3u) {
    let dst=vec2u(frame(74),frame(75));
    if any(id.xy>=dst) {return;}
    let size=vec2i(i32(data[1]),i32(data[2]));
    let ratio=vec2f(size)/vec2f(dst);
    let centre=(vec2f(id.xy)+0.5)*ratio-0.5;
    var p=centre;
    var src=frame(10);
    var history=vec4f(0.);
    var weight=0.;
    let previous=frame(81);
    if previous!=0u {
        let jitter=bitcast<vec2f>(vec2u(frame(82),frame(83)));
        let sample_pos=centre+jitter;
        let tap=clamp(vec2i(round(sample_pos)),vec2i(0),size-1);
        let index=u32(tap.y*size.x+tap.x);
        let expected=bitcast<f32>(data[frame(7)+index]);
        let mv=frame(5)+2u*index;
        let motion=bitcast<vec2f>(vec2u(data[mv],data[mv+1]));
        let pos=vec2f(id.xy)+motion/ratio;
        if expected>0. && all(pos>=vec2f(0.)) && all(pos<=vec2f(dst)-1.) {
            let old=vec2i(floor(pos));
            for(var k=0u;k<4u;k++){
                let q=old+vec2i(i32(k&1u),i32(k>>1u));
                if any(q>=vec2i(dst)) {continue;}
                let zxy=vec2i((vec2f(q)+0.5)*ratio);
                let z=bitcast<f32>(data[frame(9)+u32(zxy.y*size.x+zxy.x)]);
                if abs(z-expected)>max(0.00001,expected*0.02) {continue;}
                let f=1.-abs(pos-vec2f(q));
                history+=unpack4x8unorm(data[previous+u32(q.y)*dst.x+u32(q.x)])*(f.x*f.y);
                weight+=f.x*f.y;
            }
            if weight>0.01 {
                history/=weight;
                p=sample_pos;
                src=frame(4);
                // Give a close phase more weight than a sample half a texel away.
                let error=p-vec2f(tap);
                weight*=mix(0.60,0.95,smoothstep(0.,0.30,dot(error,error)));
            } else {weight=0.;}
        }
    }
    let base=vec2i(floor(p));
    let wx=cubic(fract(p.x));
    let wy=cubic(fract(p.y));
    var sum=vec4f(0.);
    var lo=vec4f(1.);
    var hi=vec4f(0.);
    var avg=vec3f(0.);

    for(var j=0;j<4;j++){
        for(var i=0;i<4;i++){
            let tap=clamp(base+vec2i(i,j)-1,vec2i(0),size-1);
            let c=unpack4x8unorm(data[src+u32(tap.y*size.x+tap.x)]);
            sum+=c*wx[i]*wy[j];
            if i>=1 && i<=2 && j>=1 && j<=2 {
                hi=max(hi,c); lo=min(lo,c);
            }
            avg+=c.rgb*(1./16.);
        }
    }
    let gain=0.01*f32(frame(77))*clamp(1.-(hi.rgb-lo.rgb),vec3f(0.),vec3f(1.));
    let current=clamp(sum+vec4f((sum.rgb-avg)*gain,0.),lo,hi);
    let color=mix(current,clamp(history,lo,hi),weight);
    data[frame(76)+id.y*dst.x+id.x]=pack4x8unorm(color);
}
