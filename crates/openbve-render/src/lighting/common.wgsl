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

fn env_flags()->u32 {return light(44);}
fn photorealistic()->bool {return modern() && (env_flags()&1u)!=0u;}
fn physical_sky_enabled()->bool {return modern() && (env_flags()&2u)!=0u;}
fn auto_exposure_enabled()->bool {return modern() && (env_flags()&4u)!=0u && light(52)!=0u;}
fn far_fade_enabled()->bool {return modern() && (env_flags()&8u)!=0u;}
fn tunnel_sky_cut_enabled()->bool {return modern() && (env_flags()&16u)!=0u;}
fn solar_ephemeris_active()->bool {return modern() && (env_flags()&32u)!=0u;}
fn headlight_high_beam()->bool {return (env_flags()&64u)!=0u;}
fn headlight_enabled()->bool {return (env_flags()&128u)!=0u || env_flags()==0u;}
fn in_3d_cab()->bool {return modern() && (env_flags()&256u)!=0u;}
fn wiper_mask_active()->bool {return (env_flags()&512u)!=0u;}
fn rain_intensity()->f32 {return bitcast<f32>(light(67));}
fn train_speed_mps()->f32 {return bitcast<f32>(light(69));}
fn cab_sway_x()->f32 {return bitcast<f32>(light(71));}
fn sky_cut()->f32 {return select(0.,bitcast<f32>(light(45)),tunnel_sky_cut_enabled());}
fn outdoor_factor()->f32 {return 1.-sky_cut();}

fn effective_exposure()->f32 {
    if auto_exposure_enabled() {
        let state=light(52);
        if data[state+3u]!=0u {return bitcast<f32>(data[state]);}
    }
    return bitcast<f32>(light(26));
}

fn solar_tint()->vec3f {
    let packed=light(51);
    if packed==0u {return vec3f(1.);}
    return unpack4x8unorm(packed).rgb;
}

fn solar_scale()->f32 {
    let s=bitcast<f32>(light(57));
    return select(1.,s,s>0. || solar_ephemeris_active());
}

fn view_ray(xy:vec2u)->vec3f {
    let w=max(1.,f32(data[1]));
    let h=max(1.,f32(data[2]));
    let ndc=vec2f((f32(xy.x)+0.5)/w*2.-1.,1.-(f32(xy.y)+0.5)/h*2.);
    let fwd=bitcast<vec3f>(vec3u(light(58),light(59),light(60)));
    let right=bitcast<vec3f>(vec3u(light(61),light(62),light(63)));
    let up=bitcast<vec3f>(vec3u(light(64),light(65),light(66)));
    let dir=fwd+ndc.x*right+ndc.y*up;
    return dir*inverseSqrt(max(dot(dir,dir),1e-6));
}

fn sky_hash(p:vec2f)->f32 {
    let q=fract(p*vec2f(123.34,456.21));
    let d=dot(q,q+45.32);
    return fract((q.x+q.y)*d);
}

fn sky_noise(p:vec2f)->f32 {
    let i=floor(p);
    let f=fract(p);
    let u=f*f*(3.-2.*f);
    let a=sky_hash(i);
    let b=sky_hash(i+vec2f(1.,0.));
    let c=sky_hash(i+vec2f(0.,1.));
    let d=sky_hash(i+vec2f(1.,1.));
    return mix(mix(a,b,u.x),mix(c,d,u.x),u.y);
}

fn cloud_fbm(p:vec2f)->f32 {
    var v=0.;
    var amp=0.52;
    var q=p;
    for(var k=0u;k<4u;k++){
        v+=amp*sky_noise(q);
        q=q*2.03+vec2f(17.3,9.7);
        amp*=0.5;
    }
    return v;
}

