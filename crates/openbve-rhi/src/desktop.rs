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

/// Version metadata read from a Windows PE resource without executing DLL code.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileVersionInfo {
    pub description: String,
    pub version: String,
    pub copyright: String,
    pub company: String,
}

fn wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn wide_os(p: &std::path::Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Read version strings from a PE file's VS_VERSION_INFO resource without loading
/// the module into the process.
pub fn pe_version_info(path: &std::path::Path) -> Option<FileVersionInfo> {
    use windows::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
    };
    use windows::core::PCWSTR;
    let wide = wide_os(path);
    let mut handle = 0u32;
    // SAFETY: `wide` is NUL-terminated UTF-16 and `handle` is a valid out pointer.
    let size = unsafe { GetFileVersionInfoSizeW(PCWSTR(wide.as_ptr()), Some(&mut handle)) };
    if size == 0 {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    // SAFETY: `buf` has exact byte capacity `size` returned by GetFileVersionInfoSizeW.
    unsafe {
        GetFileVersionInfoW(
            PCWSTR(wide.as_ptr()),
            Some(0),
            size,
            buf.as_mut_ptr().cast(),
        )
        .ok()?;
    }
    let mut translations: Vec<(u16, u16)> = Vec::new();
    let trans_key = wide_null(r"\VarFileInfo\Translation");
    let mut ptr = std::ptr::null_mut();
    let mut len = 0u32;
    // SAFETY: `buf` is a live version block and `trans_key` is NUL-terminated UTF-16.
    if unsafe {
        VerQueryValueW(
            buf.as_ptr().cast(),
            PCWSTR(trans_key.as_ptr()),
            &mut ptr,
            &mut len,
        )
        .as_bool()
    } && !ptr.is_null()
        && len >= 4
    {
        let count = (len as usize) / 4;
        // SAFETY: Win32 guarantees `count` pairs of u16 (lang, codepage) inside `buf`.
        let pairs = unsafe { std::slice::from_raw_parts(ptr.cast::<u16>(), count * 2) };
        for &[lang, cp] in pairs.as_chunks::<2>().0 {
            translations.push((lang, cp));
        }
    }
    for fallback in [(0x0000, 0x04b0), (0x0409, 0x04b0), (0x0409, 0x04e4)] {
        if !translations.contains(&fallback) {
            translations.push(fallback);
        }
    }
    let query = |name: &str| -> String {
        for &(lang, cp) in &translations {
            let sub = wide_null(&format!(r"\StringFileInfo\{lang:04x}{cp:04x}\{name}"));
            let mut value_ptr = std::ptr::null_mut();
            let mut value_len = 0u32;
            // SAFETY: `buf` is a live version block; `sub` is NUL-terminated UTF-16.
            let ok = unsafe {
                VerQueryValueW(
                    buf.as_ptr().cast(),
                    PCWSTR(sub.as_ptr()),
                    &mut value_ptr,
                    &mut value_len,
                )
                .as_bool()
            };
            if ok && !value_ptr.is_null() && value_len > 0 {
                // SAFETY: VerQueryValueW returns UTF-16 character length inside `buf`.
                let slice = unsafe {
                    std::slice::from_raw_parts(value_ptr.cast::<u16>(), value_len as usize)
                };
                let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
                let text = String::from_utf16_lossy(&slice[..end]).trim().to_owned();
                if !text.is_empty() {
                    return text;
                }
            }
        }
        String::new()
    };
    Some(FileVersionInfo {
        description: query("FileDescription"),
        version: query("FileVersion"),
        copyright: query("LegalCopyright"),
        company: query("CompanyName"),
    })
}

fn init_sta() -> Result<Apartment> {
    // SAFETY: Caller runs dialogs on a dedicated thread and keeps Apartment alive
    // until all COM shell interfaces drop.
    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        if hr == windows::Win32::Foundation::RPC_E_CHANGED_MODE {
            return Err(RhiError::Invalid(
                "shell dialog requires an STA COM apartment",
            ));
        }
        hr.ok()?;
    }
    Ok(Apartment(std::marker::PhantomData))
}

fn is_cancelled(err: &windows::core::Error) -> bool {
    err.code() == windows::Win32::Foundation::ERROR_CANCELLED.to_hresult()
}

fn set_initial_folder(
    dialog: &windows::Win32::UI::Shell::IFileDialog,
    initial: Option<&std::path::Path>,
) {
    use windows::Win32::UI::Shell::{IShellItem, SHCreateItemFromParsingName};
    use windows::core::PCWSTR;
    let Some(dir) = initial.filter(|p| p.is_dir()) else {
        return;
    };
    let wide = wide_os(dir);
    // SAFETY: `wide` is NUL-terminated UTF-16 and `dialog` is a live COM object.
    unsafe {
        if let Ok(item) =
            SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(wide.as_ptr()), None)
        {
            let _ = dialog.SetFolder(&item);
        }
    }
}

fn shell_item_path(item: &windows::Win32::UI::Shell::IShellItem) -> Result<std::path::PathBuf> {
    use windows::Win32::UI::Shell::SIGDN_FILESYSPATH;
    // SAFETY: SIGDN_FILESYSPATH returns a CoTaskMem-allocated UTF-16 string freed below.
    unsafe {
        let raw = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let text = raw
            .to_string()
            .map_err(|_| RhiError::Invalid("non-UTF16 shell path"));
        CoTaskMemFree(Some(raw.0.cast()));
        Ok(std::path::PathBuf::from(text?))
    }
}

