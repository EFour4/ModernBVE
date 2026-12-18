use crate::AudioError::{self, Invalid};
use std::{io::Cursor, sync::Arc};
use symphonia::core::{
    audio::SampleBuffer, errors::Error, formats::FormatOptions, io::MediaSourceStream,
};

/// Shared, native-rate mono PCM for a positional source.
#[derive(Clone, Debug)]
pub struct Clip {
    samples: Arc<[f32]>,
    rate: u32,
}
impl Clip {
    pub fn rate(&self) -> u32 {
        self.rate
    }
    pub fn duration_seconds(&self) -> f64 {
        self.samples.len() as f64 / f64::from(self.rate)
    }
    pub fn samples(&self) -> &[f32] {
        &self.samples
    }
    pub fn mono(rate: u32, samples: Vec<f32>) -> Result<Self, AudioError> {
        if rate == 0 || samples.is_empty() || samples.iter().any(|x| !x.is_finite()) {
            return Err(Invalid);
        }
        Ok(Self {
            rate,
            samples: samples.into(),
        })
    }
    pub fn decode(bytes: Vec<u8>) -> Result<Self, AudioError> {
        match bytes.get(..4) {
            Some(b"RIFF") => wav(&bytes),
            Some(b"fLaC") => crate::flac::decode(&bytes),
            Some(b"OggS") => vorbis(bytes),
            _ => Err(Invalid),
        }
    }

    // OpenBveApi/Sounds/Sounds.cs GetNormalizedMonoMix.
    pub(crate) fn downmix(rate: u32, mut channels: Vec<Vec<f32>>) -> Result<Self, AudioError> {
        let mean = |x: &[f32]| x.iter().map(|v| v.abs()).sum::<f32>() / x.len() as f32;
        let first = channels.first().ok_or(Invalid)?;
        if first.is_empty()
            || channels
                .iter()
                .any(|x| x.len() != first.len() || x.iter().any(|s| !s.is_finite()))
        {
            return Err(Invalid);
        }
        if channels.len() == 1 {
            return Self::mono(rate, channels.remove(0));
        }
        let level = |channels: &[Vec<f32>]| {
            channels.iter().map(|x| mean(x)).sum::<f32>() / channels.len() as f32
        };
        let threshold = level(&channels) * 0.05;
        if threshold > 0. {
            channels.retain(|x| mean(x) > threshold);
        }
        let target = level(&channels);
        let (mut mix, rest) = channels
            .split_first()
            .ok_or(Invalid)
            .map(|(x, r)| (x.clone(), r))?;
        for channel in rest {
            for (m, x) in mix.iter_mut().zip(channel) {
                *m += x;
            }
        }
        let volume = mean(&mix);
        if volume < 0.05 * target * channels.len() as f32 {
            return Self::mono(rate, channels.remove(0));
        }
        if volume > 0. {
            let peak = mix.iter().map(|s| s.abs()).fold(0., f32::max);
            let scale = (target / volume).min(peak.recip());
            for s in &mut mix {
                *s *= scale;
            }
        }
        Self::mono(rate, mix)
    }
}

// RIFF/WAVE fmt, extensible PCM/IEEE float and word-aligned data chunks.
fn wav(bytes: &[u8]) -> Result<Clip, AudioError> {
    let mut file = Cursor::new(bytes);
    use std::io::Read;
    fn read<const N: usize>(r: &mut impl Read) -> Result<[u8; N], AudioError> {
        let mut x = [0; N];
        r.read_exact(&mut x)?;
        Ok(x)
    }
    file.set_position(4);
    let size = u32::from_le_bytes(read(&mut file)?) as usize;
    let mut rest = bytes
        .get(8..)
        .and_then(|b| b.get(..size))
        .and_then(|s| s.strip_prefix(b"WAVE"))
        .ok_or(Invalid)?;
    let mut fmt = None;
    let mut data = Vec::new();
    while !rest.is_empty() {
        let tag = read::<4>(&mut rest)?;
        let size = u32::from_le_bytes(read(&mut rest)?) as usize;
        let chunk = rest.get(..size).ok_or(Invalid)?;
        match &tag {
            b"fmt " => fmt = Some(chunk),
            b"data" => data.push(chunk),
            _ => {}
        }
        rest = &rest[size..];
        if size % 2 == 1 && !rest.is_empty() {
            rest = &rest[1..];
        }
    }
    let mut fmt = fmt.ok_or(Invalid)?;
    let mut kind = u16::from_le_bytes(read(&mut fmt)?);
    let n = u16::from_le_bytes(read(&mut fmt)?) as usize;
    let rate = u32::from_le_bytes(read(&mut fmt)?);
    read::<4>(&mut fmt)?;
    let align = u16::from_le_bytes(read(&mut fmt)?) as usize;
    let bits = u16::from_le_bytes(read(&mut fmt)?);
    if kind == 0xfffe {
        read::<8>(&mut fmt)?;
        kind = u16::from_le_bytes(read(&mut fmt)?);
    }
    if kind == 2 && bits == 4 {
        return ms_adpcm(rate, n, align, fmt, data);
    }
    if n == 0 || align == 0 || align != n * usize::from(bits) / 8 {
        return Err(Invalid);
    }
    let mut channels = vec![vec![]; n];
    for mut chunk in data {
        if chunk.len() % align != 0 {
            return Err(Invalid);
        }
        while !chunk.is_empty() {
            for ch in &mut channels {
                ch.push(match (kind, bits) {
                    (1, 8) => (read::<1>(&mut chunk)?[0] as f32 - 128.) / 128.,
                    (1, 16) => i16::from_le_bytes(read(&mut chunk)?) as f32 / 32768.,
                    (1, 24) => {
                        let [a, b, c] = read(&mut chunk)?;
                        i32::from_le_bytes([0, a, b, c]) as f32 / 2147483648.
                    }
                    (1, 32) => i32::from_le_bytes(read(&mut chunk)?) as f32 / 2147483648.,
                    (3, 32) => f32::from_le_bytes(read(&mut chunk)?),
                    (3, 64) => f64::from_le_bytes(read(&mut chunk)?) as f32,
                    _ => return Err(Invalid),
                });
            }
        }
    }
    Clip::downmix(rate, channels)
}

