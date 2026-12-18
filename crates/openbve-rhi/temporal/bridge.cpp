// Optional DX12 sidecar. The Rust RHI owns the queue, submitted list,
// swapchain and frame buffer. Vendor SDK objects never cross the ABI.
#include "bridge.h"
#include <memory>
#include <chrono>
#include "unpack.h"
#include "pack.h"
#include "amd.inl"
#include "nvidia.inl"

using Clock=std::chrono::steady_clock;
static constexpr auto readState=D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
static constexpr auto writeState=D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
static void barrier(ID3D12GraphicsCommandList* list, ID3D12Resource* r,
                    D3D12_RESOURCE_STATES a, D3D12_RESOURCE_STATES b) {
    D3D12_RESOURCE_BARRIER br{};
    br.Type=D3D12_RESOURCE_BARRIER_TYPE_TRANSITION;
    br.Transition={r,D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,a,b};
    list->ResourceBarrier(1,&br);
}

struct Context {
    ~Context() { vendor.reset(); }
    std::unique_ptr<Vendor> vendor;
    ComPtr<ID3D12Device> device;
    ComPtr<ID3D12DescriptorHeap> descriptors;
    ComPtr<ID3D12RootSignature> root;
    ComPtr<ID3D12PipelineState> extract,compose;
    ComPtr<ID3D12Resource> images[9];
    bool sdrHudless=false;
    bool rr() const { return mode==5 || mode==6; }
    Clock::time_point last=Clock::now();
    uint64_t serial=0;
    uint32_t mode=0;
    bool ready=false;

    void setup(ID3D12Device* d) {
        device=d;
        D3D12_DESCRIPTOR_HEAP_DESC hd{D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,20,D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,0};
        checkHr(d->CreateDescriptorHeap(&hd,IID_PPV_ARGS(&descriptors)));
        D3D12_DESCRIPTOR_RANGE range{D3D12_DESCRIPTOR_RANGE_TYPE_UAV,10,0,0,0};
        D3D12_ROOT_PARAMETER params[2]{};
        params[0].ParameterType=D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS;
        params[0].Constants={0,0,11};
        params[1].ParameterType=D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE;
        params[1].DescriptorTable={1,&range};
        D3D12_ROOT_SIGNATURE_DESC desc{2,params};
        ComPtr<ID3DBlob> blob;
        checkHr(D3D12SerializeRootSignature(&desc,D3D_ROOT_SIGNATURE_VERSION_1,&blob,nullptr));
        checkHr(d->CreateRootSignature(0,blob->GetBufferPointer(),blob->GetBufferSize(),IID_PPV_ARGS(&root)));
        D3D12_COMPUTE_PIPELINE_STATE_DESC pipeline{};
        pipeline.pRootSignature=root.Get();
        pipeline.CS={extractShader,sizeof(extractShader)};
        checkHr(d->CreateComputePipelineState(&pipeline,IID_PPV_ARGS(&extract)));
        pipeline.CS={composeShader,sizeof(composeShader)};
        checkHr(d->CreateComputePipelineState(&pipeline,IID_PPV_ARGS(&compose)));
    }