/// Open a native Windows Explorer folder picker dialog (`IFileOpenDialog` + `FOS_PICKFOLDERS`).
/// Call from a background thread so the winit window keeps pumping messages.
pub fn pick_folder(
    title: &str,
    initial: Option<&std::path::Path>,
) -> Result<Option<std::path::PathBuf>> {
    use windows::Win32::UI::Shell::{
        FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog,
    };
    use windows::core::PCWSTR;
    let _sta = init_sta()?;
    let title_w = wide_null(title);
    // SAFETY: STA COM is initialized; all pointers stay valid across each COM call.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let opts = dialog.GetOptions()?;
        dialog.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)?;
        if !title.is_empty() {
            let _ = dialog.SetTitle(PCWSTR(title_w.as_ptr()));
        }
        set_initial_folder(&dialog.clone().into(), initial);
        match dialog.Show(None) {
            Ok(()) => Ok(Some(shell_item_path(&dialog.GetResult()?)?)),
            Err(e) if is_cancelled(&e) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
}

/// Open a native Windows Explorer file picker dialog (`IFileOpenDialog`).
pub fn pick_file(
    title: &str,
    initial: Option<&std::path::Path>,
    filters: &[(&str, &str)],
) -> Result<Option<std::path::PathBuf>> {
    use windows::Win32::UI::Shell::{
        Common::COMDLG_FILTERSPEC, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FileOpenDialog,
        IFileOpenDialog,
    };
    use windows::core::PCWSTR;
    let _sta = init_sta()?;
    let title_w = wide_null(title);
    let wide_filters: Vec<(Vec<u16>, Vec<u16>)> = filters
        .iter()
        .map(|(name, spec)| (wide_null(name), wide_null(spec)))
        .collect();
    let specs: Vec<COMDLG_FILTERSPEC> = wide_filters
        .iter()
        .map(|(name, spec)| COMDLG_FILTERSPEC {
            pszName: PCWSTR(name.as_ptr()),
            pszSpec: PCWSTR(spec.as_ptr()),
        })
        .collect();
    // SAFETY: STA COM is initialized and `wide_filters` outlives `specs` across SetFileTypes.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let opts = dialog.GetOptions()?;
        dialog.SetOptions(opts | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM)?;
        if !title.is_empty() {
            let _ = dialog.SetTitle(PCWSTR(title_w.as_ptr()));
        }
        if !specs.is_empty() {
            let _ = dialog.SetFileTypes(&specs);
        }
        set_initial_folder(&dialog.clone().into(), initial);
        match dialog.Show(None) {
            Ok(()) => Ok(Some(shell_item_path(&dialog.GetResult()?)?)),
            Err(e) if is_cancelled(&e) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
}

/// Open a native Windows Explorer save-file dialog (`IFileSaveDialog`).
pub fn save_file(
    title: &str,
    initial: Option<&std::path::Path>,
    default_name: &str,
    filters: &[(&str, &str)],
) -> Result<Option<std::path::PathBuf>> {
    use windows::Win32::UI::Shell::{
        Common::COMDLG_FILTERSPEC, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FileSaveDialog,
        IFileSaveDialog,
    };
    use windows::core::PCWSTR;
    let _sta = init_sta()?;
    let title_w = wide_null(title);
    let name_w = wide_null(default_name);
    let ext_w = wide_null("zip");
    let wide_filters: Vec<(Vec<u16>, Vec<u16>)> = filters
        .iter()
        .map(|(name, spec)| (wide_null(name), wide_null(spec)))
        .collect();
    let specs: Vec<COMDLG_FILTERSPEC> = wide_filters
        .iter()
        .map(|(name, spec)| COMDLG_FILTERSPEC {
            pszName: PCWSTR(name.as_ptr()),
            pszSpec: PCWSTR(spec.as_ptr()),
        })
        .collect();
    // SAFETY: STA COM is initialized and all UTF-16 buffers stay alive for the COM calls.
    unsafe {
        let dialog: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
        let opts = dialog.GetOptions()?;
        dialog.SetOptions(opts | FOS_OVERWRITEPROMPT | FOS_FORCEFILESYSTEM)?;
        if !title.is_empty() {
            let _ = dialog.SetTitle(PCWSTR(title_w.as_ptr()));
        }
        if !default_name.is_empty() {
            let _ = dialog.SetFileName(PCWSTR(name_w.as_ptr()));
        }
        let _ = dialog.SetDefaultExtension(PCWSTR(ext_w.as_ptr()));
        if !specs.is_empty() {
            let _ = dialog.SetFileTypes(&specs);
        }
        set_initial_folder(&dialog.clone().into(), initial);
        match dialog.Show(None) {
            Ok(()) => Ok(Some(shell_item_path(&dialog.GetResult()?)?)),
            Err(e) if is_cancelled(&e) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
}

#[cfg(test)]
mod version_tests {
    use super::*;

    #[test]
    fn pe_version_info_reads_windows_dll_metadata() {
        let root = std::env::var_os("SystemRoot")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
        let info = pe_version_info(&root.join("System32/kernel32.dll"));
        assert!(info.is_some());
        let info = info.unwrap_or_default();
        assert!(!info.version.is_empty());
        assert!(!info.description.is_empty());
    }
}
