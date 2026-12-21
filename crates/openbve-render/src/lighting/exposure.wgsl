// Lock-free 2-pass GPU log-luminance histogram and asymmetric temporal auto-exposure.
// Compatible with Vulkan 1.3, DX12 SM 6.6, and DX11 SM 5.0 (zero global atomics).
// Excludes 3D cab interior surfaces (finish == 7u) so self-emissive cab displays
// neither bias exterior exposure nor suffer crushing/washout during portal transitions.

@group(0) @binding(0) var<storage,read_write> data:array<u32>;
fn frame(i:u32)->u32 {return data[data[0]+i];}
fn light(i:u32)->u32 {return data[frame(16)+i];}
fn finish(i:u32)->u32 {return data[light(1)+8*i+3]&255u;}

const MIN_LOG2:f32 = -8.0;
const MAX_LOG2:f32 = 2.0;
const LOG2_RANGE:f32 = 10.0;

var<workgroup> wg_bin:array<u32,64>;
var<workgroup> wg_weight:array<u32,64>;
var<workgroup> wg_global:array<u32,16>;

fn srgb_to_linear_luma(c:vec3f)->f32 {
    let lin=pow(max(c,vec3f(0.)),vec3f(2.2));
    return dot(lin,vec3f(0.2126,0.7152,0.0722));
}

fn inv_shoulder_luma(luma:f32)->f32 {
    if luma<=0.65 {return luma;}
    let t=min(luma-0.65,0.335);
    return 0.65+0.35*t/max(0.35-t,0.015);
}

@compute @workgroup_size(8,8)
fn exposure_hist(
    @builtin(workgroup_id) wg:vec3u,
    @builtin(local_invocation_id) lid:vec3u,
    @builtin(local_invocation_index) lidx:u32,
){
    let hist_base=light(53);
    let state_base=light(52);
    let w=data[1];
    let h=data[2];
    let ready=hist_base!=0u && state_base!=0u && w!=0u && h!=0u;

    var weight=0u;
    var bin=0u;
    if ready {
        let gx=wg.x*8u+lid.x;
        let gy=wg.y*8u+lid.y;
        let px=min(w-1u,(gx*w)/128u);
        let py=min(h-1u,(gy*h)/128u);
        let idx=py*w+px;

        let kind=finish(idx);
        weight=4u;
        if kind==7u {
            // Exclude 3D cab interior & emissive instruments from exterior auto-exposure metering.
            weight=0u;
        } else if kind==8u || data[frame(6)+idx]==0u {
            // Down-weight pure sky pixels so looking slightly upward never crushes track detail.
            weight=1u;
        }

        if weight>0u {
            let prev_valid=data[state_base+3u];
            let prev_ev=select(bitcast<f32>(light(26)),bitcast<f32>(data[state_base]),prev_valid!=0u);
            let c=unpack4x8unorm(data[frame(4)+idx]).rgb;
            let exposed=inv_shoulder_luma(srgb_to_linear_luma(c));
            let scene_luma=exposed/max(prev_ev,0.1);
            let log2_luma=log2(max(scene_luma,0.00025));
            let norm=saturate((log2_luma-MIN_LOG2)/LOG2_RANGE);
            bin=min(15u,u32(norm*15.999));
        }
    }
    wg_bin[lidx]=bin;
    wg_weight[lidx]=weight;
    workgroupBarrier();

    if ready && lidx<16u {
        var sum=0u;
        for(var k=0u;k<64u;k++){
            if wg_bin[k]==lidx {sum+=wg_weight[k];}
        }
        let tile=wg.y*16u+wg.x;
        data[hist_base+tile*16u+lidx]=sum;
    }
}

@compute @workgroup_size(16,1,1)
fn exposure_adapt(@builtin(local_invocation_index) lidx:u32){
    let hist_base=light(53);
    let state_base=light(52);
    let ready=hist_base!=0u && state_base!=0u;

    var bin_total=0u;
    if ready {
        for(var tile=0u;tile<256u;tile++){
            bin_total+=data[hist_base+tile*16u+lidx];
        }
    }
    wg_global[lidx]=bin_total;
    workgroupBarrier();

    if !ready || lidx!=0u {return;}

    var total_weight=0u;
    for(var b=0u;b<16u;b++){
        total_weight+=wg_global[b];
    }

    let ev_min=bitcast<f32>(light(55));
    let ev_max=bitcast<f32>(light(56));
    let dt=bitcast<f32>(light(54));
    let prev_ev=bitcast<f32>(data[state_base]);
    let prev_valid=data[state_base+3u];

    var target_ev=clamp(bitcast<f32>(light(26)),ev_min,ev_max);
    var avg_log2=-2.2;
    if total_weight>0u {
        // Trim bottom 10% and top 5% outlier weights for stable tunnel/portal transitions.
        let low_cut=f32(total_weight)*0.10;
        let high_cut=f32(total_weight)*0.95;
        var seen=0.;
        var weighted_log2=0.;
        var kept=0.;
        for(var b=0u;b<16u;b++){
            let cnt=f32(wg_global[b]);
            let start=seen;
            let end=seen+cnt;
            seen=end;
            let lo=max(start,low_cut);
            let hi=min(end,high_cut);
            let contrib=max(0.,hi-lo);
            if contrib>0. {
                let center_log2=MIN_LOG2+((f32(b)+0.5)/16.)*LOG2_RANGE;
                weighted_log2+=contrib*center_log2;
                kept+=contrib;
            }
        }
        if kept>0.001 {
            avg_log2=weighted_log2/kept;
            let avg_luma=exp2(avg_log2);
            // Key value 0.24 keeps balanced outdoor exposure near ~1.0 while lifting tunnels cleanly.
            target_ev=clamp(0.24/max(avg_luma,0.015),ev_min,ev_max);
        }
    }

    var adapted=target_ev;
    if prev_valid!=0u && dt>0. && dt<=2.0 && prev_ev>0.05 {
        // Asymmetric adaptation: faster dark->bright (~0.85 s) than bright->dark (~1.45 s).
        let tau=select(1.45,0.85,target_ev<prev_ev);
        let alpha=1.-exp(-dt/tau);
        adapted=clamp(mix(prev_ev,target_ev,alpha),ev_min,ev_max);
    }

    data[state_base]=bitcast<u32>(adapted);
    data[state_base+1u]=bitcast<u32>(target_ev);
    data[state_base+2u]=bitcast<u32>(avg_log2);
    data[state_base+3u]=1u;
}
