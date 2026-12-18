#define NOMINMAX
#include <windows.h>
#include <d3d11.h>
#include <mfapi.h>
#include <mfidl.h>
#include <mfreadwrite.h>
#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Graphics.Capture.h>
#include <winrt/Windows.Graphics.DirectX.Direct3D11.h>
#include <winrt/Windows.Data.Json.h>
#include <windows.graphics.capture.interop.h>
#include <windows.graphics.directx.direct3d11.interop.h>
#include <string>
#include <atomic>
#include <iostream>
#include <memory>
#include "fit.h"

using namespace winrt;
using namespace winrt::Windows::Graphics::Capture;
using namespace winrt::Windows::Graphics::DirectX;
using namespace winrt::Windows::Data::Json;

struct Listing {
    DWORD exclude;
    JsonArray windows;
};

BOOL CALLBACK enumerate(HWND window, LPARAM value) {
    auto& list = *reinterpret_cast<Listing*>(value);
    DWORD process = 0;
    GetWindowThreadProcessId(window, &process);
    RECT bounds{};
    wchar_t title[1024]{};
    if (!process || process == list.exclude || !IsWindowVisible(window) || IsIconic(window)
        || !GetWindowTextW(window,title,1024) || !GetWindowRect(window,&bounds)
        || bounds.right <= bounds.left || bounds.bottom <= bounds.top) return TRUE;
    try {
        JsonObject item;
        item.SetNamedValue(L"id", JsonValue::CreateNumberValue(HandleToULong(window)));
        item.SetNamedValue(L"process", JsonValue::CreateNumberValue(process));
        item.SetNamedValue(L"app", JsonValue::CreateStringValue(title));
        item.SetNamedValue(L"width", JsonValue::CreateNumberValue(bounds.right - bounds.left));
        item.SetNamedValue(L"height", JsonValue::CreateNumberValue(bounds.bottom - bounds.top));
        list.windows.Append(item.as<IJsonValue>());
        return TRUE;
    } catch (...) { return FALSE; }
}

struct Movie {
    com_ptr<IMFSinkWriter> writer;
    DWORD stream = 0;
    Size canvas;
    long long first = -1, last = -1;
    static constexpr long long interval = 10000000 / 30;

    Movie(const wchar_t* file, Size size) : canvas(outputSize(size)) {
        check_hresult(MFCreateSinkWriterFromURL(file, nullptr, nullptr, writer.put()));
        for (bool encoding : {true, false}) {
            com_ptr<IMFMediaType> type;
            check_hresult(MFCreateMediaType(type.put()));
            check_hresult(type->SetGUID(MF_MT_MAJOR_TYPE, MFMediaType_Video));
            check_hresult(type->SetGUID(MF_MT_SUBTYPE, encoding ? MFVideoFormat_H264 : MFVideoFormat_RGB32));
            check_hresult(type->SetUINT32(MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive));
            check_hresult(MFSetAttributeSize(type.get(), MF_MT_FRAME_SIZE, canvas.width, canvas.height));
            check_hresult(MFSetAttributeRatio(type.get(), MF_MT_FRAME_RATE, 30, 1));
            check_hresult(MFSetAttributeRatio(type.get(), MF_MT_PIXEL_ASPECT_RATIO, 1, 1));
            if (encoding) {
                check_hresult(type->SetUINT32(MF_MT_AVG_BITRATE, 8000000));
                check_hresult(writer->AddStream(type.get(), &stream));
            } else {
                check_hresult(writer->SetInputMediaType(stream, type.get(), nullptr));
            }
        }
        check_hresult(writer->BeginWriting());
    }

    void write(ID3D11DeviceContext* context, ID3D11Texture2D* texture, Size size, long long time) {
        if (first < 0) first = time;
        time -= first;
        if (last >= 0 && time - last < interval - 10000) return;
        DWORD bytes = canvas.width * canvas.height * 4;
        com_ptr<IMFMediaBuffer> buffer;
        check_hresult(MFCreateMemoryBuffer(bytes, buffer.put()));
        D3D11_MAPPED_SUBRESOURCE mapped{};
        BYTE* output = nullptr;
        check_hresult(buffer->Lock(&output, nullptr, nullptr));
        auto status = context->Map(texture, 0, D3D11_MAP_READ, 0, &mapped);
        if (SUCCEEDED(status)) {
            fit(static_cast<BYTE*>(mapped.pData), mapped.RowPitch, size, output, canvas);
            context->Unmap(texture, 0);
        }
        check_hresult(buffer->Unlock());
        check_hresult(status);
        check_hresult(buffer->SetCurrentLength(bytes));
        com_ptr<IMFSample> sample;
        check_hresult(MFCreateSample(sample.put()));
        check_hresult(sample->AddBuffer(buffer.get()));
        check_hresult(sample->SetSampleTime(time));
        check_hresult(sample->SetSampleDuration(interval));
        check_hresult(writer->WriteSample(stream, sample.get()));
        last = time;
    }
};

