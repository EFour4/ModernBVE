#pragma once
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <dxgi1_6.h>
#include <d3d12.h>
#include <wrl/client.h>
#include <cstdint>
#include <cstdio>
#include <stdexcept>
#include <string>

using Microsoft::WRL::ComPtr;

struct Frame {
    uint32_t input[2], display[2];
    uint32_t color, depth, motion, output;
    float jitter[2], nearPlane, farPlane, fov;
    float eye[3], forward[3], up[3];
    uint32_t reset;
};
static_assert(sizeof(Frame)==92);
struct Images {
    ID3D12Resource *color, *depth, *motion, *output;
    ID3D12Resource *albedo, *specular, *normalRoughness, *hitDistance;
    // Color and output are RGBA8 UNORM or RGBA16F linear HDR for Ray Reconstruction.
    // Depth R32F reverse Z, motion RG16F
    // previous minus current in unjittered pixels. Inputs NON_PIXEL_SHADER_RESOURCE,
    // output UNORDERED_ACCESS, always restore these states.
};
struct Vendor {
    uint32_t profile=3, model=0, rrModel=0, sharpness=0, multiplier=2, reflexMode=0;
    uint32_t lastPresents = 0; // zero means no SDK present count is available
    virtual ~Vendor() = default;
    // Mode 0 native TAA + FG, 1 DLSS quality, 2 DLAA, 3 FSR3 quality, 4 FSR native.
    // Modes 5/6 select DLSS Ray Reconstruction at Quality/native resolution.
    virtual void init(uint32_t mode, bool fg, const wchar_t* path) = 0;
    // Return one owned swap chain ref, held and released by Rust before vendor dtor.
    virtual IDXGISwapChain3* create(ID3D12Device* device, ID3D12CommandQueue* queue,
        IDXGIFactory4* factory, HWND hwnd, DXGI_SWAP_CHAIN_DESC1 desc) = 0;
    virtual void resize() = 0; // before ResizeBuffers and before releasing images
    virtual void detach() {}
    virtual void dispatch(ID3D12GraphicsCommandList* list, const Frame& f,
        Images images, float milliseconds, uint64_t frameIndex) = 0;
    virtual void beginFrame() {}
    virtual void tagHudless(ID3D12GraphicsCommandList*, const Frame&, ID3D12Resource*) {}
    virtual void beginRender() {}
    virtual void beforePresent() {}
    virtual void afterPresent() {}
};
// Throw std::runtime_error for failures. Bridge catches exceptions at C ABI.
inline void checkHr(HRESULT hr) {
    if (FAILED(hr)) throw std::runtime_error("D3D12 error " + std::to_string(hr));
}
