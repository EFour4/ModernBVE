//! Keep large signs and panoramas from inflating every small decal to the
//! maximum texture dimensions. Only expand images within a single array.
use super::{Invalid, Result, TextureArray};
use crate::RenderError;

const ARRAYS: usize = openbve_rhi::MATERIAL_REGISTERS.len();
const LAYERS: usize = 2048;
type Extent = [u32; 2];

fn union(a: Extent, b: Extent) -> Extent {
    [a[0].max(b[0]), a[1].max(b[1])]
}

fn bytes([width, height]: Extent) -> u64 {
    (0..=width.max(height).ilog2())
        .map(|level| u64::from((width >> level).max(1)) * u64::from((height >> level).max(1)) * 4)
        .sum()
}

fn bounds(group: &[usize], sizes: &[Extent]) -> Extent {
    group.iter().fold([1, 1], |a, &i| union(a, sizes[i]))
}

// Split at the width or height boundary that saves the most bytes,
// counting all mipmap tails. Equal dimensions need no additional arrays
// unless the layer limit is reached. Reserve sufficient slots for all
// oversized groups at every step.
fn partition(sizes: &[Extent]) -> Vec<Vec<usize>> {
    split(sizes, vec![(0..sizes.len()).collect()], ARRAYS)
}

fn split(sizes: &[Extent], mut groups: Vec<Vec<usize>>, limit: usize) -> Vec<Vec<usize>> {
    while groups.len() < limit {
        let required: usize = groups.iter().map(|g| g.len().div_ceil(LAYERS)).sum();
        let mut best = None;
        for (index, group) in groups.iter_mut().enumerate() {
            let n = group.len();
            if n < 2 {
                continue;
            }
            let total = bytes(bounds(group, sizes)) * n as u64;
            for axis in 0..2 {
                group.sort_unstable_by_key(|&i| (sizes[i][axis], sizes[i][1 - axis], i));
                let mut suffix = vec![[1, 1]; n + 1];
                for j in (1..n).rev() {
                    suffix[j] = union(sizes[group[j]], suffix[j + 1]);
                }
                let mut prefix = [1, 1];
                for j in 1..n {
                    prefix = union(prefix, sizes[group[j - 1]]);
                    let slots = required - n.div_ceil(LAYERS)
                        + j.div_ceil(LAYERS)
                        + (n - j).div_ceil(LAYERS);
                    if slots > limit {
                        continue;
                    }
                    let saved =
                        total - bytes(prefix) * j as u64 - bytes(suffix[j]) * (n - j) as u64;
                    if saved == 0 && n <= LAYERS {
                        continue;
                    }
                    let rank = (saved, j.min(n - j));
                    if best.is_none_or(|(score, _, _, _)| rank > score) {
                        best = Some((rank, index, axis, j));
                    }
                }
            }
        }
        let Some((_, index, axis, j)) = best else {
            break;
        };
        let group = &mut groups[index];
        group.sort_unstable_by_key(|&i| (sizes[i][axis], sizes[i][1 - axis], i));
        let second = group.split_off(j);
        groups.push(second);
    }
    groups
}

// A width or height split can strand a row of identical decals in a
// panorama array. Reassign whole runs when this reduces the total padded
// mip footprint. Bound the work independently of the number of images.
fn compact(groups: &mut [Vec<usize>], sizes: &[Extent]) {
    for _ in 0..32 {
        let extents: Vec<_> = groups.iter().map(|g| bounds(g, sizes)).collect();
        let lengths: Vec<_> = groups.iter().map(Vec::len).collect();
        let mut saving = 0;
        let mut best = None;
        for (src, group) in groups.iter_mut().enumerate() {
            let n = group.len();
            if n < 2 {
                continue;
            }
            group.sort_unstable_by_key(|&i| (sizes[i], i));
            let mut suffix = vec![[1, 1]; n + 1];
            for i in (0..n).rev() {
                suffix[i] = union(sizes[group[i]], suffix[i + 1]);
            }
            let mut prefix = [1, 1];
            let mut start = 0;
            while start < n {
                let size = sizes[group[start]];
                let count = group[start..].partition_point(|&i| sizes[i] == size);
                let end = start + count;
                if count == n {
                    break;
                }
                let freed = bytes(extents[src]) * n as u64
                    - bytes(union(prefix, suffix[end])) * (n - count) as u64;
                for (dst, &extent) in extents.iter().enumerate() {
                    let len = lengths[dst];
                    if src == dst || len + count > LAYERS {
                        continue;
                    }
                    let cost = bytes(union(extent, size)) * (len + count) as u64
                        - bytes(extent) * len as u64;
                    if freed > cost + saving {
                        saving = freed - cost;
                        best = Some((src, dst, start..end));
                    }
                }
                prefix = union(prefix, size);
                start = end;
            }
        }
        let Some((src, dst, range)) = best else { break };
        let moved = groups[src].drain(range).collect::<Vec<_>>();
        groups[dst].extend(moved);
    }
}

