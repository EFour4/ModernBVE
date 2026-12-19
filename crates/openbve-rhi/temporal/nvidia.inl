#pragma once
#include "bridge.h"
#include <cmath>
#include <sl.h>
#include <sl_dlss_d.h>
#include <sl_helpers.h>
#include <sl_matrix_helpers.h>

// Single DX12 viewport. Keep all function pointers and camera history scoped
// to this Streamline session. Returning to the launcher unloads the plugins.
struct Nvidia final : Vendor {
    sl::ViewportHandle viewport{0u};
    sl::FrameToken* token = nullptr;
    sl::FrameToken* tagged = nullptr;
    sl::float4x4 previousPose{}, previousProjection{};
    sl::Feature features[5]{};
    bool rr() const { return mode==5 || mode==6; }
    bool native() const { return mode==2 || mode==6; }
    PFun_slDLSSDSetOptions* setRR = nullptr;
    PFun_slDLSSDGetState* getRR = nullptr;
    ID3D12Device* bound = nullptr; // retained by Context until shutdown
    bool evaluated = false;
    uint32_t mode = 0, featureCount = 0;
    uint64_t presents = 0, rendered = 0;
    bool fg = false, initialized = false, created = false, configured = false, rendering = false;
    std::wstring folder;
    const wchar_t* pluginPath = nullptr;
    PFun_slDLSSSetOptions* setUpscale = nullptr;
    PFun_slDLSSGetOptimalSettings* optimal = nullptr;
    PFun_slDLSSGSetOptions* setGeneration = nullptr;
    PFun_slDLSSGGetState* getGeneration = nullptr;
    PFun_slReflexSleep* sleep = nullptr;
    PFun_slPCLSetMarker* marker = nullptr;

    static void check(sl::Result r, const char* stage) {
        if (r != sl::Result::eOk)
            throw std::runtime_error(std::string(stage) + " " + sl::getResultAsStr(r));
    }
    template<class Fn> static Fn* load(sl::Feature feature, const char* name) {
        void* address = nullptr;
        check(slGetFeatureFunction(feature, name, address), name);
        if (!address) throw std::runtime_error(name);
        return reinterpret_cast<Fn*>(address);
    }

    void init(uint32_t requested, bool generate, const wchar_t* path) override {
        mode = requested;
        fg = generate;
        if ((mode > 2 && !rr()) || (!mode && !fg)) throw std::runtime_error("Invalid DLSS mode");
        // Load once for this device. Live changes only select features.
        features[featureCount++] = sl::kFeatureDLSS;
        features[featureCount++] = sl::kFeatureDLSS_RR;
        features[featureCount++] = sl::kFeatureReflex;
        features[featureCount++] = sl::kFeaturePCL;
        features[featureCount++] = sl::kFeatureDLSS_G;
        folder = path;
        pluginPath = folder.c_str();
        sl::Preferences prefs{};
        prefs.pathsToPlugins = &pluginPath;
        prefs.numPathsToPlugins = 1;
        prefs.featuresToLoad = features;
        prefs.numFeaturesToLoad = featureCount;
        prefs.engine = sl::EngineType::eCustom;
        prefs.engineVersion = "1.14.1-rs.4.beta.4.hotfix.1";
        prefs.projectId = "ddfec630-c70b-408a-b67a-66f9f5060ce1";
        prefs.renderAPI = sl::RenderAPI::eD3D12;
        prefs.flags = sl::PreferenceFlags::eUseManualHooking |
            sl::PreferenceFlags::eUseDXGIFactoryProxy |
            sl::PreferenceFlags::eDisableCLStateTracking |
            sl::PreferenceFlags::eUseFrameBasedResourceTagging;
        check(slInit(prefs), "slInit");
        initialized = true;
    }

