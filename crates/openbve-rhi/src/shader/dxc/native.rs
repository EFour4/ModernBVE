//! Optional DXC COM entry point. Vulkan and D3D11 must start without DXC installed.
use super::ShaderError;
use libloading::os::windows::{
    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, Library,
};
use std::path::Path;
use windows::{
    Win32::Graphics::Direct3D::Dxc::{
        CLSID_DxcCompiler, DXC_CP_UTF8, DxcBuffer, IDxcBlob, IDxcCompiler3, IDxcResult,
    },
    core::{GUID, HRESULT, Interface, PCWSTR},
};

fn error(e: impl std::fmt::Display) -> ShaderError {
    ShaderError::Dxc(e.to_string())
}

fn load(path: &Path) -> Result<Library, ShaderError> {
    let path = path.canonicalize()?;
    // SAFETY: Load only the explicitly selected DXC distribution, resolving
    // imports from its own directory and System32, never the current train.
    unsafe {
        Library::load_with_flags(
            path,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    }
    .map_err(error)
}

fn copy(blob: &IDxcBlob) -> Vec<u8> {
    // SAFETY: DXC owns this contiguous buffer until the borrowed blob is released.
    unsafe {
        let n = blob.GetBufferSize();
        if n == 0 {
            return Vec::new();
        }
        std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), n).to_vec()
    }
}

pub(super) fn compile(
    path: &Path,
    source: &str,
    entry: &str,
    profile: &str,
) -> Result<Vec<u8>, ShaderError> {
    let _validator = load(&path.with_file_name("dxil.dll"))?;
    let library = load(path)?;
    type Create =
        unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut std::ffi::c_void) -> HRESULT;
    let source = DxcBuffer {
        Ptr: source.as_ptr().cast(),
        Size: source.len(),
        Encoding: DXC_CP_UTF8.0,
    };
    let words = [
        "shader.hlsl",
        "-T",
        profile,
        "-E",
        entry,
        "-HV",
        "2018",
        "-O3",
        "-Ges",
    ]
    .map(|s| s.encode_utf16().chain([0]).collect::<Vec<_>>());
    let args = words.each_ref().map(|s| PCWSTR(s.as_ptr()));
    // SAFETY: Create matches DxcCreateInstance in dxcapi.h. The requested IID
    // owns one reference on success. The UTF-8 buffer and terminated arguments
    // live through synchronous Compile. COM objects drop before both libraries.
    unsafe {
        let create = library
            .get::<Create>(b"DxcCreateInstance\0")
            .map_err(error)?;
        let mut ptr = std::ptr::null_mut();
        create(&CLSID_DxcCompiler, &IDxcCompiler3::IID, &mut ptr)
            .ok()
            .map_err(error)?;
        if ptr.is_null() {
            return Err(error("DXC returned no compiler"));
        }
        let compiler = IDxcCompiler3::from_raw(ptr);
        let result: IDxcResult = compiler
            .Compile(&source, Some(&args), None)
            .map_err(error)?;
        if result.GetStatus().map_err(error)?.is_err() {
            let messages = result.GetErrorBuffer().map_err(error)?;
            return Err(error(String::from_utf8_lossy(&copy(&messages))));
        }
        Ok(copy(&result.GetResult().map_err(error)?))
    }
}