// Keep small decals at their native resolution. Under pressure, remove
// one top mip from the largest per-layer footprint, then reassess. Both
// axes follow the hardware mip rule, including NPOT and 1D images.
fn fit(
    sizes: &[Extent],
    groups: &[Vec<usize>],
    budget: u64,
    pinned: &[bool],
) -> Result<Vec<Extent>> {
    let mut extents: Vec<_> = groups.iter().map(|group| bounds(group, sizes)).collect();
    let floors: Vec<_> = groups
        .iter()
        .map(|group| {
            group
                .iter()
                .filter(|&&id| pinned[id])
                .fold([1, 1], |size, &id| union(size, sizes[id]))
        })
        .collect();
    let mut grouped = groups
        .iter()
        .zip(&extents)
        .map(|(group, &size)| bytes(size) * group.len() as u64)
        .sum::<u64>();
    while grouped > budget {
        let Some((i, largest)) = extents
            .iter_mut()
            .enumerate()
            .filter(|(i, size)| **size != floors[*i])
            .max_by_key(|(_, size)| bytes(**size))
        else {
            return Err(RenderError::MaterialBudget {
                native: sizes.iter().copied().map(bytes).sum(),
                grouped,
            });
        };
        let next = union(largest.map(|dim| (dim / 2).max(1)), floors[i]);
        grouped -= (bytes(*largest) - bytes(next)) * groups[i].len() as u64;
        *largest = next;
    }
    Ok(extents)
}

// Choose source mip levels *before* grouping. Otherwise padding hundreds of
// small layers to the bounds of a few large decals can consume almost the
// whole page, forcing even a nearby carriage wall down to 64 x 64.
pub(super) fn allocate_ranked(
    sizes: &[Extent],
    budget: u64,
    pinned: &[bool],
    focus: &[bool],
    detail: &[bool],
) -> Result<(Vec<TextureArray>, Vec<usize>)> {
    if !focus.contains(&true) && !detail.contains(&true) {
        return allocate_arrays(sizes, budget, pinned);
    }
    if sizes.len() > ARRAYS * LAYERS || sizes.iter().flatten().any(|v| !(1..=16384).contains(v)) {
        return Err(Invalid("texture array dimensions"));
    }
    // Animated route maps may contain hundreds of nearly equal-sized
    // alternate states. They share a smaller footprint under pressure.
    let mut counts = std::collections::HashMap::new();
    let bucket = |s: Extent| s.map(|v| v.div_ceil(16));
    for &size in sizes {
        *counts.entry(bucket(size)).or_insert(0usize) += 1;
    }
    // Compare areas so a long strip and an equally detailed square
    // texture keep the same number of texels. Prioritize the player's own
    // train first, then geometry within the current page's travel range,
    // over distant and alternate states.
    let crowded: Vec<_> = sizes
        .iter()
        .map(|&size| {
            counts.get(&bucket(size)).copied().unwrap_or(0) >= 64
                && size[0].max(size[1]) >= 2 * size[0].min(size[1])
        })
        .collect();
    let mut previous = Vec::new();
    for (hero, near, edge) in [
        (16384u32, 16384u32, 16384u32),
        (16384, 16384, 2048),
        (16384, 16384, 1024),
        (16384, 16384, 768),
        (4096, 4096, 640),
        (3072, 3072, 512),
        (2560, 2560, 448),
        (2304, 2304, 416),
        (2048, 2048, 384),
        (2048, 2048, 288),
        (2048, 2048, 224),
        (2048, 2048, 160),
        (2048, 1792, 224),
        (2048, 1536, 224),
        (2048, 1280, 224),
        (2048, 1024, 256),
        (2048, 1024, 192),
        (2048, 1024, 128),
        (2048, 768, 256),
        (2048, 768, 192),
        (2048, 768, 128),
        (2048, 512, 256),
        (2048, 512, 192),
        (2048, 512, 128),
        (2048, 384, 128),
        (2048, 384, 96),
        (2048, 256, 64),
        (1792, 512, 128),
        (1536, 512, 128),
        (1536, 384, 96),
        (1280, 512, 128),
        (1024, 512, 128),
        (1024, 384, 96),
        (1024, 256, 64),
        (768, 384, 96),
        (512, 256, 64),
        (384, 256, 64),
        (256, 256, 64),
    ] {
        let desired: Vec<_> = sizes
            .iter()
            .enumerate()
            .map(|(i, &s)| {
                if pinned[i] {
                    return s;
                }
                let limit = u64::from(if focus[i] {
                    hero
                } else if detail[i] {
                    near
                } else if crowded[i] {
                    (edge / 4).max(32)
                } else {
                    edge
                });
                let mut e = s;
                while u64::from(e[0]) * u64::from(e[1]) > limit * limit {
                    e = e.map(|v| (v / 2).max(1));
                }
                e
            })
            .collect();
        if desired == previous || desired.iter().copied().map(bytes).sum::<u64>() > budget {
            continue;
        }
        let mut groups = partition(&desired);
        if groups.len() == ARRAYS {
            compact(&mut groups, &desired);
        }
        let extents: Vec<_> = groups.iter().map(|g| bounds(g, &desired)).collect();
        let cost = extents
            .iter()
            .zip(&groups)
            .map(|(&e, g)| bytes(e) * g.len() as u64)
            .sum::<u64>();
        if cost <= budget {
            return allocate_layout(sizes.len(), &groups, &extents);
        }
        previous = desired;
    }
    // Very small adapters may not even fit this floor. The hard cab
    // guarantee still applies, with the ordinary budget error on exhaustion.
    allocate_arrays(sizes, budget, pinned)
}