// Microsoft ADPCM: Plugin.Parser.cs 235–267, 287–391, WaveFormatAdPcm.cs 30–34.
fn ms_adpcm(
    rate: u32,
    n: usize,
    align: usize,
    fmt: &[u8],
    data: Vec<&[u8]>,
) -> Result<Clip, AudioError> {
    const ADAPT: [i64; 16] = [
        230, 230, 230, 230, 307, 409, 512, 614, 768, 614, 512, 409, 307, 230, 230, 230,
    ];
    let word = |buf: &[u8], i: usize| -> Result<i64, AudioError> {
        let pair = buf.get(i..i + 2).ok_or(Invalid)?;
        Ok(i64::from(i16::from_le_bytes([pair[0], pair[1]])))
    };
    if !(1..=2).contains(&n)
        || align < 7 * n
        || word(fmt, 0)? < 32
        || word(fmt, 2)? as usize != (align - 7 * n) * 2 / n + 2
    {
        return Err(Invalid);
    }
    let count = word(fmt, 4)?;
    let mut channels = vec![vec![]; n];
    for chunk in data {
        if !chunk.len().is_multiple_of(align) {
            return Err(Invalid);
        }
        for block in chunk.chunks_exact(align) {
            for (i, ch) in channels.iter_mut().enumerate() {
                let predictor = block[i] as usize;
                if predictor as i64 >= count {
                    return Err(Invalid);
                }
                let a = word(fmt, 6 + 4 * predictor)?;
                let b = word(fmt, 8 + 4 * predictor)?;
                let mut delta = word(block, n + 2 * i)?;
                let mut last = word(block, 3 * n + 2 * i)?;
                let mut prev = word(block, 5 * n + 2 * i)?;
                ch.extend([prev as f32 / 32768., last as f32 / 32768.]);
                for code in block[7 * n..]
                    .iter()
                    .flat_map(|b| [b >> 4, b & 15])
                    .skip(i)
                    .step_by(n)
                {
                    let signed = if code >= 8 {
                        code as i64 - 16
                    } else {
                        code as i64
                    };
                    let sample =
                        ((a * last + b * prev) / 256 + delta * signed).clamp(-32768, 32767);
                    delta = ((delta * ADAPT[code as usize] / 256) as i16).max(16) as i64;
                    prev = last;
                    last = sample;
                    ch.push(sample as f32 / 32768.);
                }
            }
        }
    }
    Clip::downmix(rate, channels)
}

fn vorbis(bytes: Vec<u8>) -> Result<Clip, AudioError> {
    let source = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
    let opts = FormatOptions {
        enable_gapless: true,
        ..Default::default()
    };
    let mut format = symphonia::default::get_probe()
        .format(&Default::default(), source, &opts, &Default::default())?
        .format;
    let track = format.default_track().ok_or(Invalid)?;
    let id = track.id;
    let frames = track.codec_params.n_frames;
    let mut decoder =
        symphonia::default::get_codecs().make(&track.codec_params, &Default::default())?;
    let rate = track.codec_params.sample_rate.ok_or(Invalid)?;
    let count = track.codec_params.channels.ok_or(Invalid)?.count();
    if count == 0 {
        return Err(Invalid);
    }
    let mut channels = vec![vec![]; count];
    loop {
        let packet = match format.next_packet() {
            Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            other => other?,
        };
        if packet.track_id() != id {
            continue;
        }
        let decoded = decoder.decode(&packet)?;
        if decoded.spec().rate != rate || decoded.spec().channels.count() != count {
            return Err(Invalid);
        }
        let mut buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, *decoded.spec());
        buf.copy_interleaved_ref(decoded);
        for frame in buf.samples().chunks_exact(count) {
            for (channel, s) in channels.iter_mut().zip(frame) {
                channel.push(*s);
            }
        }
    }
    // Very short streams may place every packet in the final page. In
    // that case the demuxer can return padding past the final granule.
    if let Some(frames) = frames {
        for ch in &mut channels {
            if ch.len() < frames as usize {
                return Err(Invalid);
            }
            ch.truncate(frames as usize);
        }
    }
    Clip::downmix(rate, channels)
}
