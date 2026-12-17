use super::Loader;
use crate::Result;
use ash::{ext, vk};
use std::{
    ffi::{CStr, c_void},
    io::Write,
    sync::atomic::{AtomicBool, Ordering},
};

pub(super) const LAYER: &CStr = c"VK_LAYER_KHRONOS_validation";

pub(super) fn available(entry: &ash::Entry) -> Result<bool> {
    // SAFETY: read-only query on the system loader.
    Ok(unsafe { entry.enumerate_instance_layer_properties() }?
        .iter()
        .any(|l| l.layer_name_as_c_str() == Ok(LAYER)))
}

pub(super) struct Debug {
    api: ext::debug_utils::Instance,
    handle: vk::DebugUtilsMessengerEXT,
    error: Box<AtomicBool>,
}

impl Debug {
    pub(super) fn new(loader: &Loader) -> Result<Self> {
        let api = ext::debug_utils::Instance::new(&loader._entry, &loader.instance);
        let mut error = Box::<AtomicBool>::default();
        let info = vk::DebugUtilsMessengerCreateInfoEXT::default()
            .message_severity(
                vk::DebugUtilsMessageSeverityFlagsEXT::ERROR
                    | vk::DebugUtilsMessageSeverityFlagsEXT::WARNING,
            )
            .message_type(
                vk::DebugUtilsMessageTypeFlagsEXT::VALIDATION
                    | vk::DebugUtilsMessageTypeFlagsEXT::GENERAL,
            )
            .pfn_user_callback(Some(callback))
            .user_data(std::ptr::from_mut(&mut *error).cast());
        // SAFETY: EXT_debug_utils is enabled. The box remains at a stable address until Drop.
        let handle = unsafe { api.create_debug_utils_messenger(&info, None) }?;
        Ok(Self { api, handle, error })
    }
    pub(super) fn failed(&self) -> bool {
        self.error.load(Ordering::Relaxed)
    }
}

impl Drop for Debug {
    fn drop(&mut self) {
        // SAFETY: instance and callback data outlive messenger destruction.
        unsafe { self.api.destroy_debug_utils_messenger(self.handle, None) }
    }
}

unsafe extern "system" fn callback(
    severity: vk::DebugUtilsMessageSeverityFlagsEXT,
    _: vk::DebugUtilsMessageTypeFlagsEXT,
    message: *const vk::DebugUtilsMessengerCallbackDataEXT<'_>,
    data: *mut c_void,
) -> vk::Bool32 {
    // SAFETY: the loader provides a valid callback payload and our boxed atomic.
    unsafe {
        if severity.contains(vk::DebugUtilsMessageSeverityFlagsEXT::ERROR) {
            (*data.cast::<AtomicBool>()).store(true, Ordering::Relaxed);
        }
        if !(*message).p_message.is_null() {
            let text = CStr::from_ptr((*message).p_message).to_string_lossy();
            let _ = writeln!(std::io::stderr(), "Vulkan {severity:?}: {text}");
        }
    }
    vk::FALSE
}
