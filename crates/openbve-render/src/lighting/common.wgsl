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

@compute @workgroup_size(8,8)
fn composite(@builtin(global_invocation_id) id:vec3u){
    if id.x>=data[1] || id.y>=data[2] {return;}
    let i=id.y*data[1]+id.x;
    let lit=unpack4x8unorm(data[light(0)+i]);
    let emission=unpack4x8unorm(data[light(19)+i]);
    data[frame(4)+i]=pack4x8unorm(lit+emission);
}