    void allocate(const Frame& f) {
        D3D12_HEAP_PROPERTIES heap{D3D12_HEAP_TYPE_DEFAULT};
        D3D12_RESOURCE_DESC desc{};
        desc.Dimension=D3D12_RESOURCE_DIMENSION_TEXTURE2D;
        desc.DepthOrArraySize=desc.MipLevels=1;
        desc.SampleDesc.Count=1;
        desc.Flags=D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        auto cpu=descriptors->GetCPUDescriptorHandleForHeapStart();
        auto rgb=rr()?DXGI_FORMAT_R16G16B16A16_FLOAT:DXGI_FORMAT_R8G8B8A8_UNORM;
        DXGI_FORMAT formats[]={rgb,DXGI_FORMAT_R32_FLOAT,DXGI_FORMAT_R16G16_FLOAT,rgb,
            DXGI_FORMAT_R16G16B16A16_FLOAT,DXGI_FORMAT_R16G16B16A16_FLOAT,
            DXGI_FORMAT_R16G16B16A16_FLOAT,DXGI_FORMAT_R32_FLOAT,DXGI_FORMAT_R8G8B8A8_UNORM};
        for(int i=0;i<9;i++){
            // Each in-flight frame has its own storage UAV. The remaining
            // views never change until both frames retire on resize.
            auto stride=device->GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
            cpu.ptr+=stride;
            auto second=cpu;
            second.ptr+=10*stride;
            if((i>=4 && !rr()) || (i==8 && !sdrHudless)){
                D3D12_UNORDERED_ACCESS_VIEW_DESC nullView{};
                nullView.Format=formats[i];
                nullView.ViewDimension=D3D12_UAV_DIMENSION_TEXTURE2D;
                device->CreateUnorderedAccessView(nullptr,nullptr,&nullView,cpu);
                device->CreateUnorderedAccessView(nullptr,nullptr,&nullView,second);
                continue;
            }
            auto dims=(i==3 || i==8)?f.display:f.input;
            desc.Width=dims[0];
            desc.Height=dims[1];
            desc.Format=formats[i];
            checkHr(device->CreateCommittedResource(&heap,D3D12_HEAP_FLAG_NONE,&desc,
                    i==3?writeState:readState,nullptr,IID_PPV_ARGS(&images[i])));
            device->CreateUnorderedAccessView(images[i].Get(),nullptr,nullptr,cpu);
            device->CreateUnorderedAccessView(images[i].Get(),nullptr,nullptr,second);
        }
        ready=true;
    }
    void resize() {
        if(!ready) return;
        vendor->resize();
        for(auto& image:images) image.Reset();
        ready=false;
    }
    void render(ID3D12GraphicsCommandList* list, ID3D12Resource* buffer, Frame f) {
        if(!ready) {allocate(f);f.reset=1;}
        auto now=Clock::now();
        auto ms=std::chrono::duration<float,std::milli>(now-last).count();
        last=now;
        D3D12_UNORDERED_ACCESS_VIEW_DESC raw{};
        raw.Format=DXGI_FORMAT_R32_TYPELESS;
        raw.ViewDimension=D3D12_UAV_DIMENSION_BUFFER;
        raw.Buffer.NumElements=UINT(buffer->GetDesc().Width/4);
        raw.Buffer.Flags=D3D12_BUFFER_UAV_FLAG_RAW;
        auto offset=(serial%2)*10*device->GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
        auto cpu=descriptors->GetCPUDescriptorHandleForHeapStart();
        auto gpu=descriptors->GetGPUDescriptorHandleForHeapStart();
        cpu.ptr+=offset;
        gpu.ptr+=offset;
        device->CreateUnorderedAccessView(buffer,nullptr,&raw,cpu);
        auto convert=[&](ID3D12PipelineState* p,const uint32_t* size) {
            auto h=descriptors.Get();
            list->SetDescriptorHeaps(1,&h);
            list->SetComputeRootSignature(root.Get());
            list->SetComputeRoot32BitConstants(0,8,&f,0);
            list->SetComputeRoot32BitConstant(0,rr()?1u:0u,8);
            list->SetComputeRoot32BitConstant(0,sdrHudless?1u:0u,9);
            list->SetComputeRoot32BitConstant(0,mode==3||mode==4?0u:vendor->sharpness,10);
            list->SetComputeRootDescriptorTable(1,gpu);
            list->SetPipelineState(p);
            list->Dispatch((size[0]+7)/8,(size[1]+7)/8,1);
        };
        barrier(list,buffer,D3D12_RESOURCE_STATE_COMMON,writeState);
        for(int i=0;i<8;i++) if(i!=3 && images[i]) barrier(list,images[i].Get(),readState,writeState);
        convert(extract.Get(),f.input);
        for(int i=0;i<8;i++) if(i!=3 && images[i]) barrier(list,images[i].Get(),writeState,readState);
        Images resources{images[0].Get(),images[1].Get(),images[2].Get(),images[3].Get(),
            images[4].Get(),images[5].Get(),images[6].Get(),images[7].Get()};
        vendor->dispatch(list,f,resources,f.reset?16.667f:ms,++serial);
        if(!mode){
            barrier(list,resources.color,readState,D3D12_RESOURCE_STATE_COPY_SOURCE);
            barrier(list,resources.output,writeState,D3D12_RESOURCE_STATE_COPY_DEST);
            list->CopyResource(resources.output,resources.color);
            barrier(list,resources.color,D3D12_RESOURCE_STATE_COPY_SOURCE,readState);
            barrier(list,resources.output,D3D12_RESOURCE_STATE_COPY_DEST,writeState);
        }
        D3D12_RESOURCE_BARRIER order{};
        order.Type=D3D12_RESOURCE_BARRIER_TYPE_UAV;
        list->ResourceBarrier(1,&order);
        if(sdrHudless) barrier(list,images[8].Get(),readState,writeState);
        convert(compose.Get(),f.display);
        if(sdrHudless) {
            barrier(list,images[8].Get(),writeState,readState);
            vendor->tagHudless(list,f,images[8].Get());
        }
        barrier(list,buffer,writeState,D3D12_RESOURCE_STATE_COMMON);
    }
};