// Lightweight Rayleigh/Mie sky dome + animated cloud layer (< 0.5 ms GPU cost).
fn physical_sky_color(dir:vec3f, include_clouds:bool)->vec3f {
    let out_f=outdoor_factor();
    if out_f<=0.002 {return vec3f(0.);}
    let s=sun();
    let sun_y=s.y;
    let day_t=smoothstep(-0.08,0.22,sun_y);
    let sunset_t=smoothstep(-0.10,0.02,sun_y)*(1.-smoothstep(0.05,0.34,sun_y));
    let haze=bitcast<f32>(light(47));
    let cover=bitcast<f32>(light(46));

    let up_t=saturate(dir.y);
    let zenith_day=mix(vec3f(0.11,0.32,0.74),vec3f(0.36,0.44,0.54),haze*0.7+cover*0.45);
    let horizon_day=mix(vec3f(0.56,0.75,0.94),vec3f(0.68,0.72,0.76),haze*0.65+cover*0.5);
    let zenith_night=vec3f(0.015,0.024,0.052);
    let horizon_night=vec3f(0.04,0.06,0.11);

    let zenith=mix(zenith_night,zenith_day,day_t);
    let mut_horizon=mix(horizon_night,horizon_day,day_t);
    let sun_dot=saturate(dot(dir,s));
    let sunset_band=vec3f(1.0,0.42,0.14)*sunset_t*(0.45+0.95*pow(sun_dot,3.));
    let horizon=mut_horizon+sunset_band*(1.-cover*0.55);

    var sky=mix(horizon,zenith,pow(up_t,0.48));
    // Below-horizon ground hemisphere reflection bounce.
    if dir.y<0. {
        let ground=mix(vec3f(0.02,0.025,0.03),vec3f(0.16,0.18,0.20),day_t)*(1.-0.3*cover);
        sky=mix(horizon*0.75,ground,smoothstep(0.,-0.25,dir.y));
    }

    // Mie forward scatter aureole & crisp solar disk.
    let mie=pow(sun_dot,8.)*(0.24+0.36*haze+0.55*sunset_t);
    let disk=smoothstep(0.99945,0.99985,sun_dot)*3.2;
    let sun_col=mix(vec3f(1.0,0.50,0.22),vec3f(1.0,0.97,0.90),smoothstep(0.02,0.28,sun_y));
    sky+=sun_col*(mie+disk*(1.-cover*0.85))*day_t*solar_scale();

    if include_clouds && dir.y>0.015 && cover>0.02 {
        let t_sec=bitcast<f32>(light(48));
        let plane=dir.xz/(dir.y+0.12)*1.65+vec2f(t_sec*0.008,t_sec*0.003);
        let n=cloud_fbm(plane);
        let threshold=1.-cover*0.78;
        let density=smoothstep(threshold-0.18,threshold+0.28,n)*smoothstep(0.015,0.20,dir.y);
        let lit_cloud=mix(vec3f(0.12,0.15,0.22),vec3f(0.96,0.96,0.98),day_t)+sunset_band*0.65;
        let dark_cloud=mix(vec3f(0.03,0.04,0.07),vec3f(0.42,0.46,0.52),day_t)*(1.-0.35*cover);
        let silver=pow(sun_dot,6.)*0.42*day_t*(1.-0.4*cover);
        let cloud_col=mix(dark_cloud,lit_cloud,0.45+0.55*saturate(n))+sun_col*silver;
        sky=mix(sky,cloud_col,density*0.88);
    }

    return saturate(sky*out_f);
}

// LibRender2/Lighting/Lighting.cs and assets/Shaders/default.vert:110-122.
// Route ambient already includes baked indirect fill. Restrict modern AO
// to contact contrast so an enclosed platform retains its authored light.
fn route_light()->bool {return light(20)!=0;}
fn direct_color()->vec3f {
    var c=vec3f(0.75);
    if route_light() {c=unpack4x8unorm(light(21)).rgb;}
    if photorealistic() {
        c=solar_tint()*1.28*solar_scale();
    } else if solar_ephemeris_active() {
        c*=mix(vec3f(1.),solar_tint(),0.55)*solar_scale();
    }
    return c*outdoor_factor();
}
fn diffuse_light(ao:f32, direct:f32, indirect:vec3f)->vec3f {
    var ambient=vec3f(0.25*ao);
    if route_light() {
        ambient=unpack4x8unorm(light(20)).rgb*mix(1.,ao,0.18);
    }
    let value=ambient+direct_color()*direct+indirect;
    return select(value,saturate(value),route_light());
}

