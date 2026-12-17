//! Negotiate WSI before the launcher or driving window exists. A headless
//! Vulkan device remains usable even without a window-system extension.
use ash::{khr, vk};
use std::ffi::CStr;
#[cfg(not(target_os = "macos"))]
use {
    super::Loader,
    crate::{Result, RhiError, WindowHandle},
};

const SURFACES: &[&CStr] = &[
    #[cfg(windows)]
    khr::win32_surface::NAME,
    #[cfg(target_os = "linux")]
    khr::wayland_surface::NAME,
    #[cfg(target_os = "linux")]
    khr::xlib_surface::NAME,
    #[cfg(target_os = "linux")]
    khr::xcb_surface::NAME,
    #[cfg(target_os = "macos")]
    ash::ext::metal_surface::NAME,
];

pub(super) fn supported(available: &[vk::ExtensionProperties]) -> Vec<&'static CStr> {
    let has = |name: &&CStr| {
        available
            .iter()
            .any(|ext| ext.extension_name_as_c_str() == Ok(*name))
    };
    if !has(&khr::surface::NAME) {
        return Vec::new();
    }
    SURFACES.iter().copied().filter(has).collect()
}

#[cfg(windows)]
pub(super) fn surface(loader: &Loader, window: &WindowHandle) -> Result<vk::SurfaceKHR> {
    let win32 = loader
        .win32
        .as_ref()
        .ok_or(RhiError::Driver("no Vulkan Win32 surface extension"))?;
    let info = vk::Win32SurfaceCreateInfoKHR::default()
        .hwnd(window.hwnd.get())
        .hinstance(
            window
                .hinstance
                .ok_or(RhiError::Invalid("missing Win32 module handle"))?
                .get(),
        );
    // SAFETY: WindowHandle retains a live Win32 window on its GUI thread.
    Ok(unsafe { win32.create_win32_surface(&info, None) }?)
}

#[cfg(target_os = "linux")]
pub(super) fn surface(loader: &Loader, window: &WindowHandle) -> Result<vk::SurfaceKHR> {
    use raw_window_handle::{RawDisplayHandle as Display, RawWindowHandle as Window};
    let entry = &loader._entry;
    let instance = &loader.instance;
    match (window.display, window.raw) {
        (Display::Wayland(d), Window::Wayland(w))
            if loader.surfaces.contains(&khr::wayland_surface::NAME) =>
        {
            let api = khr::wayland_surface::Instance::new(entry, instance);
            let info = vk::WaylandSurfaceCreateInfoKHR::default()
                .display(d.display.as_ptr())
                .surface(w.surface.as_ptr());
            // SAFETY: the extension is enabled and the retained window owns both Wayland handles.
            Ok(unsafe { api.create_wayland_surface(&info, None) }?)
        }
        (Display::Xlib(d), Window::Xlib(w))
            if loader.surfaces.contains(&khr::xlib_surface::NAME) =>
        {
            let api = khr::xlib_surface::Instance::new(entry, instance);
            let display = d.display.ok_or(RhiError::Invalid("missing Xlib display"))?;
            let info = vk::XlibSurfaceCreateInfoKHR::default()
                .dpy(display.as_ptr())
                .window(w.window);
            // SAFETY: the extension is enabled and the retained window belongs to this Xlib display.
            Ok(unsafe { api.create_xlib_surface(&info, None) }?)
        }
        (Display::Xcb(d), Window::Xcb(w)) if loader.surfaces.contains(&khr::xcb_surface::NAME) => {
            let api = khr::xcb_surface::Instance::new(entry, instance);
            let connection = d
                .connection
                .ok_or(RhiError::Invalid("missing XCB connection"))?;
            let info = vk::XcbSurfaceCreateInfoKHR::default()
                .connection(connection.as_ptr())
                .window(w.window.get());
            // SAFETY: the extension is enabled and the retained window belongs to this XCB connection.
            Ok(unsafe { api.create_xcb_surface(&info, None) }?)
        }
        _ => Err(RhiError::Unavailable(
            "Vulkan cannot present to this display. Check Wayland/X11 driver support".into(),
        )),
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub(super) fn surface(_: &Loader, window: &WindowHandle) -> Result<vk::SurfaceKHR> {
    Err(RhiError::Unavailable(format!(
        "unsupported native window {:?}",
        window.raw
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surface_extensions_require_the_base_extension_and_native_driver() {
        fn extension(name: &CStr) -> vk::ExtensionProperties {
            let mut ext = vk::ExtensionProperties::default();
            for (dst, src) in ext.extension_name.iter_mut().zip(name.to_bytes_with_nul()) {
                *dst = *src as _;
            }
            ext
        }
        let base = extension(khr::surface::NAME);
        assert!(supported(&[base]).is_empty());
        for &name in SURFACES {
            let platform = extension(name);
            assert!(supported(&[platform]).is_empty());
            assert_eq!(supported(&[base, platform]), [name]);
        }
    }
}
