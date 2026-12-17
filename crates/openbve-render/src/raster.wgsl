// Frame tail at data[0], see frame.rs. Each pixel owns 1, 2, 4 or 8 independent
// reverse-Z samples, so no inter-thread ordering is needed for blending.
@group(0) @binding(0) var<storage,read_write> data:array<u32>;
fn frame(i:u32)->u32 {return data[data[0]+i];}
fn column(i:u32)->vec4f {
    return bitcast<vec4f>(vec4u(data[i],data[i+1],data[i+2],data[i+3]));
}
fn matrix(i:u32)->mat4x4f {
    return mat4x4f(column(i),column(i+4),column(i+8),column(i+12));
}
fn det(a:vec2f,b:vec2f)->f32 {return a.x*b.y-b.x*a.y;}
// Solve homogeneous edge equations, including faces crossing the near
// plane. Normalized weights interpolate attributes in object space.
fn weights(a:vec4f,b:vec4f,c:vec4f,p:vec2f)->vec3f {
    let x=a.xy-p*a.w;
    let y=b.xy-p*b.w;
    let z=c.xy-p*c.w;
    return vec3f(det(y,z),det(z,x),det(x,y));
}
fn inclusive(a:vec4f,b:vec4f,s:f32)->bool {
    let edge=(b.xy*a.w-a.xy*b.w)*s;
    return edge.y<0. || (edge.y==0. && edge.x<0.);
}
struct Sample {
    color:vec4f,
    emission:vec3f,
    depth:f32,
    nearest:f32,
    motion:vec2f,
    expected:f32,
    position:vec3f,
    normal:vec3f,
    draw_id:u32,
    early_key:u32,
}
fn raster(pixel:vec2f,bin:u32,threshold:f32,depth_only:bool,index:u32)->Sample{
    let size=vec2f(f32(data[1]),f32(data[2]));
    let scale=vec2f(2.,-2.)/size;
    let p=(pixel-0.5*size)*scale;
    let overflow=(data[bin]&0x80000000u)!=0;
    let count=select(data[bin],data[3],overflow);
    var result=Sample();
    var accum=vec4f(0.);
    var glass_emission=vec3f(0.);
    var additive=vec3f(0.);
    var reveal=1.;
    var winner=0u;
    var has_glass=overflow;
    // At 1x the depth prepass already found the nearest visible opaque or
    // alpha-tested triangle. Replay its key plus only the late candidates.
    // Inline keys append, whereas newly spilled keys prepend to the list.
    // Each pass is separated by a UAV barrier. Higher coverage counts and
    // exhausted bins keep the full scan because they have multiple winners.
    var early_count=0u;
    var prior=0u;
    if !depth_only && !overflow && frame(22)==1u {
        early_count=data[frame(7)+index];
        let packed=data[frame(4)+index];
        has_glass=(packed&0x80000000u)!=0u;
        prior=packed&0x7fffffffu;
    }
    // First find the opaque winner, then accumulate all glass in front.
    for(var layer=0u;layer<select(2u,1u,depth_only);layer++){
        if layer==1u && !has_glass {break;}
        var node=data[bin+1];
        let skip=select(early_count,0u,layer==1u);
        // A winning key is possible only if the early count was nonzero.
        let replay=layer==0u && prior!=0u;
        for(var item=skip-select(0u,1u,replay);item<count;item++){
            var id=item;
            var start=0u;
            var end=1u;
            var cached=0u;
            var side=0u;
            var key=0u;
            if !overflow {
                if item<skip {
                    key=prior;
                } else if item<128 {
                    key=data[bin+2+item];
                } else {
                    key=data[node];
                    node=data[node+1];
                }
                let glass=(key&0x80000000u)!=0u;
                has_glass=has_glass || glass;
                if glass!=(layer==1u) {continue;}
                var order_key=key;
                if (key&0x40000000u)==0u {
                    cached=key&0x3fffffffu;
                    order_key=data[cached];
                    side=order_key>>30u;
                }
                id=(order_key&0x3fffffffu)>>8u;
                start=order_key&255u;
                end=start+1;
            }
            let record=frame(2)+5*id;
            let material=frame(17)+10*id;
            let draw=data[6]+id*5;
            // A tile scans the full visible list only after exhausting
            // the global pool. No geometry is discarded.
            if overflow {
                if (data[record+2]==2u)!=(layer==1u) {continue;}
                if data[draw+1]==0 && (depth_only || data[data[7]+id*5+1]==0) {continue;}
                end=data[draw]/3;
            }
            for(var t=start;t<end;t++){
                var a:vec4f;
                var b:vec4f;
                var c:vec4f;
                if cached!=0u {
                    a=column(cached+4);
                    b=column(cached+8);
                    c=column(cached+12);
                } else {
                    let i=frame(1)+data[draw+2]+t*3;
                    let vertices=frame(0);
                    let model=matrix(data[record]);
                    let mvp=matrix(16)*model;
                    a=mvp*vec4f(column(vertices+9*data[i]).xyz,1.);
                    b=mvp*vec4f(column(vertices+9*data[i+1]).xyz,1.);
                    c=mvp*vec4f(column(vertices+9*data[i+2]).xyz,1.);
                    // Exhausted tiles bypass the checks in bin.wgsl.
                    if all(a.xyw==b.xyw) || all(b.xyw==c.xyw) || all(c.xyw==a.xyw) {continue;}
                    if (data[material+2]&64u)!=0 {
                        let det_model=dot(cross(model[0].xyz,model[1].xyz),model[2].xyz);
                        side=select(0u,select(1u,2u,det_model<0.),det_model!=0.);
                    }
                }
                let edges=weights(a,b,c,p);
                let total=dot(edges,vec3f(1.));
                let s=sign(total);
                // Legacy AddFace keeps clockwise winding. Compensate for
                // mirrored instances whose source mesh is shared.
                if side==select(1u,2u,s<0.) {continue;}
                if total==0. || any(edges*s<vec3f(0.)) {continue;}
                if (edges.x==0. && !inclusive(b,c,s)) || (edges.y==0. && !inclusive(c,a,s)) || (edges.z==0. && !inclusive(a,b,s)) {continue;}
                let w=edges/total;
                let clip=a+(b-a)*w.y+(c-a)*w.z;
                if clip.w<=0. || clip.z<0. || clip.z>clip.w {continue;}
                let depth=clip.z/clip.w;
                let order=(id<<8u)|t;
                if depth<result.depth || (layer==0 && depth==result.depth && order<winner) {continue;}
                let surface=data[record+2];
                if depth_only && surface==0u {
                    result.depth=depth;
                    result.early_key=key;
                    winner=order;
                    continue;
                }
                var va:u32;
                var vb:u32;
                var vc:u32;
                if cached!=0u {
                    va=data[cached+1];
                    vb=data[cached+2];
                    vc=data[cached+3];
                } else {
                    let i=frame(1)+data[draw+2]+t*3;
                    let vertices=frame(0);
                    va=vertices+9*data[i];
                    vb=vertices+9*data[i+1];
                    vc=vertices+9*data[i+2];
                }
                let x=column(va).xyz;
                let flags=data[material+2];
                var color=unpack4x8unorm(data[record+3])*(
                    unpack4x8unorm(data[va+8])*w.x+
                    unpack4x8unorm(data[vb+8])*w.y+
                    unpack4x8unorm(data[vc+8])*w.z);
                let mip=data[record+4];
                var emission=vec3f(0.);
                if data[material]!=0 || data[material+1]!=0 || flags!=0 ||
                    data[material+5]!=0 || data[material+7]!=0 {
                    let uv=mat3x2f(column(va+5).yz,column(vb+5).yz,column(vc+5).yz);
                    let tc=uv*w;
                    let wx=weights(a,b,c,p+vec2f(scale.x,0.));
                    let wy=weights(a,b,c,p+vec2f(0.,scale.y));
                    let tx=dot(wx,vec3f(1.));
                    let ty=dot(wy,vec3f(1.));
                    let dx=select(vec2f(0.),uv*(wx/tx)-tc,tx!=0.);
                    let dy=select(vec2f(0.),uv*(wy/ty)-tc,ty!=0.);
                    let paint=sample_material(material,color,tc,dx,dy,surface==1u);
                    color=paint.diffuse;
                    emission=paint.emission;
                } else if mip!=0 {
                    let uv=mat3x2f(column(va+5).yz,column(vb+5).yz,column(vc+5).yz);
                    let tc=uv*w;
                    if surface==1u {
                        let texel=filter_mip(mip,tc);
                        // default.frag:292-300. Approximate fwidth with
                        // perspective-correct finite differences in pixels.
                        let wx=weights(a,b,c,p+vec2f(scale.x,0.));
                        let wy=weights(a,b,c,p+vec2f(0.,scale.y));
                        let ax=filter_mip(mip,uv*(wx/dot(wx,vec3f(1.)))).a;
                        let ay=filter_mip(mip,uv*(wy/dot(wy,vec3f(1.)))).a;
                        let width=max(0.0001,(abs(ax-texel.a)+abs(ay-texel.a))*color.a);
                        color=vec4f(color.rgb*texel.rgb,saturate((color.a*texel.a-0.5)/width+0.5));
                    } else {color*=sample_mip(mip,tc);}
                }
                if data[material+6]!=0 {
                    let first=(matrix(data[record])*vec4f(x,1.)).xyz;
                    color.a*=glow_factor(material,first);
                }
                if surface==1u && color.a<=threshold {continue;}
                if layer==0 {
                    result.color=vec4f(color.rgb,1.);
                    result.emission=emission;
                    result.depth=depth;
                    result.early_key=key;
                    winner=order;
                } else {
                    if color.a<=0. {continue;}
                    if (flags&8u)!=0 {
                        additive+=emission*color.a;
                    } else {
                        let weight=color.a*(0.01+depth*depth*depth);
                        accum+=vec4f(color.rgb,1.)*weight;
                        glass_emission+=emission*weight;
                        reveal*=1.-color.a;
                    }
                }
                if !depth_only && depth>=result.nearest {
                    let y=column(vb).xyz;
                    let z=column(vc).xyz;
                    let local=x*w.x+y*w.y+z*w.z;
                    if frame(16)!=0 {
                        let model=matrix(data[record]);
                        result.position=(model*vec4f(local,1.)).xyz;
                        let face=normalize(cross((model*vec4f(y-x,0.)).xyz,(model*vec4f(z-x,0.)).xyz));
                        let interpolated=column(va+3).xyz*w.x+column(vb+3).xyz*w.y+column(vc+3).xyz*w.z;
                        var n=face;
                        if dot(interpolated,interpolated)>0.00001 {
                            // The spline basis can scale along its longitudinal axis.
                            let axes=mat3x3f(model[0].xyz,model[1].xyz,model[2].xyz);
                            n=normalize(axes*(interpolated/vec3f(dot(axes[0],axes[0]),dot(axes[1],axes[1]),dot(axes[2],axes[2]))));
                        }
                        result.normal=select(n,-n,dot(n,result.position)>0.);
                        result.draw_id=id;
                    }
                    let old=matrix(32)*matrix(data[record+1])*vec4f(local,1.);
                    result.nearest=depth;
                    result.expected=-1.;
                    if old.w>0. {
                        let delta=bitcast<vec2f>(vec2u(frame(12),frame(13)));
                        result.motion=(old.xy/old.w-p)/scale-delta;
                        result.expected=old.z/old.w;
                    }
                }
            }
        }
    }
    if accum.a>0. {
        result.color=result.color*reveal+vec4f(accum.rgb/accum.a,1.)*(1.-reveal);
        result.emission=result.emission*reveal+glass_emission/accum.a*(1.-reveal);
    }
    result.emission+=additive;
    if has_glass {result.early_key|=0x80000000u;}
    if any(additive>vec3f(0.)) {result.color.a=1.;}
    return result;
}
fn pixel_main(xy:vec2u,depth_only:bool){
    if xy.x>=data[1] || xy.y>=data[2] {return;}
    let index=xy.y*data[1]+xy.x;
    let bin=frame(3)+130*(xy.y/8*((data[1]+7)/8)+xy.x/8);
    // Standard sample locations in sixteenths of a pixel. Each pattern
    // starts at count - 1, preserving the original rotated 4x grid.
    let pattern=array<vec2f,15>(
        vec2f(8,8),
        vec2f(12,12),vec2f(4,4),
        vec2f(6,2),vec2f(14,6),vec2f(2,10),vec2f(10,14),
        vec2f(9,5),vec2f(7,11),vec2f(13,9),vec2f(5,3),
        vec2f(3,13),vec2f(1,7),vec2f(11,15),vec2f(15,1));
    let count=frame(22);
    let weight=1./f32(count);
    var depth=1.;
    var color=vec4f(0.);
    var emission=vec3f(0.);
    var nearest=Sample();
    for(var lane=0u;lane<count;lane++){
        let value=raster(vec2f(xy)+pattern[count-1u+lane]/16.,bin,(f32(lane)+0.5)*weight,depth_only,index);
        depth=min(depth,value.depth);
        color+=value.color*weight;
        emission+=value.emission*weight;
        if value.nearest>=nearest.nearest {nearest=value;}
    }
    data[data[5]+index]=bitcast<u32>(depth);
    if depth_only {
        // Raw color and expected depth are not live until the final pass.
        if count==1u {
            data[frame(4)+index]=nearest.early_key;
            data[frame(7)+index]=data[bin];
        }
        return;
    }
    if frame(16)==0 {color+=vec4f(emission,0.);}
    data[frame(4)+index]=pack4x8unorm(color);
    data[frame(5)+index*2]=bitcast<u32>(nearest.motion.x);
    data[frame(5)+index*2+1]=bitcast<u32>(nearest.motion.y);
    data[frame(6)+index]=bitcast<u32>(nearest.nearest);
    data[frame(7)+index]=bitcast<u32>(nearest.expected);
    if frame(16)!=0 {
        let header=frame(16);
        data[data[header+19]+index]=pack4x8unorm(vec4f(emission,0.));
        let g=data[header+1]+8*index;
        for(var j=0u;j<3;j++){
            data[g+j]=bitcast<u32>(nearest.position[j]);
            data[g+4+j]=bitcast<u32>(nearest.normal[j]);
        }
        data[g+3]=nearest.draw_id;
        data[g+7]=data[data[header+5]+nearest.draw_id];
    }
}
@compute @workgroup_size(8,8)
fn shade(@builtin(global_invocation_id) id:vec3u){pixel_main(id.xy,frame(18)==0);}