fn finish(i:u32)->u32 {return data[light(1)+8*i+3]&255u;}
fn face_normal(i:u32)->vec3f {
    let face=unpack4x8snorm(data[light(1)+8*i+3]>>8u).xyz;
    return select(normal(i),face,dot(face,face)>0.);
}
fn modern()->bool {return light(23)==2u;}
fn authored(i:u32)->vec3f {
    // OpenBVE/Graphics/NewRenderer.cs:320-336, Colors.Color24.cs:128.
    // The cab uses LightGrey ambient and directional illumination even
    // on routes with heavily tinted light. Track.Brightness is applied
    // separately to daytime texels in sample_material().
    if finish(i)==7u {
        let axis=bitcast<vec3f>(vec3u(light(36),light(37),light(38)));
        let direct=saturate(dot(normal(i),axis))*outdoor_factor()*solar_scale();
        if photorealistic() {
            return vec3f(saturate(0.32+0.68*direct))*mix(vec3f(1.),solar_tint(),0.45*direct);
        }
        return vec3f(saturate((178./255.)*(1.+direct)));
    }
    return diffuse_light(1.,saturate(dot(normal(i),sun())),vec3f(0.));
}
fn sky_light()->vec3f {
    let out_f=outdoor_factor();
    if photorealistic() {
        let day_t=smoothstep(-0.08,0.22,sun().y);
        let haze=bitcast<f32>(light(47));
        let sky=mix(vec3f(0.05,0.07,0.12),mix(vec3f(0.38,0.48,0.62),vec3f(0.50,0.52,0.55),haze),day_t);
        return mix(vec3f(0.018),sky,out_f);
    }
    let base=unpack4x8unorm(light(20)).rgb;
    if tunnel_sky_cut_enabled() {
        return mix(base*0.14,base,out_f);
    }
    return base;
}
fn environment_light(i:u32)->vec3f {
    let dir=reflect(normalize(position(i)),normal(i));
    if physical_sky_enabled() {
        return physical_sky_color(dir,true);
    }
    return mix(vec3f(0.16,0.18,0.21),vec3f(0.60,0.79,1.),smoothstep(-0.15,0.45,dir.y))*sky_light();
}
fn surface_f0(i:u32)->f32 {
    let kind=finish(i);
    if kind==2u {return 0.52;}
    if kind==6u {return 0.36;}
    let wet=bitcast<f32>(light(25))*outdoor_factor();
    if kind==3u {return 0.04+0.05*wet;}
    if wet>0.01 && (kind==4u || kind==0u) {
        return 0.04+0.04*wet*smoothstep(0.45,0.95,normal(i).y);
    }
    return 0.04;
}
fn reflected_weight(i:u32,v:vec3f)->f32 {
    let f0=surface_f0(i);
    let fresnel=f0+(1.-f0)*pow(1.-saturate(dot(normal(i),v)),5.);
    let limit=bitcast<f32>(frame(65));
    return fresnel*(1.-smoothstep(min(0.10,0.25*limit),max(limit,0.001),roughness(i)));
}
// Trowbridge-Reitz distribution, Schlick Fresnel and Smith masking.
fn highlight(i:u32,v:vec3f,l:vec3f)->f32 {
    let n=normal(i);
    let nl=saturate(dot(n,l));
    let nv=max(0.001,saturate(dot(n,v)));
    let h=(v+l)*inverseSqrt(max(dot(v+l,v+l),0.00001));
    let nh=saturate(dot(n,h));
    let a=max(0.045,roughness(i)*roughness(i));
    let d=nh*nh*(a*a-1.)+1.;
    let k=(roughness(i)+1.)*(roughness(i)+1.)/8.;
    let mask=nl/((nl*(1.-k)+k)*(nv*(1.-k)+k));
    let f0=surface_f0(i);
    let f=f0+(1.-f0)*pow(1.-saturate(dot(h,v)),5.);
    return min(3.,f*a*a*mask/(12.56637*d*d));
}
fn modern_surface(i:u32,base:vec3f,irr:vec3f,reflection:vec3f,visible:f32)->vec3f {
    let kind=finish(i);
    if kind==1u {return base*authored(i);}
    if kind==8u {
        if physical_sky_enabled() {
            let xy=vec2u(i%data[1],i/data[1]);
            return physical_sky_color(view_ray(xy),true);
        }
        return base*authored(i);
    }
    if kind==5u {return base;}
    let n=normal(i);
    let p=position(i);
    let v=-p*inverseSqrt(max(0.00001,dot(p,p)));
    let glossy=roughness(i)<bitcast<f32>(frame(65));
    var albedo_linear=pow(base,vec3f(2.2));
    let wet_coat=bitcast<f32>(light(25))*outdoor_factor()*smoothstep(0.45,0.95,n.y);
    if wet_coat>0.01 && (kind==4u || kind==0u) {
        // Water film darkens porous concrete, ballast, and sleepers while raising specular contrast.
        albedo_linear*=mix(1.,0.74,wet_coat);
    }
    var energy=irr*irr;
    var spec=vec3f(0.);
    if glossy {
        let w=reflected_weight(i,v);
        albedo_linear*=1.-w*0.75;
        spec=reflection*reflection*w+visible*highlight(i,v,sun())*direct_color();
    }
    // Static fixtures follow visible animated geometry. Use finite-range
    // attenuation and Lambert incidence, with smooth falloff at the radius.
    if light(34)!=0u {
        let cell=bitcast<vec3u>(vec3i(floor(p/16.)));
        let hash=cell.x*73856093u ^ cell.y*19349663u ^ cell.z*83492791u;
        let bucket=light(35)+(hash&(light(34)-1u));
        let end=data[bucket+1];
        for(var j=data[bucket];j<end;j++){
            let lamp=data[j];
            let source=column(lamp);
            var delta=source.xyz-p;
            let axis4=column(lamp+8);
            let axis=axis4.xyz;
            let cutoff=axis4.w;
            let strip=(frame(52)&1u)!=0u && dot(axis,axis)>0.;
            if strip {
                delta-=axis*clamp(dot(delta,axis)/max(dot(axis,axis),1.e-6),-1.,1.);
            }
            let d2=dot(delta,delta);
            if d2>=source.w {continue;}
            let l=delta*inverseSqrt(max(0.0001,d2));
            // A horizontal diffuser or ruled housing has an opaque upper back.
            let has_housing=cutoff>0.001 || (strip && abs(axis.y)<0.25*length(axis));
            let cut_hi=select(0.36,cutoff,cutoff>0.001);
            let housing=select(1.,smoothstep(-0.10,cut_hi,l.y),has_housing);
            let spread=select(1.,4.,strip);
            let flux=column(lamp+4).rgb*(1.-smoothstep(min(16.,source.w*0.25),source.w,d2))*housing*7./(spread+d2);
            energy+=flux*saturate(dot(n,l));
            if glossy {spec+=flux*highlight(i,v,l);}
        }
    }
    // Asymmetric twin-lamp railway headlights (Low Beam vs High Beam).
    // Camera look-around must never steer the train-mounted lamps.
    if headlight_enabled() {
        let origin=column(frame(16)+27).xyz;
        let axis=normalize(column(frame(16)+30).xyz);
        var right=column(frame(16)+76).xyz;
        var up=column(frame(16)+79).xyz;
        if dot(right,right)<0.01 {
            let ref_up=select(vec3f(0.,1.,0.),vec3f(1.,0.,0.),abs(axis.y)>0.95);
            right=normalize(cross(ref_up,axis));
            up=normalize(cross(axis,right));
        }
        let high_beam=headlight_high_beam();
        let max_range=select(105.,260.,high_beam);
        let fade_start=select(58.,145.,high_beam);
        let darkness_boost=0.25+bitcast<f32>(light(33));
        let beam_color=select(vec3f(1.,0.93,0.78),vec3f(1.,0.97,0.90),high_beam);
        let candela=select(310.,960.,high_beam)*darkness_boost;
        let dip=select(-0.056,0.009,high_beam);
        let h_spread=select(0.36,0.155,high_beam);
        let v_down=select(0.22,0.11,high_beam);
        let v_up=select(0.055,0.095,high_beam);

        for(var side=0u;side<2u;side++){
            let lateral=select(-0.56,0.56,side==1u);
            let lamp_pos=origin+right*lateral;
            let beam=p-lamp_pos;
            let along=dot(axis,beam);
            if along<=0.2 || along>=max_range {continue;}
            let d2=dot(beam,beam);
            let inv_d=inverseSqrt(max(0.001,d2));
            let l=-beam*inv_d;
            let rx=dot(beam,right)/along;
            let ry=dot(beam,up)/along-dip;
            // Asymmetric vertical cutoff on Low Beam keeps oncoming glare low while
            // lighting rails, sleepers, ballast, and tunnel lower walls evenly.
            let h_att=1.-smoothstep(h_spread*0.42,h_spread,abs(rx));
            let v_att=select(
                1.-smoothstep(v_down*0.45,v_down,-ry),
                1.-smoothstep(v_up*0.30,v_up,ry),
                ry>=0.
            );
            let core=exp(-3.2*(rx*rx/(h_spread*h_spread)+ry*ry/(v_down*v_down)));
            let pattern=saturate(h_att*v_att*(0.65+0.65*core));
            let dist_att=(1.-smoothstep(fade_start,max_range,along))/(22.+d2);
            let flux=beam_color*pattern*dist_att*candela;
            energy+=flux*saturate(dot(n,l));
            if glossy {spec+=flux*highlight(i,v,l);}
        }
    }
    let radiance=(albedo_linear*energy+spec)*effective_exposure();
    // Preserve midtones, roll off the HDR shoulder before SDR packing.
    let peak=max(max(radiance.x,radiance.y),radiance.z);
    let excess=max(0.,peak-0.65);
    let mapped=min(peak,0.65)+0.35*excess/(0.35+excess);
    return pow(max(vec3f(0.),radiance*(mapped/max(peak,0.000001))),vec3f(1./2.2));
}