    IDXGISwapChain3* create(ID3D12Device* device, ID3D12CommandQueue* queue,
            IDXGIFactory4* factory, HWND hwnd, DXGI_SWAP_CHAIN_DESC1 desc) override {
        if (!bound) {
            bound=device;
            check(slSetD3DDevice(device), "slSetD3DDevice");
            fprintf(stderr,"ModernBVE temporal: Streamline device registered\n");
        } else if (bound!=device) {
            throw std::runtime_error("Streamline device changed");
        }
        LUID luid = device->GetAdapterLuid();
        sl::AdapterInfo adapter{};
        adapter.deviceLUID = reinterpret_cast<uint8_t*>(&luid);
        adapter.deviceLUIDSizeInBytes = sizeof(luid);
        for (uint32_t i = 0; i < featureCount; ++i) {
            auto feature = features[i];
            if ((feature==sl::kFeatureDLSS_RR && !rr()) ||
                (feature==sl::kFeatureDLSS && !mode) ||
                (feature==sl::kFeatureDLSS_G && !fg) ||
                ((feature==sl::kFeaturePCL || feature==sl::kFeatureReflex) && !fg && !reflexMode)) continue;
            check(slIsFeatureSupported(feature, adapter),
                feature == sl::kFeatureDLSS ? "DLSS" :
                feature == sl::kFeatureDLSS_RR ? "DLSS Ray Reconstruction" :
                feature == sl::kFeatureDLSS_G ? "DLSS Frame Generation" :
                feature == sl::kFeaturePCL ? "PCL" : "Reflex");
        }
        if (mode) {
            setUpscale = load<PFun_slDLSSSetOptions>(sl::kFeatureDLSS, "slDLSSSetOptions");
            optimal = load<PFun_slDLSSGetOptimalSettings>(sl::kFeatureDLSS, "slDLSSGetOptimalSettings");
            if (rr()) {
                setRR = load<PFun_slDLSSDSetOptions>(sl::kFeatureDLSS_RR, "slDLSSDSetOptions");
                getRR = load<PFun_slDLSSDGetState>(sl::kFeatureDLSS_RR, "slDLSSDGetState");
            }
        }
        if (fg) {
            setGeneration = load<PFun_slDLSSGSetOptions>(sl::kFeatureDLSS_G, "slDLSSGSetOptions");
            getGeneration = load<PFun_slDLSSGGetState>(sl::kFeatureDLSS_G, "slDLSSGGetState");
        }
        if (fg || reflexMode) {
            sleep = load<PFun_slReflexSleep>(sl::kFeatureReflex, "slReflexSleep");
            marker = load<PFun_slPCLSetMarker>(sl::kFeaturePCL, "slPCLSetMarker");
            sl::ReflexOptions reflex{};
            reflex.mode = reflexMode==2 ? sl::ReflexMode::eLowLatencyWithBoost : sl::ReflexMode::eLowLatency;
            auto setReflex = load<PFun_slReflexSetOptions>(sl::kFeatureReflex, "slReflexSetOptions");
            check(setReflex(reflex), "Reflex low latency");
        }
        // The proxy takes over one owned factory reference. Never upgrade the
        // Rust caller's borrowed pointer or bypass the proxy on creation.
        ComPtr<IDXGIFactory4> proxy = factory;
        check(slUpgradeInterface(reinterpret_cast<void**>(proxy.GetAddressOf())), "DXGI proxy");
        ComPtr<IDXGISwapChain1> chain;
        checkHr(proxy->CreateSwapChainForHwnd(queue, hwnd, &desc, nullptr, nullptr, &chain));
        ComPtr<IDXGISwapChain3> result;
        checkHr(chain.As(&result));
        created = true;
        return result.Detach();
    }

    void detach() override {
        created=false;
        rendering=false;
        token=nullptr;
        tagged=nullptr;
    }
    void beginFrame() override {
        if (!created || token) return;
        check(slGetNewFrameToken(token), "slGetNewFrameToken");
        if (fg || reflexMode) {
            check(sleep(*token), "slReflexSleep");
            check(marker(sl::PCLMarker::eSimulationStart, *token), "simulation start");
        }
    }
    void beginRender() override {
        if (!created) return;
        beginFrame();
        if ((fg || reflexMode) && !rendering) {
            check(marker(sl::PCLMarker::eSimulationEnd, *token), "simulation end");
            check(marker(sl::PCLMarker::eRenderSubmitStart, *token), "render start");
        }
        rendering = true;
    }