pub(super) fn allocate_arrays(
    sizes: &[Extent],
    budget: u64,
    pinned: &[bool],
) -> Result<(Vec<TextureArray>, Vec<usize>)> {
    if sizes.len() > ARRAYS * LAYERS || sizes.iter().flatten().any(|v| !(1..=16384).contains(v)) {
        return Err(Invalid("texture array dimensions"));
    }
    // Packing the cab together with scenery can force a whole block
    // of buildings to the size of a single instrument. Partition them
    // independently so camera changes do not repack the pinned arrays.
    let (cab, scenery): (Vec<_>, Vec<_>) = (0..sizes.len()).partition(|&i| pinned[i]);
    let isolated = !cab.is_empty()
        && !scenery.is_empty()
        && cab.len().div_ceil(LAYERS) <= 6
        && scenery.len().div_ceil(LAYERS) <= ARRAYS - 6;
    let mut groups = if isolated {
        let mut fixed = split(sizes, vec![cab], 6);
        fixed.extend(split(sizes, vec![scenery], ARRAYS - fixed.len()));
        fixed
    } else {
        partition(sizes)
    };
    if !isolated && groups.len() == ARRAYS && sizes.len() < ARRAYS * LAYERS {
        compact(&mut groups, sizes);
    }
    // Isolate cab images from equally sized scenery when sharing an array
    // would otherwise pin the entire group. Respect the SRV limit.
    for i in 0..groups.len() {
        if groups.len() == ARRAYS {
            break;
        }
        let group = &mut groups[i];
        if group.iter().any(|&id| pinned[id]) && group.iter().any(|&id| !pinned[id]) {
            let cab = group.extract_if(.., |id| pinned[*id]).collect();
            groups.push(cab);
        }
    }
    let extents = match fit(sizes, &groups, budget, pinned) {
        Ok(extents) => extents,
        Err(err) => {
            // With all slots occupied, a few cab layers can force
            // entire scenery arrays to stay at full resolution. Reserve
            // disjoint slots for the pinned and pageable sets and retry.
            let (cab, scenery): (Vec<_>, Vec<_>) = (0..sizes.len()).partition(|&i| pinned[i]);
            if cab.is_empty()
                || scenery.is_empty()
                || cab.len().div_ceil(LAYERS) + scenery.len().div_ceil(LAYERS) > ARRAYS
            {
                return Err(err);
            }
            groups = split(sizes, vec![cab, scenery], ARRAYS);
            fit(sizes, &groups, budget, pinned)?
        }
    };
    allocate_layout(sizes.len(), &groups, &extents)
}

