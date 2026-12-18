//! Narrow C ABI to the optional vendor SDK sidecar. A session belongs to a
//! single direct queue and viewport. No DLL lookup via PATH or the route.
use super::*;
use crate::{TemporalFrame, TemporalOptions};
use libloading::os::windows::Library;
use std::{ffi::c_void, os::windows::ffi::OsStrExt};
use windows::Win32::Foundation::HWND;
type Ptr = *mut c_void;
type Open2 = unsafe extern "C" fn(*mut Ptr, u32, u32, *const u16, *const u32) -> i32;
type Open = unsafe extern "C" fn(*mut Ptr, u32, u32, *const u16) -> i32;
type Chain =
    unsafe extern "C" fn(Ptr, Ptr, Ptr, Ptr, Ptr, *const DXGI_SWAP_CHAIN_DESC1, *mut Ptr) -> i32;
type Render = unsafe extern "C" fn(Ptr, Ptr, Ptr, *const TemporalFrame) -> i32;
type Event = unsafe extern "C" fn(Ptr, u32) -> i32;
type Presents = unsafe extern "C" fn(Ptr) -> u32;

pub(super) struct Session {
    pub double_buffered: bool,
    context: Ptr,
    chain: Chain,
    render: Render,
    event: Event,
    presents: Presents,
    pub options: TemporalOptions,
    _dll: Library,
}

fn status(result: i32) -> Result<()> {
    if result == 0 {
        Ok(())
    } else {
        Err(RhiError::Driver(
            "temporal SDK call failed; check stderr or disable upscaling and frame generation",
        ))
    }
}

