struct Varyings {
    @builtin(position) clip: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
}

// A quad covers one of five vertical bands. The first two draw records
// write overlapping bands using different instance counts.
@vertex
fn vs(@builtin(vertex_index) index: u32, @builtin(instance_index) instance: u32) -> Varyings {
    var band = instance;
    var z = 1.0;
    var color = vec4<f32>(1.0, 0.0, 0.0, 1.0);
    switch (index >> 16u) {
        case 1u: {}
        case 2u: {
            z = 0.25;
            color = vec4<f32>(0.0, 1.0, 0.0, 1.0);
        }
        case 3u: {
            band = 1u;
            color = vec4<f32>(0.0, 0.0, 1.0, 1.0);
        }
        case 4u: {
            band = 3u;
            z = 0.0;
            color = vec4<f32>(1.0, 0.0, 1.0, 1.0);
        }
        default: {
            band = 4u;
            z = select(-0.25, 1.25, (index >> 16u) == 5u);
        }
    }
    let x = f32(band + (index & 1u)) * 0.4 - 1.0;
    let y = 1.0 - f32(index & 2u);
    return Varyings(vec4<f32>(x, y, z, 1.0), color);
}

@fragment
fn fs(input: Varyings) -> @location(0) vec4<f32> {
    return input.color;
}