// default.frag linear fog + optional dynamic atmospheric horizon tinting & far horizon melt.
fn route_fog(i:u32,c:vec4f)->vec4f {
    let kind=finish(i);
    if kind==7u || c.a==0. {return c;}
    if kind==8u && physical_sky_enabled() {return c;}
    var col=c.rgb;
    let p=position(i);
    let dist=length(p);
    let view_dir=p*inverseSqrt(max(dot(p,p),1e-6));
    let horizon_col=select(
        unpack4x8unorm(light(42)).rgb,
        physical_sky_color(normalize(vec3f(view_dir.x,max(view_dir.y,0.01),view_dir.z)),false),
        physical_sky_enabled()
    );
    if light(42)!=0u {
        let start=bitcast<f32>(light(40));
        let end=bitcast<f32>(light(41));
        let visibility=saturate((end-dist)/max(0.001,end-start));
        let fog_col=select(
            unpack4x8unorm(light(42)).rgb,
            mix(unpack4x8unorm(light(42)).rgb,horizon_col,0.75*outdoor_factor()),
            physical_sky_enabled()
        );
        col=mix(fog_col,col,visibility);
    }
    if far_fade_enabled() && kind!=8u && data[frame(6)+i]!=0u {
        let fs=bitcast<f32>(light(49));
        let fe=bitcast<f32>(light(50));
        let mist=smoothstep(fs,fe,dist);
        if mist>0. {
            let fade_col=select(
                select(sky_light(),unpack4x8unorm(light(42)).rgb,light(42)!=0u),
                horizon_col,
                physical_sky_enabled()
            );
            col=mix(col,fade_col,mist*0.85);
        }
    }
    return vec4f(col,c.a);
}