bool stopping() {
    DWORD count = 0;
    return !PeekNamedPipe(GetStdHandle(STD_INPUT_HANDLE),nullptr,0,nullptr,&count,nullptr) || count;
}

void record(HWND window, DWORD expected, const wchar_t* file) {
    DWORD owner = 0;
    GetWindowThreadProcessId(window,&owner);
    if (!owner || owner != expected || !GraphicsCaptureSession::IsSupported())
        throw hresult_error(E_ACCESSDENIED);
    auto factory = get_activation_factory<GraphicsCaptureItem,IGraphicsCaptureItemInterop>();
    GraphicsCaptureItem item{nullptr};
    check_hresult(factory->CreateForWindow(window, guid_of<GraphicsCaptureItem>(), put_abi(item)));
    auto closed = std::make_shared<std::atomic_bool>(false);
    auto listener = item.Closed(auto_revoke, [closed](auto&&, auto&&) { closed->store(true); });
    com_ptr<ID3D11Device> device;
    com_ptr<ID3D11DeviceContext> context;
    check_hresult(D3D11CreateDevice(nullptr,D3D_DRIVER_TYPE_HARDWARE,nullptr,D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        nullptr,0,D3D11_SDK_VERSION,device.put(),nullptr,context.put()));
    com_ptr<::IInspectable> inspectable;
    check_hresult(CreateDirect3D11DeviceFromDXGIDevice(device.as<IDXGIDevice>().get(),inspectable.put()));
    auto runtime = inspectable.as<Direct3D11::IDirect3DDevice>();
    auto bounds = item.Size();
    if (bounds.Width <= 0 || bounds.Height <= 0) throw hresult_error(E_INVALIDARG);
    constexpr auto format = DirectXPixelFormat::B8G8R8A8UIntNormalized;
    auto pool = Direct3D11CaptureFramePool::CreateFreeThreaded(runtime,format,2,bounds);
    auto session = pool.CreateCaptureSession(item);
    Movie movie(file,{bounds.Width,bounds.Height});
    com_ptr<ID3D11Texture2D> staging;
    session.StartCapture();
    while (!closed->load() && IsWindow(window) && !stopping()) {
        auto frame = pool.TryGetNextFrame();
        if (!frame) { Sleep(5); continue; }
        auto size = frame.ContentSize();
        if (size.Width <= 0 || size.Height <= 0) continue;
        if (size.Width != bounds.Width || size.Height != bounds.Height) {
            frame.Close();
            staging = nullptr;
            bounds = size;
            pool.Recreate(runtime,format,2,bounds);
            continue;
        }
        auto access = frame.Surface().as<::Windows::Graphics::DirectX::Direct3D11::IDirect3DDxgiInterfaceAccess>();
        com_ptr<ID3D11Texture2D> texture;
        check_hresult(access->GetInterface(__uuidof(ID3D11Texture2D),texture.put_void()));
        D3D11_TEXTURE2D_DESC descriptor{};
        texture->GetDesc(&descriptor);
        if (descriptor.Width < UINT(size.Width) || descriptor.Height < UINT(size.Height)) continue;
        if (!staging) {
            descriptor.Usage = D3D11_USAGE_STAGING;
            descriptor.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
            descriptor.BindFlags = descriptor.MiscFlags = 0;
            check_hresult(device->CreateTexture2D(&descriptor,nullptr,staging.put()));
        }
        context->CopyResource(staging.get(),texture.get());
        if (movie.last < 0) std::cout << R"({"event":"started"})" << std::endl;
        movie.write(context.get(),staging.get(),{size.Width,size.Height},frame.SystemRelativeTime().count());
    }
    session.Close();
    pool.Close();
    if (movie.last < 0) throw hresult_error(E_ABORT);
    check_hresult(movie.writer->Finalize());
    std::cout << R"({"event":"finished","seconds":)" << (movie.last + Movie::interval) / 1e7;
    if (closed->load() || !IsWindow(window)) std::cout << R"(,"reason":"The window closed.")";
    std::cout << "}" << std::endl;
}

int wmain(int argc, wchar_t** argv) {
    try {
        init_apartment();
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        if (argc == 4 && !wcscmp(argv[1],L"windows")) {
            Listing list{std::stoul(argv[3]),JsonArray()};
            if (!EnumWindows(enumerate,reinterpret_cast<LPARAM>(&list))) throw hresult_error(E_FAIL);
            std::cout << to_string(list.windows.Stringify()) << std::endl;
        } else if (argc == 5 && !wcscmp(argv[1],L"record")) {
            check_hresult(MFStartup(MF_VERSION));
            struct Shutdown { ~Shutdown() { MFShutdown(); } } shutdown;
            record(reinterpret_cast<HWND>(ULONG_PTR(std::stoul(argv[2]))),std::stoul(argv[3]),argv[4]);
        } else return 1;
        return 0;
    } catch (...) {
        std::cout << R"({"event":"failed","reason":"Check Windows Graphics Capture access and Media Foundation, then select an open window again."})" << std::endl;
        return 1;
    }
}
