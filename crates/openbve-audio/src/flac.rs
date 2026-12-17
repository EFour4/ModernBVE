//! Native FLAC frames, following Plugins/Sound.Flac/Decoder.cs.
//! Bound each block by the frame header, never preallocate from total sample count.
use crate::{
    AudioError::{self, Invalid},
    Clip,
};
use symphonia::core::io::{BitReaderLtr, FiniteBitStream, ReadBitsLtr};

fn crc(data: &[u8], poly: u16) -> u16 {
    let mut hash = 0u16;
    for byte in data {
        hash ^= u16::from(*byte) << 8;
        for _ in 0..8 {
            hash = (hash << 1) ^ if hash & 0x8000 != 0 { poly } else { 0 };
        }
    }
    hash
}

pub fn decode(bytes: &[u8]) -> Result<Clip, AudioError> {
    let mut bits = BitReaderLtr::new(bytes);
    bits.ignore_bits(32)?;
    let last = bits.read_bool()?;
    if bits.read_bits_leq32(31)? != 34 {
        return Err(Invalid);
    }
    bits.ignore_bits(80)?;
    let rate = bits.read_bits_leq32(20)?;
    let n = bits.read_bits_leq32(3)? as usize + 1;
    let depth = bits.read_bits_leq32(5)? + 1;
    let total = bits.read_bits_leq64(36)?;
    bits.ignore_bits(128)?;
    if !last {
        loop {
            let end = bits.read_bool()?;
            bits.ignore_bits(7)?;
            let size = bits.read_bits_leq32(24)?;
            bits.ignore_bits(size * 8)?;
            if end {
                break;
            }
        }
    }
    if depth < 4 || rate == 0 {
        return Err(Invalid);
    }
    let scale = (1i64 << (depth - 1)) as f32;
    let mut channels = vec![vec![]; n];
    while bits.bits_left() > 0 {
        let pos = |b: &BitReaderLtr<'_>| bytes.len() - (b.bits_left() / 8) as usize;
        let start = pos(&bits);
        if bits.read_bits_leq32(15)? != 0x7ffc {
            return Err(Invalid);
        }
        bits.ignore_bits(1)?;
        let code = bits.read_bits_leq32(4)?;
        let freq = bits.read_bits_leq32(4)?;
        let stereo = bits.read_bits_leq32(4)?;
        if !matches!((stereo, n), (8..=10, 2)) && stereo as usize + 1 != n {
            return Err(Invalid);
        }
        let bits_per_sample = match bits.read_bits_leq32(3)? {
            0 => depth,
            1 => 8,
            2 => 12,
            4 => 16,
            5 => 20,
            6 => 24,
            7 => 32,
            _ => return Err(Invalid),
        };
        if depth != bits_per_sample || bits.read_bool()? {
            return Err(Invalid);
        }
        // UTF-8 coded frame/sample number.
        let prefix = (bits.read_bits_leq32(8)? as u8).leading_ones();
        if prefix == 1 || prefix > 7 {
            return Err(Invalid);
        }
        for _ in 1..prefix {
            if bits.read_bits_leq32(8)? >> 6 != 2 {
                return Err(Invalid);
            }
        }
        let len = match code {
            1 => 192,
            2..=5 => 576 << (code - 2),
            6 => bits.read_bits_leq32(8)? as usize + 1,
            7 => bits.read_bits_leq32(16)? as usize + 1,
            8..=15 => 256 << (code - 8),
            _ => return Err(Invalid),
        };
        let frame_rate = match freq {
            0 => rate,
            1..=11 => [
                88200, 176400, 192000, 8000, 16000, 22050, 24000, 32000, 44100, 48000, 96000,
            ][freq as usize - 1],
            12 => bits.read_bits_leq32(8)? * 1000,
            13 => bits.read_bits_leq32(16)?,
            14 => bits.read_bits_leq32(16)? * 10,
            _ => return Err(Invalid),
        };
        bits.ignore_bits(8)?;
        if frame_rate != rate || crc(&bytes[start..pos(&bits)], 0x0700) != 0 {
            return Err(Invalid);
        }
        let mut frame = Vec::with_capacity(n);
        for ch in 0..n {
            let side = matches!((stereo, ch), (8 | 10, 1) | (9, 0));
            frame.push(subframe(&mut bits, len, depth + u32::from(side))?);
        }
        bits.realign();
        bits.ignore_bits(16)?;
        if crc(&bytes[start..pos(&bits)], 0x8005) != 0 {
            return Err(Invalid);
        }
        if let [a, b] = frame.as_mut_slice() {
            for (x, y) in a.iter_mut().zip(b) {
                match stereo {
                    8 => *y = *x - *y,
                    9 => *x += *y,
                    10 => {
                        let right = *x - (*y >> 1);
                        *x = right + *y;
                        *y = right;
                    }
                    _ => {}
                }
            }
        }
        for (channel, x) in channels.iter_mut().zip(frame) {
            channel.extend(x.into_iter().map(|v| v as f32 / scale));
        }
    }
    if total != 0 && channels[0].len() as u64 != total {
        return Err(Invalid);
    }
    Clip::downmix(rate, channels)
}