// 32-sector (4-bit/sector) dynamic wiper clear mask packed into light(72..75).
fn sample_wiper_mask(u:f32)->f32 {
    let pos=saturate(u)*31.;
    let i0=min(31u,u32(floor(pos)));
    let i1=min(31u,i0+1u);
    let frac=pos-f32(i0);
    let w0=(light(72u+(i0>>3u))>>((i0&7u)*4u))&15u;
    let w1=(light(72u+(i1>>3u))>>((i1&7u)*4u))&15u;
    return mix(f32(w0),f32(w1),frac)/15.;
}

fn windscreen_wet_factor(uv:vec2f,aspect:f32)->f32 {
    if !wiper_mask_active() {return 1.;}
    let dx=(uv.x-0.5)*aspect*0.56;
    let dy=1.08-uv.y;
    let r=length(vec2f(dx,dy));
    let ang=atan2(dx,max(dy,1e-4));
    let in_r=smoothstep(0.12,0.16,r)*(1.-smoothstep(0.86,0.91,r));
    let in_a=1.-smoothstep(1.03,1.09,abs(ang));
    let in_arc=in_r*in_a;
    let sector=sample_wiper_mask((ang+1.08)/2.16);
    // Unswept upper corners stay wet (1.0); swept fan arc tracks exact blade clearing.
    return mix(1.,sector,in_arc);
}

