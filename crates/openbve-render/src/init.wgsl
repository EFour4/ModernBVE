// Convert local meshlet boxes to camera-relative bounds from the spline
// matrices produced this frame. Each draw owns its previous transform.
@group(0) @binding(0) var<storage,read_write> data:array<u32>;
fn load3(i:u32)->vec3f {
    return bitcast<vec3f>(vec3u(data[i],data[i+1],data[i+2]));
}
fn store3(i:u32,v:vec3f){
    data[i]=bitcast<u32>(v.x);
    data[i+1]=bitcast<u32>(v.y);
    data[i+2]=bitcast<u32>(v.z);
}
@compute @workgroup_size(64)
fn initialize(@builtin(global_invocation_id) id:vec3u) {
    let base=data[0];
    let item=id.x;
    if item<data[base+15] {
        let bin=data[base+3]+130*item;
        data[bin]=0u;
        data[bin+1]=0u;
        // A page change can reuse frame storage with different offsets.
        // Clear the entire previous depth range before early Hi-Z culling.
        if data[base+11]==0 {
            for(var p=item;p<data[1]*data[2];p+=data[base+15]){
                data[data[4]+p]=0u;
            }
        }
    }
    if item>=data[3] || data[base+14]==0 {return;}
    let records=data[base+2];
    let model=data[records+item*5];
    if model>=records {return;}
    let old=data[records+item*5+1];
    let candidate=48+item*17;
    let lo=load3(candidate);
    let hi=load3(candidate+3);
    let center=(lo+hi)*0.5;
    let radius=(hi-lo)*0.5;
    let axes=mat3x3f(load3(model),load3(model+4),load3(model+8));
    let origin=load3(model+12);
    let shift=load3(old+12);
    let position=origin+axes*center;
    let half_size=abs(axes[0])*radius.x+abs(axes[1])*radius.y+abs(axes[2])*radius.z;
    for(var i=0u;i<12;i++){data[old+i]=data[model+i];}
    store3(old+12,origin+shift);
    store3(candidate,position-half_size);
    store3(candidate+3,position+half_size);
    store3(candidate+6,position+shift-half_size);
    store3(candidate+9,position+shift+half_size);
}