fn subframe(bits: &mut BitReaderLtr<'_>, len: usize, depth: u32) -> Result<Vec<i64>, AudioError> {
    if bits.read_bool()? {
        return Err(Invalid);
    }
    let code = bits.read_bits_leq32(6)?;
    let wasted = if bits.read_bool()? {
        bits.read_unary_zeros_capped(depth)? + 1
    } else {
        0
    };
    if wasted >= depth {
        return Err(Invalid);
    }
    let width = depth - wasted;
    let mut samples = Vec::with_capacity(len);
    if code == 0 {
        samples.resize(len, bits.read_bits_leq64_signed(width)?);
    } else {
        let order = match code {
            1 => len,
            8..=12 => code as usize - 8,
            32..=63 => code as usize - 31,
            _ => return Err(Invalid),
        };
        if order > len {
            return Err(Invalid);
        }
        for _ in 0..order {
            samples.push(bits.read_bits_leq64_signed(width)?);
        }
        if code != 1 {
            let (coefficients, shift) = if code < 32 {
                let fixed: [&[i64]; 5] = [&[], &[1], &[2, -1], &[3, -3, 1], &[4, -6, 4, -1]];
                (fixed[order].to_vec(), 0)
            } else {
                let precision = bits.read_bits_leq32(4)? + 1;
                let shift = bits.read_bits_leq32_signed(5)?;
                if precision == 16 || shift < 0 {
                    return Err(Invalid);
                }
                let mut coeff = Vec::with_capacity(order);
                for _ in 0..order {
                    coeff.push(bits.read_bits_leq64_signed(precision)?);
                }
                (coeff, shift)
            };
            let rice_bits = bits.read_bits_leq32(2)? + 4;
            let partitions = 1 << bits.read_bits_leq32(4)?;
            if rice_bits > 5 || !len.is_multiple_of(partitions) || len / partitions < order {
                return Err(Invalid);
            }
            let bound = 1i64 << (width - 1);
            for part in 1..=partitions {
                let k = bits.read_bits_leq32(rice_bits)?;
                let raw = if k == (1 << rice_bits) - 1 {
                    Some(bits.read_bits_leq32(5)?)
                } else {
                    None
                };
                while samples.len() < part * (len / partitions) {
                    let error = match raw {
                        Some(0) => 0,
                        Some(w) => bits.read_bits_leq64_signed(w)?,
                        None => {
                            let q = bits.read_unary_zeros()? as i64;
                            let u = (q << k) | bits.read_bits_leq32(k)? as i64;
                            (u >> 1) ^ -(u & 1)
                        }
                    };
                    // At most 32 signed 15-bit coefficients and 33-bit samples.
                    let predicted = coefficients
                        .iter()
                        .zip(samples.iter().rev())
                        .map(|(c, s)| c * s)
                        .sum::<i64>()
                        >> shift;
                    let value = predicted + error;
                    if !(-bound..bound).contains(&value) {
                        return Err(Invalid);
                    }
                    samples.push(value);
                }
            }
        }
    }
    for v in &mut samples {
        *v <<= wasted;
    }
    Ok(samples)
}
