// Renderer storage | glyph columns | trailer | resolved RGBA8 offset.
@group(0) @binding(0) var<storage,read> data:array<u32>;
const ink=0xff24170cu;
const text=0xfffff6efu;
const accent=0xffc4e15au;

@fragment fn blit(@builtin(position) p:vec4f)->@location(0) vec4f {
    return unpack4x8unorm(compose(vec2u(p.xy)));
}

// The vendor presentation path writes its reconstructed image immediately
// before the optional native cab. Empty overlay pixels keep the world.
fn scene_color(offset:u32,index:u32,count:u32)->u32 {
    let base=offset&0x7fffffffu;
    if base!=offset {
        let cab=data[base+count+index];
        if cab!=0u {return cab;}
    }
    return data[base+index];
}
fn compose(id:vec2u)->u32 {
    let end=arrayLength(&data)-8u;
    let w=data[end];
    let h=data[end+1];
    if id.x>=w || id.y>=h {return ink;}
    let sw=data[end+2];
    let sh=data[end+3];
    let scale=data[end+4];
    let stride=data[end+5];
    let rows=data[end+6];
    if scale==0u {
        var dst=unpack4x8unorm(rows);
        if sw>0u {
            let size=clamp(vec2u(h*sw/sh,w*sh/sw),vec2u(1u),vec2u(w,h));
            let pos=id-(vec2u(w,h)-size)/2u;
            if all(pos<size) {
                let uv=pos*vec2u(sw,sh)/size;
                let rgba=scene_color(data[end+7],uv.y*sw+uv.x,sw*sh);
                dst=unpack4x8unorm(select(0xffedc594u,rgba|0xff000000u,rgba>>24u!=0u));
            }
        }
        let start=end-stride;
        let pitch=(w+31u)/32u;
        let tile=start+id.y/32u*pitch+id.x/32u;
        let last=start+pitch*((h+31u)/32u);
        let commands=start+data[last];
        let atlas=start-data[last+1u];
        for(var i=data[tile];i<data[tile+1u];i++) {
            let k=commands+data[start+i];
            if id.x<data[k] || id.y<data[k+1] || id.x>=data[k+2] || id.y>=data[k+3] {continue;}
            var src=unpack4x8unorm(data[k+4]);
            let tx=data[k+5];
            let ty=data[k+6];
            if tx>0u && ty==0u {
                let dim=vec2u(tx,data[k+8]);
                let rel=vec2f(id)+0.5-bitcast<vec2f>(vec2u(data[k+9],data[k+10]));
                let cs=bitcast<f32>(data[k+11]);
                let sn=bitcast<f32>(data[k+12]);
                let scale_uv=bitcast<vec2f>(vec2u(data[k+13],data[k+14]));
                let pivot=bitcast<vec2f>(vec2u(data[k+15],data[k+16]));
                let shift=bitcast<vec2f>(vec2u(data[k+17],data[k+18]));
                let st=pivot+scale_uv*vec2f(dot(rel,vec2f(cs,sn)),dot(rel,vec2f(-sn,cs)));
                if any(st<vec2f(0.)) || any(st>=vec2f(1.)) {continue;}
                let uv=min(dim-1u,vec2u(fract(st+shift)*vec2f(dim)));
                src*=unpack4x8unorm(data[atlas+data[k+7]+uv.y*tx+uv.x]);
            } else if tx>0u {
                let xy=id-vec2u(data[k+8],data[k+9]);
                let uv=xy*vec2u(tx,ty)/vec2u(data[k+10],data[k+11]);
                src*=unpack4x8unorm(data[atlas+data[k+7]+uv.y*tx+uv.x]);
            } else if ty==1u {
                // One physical pixel of antialiasing along the rounded outline.
                let radius=f32(data[k+7]);
                let origin=vec2f(bitcast<vec2i>(vec2u(data[k+8],data[k+9])));
                let extent=vec2f(f32(data[k+10]),f32(data[k+11]))*0.5;
                let q=abs(vec2f(id)+0.5-origin-extent)-extent+radius;
                let dist=length(max(q,vec2f(0.)))+min(max(q.x,q.y),0.)-radius;
                src.a*=clamp(0.5-dist,0.,1.);
            } else if ty!=0u {
                let p=vec2f(id)+0.5;
                let a=vec2f(bitcast<vec2i>(vec2u(data[k+7],data[k+8])))-p;
                let b=vec2f(bitcast<vec2i>(vec2u(data[k+9],data[k+10])))-p;
                let c=vec2f(bitcast<vec2i>(vec2u(data[k+11],data[k+12])))-p;
                let signs=vec3f(a.x*b.y-a.y*b.x,b.x*c.y-b.y*c.x,c.x*a.y-c.y*a.x);
                if any(signs<vec3f(0.)) && any(signs>vec3f(0.)) {continue;}
            }
            dst=vec4f(mix(dst.rgb,src.rgb,src.a),1.);
        }
        return pack4x8unorm(dst);
    }
    let step=11u*scale;
    let footer=id.y+step>=h && h>=rows*step;
    let y=select(id.y,id.y+step-h,footer);
    let line=select(y/step,rows-1u,footer);
    if rows!=0u && (footer || line+1u<rows) {
        let column=id.x/scale;
        let bits=data[end-(rows-line)*stride+column];
        if bits!=0u {
            let r=(y%step)/scale;
            let lit=r>=2u && r<9u && (bits & (1u<<((r-2u)&31u)))!=0u;
            let color=select(text,accent,line==0u || column==0u);
            return select(ink,color,lit || column==0u);
        }
    }
    let size=clamp(vec2u(h*sw/sh,w*sh/sw),vec2u(1u),vec2u(w,h));
    let pos=id.xy-(vec2u(w,h)-size)/2u;
    var pixel=ink;
    if all(pos<size) {
        let uv=pos*vec2u(sw,sh)/size;
        let rgba=scene_color(data[end+7],uv.y*sw+uv.x,sw*sh);
        pixel=select(0xffedc594u,rgba|0xff000000u,rgba>>24u!=0u);
    }
    return pixel;
}
