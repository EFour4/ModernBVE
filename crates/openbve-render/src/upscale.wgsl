// Temporal reconstruction uses the motion-compensated, disocclusion-tested
// TAA plane. Reconstruct at output pixel centres with a separable cubic
// filter and limit contrast sharpening to the local neighbourhood.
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
    let p=(vec2f(id.xy)+0.5)*vec2f(size)/vec2f(dst)-0.5;
    let base=vec2i(floor(p));
    let wx=cubic(fract(p.x));
    let wy=cubic(fract(p.y));
    var sum=vec4f(0.);
    var lo=vec4f(1.);
    var hi=vec4f(0.);
    var avg=vec3f(0.);
    let src=frame(10);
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
    let color=clamp(sum+vec4f((sum.rgb-avg)*gain,0.),lo,hi);
    data[frame(76)+id.y*dst.x+id.x]=pack4x8unorm(color);
}