fn allocate_layout(
    count: usize,
    groups: &[Vec<usize>],
    extents: &[Extent],
) -> Result<(Vec<TextureArray>, Vec<usize>)> {
    let mut assignments = vec![0; count];
    let mut arrays = Vec::with_capacity(groups.len());
    for (index, group) in groups.iter().enumerate() {
        let extent = extents[index];
        let [width, height] = extent;
        let mut rgba = Vec::new();
        rgba.try_reserve_exact(bytes(extent) as usize * group.len())
            .map_err(|_| Invalid("texture array allocation"))?;
        for &id in group {
            assignments[id] = index;
        }
        // An empty scene still needs a valid SRV and sampler bindings.
        if group.is_empty() {
            rgba.extend([255; 4]);
        }
        arrays.push(TextureArray {
            width,
            height,
            mip_levels: 1 + width.max(height).ilog2(),
            layers: u32::from(group.is_empty()),
            rgba,
        });
    }
    Ok((arrays, assignments))
}

/// SM5 cannot dynamically index an SRV table. Specialize the switch to
/// the current scene without requiring descriptor indexing on any backend.
pub(super) fn lookup_shader(count: usize) -> String {
    let mut shader = String::new();
    for i in 0..count {
        let binding = if i == 0 { 1 } else { 5 + i };
        shader.push_str(&format!(
            "@group(0) @binding({binding}) var images{i}:texture_2d_array<f32>;\n"
        ));
    }
    shader.push_str(
        "fn sample_array(id:u32,flags:u32,uv:vec2f,dx:vec2f,dy:vec2f)->vec4f {
        if id==0 {return vec4f(1.);}
        let layer=i32((id-1)&2047u);
    ",
    );
    if count > 1 {
        shader.push_str("switch (id-1)>>11u {\n");
        for i in 1..count {
            shader.push_str(&format!(
                "case {i}u: {{return sample_layer(images{i},layer,flags,uv,dx,dy);}}\n"
            ));
        }
        shader.push_str("default: {} }\n");
    }
    shader.push_str("return sample_layer(images0,layer,flags,uv,dx,dy);\n}");
    shader.push_str("\nfn resident_size(id:u32)->vec2f {\nif id==0u {return vec2f(1.);}\nswitch (id-1u)>>11u {\n");
    for i in 0..count {
        shader.push_str(&format!(
            "case {i}u: {{return vec2f(textureDimensions(images{i},0));}}\n"
        ));
    }
    shader.push_str("default: {return vec2f(1.);} } }\n");
    shader
}

#[cfg(test)]
mod tests {
    use super::*;
    const TEST_BUDGET: u64 = 1 << 30;
    #[test]
    fn decals_move_out_of_panorama_arrays_without_losing_resolution() {
        let sizes = [[4096, 256], [32, 32], [32, 32], [64, 64]];
        let mut groups = vec![vec![0, 1, 2], vec![3]];
        compact(&mut groups, &sizes);
        assert_eq!(groups[0], [0]);
        assert_eq!(groups[1].len(), 3);
        assert_eq!(bounds(&groups[1], &sizes), [64, 64]);
    }

    #[test]
    fn all_eight_arrays_can_repartition_for_pinned_instruments() -> Result<()> {
        let mut sizes = Vec::new();
        let mut pinned = Vec::new();
        for i in 1..=8 {
            sizes.extend([[16 * i, 16 * i]; 16]);
            pinned.push(true);
            pinned.extend([false; 15]);
        }
        let budget = 8 * bytes([128, 128]) + 120 * bytes([8, 8]);
        let (arrays, ids) = super::allocate_arrays(&sizes, budget, &pinned)?;
        for i in (0..sizes.len()).step_by(16) {
            assert!(arrays[ids[i]].width >= sizes[i][0]);
            assert!(arrays[ids[i]].height >= sizes[i][1]);
        }
        Ok(())
    }
    fn allocate_arrays(sizes: &[Extent]) -> Result<(Vec<TextureArray>, Vec<usize>)> {
        super::allocate_arrays(sizes, TEST_BUDGET, &vec![false; sizes.len()])
    }
    #[test]
    fn cab_stays_at_mip_zero_under_pressure() -> Result<()> {
        let sizes = [[64, 64]; 4];
        let pinned = [false, true, false, false];
        let (arrays, ids) =
            super::allocate_arrays(&sizes, bytes([64, 64]) + 3 * bytes([16, 16]), &pinned)?;
        assert_eq!(arrays[ids[1]].width, 64);
        assert_eq!(arrays[ids[0]].width, 16);
        assert!(super::allocate_arrays(&sizes, bytes([64, 64]) - 1, &pinned).is_err());
        Ok(())
    }

