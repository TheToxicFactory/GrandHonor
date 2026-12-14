#include "photo.h"
#include <d3d11.h>
#include <dxgi1_3.h>
#include <microsoft.ui.xaml.media.dxinterop.h>
#include <DirectXPackedVector.h>
#include <cmath>

namespace gh {
namespace {
// Greg Zaal, Shanghai Bund, Poly Haven, CC0. Unmodified RGBE samples from
// x=1568, y=872 of https://polyhaven.com/a/shanghai_bund (4096 x 2048).
constexpr UINT width = 960, height = 320, rows = height + 12;
struct Sample { float r,g,b,y; };
struct Scene final : Photo {
    using Pixel = DirectX::PackedVector::XMHALF4;
    com_ptr<ID3D11Device> device;
    com_ptr<ID3D11DeviceContext> context;
    com_ptr<IDXGISwapChain1> chain;
    com_ptr<ISwapChainPanelNative> native;
    std::vector<Sample> samples;
    std::vector<Pixel> output;
    bool hdr;
    Scene(c::SwapChainPanel const &panel, bool enabled) : hdr(enabled) {
        auto module = GetModuleHandleW(nullptr);
        auto resource = FindResourceW(module, MAKEINTRESOURCEW(201), MAKEINTRESOURCEW(10));
        if (!resource || SizeofResource(module,resource)!=width*height*4) throw hresult_error(E_FAIL);
        auto src = static_cast<BYTE const *>(LockResource(LoadResource(module,resource)));
        if (!src) throw hresult_error(E_FAIL);
        samples.reserve(width*height);
        output.resize(width*rows);
        for (UINT i=0;i<width*height;++i,src+=4) {
            float scale = std::ldexp(1.f,int(src[3])-136);
            float y = (.2126f*src[0]+.7152f*src[1]+.0722f*src[2])*scale;
            // Fixed virtual exposure for the SDR input of the video curve.
            scale /= 1.f+y;
            samples.push_back({src[0]*scale,src[1]*scale,src[2]*scale,y/(1.f+y)});
        }
        check_hresult(D3D11CreateDevice(nullptr,D3D_DRIVER_TYPE_HARDWARE,nullptr,D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            nullptr,0,D3D11_SDK_VERSION,device.put(),nullptr,context.put()));
        auto dxgi=device.as<IDXGIDevice>();
        com_ptr<IDXGIAdapter> adapter;
        check_hresult(dxgi->GetAdapter(adapter.put()));
        com_ptr<IDXGIFactory2> factory;
        check_hresult(adapter->GetParent(IID_PPV_ARGS(factory.put())));
        DXGI_SWAP_CHAIN_DESC1 d{};
        d.Width=width; d.Height=rows; d.Format=DXGI_FORMAT_R16G16B16A16_FLOAT;
        d.SampleDesc.Count=1; d.BufferUsage=DXGI_USAGE_RENDER_TARGET_OUTPUT;
        d.BufferCount=2; d.SwapEffect=DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL;
        d.Scaling=DXGI_SCALING_STRETCH; d.AlphaMode=DXGI_ALPHA_MODE_PREMULTIPLIED;
        check_hresult(factory->CreateSwapChainForComposition(device.get(),&d,nullptr,chain.put()));
        native=panel.as<ISwapChainPanelNative>();
        check_hresult(native->SetSwapChain(chain.get()));
    }
    ~Scene() override { if (native) native->SetSwapChain(nullptr); }
    bool paint(std::array<int,6> const &steps) noexcept override {
        const float peak=(150+50*steps[0])/203.f;
        std::array<float,4097> gain{};
        for (int i=1;i<=4096;++i) {
            float y=i/4096.f;
            gain[i]=hdr_light(y,peak,steps)/y;
        }
        // Windows scRGB uses 80 nits per linear unit. Only the SDR fallback rolls off whites.
        auto encode=[&](float v){return hdr?v*(203.f/80.f):v/(1.f+v);};
        size_t i=0;
        for (auto const &s:samples) {
            float g=gain[unsigned(s.y*4096+.5f)];
            float light=s.y*g;
            float chroma=hdr_chroma(s.r,s.g,s.b,s.y,light,peak,.1f*steps[3]*g);
            auto channel=[&](float v){return encode(std::clamp(light+(v-s.y)*chroma,0.f,peak));};
            output[i++]=Pixel(channel(s.r),channel(s.g),channel(s.b),1.f);
        }
        // Last four steps are deliberately close to peak to show clipping.
        constexpr float levels[]={0,.002f,.005f,.01f,.025f,.05f,.1f,.25f,.5f,.75f,.85f,.9f,.95f,1.f};
        for (;i<output.size();++i) {
            auto step=unsigned(i%width)*14/width;
            float v=encode(levels[step]*peak);
            output[i]=Pixel(v,v,v,1.f);
        }
        com_ptr<ID3D11Texture2D> back;
        if (FAILED(chain->GetBuffer(0,IID_PPV_ARGS(back.put())))) return false;
        context->UpdateSubresource(back.get(),0,nullptr,output.data(),width*sizeof(Pixel),0);
        return SUCCEEDED(chain->Present(0,0));
    }
};
}
std::unique_ptr<Photo> make_photo(c::SwapChainPanel const &panel, bool hdr) noexcept {
    try { return std::make_unique<Scene>(panel,hdr); }
    catch (...) { return {}; }
}
}
