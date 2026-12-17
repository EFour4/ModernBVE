@group(0) @binding(0) var<storage, read_write> data: array<u32>;

fn read3(i:u32) -> vec3f {
    return bitcast<vec3f>(vec3u(data[i], data[i+1u], data[i+2u]));
}

fn write4(i:u32, v:vec4f) {
    let bits=bitcast<vec4u>(v);
    data[i]=bits.x;
    data[i+1u]=bits.y;
    data[i+2u]=bits.z;
    data[i+3u]=bits.w;
}

struct Frame {
    point:vec3f,
    axis:vec3f,
}

// openbve_math::CubicSpline, with tangents pre-scaled by the segment span.
// Work locally until the final translation so chord subtraction remains precise.
fn evaluate(base:u32, t:f32) -> Frame {
    let d=read3(base+4u);
    let a=read3(base+7u);
    let b=read3(base+10u);
    let u=1.0-t;
    let point=d*(t*t*(3.0-2.0*t))+(a*u-b*t)*(t*u);
    let tangent=d*(6.0*t*u)+a*(u*(1.0-3.0*t))+b*(t*(3.0*t-2.0));
    let right=vec3f(tangent.z,0.0,-tangent.x);
    if !(dot(right,right)>0.0) {return Frame(vec3f(0.0),vec3f(0.0));}
    let side=normalize(right);
    let axis=normalize(tangent);
    let up=cross(axis,side);
    return Frame(point+side*bitcast<f32>(data[base+13u])+up*bitcast<f32>(data[base+14u]),axis);
}

@compute @workgroup_size(64)
fn place(@builtin(global_invocation_id) id:vec3u) {
    let i=id.x;
    let last=arrayLength(&data)-1u;
    let runs=data[last];
    let descriptors=last-runs*18u;
    let dst=i*16u;
    if dst>=descriptors {return;}
    // Find the containing run by its first instance. One dispatch handles
    // different spacings and counts without padding each run to a workgroup.
    var lo=0u;
    var hi=runs;
    while lo+1u<hi {
        let mid=(lo+hi)/2u;
        if data[descriptors+mid*18u]<=i {lo=mid;} else {hi=mid;}
    }
    let base=descriptors+lo*18u;
    let first=bitcast<f32>(data[base+15u]);
    let step=bitcast<f32>(data[base+16u]);
    let length_z=bitcast<f32>(data[base+17u]);
    let n=i-data[base];
    let p=evaluate(base,first+f32(n)*step);
    if !(dot(p.axis,p.axis)>0.0) {return;}
    var z=p.axis;
    if length_z>0.0 {
        let q=evaluate(base,first+f32(n+1u)*step);
        if !(dot(q.axis,q.axis)>0.0) {return;}
        z=(q.point-p.point)/length_z;
    }
    let right=vec3f(z.z,0.0,-z.x);
    if !(dot(right,right)>0.0) {return;}
    let x=normalize(right);
    let y=cross(normalize(z),x);
    write4(dst,vec4f(x,0.0));
    write4(dst+4u,vec4f(y,0.0));
    write4(dst+8u,vec4f(z,0.0));
    write4(dst+12u,vec4f(p.point+read3(base+1u),1.0));
}