    void configure(const Frame& f) {
        if (mode) {
            sl::DLSSOptions options{};
            options.mode = native() ? sl::DLSSMode::eDLAA : sl::DLSSMode(profile);
            options.qualityPreset = options.dlaaPreset = options.balancedPreset = options.performancePreset =
                options.ultraPerformancePreset = options.ultraQualityPreset = sl::DLSSPreset(model);
            options.outputWidth = f.display[0];
            options.outputHeight = f.display[1];
            options.colorBuffersHDR = rr() ? sl::eTrue : sl::eFalse;
            options.useAutoExposure = sl::eTrue;
            sl::DLSSOptimalSettings settings{};
            check(optimal(options, settings), "DLSS optimal settings");
            check(setUpscale(viewport, options), "DLSS configuration");
            std::fprintf(stderr, "%s %s %ux%u -> %ux%u (recommended %ux%u)\n",
                native() ? "DLAA" : "DLSS", rr()?"Ray Reconstruction":"super resolution", f.input[0], f.input[1],
                f.display[0], f.display[1], settings.optimalRenderWidth, settings.optimalRenderHeight);
        }
        if (fg) {
            sl::DLSSGOptions options{};
            options.mode = sl::DLSSGMode::eOn;
            sl::DLSSGState support{};
            check(getGeneration(viewport, support, &options), "DLSS-G capabilities");
            unsigned maximum=support.numFramesToGenerateMax ? support.numFramesToGenerateMax : 1;
            options.numFramesToGenerate = multiplier-1 < maximum ? multiplier-1 : maximum;
            std::fprintf(stderr,"DLSS-G requested %ux, selected %ux, device limit %ux\n",
                multiplier, options.numFramesToGenerate+1, maximum+1);
            check(setGeneration(viewport, options), "DLSS Frame Generation");
        }
    }

    void constants(const Frame& f) {
        sl::Constants c{};
        c.cameraNear = f.nearPlane;
        c.cameraFar = f.farPlane;
        c.cameraFOV = f.fov;
        c.cameraAspectRatio = float(f.display[0]) / float(f.display[1]);
        c.cameraPos = {f.eye[0], f.eye[1], f.eye[2]};
        c.cameraFwd = {f.forward[0], f.forward[1], f.forward[2]};
        c.cameraUp = {f.up[0], f.up[1], f.up[2]};
        sl::vectorCrossProduct(c.cameraRight, c.cameraUp, c.cameraFwd);
        sl::vectorNormalize(c.cameraRight);
        c.jitterOffset = {f.jitter[0], f.jitter[1]};
        c.mvecScale = {1.f / f.input[0], 1.f / f.input[1]};
        c.cameraPinholeOffset = {0, 0};
        c.cameraMotionIncluded = sl::eTrue;
        c.motionVectors3D = sl::eFalse;
        c.depthInverted = sl::eTrue;
        c.reset = !configured || f.reset ? sl::eTrue : sl::eFalse;
        // Row-vector, unjittered, +Z forward, reversed D3D depth.
        float y = 1.f / std::tan(0.5f * f.fov);
        float z = f.nearPlane / (f.nearPlane - f.farPlane);
        c.cameraViewToClip[0] = {y / c.cameraAspectRatio, 0, 0, 0};
        c.cameraViewToClip[1] = {0, y, 0, 0};
        c.cameraViewToClip[2] = {0, 0, z, 1};
        c.cameraViewToClip[3] = {0, 0, -f.farPlane*z, 0};
        sl::matrixFullInvert(c.clipToCameraView, c.cameraViewToClip);
        sl::float4x4 pose{};
        pose[0] = {c.cameraRight.x, c.cameraRight.y, c.cameraRight.z, 0};
        pose[1] = {c.cameraUp.x, c.cameraUp.y, c.cameraUp.z, 0};
        pose[2] = {c.cameraFwd.x, c.cameraFwd.y, c.cameraFwd.z, 0};
        pose[3] = {c.cameraPos.x, c.cameraPos.y, c.cameraPos.z, 1};
        if (rr()) {
            sl::DLSSDOptions options{};
            options.mode = native() ? sl::DLSSMode::eDLAA : sl::DLSSMode(profile);
            options.outputWidth = f.display[0];
            options.outputHeight = f.display[1];
            options.colorBuffersHDR = sl::eTrue;
            options.qualityPreset = options.dlaaPreset = options.balancedPreset = options.performancePreset =
                options.ultraPerformancePreset = options.ultraQualityPreset = sl::DLSSDPreset(rrModel);
            options.normalRoughnessMode = sl::DLSSDNormalRoughnessMode::ePacked;
            options.cameraViewToWorld = pose;
            sl::matrixFullInvert(options.worldToCameraView, pose);
            check(setRR(viewport,options), "Ray Reconstruction configuration");
        }
        if (c.reset == sl::eTrue) {
            previousPose = pose;
            previousProjection = c.cameraViewToClip;
        }
        sl::float4x4 relative{}, tmp{};
        sl::calcCameraToPrevCamera(relative, pose, previousPose);
        sl::matrixMul(tmp, c.clipToCameraView, relative);
        sl::matrixMul(c.clipToPrevClip, tmp, previousProjection);
        sl::matrixFullInvert(c.prevClipToClip, c.clipToPrevClip);
        check(slSetConstants(c, *token, viewport), "slSetConstants");
        previousPose = pose;
        previousProjection = c.cameraViewToClip;
    }