fn rain_drop_layer(uv:vec2f,t:f32,speed:f32,sway:f32,grid:vec2f,seed:f32)->vec3f {
    // At standstill drops slide down (+y); at speed airflow streams streaks upward (-y) with sway tilt.
    let flow_y=mix(0.42,-1.35,saturate(speed/24.));
    let flow_x=sway*0.35+(uv.x-0.5)*saturate(speed/32.)*0.28;
    let p=uv*grid+vec2f(flow_x*t*0.55,flow_y*t)+vec2f(seed*13.7,seed*7.3);
    let cell=floor(p);
    let f=fract(p)-0.5;
    let rnd=sky_hash(cell+vec2f(seed,seed*2.1));
    let rnd2=sky_hash(cell*1.73+vec2f(seed*3.1,11.7));
    if rnd<0.18 {return vec3f(0.);}
    let center=vec2f((rnd-0.5)*0.36,(rnd2-0.5)*0.34);
    var d=f-center;
    let stretch=1.+saturate(speed/18.)*1.5;
    d.y/=stretch;
    let rad=0.22+0.14*rnd2;
    let dist=length(d);
    let mask=1.-smoothstep(rad*0.72,rad,dist);
    let n=clamp(d/max(rad,1e-4),vec2f(-1.),vec2f(1.));
    return vec3f(n*mask,mask);
}

// 3D cab windscreen raindrops with refraction tint & specular glints, driven by the wiper clear mask.
// Strictly skips finish == 7u (3D cab interior panels & instruments) so cab depth and HUD stay clean.
fn apply_windscreen_rain(xy:vec2u,i:u32,col:vec4f)->vec4f {
    if !in_3d_cab() || finish(i)==7u {return col;}
    let rain=rain_intensity()*outdoor_factor();
    if rain<=0.01 {return col;}
    let w=max(1.,f32(data[1]));
    let h=max(1.,f32(data[2]));
    let uv=(vec2f(xy)+0.5)/vec2f(w,h);
    let wet=windscreen_wet_factor(uv,w/h)*rain;
    if wet<=0.015 {return col;}
    let t=bitcast<f32>(light(48));
    let speed=train_speed_mps();
    let sway=cab_sway_x();
    let layer1=rain_drop_layer(uv,t,speed,sway,vec2f(18.,10.),1.3);
    let layer2=rain_drop_layer(uv,t*0.82,speed*0.6,sway,vec2f(34.,20.),4.7);
    let drop_n=layer1.xy*0.85+layer2.xy*0.55;
    let drop_a=saturate((layer1.z*0.92+layer2.z*0.72)*wet);

    // Subtle rain-film sheen on unwiped wet glass + crisp droplet refraction & specular glints.
    let sky_tint=select(
        sky_light()*0.85+vec3f(0.16),
        physical_sky_color(normalize(vec3f(drop_n.x*0.35,0.45-drop_n.y*0.3,0.75)),false),
        physical_sky_enabled()
    );
    let film=mix(col.rgb,mix(col.rgb,sky_tint,0.16),wet*0.55);
    if drop_a<=0.005 {return vec4f(saturate(film),col.a);}
    let glint=saturate(-drop_n.y*0.95-drop_n.x*0.35);
    let shadow_crescent=saturate(drop_n.y*0.9+drop_n.x*0.25);
    let rim=saturate(length(drop_n));
    let refracted=film*(1.-0.30*shadow_crescent)+sky_tint*(0.36*glint+0.14*rim)+vec3f(0.55)*pow(glint,2.2);
    return vec4f(saturate(mix(film,refracted,drop_a)),col.a);
}

@compute @workgroup_size(8,8)
fn composite(@builtin(global_invocation_id) id:vec3u){
    if id.x>=data[1] || id.y>=data[2] {return;}
    let i=id.y*data[1]+id.x;
    let lit=unpack4x8unorm(data[light(0)+i]);
    let emission=unpack4x8unorm(data[light(19)+i]);
    if data[frame(6)+i]==0u && physical_sky_enabled() {
        let sky=vec4f(physical_sky_color(view_ray(id.xy),true),1.);
        data[frame(4)+i]=pack4x8unorm(apply_windscreen_rain(id.xy,i,sky));
        return;
    }
    data[frame(4)+i]=pack4x8unorm(apply_windscreen_rain(id.xy,i,route_fog(i,lit+emission)));
}
