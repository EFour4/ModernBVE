//! Win32 audio playback and gamepad polling.
use crate::{Result, RhiError};
use windows::Win32::{Media::Audio::*, System::Com::*};
#[path = "microphone.rs"]
mod microphone;
pub use microphone::MonoInput;

/// Explorer creates a private console for console-subsystem executables.
/// Keep a shared terminal (including PowerShell) and all redirected handles.
pub fn detach_private_console() {
    use std::io::IsTerminal;
    use windows::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
    if std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
        && std::io::stderr().is_terminal()
    {
        // SAFETY: the mutable ID buffer lives through this call. Only detach
        // this process, at startup before any console reader thread exists.
        unsafe {
            if GetConsoleProcessList(&mut [0; 2]) == 1 {
                let _ = FreeConsole();
            }
        }
    }
}

/// Enumerate mounted drive letters without opening removable or network volumes.
pub fn drive_roots() -> impl Iterator<Item = std::path::PathBuf> {
    // SAFETY: GetLogicalDrives takes no pointers or handles and returns a bit mask.
    let mask = unsafe { windows::Win32::Storage::FileSystem::GetLogicalDrives() };
    (b'A'..=b'Z')
        .filter(move |letter| mask & (1 << (letter - b'A')) != 0)
        .map(|letter| std::path::PathBuf::from(format!("{}:\\", char::from(letter))))
}

/// A successful CoInitializeEx call must be balanced on the original thread.
struct Apartment(std::marker::PhantomData<std::rc::Rc<()>>);

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: This guard is created only on success and cannot cross threads.
        unsafe {
            CoUninitialize();
        }
    }
}

/// WASAPI shared-mode playback. Native interfaces drop before the apartment.
pub struct StereoOutput {
    pub endpoint_format: String,
    stream: IAudioRenderClient,
    device: IAudioClient,
    frames: u32,
    _apartment: Apartment,
}

impl Drop for StereoOutput {
    fn drop(&mut self) {
        // SAFETY: the client was started on this worker. Its interfaces and
        // COM initialization remain live until after Stop returns.
        unsafe {
            let _ = self.device.Stop();
        }
    }
}
impl StereoOutput {
    pub fn open() -> Result<Self> {
        let pcm = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 2,
            nSamplesPerSec: 48000,
            nAvgBytesPerSec: 192000,
            nBlockAlign: 4,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        // SAFETY: this dedicated worker owns its MTA for the entire session.
        // Shared-mode Initialize copies our valid stereo format synchronously.
        unsafe {
            let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            // S_OK and S_FALSE both increment the apartment count. Never
            // balance a failed call or borrow an incompatible apartment.
            if hr == windows::Win32::Foundation::RPC_E_CHANGED_MODE {
                return Err(RhiError::Invalid(
                    "audio worker already has a non-MTA COM apartment",
                ));
            }
            hr.ok()?;
            let apartment = Apartment(std::marker::PhantomData);
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let endpoint = devices.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
            let device: IAudioClient = endpoint.Activate(CLSCTX_ALL, None)?;
            // SAFETY: GetMixFormat returns a COM-allocated WAVEFORMATEX.
            // Read packed fields by value before releasing the allocation.
            let endpoint_format = match device.GetMixFormat() {
                Ok(p) if !p.is_null() => {
                    let fmt = p.read_unaligned();
                    let (rate, bits, channels, tag) = (
                        fmt.nSamplesPerSec,
                        fmt.wBitsPerSample,
                        fmt.nChannels,
                        fmt.wFormatTag,
                    );
                    CoTaskMemFree(Some(p.cast()));
                    format!("{rate} Hz {bits}-bit {channels} channels tag={tag:#x}")
                }
                _ => "unavailable".into(),
            };
            device.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                500_000,
                0,
                &pcm,
                None,
            )?;
            let frames = device.GetBufferSize()?;
            let stream: IAudioRenderClient = device.GetService()?;
            stream.GetBuffer(frames)?;
            stream.ReleaseBuffer(frames, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)?;
            device.Start()?;
            Ok(Self {
                stream,
                device,
                frames,
                endpoint_format,
                _apartment: apartment,
            })
        }
    }

    /// Never stall simulation to catch up after a window drag.
    pub fn submit(&mut self, stereo: &[[f32; 2]]) -> Result<bool> {
        let count =
            u32::try_from(stereo.len()).map_err(|_| RhiError::Invalid("audio block size"))?;
        // SAFETY: The stream is exclusively held during the GetBuffer/ReleaseBuffer
        // pair. Each frame provides exactly four writable bytes, no pointer escapes.
        unsafe {
            if count > self.frames {
                return Err(RhiError::Invalid(
                    "WASAPI buffer smaller than one mix block",
                ));
            }
            if count == 0 || count > self.frames.saturating_sub(self.device.GetCurrentPadding()?) {
                return Ok(false);
            }
            let pcm = self.stream.GetBuffer(count)?;
            for (i, sample) in stereo.iter().flatten().enumerate() {
                let value = (sample.clamp(-1., 1.) * 32767.) as i16;
                pcm.add(2 * i).cast::<i16>().write_unaligned(value);
            }
            self.stream.ReleaseBuffer(count, 0)?;
        }
        Ok(true)
    }
}
use windows::Win32::UI::Input::XboxController::*;

/// First connected XInput gamepad. Disconnecting releases all buttons.
pub fn controller() -> u16 {
    controller_state().unwrap_or_default().0
}

/// Left/right sticks and triggers, with the signed stick range normalized.
pub fn controller_axes() -> [f32; 6] {
    controller_state().unwrap_or_default().1
}

/// A single packet so the controls editor and driver cannot mix two pads.
pub fn controller_state() -> Option<(u16, [f32; 6])> {
    controller_states()[0]
}

/// Connected devices in joystick order. Slot zero remains the first
/// connected pad for compatibility with existing assignments.
pub fn controller_states() -> [Option<(u16, [f32; 6])>; 4] {
    let mut state = XINPUT_STATE::default();
    let mut pads = [None; 4];
    let mut next = 0;
    for slot in 0..4 {
        // SAFETY: The synchronous call writes only to this live, correctly sized state.
        if unsafe { XInputGetState(slot, &mut state) } == 0 {
            let g = state.Gamepad;
            let axis = |v: i16| (f32::from(v) / 32767.).max(-1.);
            pads[next] = Some((
                g.wButtons.0,
                [
                    axis(g.sThumbLX),
                    axis(g.sThumbLY),
                    axis(g.sThumbRX),
                    axis(g.sThumbRY),
                    f32::from(g.bLeftTrigger) / 255.,
                    f32::from(g.bRightTrigger) / 255.,
                ],
            ));
            next += 1;
        }
    }
    pads
}