    #[test]
    fn panorama_and_decals_share_no_padding() -> Result<()> {
        let mut sizes = vec![[16, 16]; 512];
        sizes[15] = [4096, 256];
        sizes[39] = [256, 4096];
        let (arrays, ids) = allocate_arrays(&sizes)?;
        assert_eq!(arrays.len(), 3);
        assert_ne!(ids[15], ids[39]);
        for (i, id) in ids.into_iter().enumerate() {
            assert_eq!(sizes[i], [arrays[id].width, arrays[id].height]);
        }
        Ok(())
    }

    #[test]
    fn a_large_animation_cannot_starve_close_print_and_small_textures() -> Result<()> {
        let mut sizes = vec![[1280, 384]; 256];
        sizes.extend([[2048, 2048], [2560, 800], [512, 4096], [256, 512], [96, 64]]);
        let mut pinned = vec![false; sizes.len()];
        pinned[256] = true;
        let mut detail = vec![false; sizes.len()];
        detail[257..259].fill(true);
        let limit = 130 << 20;
        let focus = vec![false; sizes.len()];
        let (arrays, ids) = super::allocate_ranked(&sizes, limit, &pinned, &focus, &detail)?;
        let resident = |i: usize| [arrays[ids[i]].width, arrays[ids[i]].height];
        assert!(resident(0)[0] < sizes[0][0]);
        for (i, size) in sizes.iter().enumerate().skip(256) {
            assert!(resident(i)[0] >= size[0] && resident(i)[1] >= size[1]);
        }
        assert!((0..sizes.len()).map(|id| bytes(resident(id))).sum::<u64>() <= limit);
        Ok(())
    }
    #[test]
    fn layer_and_sampler_limits_are_independent() -> Result<()> {
        let mut sizes = vec![[1, 1]; ARRAYS * LAYERS];
        sizes[..32]
            .iter_mut()
            .enumerate()
            .for_each(|(i, v)| *v = [i as u32 + 1, 1]);
        let (arrays, ids) = allocate_arrays(&sizes)?;
        assert_eq!(arrays.len(), ARRAYS);
        for i in 0..ARRAYS {
            assert_eq!(ids.iter().filter(|&&id| id == i).count(), LAYERS);
        }
        for (i, &id) in ids.iter().enumerate() {
            assert!(sizes[i][0] <= arrays[id].width);
        }
        sizes.push([1, 1]);
        assert!(allocate_arrays(&sizes).is_err());
        Ok(())
    }

    #[test]
    fn oversized_upload_drops_large_mips_and_preserves_decals() -> Result<()> {
        let mut sizes = vec![[16, 16]; 584];
        sizes[..100].fill([4096, 1024]);
        let groups = partition(&sizes);
        let resident = fit(&sizes, &groups, TEST_BUDGET, &vec![false; sizes.len()])?;
        let mut total = 0;
        for (group, size) in groups.iter().zip(resident) {
            let expected = if group[0] < 100 {
                [2048, 512]
            } else {
                [16, 16]
            };
            assert_eq!(size, expected);
            total += bytes(size) * group.len() as u64;
        }
        assert!(total <= TEST_BUDGET);
        Ok(())
    }

    #[test]
    fn player_train_focus_stays_full_res_when_nearby_scenery_must_downscale() -> Result<()> {
        let mut sizes = vec![[2048, 2048]; 64]; // dense nearby scenery
        sizes.push([2048, 2048]); // player train front nose
        let pinned = vec![false; sizes.len()];
        let mut focus = vec![false; sizes.len()];
        focus[64] = true;
        let detail = vec![true; sizes.len()];
        // 64 full 2048x2048 textures would need ~1.37 GiB; cap at 512 MiB.
        let limit = 512 << 20;
        let (arrays, ids) = super::allocate_ranked(&sizes, limit, &pinned, &focus, &detail)?;
        let train = [arrays[ids[64]].width, arrays[ids[64]].height];
        let scenery = [arrays[ids[0]].width, arrays[ids[0]].height];
        assert_eq!(train, [2048, 2048]);
        assert!(scenery[0] < 2048 && scenery[1] < 2048);
        Ok(())
    }
}