impl Session {
    pub fn nvidia(o: TemporalOptions) -> bool {
        matches!(
            o.reconstruction,
            crate::Reconstruction::Dlss
                | crate::Reconstruction::Dlaa
                | crate::Reconstruction::DlssRR
                | crate::Reconstruction::DlaaRR
        ) || o.generation == crate::Generation::Dlss
    }
    pub fn configure(&mut self, o: TemporalOptions) -> Result<()> {
        if self.options == o {
            return Ok(());
        }
        type Configure = unsafe extern "C" fn(Ptr, u32, u32, *const u32) -> i32;
        let t = o.tuning;
        let words = [
            t.profile,
            t.preset,
            t.rr_preset,
            t.sharpness,
            t.multiplier,
            t.reflex,
        ]
        .map(u32::from);
        // SAFETY: only called on the unique, detached Nvidia session. The
        // bridge consumes the six tuning words before returning.
        unsafe {
            let apply = self
                ._dll
                .get::<Configure>(b"temporalNvidiaOptions")
                .map_err(|_| {
                    RhiError::Driver("update the temporal bridge for live mode changes")
                })?;
            status(apply(
                self.context,
                o.reconstruction as u32,
                o.generation as u32,
                words.as_ptr(),
            ))?;
        }
        self.options = o;
        Ok(())
    }
    pub fn open(options: TemporalOptions) -> Result<Self> {
        let dir = std::env::current_exe()
            .map_err(|e| RhiError::Unavailable(e.to_string()))?
            .with_file_name("temporal");
        if options.ray_reconstruction()
            && ["sl.dlss_d.dll", "nvngx_dlssd.dll"]
                .iter()
                .any(|file| !dir.join(file).is_file())
        {
            return Err(RhiError::Unavailable(
                "Ray Reconstruction runtime missing. Run install-temporal.ps1 from the Windows ZIP or build scripts/build-temporal.ps1 from source.".into()
            ));
        }
        let wide = dir.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
        let missing = |e: libloading::Error| {
            RhiError::Unavailable(format!(
                "missing temporal runtime in {} ({e}); run install-temporal.ps1 or build scripts/build-temporal.ps1 from source",
                dir.display()
            ))
        };
        // SAFETY: Load only the adjacent x64 bridge with its private dependencies.
        // Symbols use the C declarations in temporal/bridge.cpp. The library
        // stays loaded through the final event and proxy swapchain release.
        unsafe {
            let dll = Library::load_with_flags(dir.join("ModernBVETemporal.dll"), 0x900)
                .map_err(missing)?;
            let open = *dll.get::<Open>(b"temporalOpen").map_err(missing)?;
            let chain = *dll.get::<Chain>(b"temporalChain").map_err(missing)?;
            let render = *dll.get::<Render>(b"temporalRender").map_err(missing)?;
            let event = *dll.get::<Event>(b"temporalEvent").map_err(missing)?;
            let presents = *dll.get::<Presents>(b"temporalPresents").map_err(missing)?;
            let mut context = std::ptr::null_mut();
            let mode = options.reconstruction as u32;
            let fg = options.generation as u32;
            if let Ok(v2) = dll.get::<Open2>(b"temporalOpen2") {
                let t = options.tuning;
                let settings = [
                    t.profile,
                    t.preset,
                    t.rr_preset,
                    t.sharpness,
                    t.multiplier,
                    t.reflex,
                ]
                .map(u32::from);
                // SAFETY: temporalOpen2 consumes six consecutive uint32_t values
                // synchronously. Both arrays and the context slot remain live.
                status(v2(&mut context, mode, fg, wide.as_ptr(), settings.as_ptr()))?;
            } else if options.tuning.profile != 0 && options.tuning.profile != 3 {
                return Err(RhiError::Unavailable(
                    "update the temporal bridge for quality profiles".into(),
                ));
            } else {
                status(open(&mut context, mode, fg, wide.as_ptr()))?;
            }
            if context.is_null() {
                return Err(RhiError::Driver("missing temporal session"));
            }
            let double_buffered = dll
                .get::<unsafe extern "C" fn() -> u32>(b"temporalSlots")
                .is_ok_and(|slots| slots() >= 2);
            Ok(Self {
                double_buffered,
                context,
                chain,
                render,
                event,
                presents,
                options,
                _dll: dll,
            })
        }
    }
    pub fn notify(&self, event: u32) -> Result<()> {
        // SAFETY: non-null session, only called on the owning render thread.
        status(unsafe { (self.event)(self.context, event) })
    }
    pub fn presents(&self) -> u32 {
        // SAFETY: the session owns the context and reads it on the presenting thread.
        unsafe { (self.presents)(self.context) }
    }
    pub fn create(
        &self,
        owner: &Native,
        factory: &IDXGIFactory4,
        hwnd: HWND,
        desc: &DXGI_SWAP_CHAIN_DESC1,
    ) -> Result<IDXGISwapChain3> {
        let mut raw = std::ptr::null_mut();
        // SAFETY: the caller retains the device, queue and window. On success
        // the bridge transfers exactly one owned IDXGISwapChain3 reference.
        unsafe {
            status((self.chain)(
                self.context,
                owner.device.as_raw(),
                owner.queue.as_raw(),
                factory.as_raw(),
                hwnd.0,
                desc,
                &mut raw,
            ))?;
            if raw.is_null() {
                return Err(RhiError::Driver("null temporal swapchain"));
            }
            Ok(IDXGISwapChain3::from_raw(raw))
        }
    }
    pub fn record(
        &self,
        list: &ID3D12GraphicsCommandList,
        storage: &Dx12Buffer,
        f: &TemporalFrame,
    ) -> Result<()> {
        crate::validate::texture(f.display[0], f.display[1])?;
        let pixels = |[w, h]: [u32; 2]| u64::from(w) * u64::from(h);
        let n = pixels(f.input);
        if f.input != self.options.render_extent(f.display)
            || [
                (f.color, n),
                (f.depth, n),
                (f.motion, n * 2),
                (f.output, pixels(f.display)),
            ]
            .into_iter()
            .any(|(offset, count)| u64::from(offset) + count > u64::from(storage.size_bytes() / 4))
        {
            return Err(RhiError::Invalid(
                "temporal input dimensions or storage offsets",
            ));
        }
        // SAFETY: packed word ranges were checked above. List and resource
        // are retained by the swapchain until the present fence retires.
        status(unsafe {
            (self.render)(self.context, list.as_raw(), storage.allocation.as_raw(), f)
        })
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.notify(4);
    }
}
