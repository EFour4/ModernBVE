// Bilinear reprojection with per-tap disocclusion rejection and local
// clamping so history cannot leave a trail outside the current silhouette.
@group(0) @binding(0) var<storage,read_write> data:array<u32>;
fn frame(i:u32)->u32 {return data[data[0]+i];}
fn resolve_pixel(xy:vec2u,i:u32)->vec4f {
    let color=unpack4x8unorm(data[frame(4)+i]);
    if frame(11)==0 {return color;}
    let size=vec2i(i32(data[1]),i32(data[2]));
    let mv=frame(5)+i*2;
    let motion=bitcast<vec2f>(vec2u(data[mv],data[mv+1]));
    // The preceding resolved colour is already on the output pixel grid.
    // Raster motion excludes projection jitter. Adding that jitter back
    // resamples static lettering through a bilinear filter on every frame.
    let prev=vec2f(xy)+motion;
    let expected=bitcast<f32>(data[frame(7)+i]);
    if expected<0. || any(prev<vec2f(0.)) || any(prev>vec2f(size)-1.) {return color;}
    var history=vec4f(0.);
    var total=0.;
    let base=vec2i(floor(prev));
    for(var k=0u;k<4;k++){
        let tap=base+vec2i(i32(k&1u),i32(k>>1u));
        if any(tap>=size) {continue;}
        let index=u32(tap.y*size.x+tap.x);
        let z=bitcast<f32>(data[frame(9)+index]);
        if abs(z-expected)>max(0.00001,expected*0.02) {continue;}
        let f=vec2f(1.)-abs(prev-vec2f(tap));
        history+=unpack4x8unorm(data[frame(8)+index])*(f.x*f.y);
        total+=f.x*f.y;
    }
    if total<=0.00001 {return color;}
    var lo=color;
    var hi=color;
    for(var y=-1;y<=1;y++){
        for(var x=-1;x<=1;x++){
            let q=clamp(vec2i(xy)+vec2i(x,y),vec2i(0),size-1);
            let c=unpack4x8unorm(data[frame(4)+u32(q.y*size.x+q.x)]);
            lo=min(lo,c);
            hi=max(hi,c);
        }
    }
    return mix(color,clamp(history/total,lo,hi),0.9*total);
}
@compute @workgroup_size(8,8)
fn resolve(@builtin(global_invocation_id) id:vec3u){
    if id.x>=data[1] || id.y>=data[2] {return;}
    let i=id.y*data[1]+id.x;
    if frame(57)!=0u {
        data[frame(4)+i]=data[frame(56)+i];
        data[frame(10)+i]=data[frame(56)+i];
        return;
    }
    data[frame(10)+i]=pack4x8unorm(resolve_pixel(id.xy,i));
}
