//! Vulkan over Metal on AppKit. Keep the CALayer attached while MoltenVK
//! uses it, including during swapchain recreation on Retina displays.
use super::Loader;
use crate::{Result, RhiError, WindowHandle};
use ash::{Entry, ext::metal_surface, vk};
use raw_window_handle::RawWindowHandle;
use raw_window_metal::Layer;

pub(super) fn entry() -> Result<Entry> {
    // Finder does not inherit an interactive shell's SDK environment. Prefer
    // the system loader, then support a Homebrew-only MoltenVK installation.
    let mut failure = String::new();
    for path in [
        "libvulkan.dylib",
        "/opt/homebrew/opt/molten-vk/lib/libMoltenVK.dylib",
        "/usr/local/opt/molten-vk/lib/libMoltenVK.dylib",
        "/usr/local/lib/libvulkan.1.dylib",
    ] {
        // SAFETY: these are system Vulkan or MoltenVK libraries. Loader owns
        // the returned Entry for the lifetime of the instance and devices.
        match unsafe { Entry::load_from(path) } {
            Ok(entry) => return Ok(entry),
            Err(error) if failure.is_empty() => failure = error.to_string(),
            Err(_) => {}
        }
    }
    Err(RhiError::Unavailable(format!(
        "install MoltenVK with Vulkan 1.3 support ({failure})"
    )))
}

pub(super) fn surface(loader: &Loader, window: &WindowHandle) -> Result<(vk::SurfaceKHR, Layer)> {
    // SAFETY: pthread_main_np is provided by libSystem and takes no arguments.
    unsafe extern "C" {
        fn pthread_main_np() -> std::ffi::c_int;
    }
    // SAFETY: querying the current thread is valid on every macOS thread.
    if unsafe { pthread_main_np() } != 1 {
        return Err(RhiError::Invalid("AppKit requires the main thread"));
    }
    let RawWindowHandle::AppKit(view) = window.raw else {
        return Err(RhiError::Invalid("expected an AppKit window"));
    };
    if !loader.surfaces.contains(&metal_surface::NAME) {
        return Err(RhiError::Unavailable("VK_EXT_metal_surface missing".into()));
    }
    // SAFETY: the retained winit window owns this NSView, and we are on its
    // main thread. Layer tracks bounds and contentsScale on the parent view.
    let layer = unsafe { Layer::from_ns_view(view.ns_view) };
    let api = metal_surface::Instance::new(&loader._entry, &loader.instance);
    let info = vk::MetalSurfaceCreateInfoEXT::default().layer(layer.as_ptr().as_ptr().cast());
    // SAFETY: Metal WSI was enabled. The swapchain retains the CAMetalLayer
    // and its window until after vkDestroySurfaceKHR.
    let surface = unsafe { api.create_metal_surface(&info, None) }?;
    Ok((surface, layer))
}