template<class F> static int invoke(F fn) noexcept {
    try { fn();return 0; }
    catch(const std::exception& error) {fprintf(stderr,"ModernBVE temporal: %s\n",error.what());}
    catch(...) {fprintf(stderr,"ModernBVE temporal: unexpected vendor exception\n");}
    return -1;
}
#define API extern "C" __declspec(dllexport)
API int temporalOpen2(Context** out,uint32_t mode,uint32_t gen,const wchar_t* path,const uint32_t* options) {
    return invoke([&] {
        auto c=std::make_unique<Context>();
        c->mode=mode;
        c->sdrHudless=c->rr() && gen==1;
        if(mode==1 || mode==2 || c->rr() || gen==1) c->vendor=std::make_unique<Nvidia>();
        else c->vendor=std::make_unique<Amd>();
        if(options) {
            auto& v=*c->vendor;
            v.profile=options[0]?options[0]:3;
            v.model=options[1]; v.rrModel=options[2]; v.sharpness=options[3];
            v.multiplier=options[4]?options[4]:2; v.reflexMode=options[5];
        }
        c->vendor->init(mode,gen!=0,path);
        *out=c.release();
    });
}
API int temporalOpen(Context** out,uint32_t mode,uint32_t gen,const wchar_t* path) {
    return temporalOpen2(out,mode,gen,path,nullptr);
}
// Called after the previous swapchain has drained and released its tags.
API int temporalNvidiaOptions(Context* c,uint32_t mode,uint32_t generation,const uint32_t* options) {
    return invoke([&] {
        auto& v=static_cast<Nvidia&>(*c->vendor);
        if(v.created || c->ready || generation>1 || mode==3 || mode==4 || mode>6)
            throw std::runtime_error("invalid temporal mode transition");
        c->mode=v.mode=mode;
        v.fg=generation==1;
        c->sdrHudless=c->rr() && v.fg;
        v.profile=options[0]?options[0]:3;
        v.model=options[1]; v.rrModel=options[2]; v.sharpness=options[3];
        v.multiplier=options[4]?options[4]:2; v.reflexMode=options[5];
        v.lastPresents=0;
    });
}
API int temporalChain(Context* c,ID3D12Device* d,ID3D12CommandQueue* q,IDXGIFactory4* factory,
                      HWND hwnd,const DXGI_SWAP_CHAIN_DESC1* desc,IDXGISwapChain3** out) {
    return invoke([&] {
        c->setup(d);
        *out=c->vendor->create(d,q,factory,hwnd,*desc);
    });
}
API int temporalEvent(Context* c,uint32_t action) {
    return invoke([&] {
        switch(action) {
            case 0:c->vendor->beginFrame();break;
            case 1:c->vendor->beforePresent();break;
            case 2:c->vendor->afterPresent();break;
            case 3:c->resize();break;
            case 4:delete c;break;
            case 5:c->vendor->beginRender();break;
            case 6:c->resize();c->vendor->detach();break;
        }
    });
}
API uint32_t temporalSlots() noexcept { return 2; }
API uint32_t temporalPresents(Context* c) noexcept {
    return c->vendor->lastPresents;
}
API int temporalRender(Context* c,ID3D12GraphicsCommandList* list,ID3D12Resource* storage,const Frame* frame) {
    return invoke([&]{c->render(list,storage,*frame);});
}
