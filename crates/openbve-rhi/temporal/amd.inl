// AMD FidelityFX SDK 1.1.4, FSR 3.1 DX12 API. The driver is loaded only
// when requested, from the same absolute directory as the bridge.
#pragma once
#include "bridge.h"
#include <ffx_api/ffx_api_loader.h>
#include <ffx_api/dx12/ffx_api_dx12.h>
#include <ffx_api/ffx_framegeneration.h>
#include <ffx_api/ffx_upscale.h>
#include <atomic>
#pragma comment(lib, "user32.lib")

struct Amd final : Vendor {
    HMODULE library{};
    ffxFunctions api{};
    ffxContext scaler{}, generator{}, proxy{};
    ffxCreateBackendDX12Desc backend{};
    // The proxy context owns a reference for as long as this pointer is used.
    IDXGISwapChain4* swap{};
    DXGI_SWAP_CHAIN_DESC1 description{};
    DXGI_SWAP_CHAIN_FULLSCREEN_DESC windowed{};
    bool upscale{}, interpolate{};
    std::atomic<ffxReturnCode_t> callbackError{};
    std::atomic<uint64_t> generated{};
    uint64_t frameOffset{};

    static void check(ffxReturnCode_t code, const char* stage) {
        if (code != FFX_API_RETURN_OK)
            throw std::runtime_error(std::string("FSR 3.1 ") + stage + " failed (" +
                                     std::to_string(code) + ")");
    }

    void report(ffxContext& context, const char* role) const {
        ffxQueryGetProviderVersion version{};
        version.header.type = FFX_API_QUERY_DESC_TYPE_GET_PROVIDER_VERSION;
        if (api.Query(&context, &version.header) == FFX_API_RETURN_OK && version.versionName)
            std::fprintf(stderr, "FidelityFX %s provider: %s\n", role, version.versionName);
    }

    void init(uint32_t mode, bool fg, const wchar_t* path) override {
        if (!(mode == 3 || mode == 4 || (mode == 0 && fg)))
            throw std::runtime_error("Invalid FSR mode");
        upscale = mode != 0;
        interpolate = fg;
        const auto file = std::wstring(path) + L"\\amd_fidelityfx_dx12.dll";
        library = LoadLibraryExW(file.c_str(), nullptr,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32);
        if (!library)
            throw std::runtime_error("Unable to load amd_fidelityfx_dx12.dll (" +
                                     std::to_string(GetLastError()) + ")");
        ffxLoadFunctions(&api, library);
        if (!api.CreateContext || !api.DestroyContext || !api.Dispatch || !api.Configure || !api.Query)
            throw std::runtime_error("Incomplete FidelityFX API");
    }

    IDXGISwapChain3* create(ID3D12Device* device, ID3D12CommandQueue* queue,
        IDXGIFactory4* factory, HWND hwnd, DXGI_SWAP_CHAIN_DESC1 desc) override {
        backend.header.type = FFX_API_CREATE_CONTEXT_DESC_TYPE_BACKEND_DX12;
        backend.device = device;
        description = desc;
        if (!interpolate) {
            ComPtr<IDXGISwapChain1> chain;
            checkHr(factory->CreateSwapChainForHwnd(queue, hwnd, &desc, nullptr, nullptr, &chain));
            ComPtr<IDXGISwapChain3> result;
            checkHr(chain.As(&result));
            return result.Detach();
        }
        ffxCreateContextDescFrameGenerationSwapChainForHwndDX12 wrap{};
        wrap.header.type = FFX_API_CREATE_CONTEXT_DESC_TYPE_FRAMEGENERATIONSWAPCHAIN_FOR_HWND_DX12;
        // DXGI can infer a zero extent. The proxy also allocates its own
        // textures from this descriptor, so provide explicit client pixels.
        if (!description.Width || !description.Height) {
            RECT rect{};
            if (!GetClientRect(hwnd, &rect) || rect.right <= rect.left || rect.bottom <= rect.top)
                throw std::runtime_error("FSR could not obtain the drawable client extent");
            description.Width = static_cast<UINT>(rect.right - rect.left);
            description.Height = static_cast<UINT>(rect.bottom - rect.top);
        }
        windowed.Windowed = TRUE;
        windowed.RefreshRate.Denominator = 1;
        wrap.fullscreenDesc = &windowed;
        wrap.gameQueue = queue;
        wrap.dxgiFactory = factory;
        wrap.hwnd = hwnd;
        wrap.desc = &description;
        wrap.swapchain = &swap;
        check(api.CreateContext(&proxy, &wrap.header, nullptr), "swapchain");
        if (!swap) throw std::runtime_error("FSR returned a null swapchain");
        return swap;
    }

