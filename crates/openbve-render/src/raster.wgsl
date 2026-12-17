// Frame tail at data[0], see frame.rs. Each pixel owns four independent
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
}
fn raster(pixel:vec2f,bin:u32,lane:u32,depth_only:bool)->Sample{
    let size=vec2f(f32(data[1]),f32(data[2]));
    let scale=vec2f(2.,-2.)/size;
    let p=(pixel-0.5*size)*scale;
    let vp=matrix(16);
    let overflow=(data[bin]&0x80000000u)!=0;
    let count=select(data[bin],data[3],overflow);
    var result=Sample();
    var accum=vec4f(0.);
    var glass_emission=vec3f(0.);
    var additive=vec3f(0.);
    var reveal=1.;
    var winner=0u;
    // First find the opaque winner, then accumulate all glass in front.
    for(var layer=0u;layer<select(2u,1u,depth_only);layer++){
        var node=data[bin+1];
        for(var item=0u;item<count;item++){
            var id=item;
            var start=0u;
            var end=1u;
            if !overflow {
                var key=0u;
                if item<128 {
                    key=data[bin+2+item];
                } else {
                    key=data[node];
                    node=data[node+1];
                }
                id=key>>8u;
                start=key&255u;
                end=start+1;
            }
            let record=frame(2)+5*id;
            let surface=data[record+2];
            let material=frame(17)+10*id;
            let flags=data[material+2];
            if (surface==2u)!=(layer==1u) {continue;}
            let draw=data[6]+id*5;
            // A tile scans the full visible list only after exhausting
            // the global pool. No geometry is discarded.
            if overflow {
                if data[draw+1]==0 && (depth_only || data[data[7]+id*5+1]==0) {continue;}
                end=data[draw]/3;
            }
            let indices=frame(1)+data[draw+2];
            let vertices=frame(0);
            let mvp=vp*matrix(data[record]);
            for(var t=start;t<end;t++){
                let i=indices+t*3;
                let va=vertices+9*data[i];
                let vb=vertices+9*data[i+1];
                let vc=vertices+9*data[i+2];
                let x=column(va).xyz;
                let y=column(vb).xyz;
                let z=column(vc).xyz;
                let a=mvp*vec4f(x,1.);
                let b=mvp*vec4f(y,1.);
                let c=mvp*vec4f(z,1.);
                let edges=weights(a,b,c,p);
                let total=dot(edges,vec3f(1.));
                let s=sign(total);
                // Legacy AddFace keeps clockwise winding. Compensate for
                // mirrored instances whose source mesh is shared.
                if (flags&64u)!=0 {
                    let model=matrix(data[record]);
                    if s*dot(cross(model[0].xyz,model[1].xyz),model[2].xyz)>0. {continue;}
                }
                if total==0. || any(edges*s<vec3f(0.)) {continue;}
                if (edges.x==0. && !inclusive(b,c,s)) || (edges.y==0. && !inclusive(c,a,s)) || (edges.z==0. && !inclusive(a,b,s)) {continue;}
                let w=edges/total;
                let clip=a+(b-a)*w.y+(c-a)*w.z;
                if clip.w<=0. || clip.z<0. || clip.z>clip.w {continue;}
                let depth=clip.z/clip.w;
                let order=(id<<8u)|t;
                if depth<result.depth || (layer==0 && depth==result.depth && order<winner) {continue;}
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
                if surface==1u && color.a<=(f32(lane)+0.5)*0.25 {continue;}
                if layer==0 {
                    result.color=vec4f(color.rgb,1.);
                    result.emission=emission;
                    result.depth=depth;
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
    if any(additive>vec3f(0.)) {result.color.a=1.;}
    return result;
}
fn pixel_main(xy:vec2u,depth_only:bool){
    if xy.x>=data[1] || xy.y>=data[2] {return;}
    let index=xy.y*data[1]+xy.x;
    let bin=frame(3)+130*(xy.y/16*((data[1]+15)/16)+xy.x/16);
    let pattern=array<vec2f,4>(vec2f(3,1),vec2f(7,3),vec2f(1,5),vec2f(5,7));
    var depth=1.;
    var color=vec4f(0.);
    var emission=vec3f(0.);
    var nearest=Sample();
    for(var lane=0u;lane<4;lane++){
        let value=raster(vec2f(xy)+pattern[lane]/8.,bin,lane,depth_only);
        depth=min(depth,value.depth);
        color+=value.color*0.25;
        emission+=value.emission*0.25;
        if value.nearest>=nearest.nearest {nearest=value;}
    }
    data[data[5]+index]=bitcast<u32>(depth);
    if depth_only {return;}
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
