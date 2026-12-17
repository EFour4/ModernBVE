//! Keep large signs and panoramas from inflating every small decal to the
//! maximum texture dimensions. Only expand images within a single array.
use super::{Invalid, Result, TextureArray};
use crate::RenderError;

const ARRAYS: usize = 8;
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
    let mut groups = vec![(0..sizes.len()).collect::<Vec<_>>()];
    while groups.len() < ARRAYS {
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
                    if slots > ARRAYS {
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

pub(super) fn allocate_arrays(
    sizes: &[Extent],
    budget: u64,
    pinned: &[bool],
) -> Result<(Vec<TextureArray>, Vec<usize>)> {
    if sizes.len() > ARRAYS * LAYERS || sizes.iter().flatten().any(|v| !(1..=16384).contains(v)) {
        return Err(Invalid("texture array dimensions"));
    }
    let mut groups = partition(sizes);
    // Isolate cab images from equally sized scenery when sharing an array
    // would otherwise pin the entire group. Keep the eight-SRV limit.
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
    let extents = fit(sizes, &groups, budget, pinned)?;
    let mut assignments = vec![0; sizes.len()];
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
        "fn lookup(id:u32,flags:u32,uv:vec2f,dx:vec2f,dy:vec2f)->vec4f {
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
    shader
}

#[cfg(test)]
mod tests {
    use super::*;
    const TEST_BUDGET: u64 = 1 << 30;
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
}