    void prepare(const Frame& f) {
        if (upscale && !scaler) {
            ffxCreateContextDescUpscale desc{};
            desc.header = {FFX_API_CREATE_CONTEXT_DESC_TYPE_UPSCALE, &backend.header};
            desc.maxRenderSize = {f.input[0], f.input[1]};
            desc.maxUpscaleSize = {f.display[0], f.display[1]};
            desc.flags = FFX_UPSCALE_ENABLE_DEPTH_INVERTED | FFX_UPSCALE_ENABLE_NON_LINEAR_COLORSPACE;
            check(api.CreateContext(&scaler, &desc.header, nullptr), "upscaler context");
            report(scaler, "upscaling");
        }
        if (interpolate && !generator) {
            ffxCreateContextDescFrameGeneration desc{};
            desc.header = {FFX_API_CREATE_CONTEXT_DESC_TYPE_FRAMEGENERATION, &backend.header};
            desc.maxRenderSize = {f.input[0], f.input[1]};
            desc.displaySize = {f.display[0], f.display[1]};
            desc.flags = FFX_FRAMEGENERATION_ENABLE_DEPTH_INVERTED;
            desc.backBufferFormat = ffxApiGetSurfaceFormatDX12(description.Format);
            check(api.CreateContext(&generator, &desc.header, nullptr), "frame generation context");
            report(generator, "frame generation");
        }
    }

    static ffxReturnCode_t generate(ffxDispatchDescFrameGeneration* desc, void* user) noexcept {
        auto& self = *static_cast<Amd*>(user);
        const auto status = self.api.Dispatch(&self.generator, &desc->header);
        if (status != FFX_API_RETURN_OK) self.callbackError.store(status);
        else self.generated.fetch_add(desc->numGeneratedFrames, std::memory_order_relaxed);
        return status;
    }

    template<class Dispatch>
    static void geometry(Dispatch& d, ID3D12GraphicsCommandList* list,
                         const Frame& f, Images images, float ms) {
        d.commandList = list;
        d.renderSize = {f.input[0], f.input[1]};
        d.depth = ffxApiGetResourceDX12(images.depth);
        d.motionVectors = ffxApiGetResourceDX12(images.motion);
        // Unjittered backward pixel displacements at input resolution.
        d.motionVectorScale = {1.f, 1.f};
        d.jitterOffset = {f.jitter[0], f.jitter[1]};
        d.frameTimeDelta = ms;
        // The finite reverse-Z projection maps depth zero to the far plane.
        d.cameraNear = f.farPlane;
        d.cameraFar = f.nearPlane;
        d.cameraFovAngleVertical = f.fov;
        d.viewSpaceToMetersFactor = 1.f;
    }

