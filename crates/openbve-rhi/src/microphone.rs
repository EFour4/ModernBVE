//! Opt-in local Track.MicSound monitoring. Keep at most 100 ms of mono
//! PCM in memory and discard old blocks rather than delaying the simulator.
use crate::Result;
use std::collections::VecDeque;
const LIMIT: usize = 4800;
struct Queue(VecDeque<f32>);
impl Queue {
    fn new() -> Self {
        Self(VecDeque::with_capacity(LIMIT))
    }
    fn push(&mut self, value: f32) {
        if self.0.len() == LIMIT {
            self.0.pop_front();
        }
        self.0.push_back(value);
    }
    fn read(&mut self, out: &mut [f32]) {
        let n = out.len().min(self.0.len());
        out.fill(0.);
        for (sample, value) in out.iter_mut().zip(self.0.drain(..n)) {
            *sample = value;
        }
    }
}

#[cfg(windows)]
mod device {
    use super::super::Apartment;
    use super::*;
    use windows::Win32::{Media::Audio::*, System::Com::*};

    pub struct MonoInput {
        stream: IAudioCaptureClient,
        device: IAudioClient,
        _apartment: Apartment,
        queue: Queue,
    }
    impl Drop for MonoInput {
        fn drop(&mut self) {
            // SAFETY: the initialized client and its creating COM apartment
            // remain alive until after this exclusive stop operation.
            unsafe {
                let _ = self.device.Stop();
            }
        }
    }
    impl MonoInput {
        pub fn open() -> Result<Self> {
            let format = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_PCM as u16,
                nChannels: 1,
                nSamplesPerSec: 48000,
                nAvgBytesPerSec: 96000,
                nBlockAlign: 2,
                wBitsPerSample: 16,
                cbSize: 0,
            };
            // SAFETY: balance STA initialization on this thread through Apartment.
            // Initialize copies a valid mono PCM format before returning.
            unsafe {
                CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
                let apartment = Apartment(std::marker::PhantomData);
                let devices: IMMDeviceEnumerator =
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                let endpoint = devices.GetDefaultAudioEndpoint(eCapture, eMultimedia)?;
                let device: IAudioClient = endpoint.Activate(CLSCTX_ALL, None)?;
                device.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    1_000_000,
                    0,
                    &format,
                    None,
                )?;
                let stream = device.GetService()?;
                device.Start()?;
                Ok(Self {
                    stream,
                    device,
                    _apartment: apartment,
                    queue: Queue::new(),
                })
            }
        }
        pub fn read(&mut self, out: &mut [f32]) -> Result<()> {
            // SAFETY: each successfully acquired nonempty packet is released
            // once on this thread. Only non-silent data is dereferenced before
            // release, exactly one unaligned 16-bit mono value per frame.
            unsafe {
                for _ in 0..16 {
                    if self.stream.GetNextPacketSize()? == 0 {
                        break;
                    }
                    let mut ptr = std::ptr::null_mut();
                    let mut frames = 0;
                    let mut flags = 0;
                    self.stream
                        .GetBuffer(&mut ptr, &mut frames, &mut flags, None, None)?;
                    if frames == 0 {
                        break;
                    }
                    let silent = ptr.is_null() || flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
                    for i in 0..frames as usize {
                        let sample = if silent {
                            0.
                        } else {
                            f32::from(ptr.cast::<i16>().add(i).read_unaligned()) / 32768.
                        };
                        self.queue.push(sample);
                    }
                    self.stream.ReleaseBuffer(frames)?;
                }
            }
            self.queue.read(out);
            Ok(())
        }
    }
}

#[cfg(not(windows))]
mod device {
    use super::*;
    use sdl2::audio::{AudioCallback, AudioDevice, AudioSpecDesired};
    impl AudioCallback for Queue {
        type Channel = f32;
        fn callback(&mut self, data: &mut [f32]) {
            for &sample in data.iter() {
                self.push(sample);
            }
        }
    }
    pub struct MonoInput(AudioDevice<Queue>);
    impl MonoInput {
        pub fn open() -> Result<Self> {
            let spec = AudioSpecDesired {
                freq: Some(48000),
                channels: Some(1),
                samples: Some(512),
            };
            let mic = sdl2::init()
                .and_then(|s| s.audio())
                .and_then(|a| a.open_capture(None, &spec, |_| Queue::new()))
                .map_err(crate::RhiError::Audio)?;
            mic.resume();
            Ok(Self(mic))
        }
        pub fn read(&mut self, out: &mut [f32]) -> Result<()> {
            self.0.lock().read(out);
            Ok(())
        }
    }
}
pub use device::MonoInput;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn monitor_discards_late_input_and_zero_fills_underruns() {
        let mut queue = Queue::new();
        for i in 1..=LIMIT + 2 {
            queue.push(i as f32);
        }
        let mut out = [-1.; LIMIT + 1];
        queue.read(&mut out);
        assert_eq!(
            (out[0], out[LIMIT - 1], out[LIMIT]),
            (3., (LIMIT + 2) as f32, 0.)
        );
        queue.read(&mut out);
        assert!(out.iter().all(|&sample| sample == 0.));
    }
}