    void dispatch(ID3D12GraphicsCommandList* list, const Frame& f, Images images,
            float, uint64_t) override {
        if (!created) throw std::runtime_error("Streamline requires a DXGI swapchain");
        beginRender();
        if (!configured) configure(f);
        constants(f);
        configured = true;
        constexpr auto tex = sl::ResourceType::eTex2d;
        constexpr auto live = sl::ResourceLifecycle::eValidUntilPresent;
        constexpr auto read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
        sl::Resource color(tex, images.color, read), depth(tex, images.depth, read);
        sl::Resource motion(tex, images.motion, read);
        sl::Resource albedo(tex, images.albedo, read), specular(tex, images.specular, read);
        sl::Resource normal(tex, images.normalRoughness, read), distance(tex, images.hitDistance, read);
        sl::Resource output(tex, images.output, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        sl::Extent source{0,0,f.input[0],f.input[1]}, dest{0,0,f.display[0],f.display[1]};
        sl::ResourceTag tags[] = {
            {&depth, sl::kBufferTypeDepth, live, &source},
            {&motion, sl::kBufferTypeMotionVectors, live, &source},
            {&color, sl::kBufferTypeScalingInputColor, live, &source},
            {&output, sl::kBufferTypeScalingOutputColor, live, &dest},
            {&albedo, sl::kBufferTypeAlbedo, live, &source},
            {&specular, sl::kBufferTypeSpecularAlbedo, live, &source},
            {&normal, sl::kBufferTypeNormalRoughness, live, &source},
            {&distance, sl::kBufferTypeSpecularHitDistance, live, &source},
        };
        check(slSetTagForFrame(*token, viewport, tags, rr()?8:(mode ? 4 : 2), list), "DLSS resource tags");
        tagged = token;
        if (mode) {
            const sl::BaseStructure* inputs[] = {&viewport};
            check(slEvaluateFeature(rr()?sl::kFeatureDLSS_RR:sl::kFeatureDLSS, *token, inputs, 1, list),
                rr()?"Ray Reconstruction evaluation":"DLSS evaluation");
            if (rr() && !evaluated) {
                sl::DLSSDState state{};
                check(getRR(viewport,state), "Ray Reconstruction state");
                std::fprintf(stderr,"Ray Reconstruction evaluated, estimated VRAM %llu bytes\n",
                    static_cast<unsigned long long>(state.estimatedVRAMUsageInBytes));
                evaluated=true;
            }
        }
        if (fg && !rr()) tagHudless(list,f,mode ? images.output : images.color);
    }

    // Frame generation expects the same transfer function and format as
    // the swapchain. RR's linear FP16 output is converted in pack first.
    void tagHudless(ID3D12GraphicsCommandList* list, const Frame& f, ID3D12Resource* image) override {
        constexpr auto live = sl::ResourceLifecycle::eValidUntilPresent;
        sl::Extent dest{0,0,f.display[0],f.display[1]};
        auto state = mode && !rr() ? D3D12_RESOURCE_STATE_UNORDERED_ACCESS
                                   : D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
        sl::Resource scene(sl::ResourceType::eTex2d, image, state);
        sl::ResourceTag present[] = {
            {&scene, sl::kBufferTypeHUDLessColor, live, &dest},
            {nullptr, sl::kBufferTypeBackbuffer, live, &dest},
        };
        check(slSetTagForFrame(*token, viewport, present, 2, list), "DLSS-G resource tags");
    }

    void beforePresent() override {
        if (!token || !(fg || reflexMode)) return;
        check(marker(sl::PCLMarker::eRenderSubmitEnd, *token), "render end");
        check(marker(sl::PCLMarker::ePresentStart, *token), "present start");
    }
    void afterPresent() override {
        if (!token) return;
        if (fg || reflexMode) check(marker(sl::PCLMarker::ePresentEnd, *token), "present end");
        if (fg) {
            sl::DLSSGState state{};
            check(getGeneration(viewport, state, nullptr), "DLSS-G state");
            if (state.status != sl::DLSSGStatus::eOk)
                throw std::runtime_error("DLSS-G status " + std::to_string(uint32_t(state.status)));
            lastPresents = state.numFramesActuallyPresented;
            presents += lastPresents;
            if (++rendered % 120 == 0) {
                std::fprintf(stderr, "DLSS-G 120 rendered, %llu actual presents\n",
                    static_cast<unsigned long long>(presents));
                presents = 0;
            }
        }
        token = nullptr;
        rendering = false;
    }
    void resize() override {
        if (!configured) return;
        if (fg) check(setGeneration(viewport, sl::DLSSGOptions{}), "disable DLSS-G");
        if (tagged) {
            // Release Streamline's references before the renderer replaces
            // the input and output textures during ResizeBuffers.
            constexpr auto live = sl::ResourceLifecycle::eValidUntilPresent;
            sl::ResourceTag remove[] = {
                {nullptr, sl::kBufferTypeDepth, live},
                {nullptr, sl::kBufferTypeMotionVectors, live},
                {nullptr, sl::kBufferTypeScalingInputColor, live},
                {nullptr, sl::kBufferTypeScalingOutputColor, live},
                {nullptr, sl::kBufferTypeHUDLessColor, live},
                {nullptr, sl::kBufferTypeBackbuffer, live},
                {nullptr, sl::kBufferTypeAlbedo, live},
                {nullptr, sl::kBufferTypeSpecularAlbedo, live},
                {nullptr, sl::kBufferTypeNormalRoughness, live},
                {nullptr, sl::kBufferTypeSpecularHitDistance, live},
            };
            check(slSetTagForFrame(*tagged, viewport, remove, rr()?10:6, nullptr), "release resource tags");
            tagged = nullptr;
        }
        if (fg) check(slFreeResources(sl::kFeatureDLSS_G, viewport), "release DLSS-G");
        if (rr()) check(slFreeResources(sl::kFeatureDLSS_RR, viewport), "release Ray Reconstruction");
        else if (mode) check(slFreeResources(sl::kFeatureDLSS, viewport), "release DLSS");
        evaluated=false;
        configured = false;
    }
    ~Nvidia() override {
        if (initialized) slShutdown();
    }
};