    void dispatch(ID3D12GraphicsCommandList* list, const Frame& f,
                  Images images, float ms, uint64_t frameIndex) override {
        check(callbackError.load(), "interpolation callback");
        prepare(f);
        auto hudless = ffxApiGetResourceDX12(images.color);
        if (upscale) {
            ffxDispatchDescUpscale d{};
            d.header.type = FFX_API_DISPATCH_DESC_TYPE_UPSCALE;
            geometry(d, list, f, images, ms);
            d.color = hudless;
            d.output = ffxApiGetResourceDX12(images.output, FFX_API_RESOURCE_STATE_UNORDERED_ACCESS);
            d.enableSharpening = sharpness != 0;
            d.sharpness = float(sharpness)/100.f;
            d.upscaleSize = {f.display[0], f.display[1]};
            d.flags = FFX_UPSCALE_FLAG_NON_LINEAR_COLOR_SRGB;
            d.preExposure = 1.f;
            d.reset = f.reset != 0;
            check(api.Dispatch(&scaler, &d.header), "upscale");
            hudless = d.output;
        }
        if (!interpolate) return;
        // FSR resets interpolation on a discontinuity in successive frame IDs.
        // This also prevents blending across camera cuts and station jumps.
        if (f.reset) ++frameOffset;
        ffxConfigureDescFrameGeneration config{};
        config.header.type = FFX_API_CONFIGURE_DESC_TYPE_FRAMEGENERATION;
        config.swapChain = swap;
        config.frameGenerationEnabled = true;
        config.frameGenerationCallback = generate;
        config.frameGenerationCallbackUserContext = this;
        config.frameID = frameIndex + frameOffset;
        config.generationRect = {0, 0, int32_t(f.display[0]), int32_t(f.display[1])};
        config.HUDLessColor = hudless;
        check(api.Configure(&generator, &config.header), "configure interpolation");

        ffxDispatchDescFrameGenerationPrepareCameraInfo camera{};
        camera.header.type = FFX_API_DISPATCH_DESC_TYPE_FRAMEGENERATION_PREPARE_CAMERAINFO;
        for (int i = 0; i != 3; ++i) {
            camera.cameraPosition[i] = f.eye[i];
            camera.cameraUp[i] = f.up[i];
            camera.cameraForward[i] = f.forward[i];
            const int j = (i + 1) % 3, k = (i + 2) % 3;
            camera.cameraRight[i] = f.up[j] * f.forward[k] - f.up[k] * f.forward[j];
        }
        ffxDispatchDescFrameGenerationPrepare d{};
        d.header = {FFX_API_DISPATCH_DESC_TYPE_FRAMEGENERATION_PREPARE, &camera.header};
        geometry(d, list, f, images, ms);
        d.frameID = config.frameID;
        check(api.Dispatch(&generator, &d.header), "prepare interpolation");
    }

    void afterPresent() override { check(callbackError.load(), "interpolation callback"); }

    ffxReturnCode_t destroy(ffxContext& context) noexcept {
        if (!context) return FFX_API_RETURN_OK;
        const auto result = api.DestroyContext(&context, nullptr);
        context = nullptr;
        return result;
    }

    ffxReturnCode_t stop() noexcept {
        ffxReturnCode_t result = FFX_API_RETURN_OK;
        auto record = [&](ffxReturnCode_t code) {
            if (result == FFX_API_RETURN_OK) result = code;
        };
        // The interpolation worker may still use the context and HUDless
        // texture after Present returns. Drain it before releasing either.
        if (proxy && generator) {
            ffxDispatchDescFrameGenerationSwapChainWaitForPresentsDX12 wait{};
            wait.header.type = FFX_API_DISPATCH_DESC_TYPE_FRAMEGENERATIONSWAPCHAIN_WAIT_FOR_PRESENTS_DX12;
            record(api.Dispatch(&proxy, &wait.header));
        }
        if (generator) {
            ffxConfigureDescFrameGeneration disable{};
            disable.header.type = FFX_API_CONFIGURE_DESC_TYPE_FRAMEGENERATION;
            disable.swapChain = swap;
            record(api.Configure(&generator, &disable.header));
            std::fprintf(stderr, "FidelityFX FG dispatched %llu interpolated frames\n",
                         static_cast<unsigned long long>(generated.exchange(0)));
        }
        record(destroy(generator));
        record(destroy(scaler));
        return result;
    }

    void resize() override { check(stop(), "drain before resize"); }
    void detach() override {
        // Release the context's extra swapchain reference while the window,
        // graphics queue and the caller's swapchain reference are still live.
        check(destroy(proxy), "detach interpolation swapchain");
        swap = nullptr;
    }
    ~Amd() override {
        stop();
        destroy(proxy);
        if (library) FreeLibrary(library);
    }
};
