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
    face:vec3f,
    draw_id:u32,
    early_key:u32,
    overlay:u32,
    overlay_depth:f32,
    lod:f32,
    variance:f32,
}
struct Pane {
    depth:f32,
    order:u32,
    color:vec4f,
    light:vec3f,
}
fn before(a:Pane,b:Pane)->bool {
    return a.depth<b.depth || (a.depth==b.depth && a.order<b.order);
}
fn raster(pixel:vec2f,bin:u32,threshold:f32,depth_only:bool,index:u32)->Sample{
    let size=vec2f(f32(data[1]),f32(data[2]));
    let native_cab=frame(18)>=2u;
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
    // Cab sheets are rendered over the world, never mixed into its WBOIT.
    // Peel overlapping samples back-to-front. No fixed layer limit and no
    // dependency on the order in which GPU workgroups appended bin keys.
    var cab_over=vec4f(0.);
    var cab_light=vec3f(0.);
    var last_depth=-1.;
    var last_order=0u;
    // At 1x the depth prepass already found the nearest visible opaque or
    // alpha-tested triangle. Replay its key plus only the late candidates.
    // Inline keys append, whereas newly spilled keys prepend to the list.
    // Each pass is separated by a UAV barrier. Higher coverage counts and
    // exhausted bins keep the full scan because they have multiple winners.
    var early_count=0u;
    var prior=0u;
    if !depth_only && !overflow && !native_cab && frame(22)==1u {
        early_count=data[frame(7)+index];
        let packed=data[frame(4)+index];
        has_glass=(packed&0x80000000u)!=0u;
        prior=packed&0x7fffffffu;
    }
    // First find the opaque winner, then accumulate all glass in front.
    for(var layer=0u; ;layer++){
        if layer>0u && (depth_only || !has_glass) {break;}
        // Keep a sorted batch of farthest fragments. Deep stacks (e.g.
        // looking through every coach) resume after the last composite.
        // Each sample keeps its own depth and authored tie-break order.
        var panes:array<Pane,16>;
        var layers=0u;
        var node=data[bin+1];
        let skip=select(early_count,0u,layer>0u);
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
                if layer>0u && !glass {continue;}
                var order_key=key;
                if (key&0x40000000u)==0u {
                    // Reject pixels outside a triangle's conservative tile-local
                    // bounds before chasing clip, material or texture pointers.
                    let xy=vec2u(pixel)%8u;
                    let bounds=(vec4u(key)>>vec4u(18u,21u,24u,27u))&vec4u(7u);
                    if any(xy<bounds.xy) || any(xy>bounds.zw) {continue;}
                    cached=frame(47)+((key&0x3ffffu)-1u)*16u;
                    order_key=data[cached];
                    side=order_key>>30u;
                }
                has_glass=has_glass || glass;
                id=(order_key&0x3fffffffu)>>8u;
                start=order_key&255u;
                end=start+1;
            }
            let record=frame(2)+5*id;
            let cab=id>=frame(28);
            if native_cab && !cab {continue;}
            let ordered=cab || id>=frame(78);
            if layer>1u && !ordered {continue;}
            let material=frame(17)+10*id;
            let draw=data[6]+id*5;
            // A tile scans the full visible list only after exhausting
            // the global pool. No geometry is discarded.
            if overflow {
                if layer>0u && data[record+2]!=2u {continue;}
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
                    let mvp=matrix(select(16u,data[0]+29,cab))*model;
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
                var depth=clip.z/clip.w;
                let order=(id<<8u)|t;
                // Round off interpolation noise on co-planar cab quads.
                // Reverse-Z ties go to the later object/face declaration.
                if cab {
                    depth=bitcast<f32>((bitcast<u32>(depth)+8u)&0xfffffff0u);
                    if depth==result.depth && order<winner {continue;}
                }
                if ordered && layer>0u && (depth<last_depth || (depth==last_depth && order<=last_order)) {continue;}
                if depth<result.depth || (layer==0 && depth==result.depth && order<winner) {continue;}
                let surface=data[record+2];
                let flags=data[material+2];
                // OpenBVE/Graphics/NewRenderer.cs:233-244,354-363. Even a
                // smooth alpha image can contain solid door frames and walls.
                // Skip the extra sampling for wholly translucent draw types.
                let can_occlude=(data[record+3]>>24u)==255u && (flags&8u)==0u && data[material+6]==0u;
                if surface==2u && layer==0u && !can_occlude {continue;}
                if !cab && frame(16)!=0u {
                    let lh=frame(16);
                    if data[lh+23]==2u && (data[lh+44]&8u)!=0u {
                        let dissolve=(data[data[lh+24]+id]>>8u)&255u;
                        if dissolve!=0u {
                            let keep=1.-f32(dissolve)/255.;
                            let ph=data[lh+11];
                            let q=floor(pixel)+vec2f(f32(ph&7u)*5.588238,f32((ph>>3u)&7u)*5.588238);
                            let ign=fract(52.9829189*fract(0.06711056*q.x+0.00583715*q.y));
                            if ign>=keep {continue;}
                        }
                    }
                }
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
                var color=unpack4x8unorm(data[record+3])*(
                    unpack4x8unorm(data[va+8])*w.x+
                    unpack4x8unorm(data[vb+8])*w.y+
                    unpack4x8unorm(data[vc+8])*w.z);
                let mip=data[record+4];
                var emission=vec3f(0.);
                var lod=0.;
                if data[material]!=0 || data[material+1]!=0 || flags!=0 ||
                    data[material+5]!=0 || data[material+7]!=0 {
                    let uv=mat3x2f(column(va+5).yz,column(vb+5).yz,column(vc+5).yz);
                    let tc=uv*w;
                    let wx=weights(a,b,c,p+vec2f(scale.x,0.));
                    let wy=weights(a,b,c,p+vec2f(0.,scale.y));
                    // Quotient rule on homogeneous edge planes. Sampling
                    // a neighbouring UV can cross the horizon at grazing angles.
                    let dx=(uv*wx-tc*dot(wx,vec3f(1.)))/total;
                    let dy=(uv*wy-tc*dot(wy,vec3f(1.)))/total;
                    let ratio=select(vec2f(1.),size/max(vec2f(1.),vec2f(f32(frame(74)),f32(frame(75)))),native_cab);
                    let footprint=select(vec2f(bitcast<f32>(frame(49))),ratio,cab);
                    if !depth_only && (frame(48)==4u || frame(51)==index) && (flags&128u)==0u {
                        let dims=resident_size(select(data[material],data[material+1],data[material]==0u));
                        let ax=length(dx*dims)*footprint.x;
                        let ay=length(dy*dims)*footprint.y;
                        let aniso=f32(max(frame(50),frame(52)>>8u));
                        lod=log2(max(1.,max(min(ax,ay),max(ax,ay)/max(1.,aniso))));
                    }
                    let paint=sample_material(material,color,tc,dx*footprint.x,dy*footprint.y,surface==1u);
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
                // Avoid counting the same pixel again in WBOIT. Allow
                // roundoff from barycentric colour interpolation, while
                // keeping even 254/255 authored alpha translucent.
                if surface==2u {
                    let solid=can_occlude && color.a>=0.999999;
                    if solid!=(layer==0u) {continue;}
                }
                if layer==0 {
                    result.color=vec4f(color.rgb,1.);
                    result.emission=emission;
                    result.depth=depth;
                    result.early_key=key;
                    winner=order;
                } else {
                    if color.a<=0. {continue;}
                    if frame(51)==index && depth>=result.overlay_depth {
                        result.overlay=id+1u;
                        result.overlay_depth=depth;
                    }
                    if ordered {
                        let pane=Pane(depth,order,select(color,vec4f(0.),(flags&8u)!=0u),emission*color.a);
                        var pos=min(layers,16u);
                        layers+=1u;
                        while pos>0u {
                            let prev=panes[pos-1u];
                            if !before(pane,prev) {break;}
                            if pos<16u {panes[pos]=prev;}
                            pos--;
                        }
                        if pos<16u {panes[pos]=pane;}
                    } else if (flags&8u)!=0 {
                        let halo=data[material+7]>>24u;
                        let physical=frame(16)!=0u && data[frame(16)+34]!=0u;
                        let strength=select(1.,select(0.32,0.,halo==1u),halo==1u || (halo==2u && physical));
                        additive+=emission*(color.a*strength);
                    } else {
                        let weight=color.a*(0.01+depth*depth*depth);
                        accum+=vec4f(color.rgb,1.)*weight;
                        glass_emission+=emission*weight;
                        reveal*=1.-color.a;
                    }
                }
                // Peel vehicle glass in reverse-Z order. A tinted partition
                // cannot own the backing door's G-buffer, depth or motion.
                if ordered && layer>0u && result.depth>0. {continue;}
                // A halo has no physical surface. Ordinary additive sprites
                // still participate in picking and motion over empty sky.
                if layer>0u && (flags&8u)!=0u && (data[material+7]>>24u)!=0u {continue;}
                // A lightly tinted pane contributes to WBOIT but must not
                // replace the visible track's position, normal and velocity.
                // Keep the nearest pane as a fallback when looking into sky.
                if layer>0u && result.depth>0. && frame(16)!=0u &&
                    (color.a<0.5 || (flags&8u)!=0u) {
                    if cab && result.draw_id<frame(28) {continue;}
                    if data[frame(16)+23]==2u {
                        let finishes=data[frame(16)+24];
                        if data[finishes+result.draw_id]!=1u && data[finishes+id]==1u {continue;}
                    }
                }
                if !depth_only && (depth>result.nearest || (depth==result.nearest && id>=result.draw_id)) {
                    let y=column(vb).xyz;
                    let z=column(vc).xyz;
                    let local=x*w.x+y*w.y+z*w.z;
                    if frame(16)!=0 {
                        let model=matrix(data[record]);
                        result.position=(model*vec4f(local,1.)).xyz;
                        let face=normalize(cross((model*vec4f(y-x,0.)).xyz,(model*vec4f(z-x,0.)).xyz));
                        let interpolated=column(va+3).xyz*w.x+column(vb+3).xyz*w.y+column(vc+3).xyz*w.z;
                        // default.vert:245,278 preserves the authored normal.
                        // Some legacy doors deliberately face the light with
                        // (0,1,0) across the entire wall. Flipping that vector
                        // towards the eye per pixel cuts the wall at eye level.
                        // Only orient the missing-normal geometric fallback.
                        var n=select(face,-face,dot(face,result.position)>0.);
                        if dot(interpolated,interpolated)>0.00001 {
                            // The spline basis can scale along its longitudinal axis.
                            let axes=mat3x3f(model[0].xyz,model[1].xyz,model[2].xyz);
                            n=normalize(axes*(interpolated/vec3f(dot(axes[0],axes[0]),dot(axes[1],axes[1]),dot(axes[2],axes[2]))));
                        }
                        // Integrate normal variation over the pixel footprint.
                        let ns=mat3x3f(column(va+3).xyz,column(vb+3).xyz,column(vc+3).xyz);
                        let wx=weights(a,b,c,p+vec2f(scale.x,0.));
                        let wy=weights(a,b,c,p+vec2f(0.,scale.y));
                        let gx=(ns*wx-interpolated*dot(wx,vec3f(1.)))/total;
                        let gy=(ns*wy-interpolated*dot(wy,vec3f(1.)))/total;
                        result.variance=min(0.15,(dot(gx,gx)+dot(gy,gy))/6.);
                        result.face=face;
                        result.normal=n;
                        result.draw_id=id;
                        result.lod=lod;
                    }
                    let old=matrix(32)*matrix(data[record+1])*vec4f(local,1.);
                    result.nearest=depth;
                    result.expected=-1.;
                    if old.w>0. {
                        let off=select(12u,45u,cab);
                        let delta=bitcast<vec2f>(vec2u(frame(off),frame(off+1)));
                        result.motion=(old.xy/old.w-p)/scale-delta;
                        // Don't reproject yesterday's glyph onto a new
                        // ATS state. Native samples use spatial AA only.
                        if !cab {result.expected=old.z/old.w;}
                    }
                }
            }
        }
        if layer>0u {
            for(var j=0u;j<min(layers,16u);j++){
                let pane=panes[j];
                last_order=pane.order;
                last_depth=pane.depth;
                cab_over=vec4f(pane.color.rgb,1.)*pane.color.a+cab_over*(1.-pane.color.a);
                cab_light=pane.light+cab_light*(1.-pane.color.a);
            }
            if layers<=16u {break;}
        }
    }
    if accum.a>0. {
        result.color=result.color*reveal+vec4f(accum.rgb/accum.a,1.)*(1.-reveal);
        result.emission=result.emission*reveal+glass_emission/accum.a*(1.-reveal);
    }
    result.emission+=additive;
    result.color=cab_over+result.color*(1.-cab_over.a);
    result.emission=cab_light+result.emission*(1.-cab_over.a);
    if result.draw_id>=frame(28) && (cab_over.a>0. || any(cab_light>vec3f(0.))) {result.expected=-1.;}
    if has_glass {result.early_key|=0x80000000u;}
    if any(additive>vec3f(0.)) {result.color.a=1.;}
    return result;
}
fn pixel_main(xy:vec2u,depth_only:bool){
    let native_cab=frame(18)>=2u;
    let src=vec2u(data[1],data[2]);
    let dst=select(src,vec2u(frame(74),frame(75)),native_cab);
    if any(xy>=dst) {return;}
    let ratio=vec2f(src)/vec2f(dst);
    let coord=min(vec2u((vec2f(xy)+0.5)*ratio),src-1u);
    let index=coord.y*src.x+coord.x;
    let bin=frame(3)+130*(coord.y/8*((src.x+7)/8)+coord.x/8);
    // Standard sample locations in sixteenths of a pixel. Each pattern
    // starts at count - 1, preserving the original rotated 4x grid.
    let pattern=array<vec2f,15>(
        vec2f(8,8),
        vec2f(12,12),vec2f(4,4),
        vec2f(6,2),vec2f(14,6),vec2f(2,10),vec2f(10,14),
        vec2f(9,5),vec2f(7,11),vec2f(13,9),vec2f(5,3),
        vec2f(3,13),vec2f(1,7),vec2f(11,15),vec2f(15,1));
    let count=select(frame(22),1u,native_cab);
    let weight=1./f32(count);
    var depth=1.;
    var color=vec4f(0.);
    var emission=vec3f(0.);
    var nearest=Sample();
    for(var lane=0u;lane<count;lane++){
        let value=raster((vec2f(xy)+pattern[count-1u+lane]/16.)*ratio,bin,(f32(lane)+0.5)*weight,depth_only,index);
        depth=min(depth,value.depth);
        color+=value.color*weight;
        emission+=value.emission*weight;
        if value.nearest>=nearest.nearest {nearest=value;}
    }
    if native_cab {
        // Keep the reconstructed view through transparent windows. Only
        // opaque instruments and their ordered overlays replace the output.
        if depth>0. {
            let lh=frame(16);
            let axis=column(lh+36).xyz;
            let flags=data[lh+44];
            let cut=select(0.,bitcast<f32>(data[lh+45]),(flags&16u)!=0u);
            let direct=saturate(dot(nearest.normal,axis))*(1.-cut);
            let shade=select(
                vec3f(saturate((178./255.)*(1.+direct))),
                vec3f(saturate(0.32+0.68*direct)),
                (flags&1u)!=0u
            );
            data[frame(76)+xy.y*dst.x+xy.x]=pack4x8unorm(vec4f(color.rgb*shade+emission,1.));
        } else if frame(18)==3u {
            data[frame(76)+xy.y*dst.x+xy.x]=0u;
        }
        return;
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
        var rough=data[data[header+5]+nearest.draw_id];
        var finish=0u;
        if nearest.draw_id>=frame(28) && nearest.nearest>0. {
            finish=7u;
            rough=bitcast<u32>(1.);
        } else if data[header+23]==2u && nearest.nearest>0. {
            finish=data[data[header+24]+nearest.draw_id]&255u;
            let flags=data[header+44];
            let outdoor_f=select(1.,1.-bitcast<f32>(data[header+45]),(flags&16u)!=0u);
            let raw_wet=bitcast<f32>(data[header+25])*outdoor_f;
            let up_f=smoothstep(0.45,0.95,nearest.normal.y);
            let wet=raw_wet*up_f;
            var puddle=0.5;
            if wet>0.01 {
                let cell=floor(nearest.position.xz*0.35);
                let fr=fract(nearest.position.xz*0.35);
                let sm=fr*fr*(3.-2.*fr);
                let h00=fract(sin(dot(cell,vec2f(127.1,311.7)))*43758.5453);
                let h10=fract(sin(dot(cell+vec2f(1.,0.),vec2f(127.1,311.7)))*43758.5453);
                let h01=fract(sin(dot(cell+vec2f(0.,1.),vec2f(127.1,311.7)))*43758.5453);
                let h11=fract(sin(dot(cell+vec2f(1.,1.),vec2f(127.1,311.7)))*43758.5453);
                puddle=smoothstep(0.28,0.76,mix(mix(h00,h10,sm.x),mix(h01,h11,sm.x),sm.y));
            }
            // Reflect only the running face of dry rail profiles; wet weather adds crisp sheen on
            // rails, sleepers/ballast puddles, platforms, metal fittings, and car windows.
            if finish==2u {
                let base_r=mix(0.38,0.13,smoothstep(0.45,0.94,nearest.normal.y));
                rough=bitcast<u32>(max(0.055,base_r-0.065*wet-0.03*raw_wet));
            } else if finish==3u {
                rough=bitcast<u32>(max(0.06,0.12-0.055*raw_wet));
            } else if finish==4u {
                rough=bitcast<u32>(mix(0.84,mix(0.22,0.08,puddle),sqrt(wet)));
            } else if finish==6u {
                rough=bitcast<u32>(max(0.09,0.28-0.15*wet-0.03*raw_wet));
            } else if finish==0u && wet>0.18 {
                let damp_r=mix(0.46,0.15,puddle);
                rough=bitcast<u32>(mix(bitcast<f32>(rough),damp_r,smoothstep(0.18,0.95,wet)));
            } else if finish==1u || finish==5u || finish==8u {rough=bitcast<u32>(1.);}
        }
        // Authored shading normals can be tangent to the triangle. Keep
        // the independent geometric normal in the unused finish bytes.
        data[g+3]=finish|(pack4x8snorm(vec4f(nearest.face,0.))<<8u);
        if finish!=7u && data[header+23]==2u && nearest.variance>0.000001 {
            let a=bitcast<f32>(rough);
            rough=bitcast<u32>(sqrt(sqrt(min(1.,a*a*a*a+nearest.variance))));
        }
        data[g+7]=rough;
        if frame(51)==index {
            data[data[0]+53]=select(0u,nearest.draw_id+1u,nearest.nearest>0.);
            data[data[0]+54]=nearest.overlay;
            data[data[0]+55]=bitcast<u32>(nearest.lod);
        }
        let mode=frame(48);
        if mode>0u && mode<=5u {
            var value=color.rgb;
            if mode==2u {value=nearest.normal*0.5+0.5;}
            if mode==3u {value=vec3f(bitcast<f32>(rough));}
            if mode==4u {value=vec3f(nearest.lod/6.,1.-nearest.lod/6.,0.2);}
            if mode==5u {
                value=vec3f(0.);
                let cells=data[header+34];
                if cells!=0u {
                    let p=nearest.position;
                    let cell=bitcast<vec3u>(vec3i(floor(p/16.)));
                    let hash=cell.x*73856093u ^ cell.y*19349663u ^ cell.z*83492791u;
                    let bucket=data[header+35]+(hash&(cells-1u));
                    for(var j=data[bucket];j<data[bucket+1];j++){
                        let lamp=data[j];
                        let source=column(lamp);
                        var d=source.xyz-p;
                        if (frame(52)&1u)!=0u {
                            let axis=column(lamp+8).xyz;
                            d-=axis*clamp(dot(d,axis)/max(dot(axis,axis),1.e-6),-1.,1.);
                        }
                        let d2=dot(d,d);
                        if d2<source.w {value+=vec3f(0.12,1./(1.+d2),0.04);}
                    }
                }
            }
            data[frame(56)+index]=pack4x8unorm(vec4f(select(vec3f(0.),value,nearest.nearest>0.),1.));
        }
    }
}
@compute @workgroup_size(8,8)
fn shade(@builtin(global_invocation_id) id:vec3u){pixel_main(id.xy,frame(18)==0);}
