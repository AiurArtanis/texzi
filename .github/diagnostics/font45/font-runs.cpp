#include <windows.h>
#include <dwrite_3.h>
#include <wrl/client.h>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <string>
#include <vector>
using Microsoft::WRL::ComPtr;
static void ok(HRESULT hr) { if (FAILED(hr)) { fprintf(stderr,"HRESULT %08lx\n",(long)hr); std::exit(2); } }
static std::string utf8(const std::wstring& s) {
    int n=WideCharToMultiByte(CP_UTF8,0,s.data(),int(s.size()),nullptr,0,nullptr,nullptr);
    std::string out(n,' '); if(n) WideCharToMultiByte(CP_UTF8,0,s.data(),int(s.size()),out.data(),n,nullptr,nullptr); return out;
}
static std::string name(IDWriteLocalizedStrings* strings) {
    UINT32 i=0,len=0; BOOL exists=FALSE; ok(strings->FindLocaleName(L"en-us",&i,&exists));
    if(!exists) i=0; ok(strings->GetStringLength(i,&len));
    std::wstring s(len+1,L'\0'); ok(strings->GetString(i,s.data(),len+1)); s.resize(len); return utf8(s);
}
static bool has(IDWriteFontCollection* coll,const std::wstring& s) {
    BOOL exists=FALSE; UINT32 i=0; if(coll) ok(coll->FindFamilyName(s.c_str(),&i,&exists)); return exists;
}
struct Render : IDWriteTextRenderer {
    IDWriteBitmapRenderTarget *target; IDWriteRenderingParams* params; const wchar_t* sample; float scale;
    Render(IDWriteBitmapRenderTarget *t,IDWriteRenderingParams *p,const wchar_t* s,float factor):target(t),params(p),sample(s),scale(factor){}
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID id,void** o) override {
        if(id==__uuidof(IUnknown)||id==__uuidof(IDWriteTextRenderer)||id==__uuidof(IDWritePixelSnapping)){
            *o=static_cast<IDWriteTextRenderer*>(this); AddRef(); return S_OK;
        } *o=nullptr; return E_NOINTERFACE;
    }
    ULONG STDMETHODCALLTYPE AddRef() override{return 2;} ULONG STDMETHODCALLTYPE Release() override{return 1;}
    HRESULT STDMETHODCALLTYPE IsPixelSnappingDisabled(void*,BOOL* value) override{*value=FALSE;return S_OK;}
    HRESULT STDMETHODCALLTYPE GetCurrentTransform(void*,DWRITE_MATRIX* m) override{*m={1,0,0,1,0,0};return S_OK;}
    HRESULT STDMETHODCALLTYPE GetPixelsPerDip(void*,FLOAT* value) override{*value=scale;return S_OK;}
    HRESULT STDMETHODCALLTYPE DrawGlyphRun(void*,FLOAT x,FLOAT y,DWRITE_MEASURING_MODE mode,const DWRITE_GLYPH_RUN* r,
                               const DWRITE_GLYPH_RUN_DESCRIPTION* d,IUnknown*) override{
        ComPtr<IDWriteFontFace3> f; ok(r->fontFace->QueryInterface(IID_PPV_ARGS(&f)));
        ComPtr<IDWriteLocalizedStrings> families,faces,postscript; ok(f->GetFamilyNames(&families)); ok(f->GetFaceNames(&faces));
        BOOL has_postscript = FALSE;
        ok(f->GetInformationalStrings(DWRITE_INFORMATIONAL_STRING_POSTSCRIPT_NAME,
                                      &postscript, &has_postscript));
        RECT box={}; ok(target->DrawGlyphRun(x,y,mode,r,params,RGB(20,20,20),&box));
        std::cout<<"run\t"<<d->textPosition<<"\t"<<d->stringLength<<"\t"<<name(families.Get())<<"\t"<<name(faces.Get())
          <<"\t"<<f->GetWeight()<<"\t"<<f->GetSimulations()<<"\t"<<x<<","<<y<<"\t"<<box.left<<","<<box.top<<","<<box.right<<","<<box.bottom<<"\t";
        for(UINT32 j=0;j<d->stringLength;j++) {auto idx=d->clusterMap[j];std::cout<<std::hex<<(unsigned)sample[d->textPosition+j]<<":"<<r->glyphIndices[idx]<<std::dec<<":"<<r->glyphAdvances[idx]<<",";}
        std::cout<<"\t"<<(has_postscript ? name(postscript.Get()) : "")<<"\n"; return S_OK;
    }
    HRESULT STDMETHODCALLTYPE DrawUnderline(void*,FLOAT,FLOAT,const DWRITE_UNDERLINE*,IUnknown*) override{return S_OK;}
    HRESULT STDMETHODCALLTYPE DrawStrikethrough(void*,FLOAT,FLOAT,const DWRITE_STRIKETHROUGH*,IUnknown*) override{return S_OK;}
    HRESULT STDMETHODCALLTYPE DrawInlineObject(void*,FLOAT,FLOAT,IDWriteInlineObject*,BOOL,BOOL,IUnknown*) override{return E_NOTIMPL;}
};
static void bitmap(IDWriteBitmapRenderTarget* target,const std::filesystem::path& out) {
    HDC dc=target->GetMemoryDC(); auto bmp=(HBITMAP)GetCurrentObject(dc,OBJ_BITMAP); DIBSECTION dib={};
    if(!GetObjectW(bmp,sizeof(dib),&dib)||!dib.dsBm.bmBits||dib.dsBm.bmBitsPixel!=32) std::exit(3);
    BITMAPFILEHEADER fh={}; BITMAPINFOHEADER h=dib.dsBmih; if(h.biHeight==0) std::exit(4);
    h.biCompression=BI_RGB; h.biSizeImage=dib.dsBm.bmWidthBytes*abs(h.biHeight); h.biSize=sizeof(h);
    fh.bfType=0x4d42; fh.bfOffBits=sizeof(fh)+sizeof(h); fh.bfSize=fh.bfOffBits+h.biSizeImage;
    std::ofstream f(out,std::ios::binary);f.write((const char*)&fh,sizeof(fh));f.write((const char*)&h,sizeof(h));f.write((const char*)dib.dsBm.bmBits,h.biSizeImage);
}
int wmain(int argc,wchar_t** argv) {
    if (argc != 2) return 1;
    ok(CoInitializeEx(nullptr, COINIT_MULTITHREADED));
    ComPtr<IDWriteFactory2> f;
    ok(DWriteCreateFactory(DWRITE_FACTORY_TYPE_ISOLATED, __uuidof(IDWriteFactory2),
                           reinterpret_cast<IUnknown**>(f.GetAddressOf())));
    ComPtr<IDWriteFontCollection> sys;
    ok(f->GetSystemFontCollection(&sys, TRUE));
    NONCLIENTMETRICSW ui={sizeof(ui)};if(!SystemParametersInfoW(SPI_GETNONCLIENTMETRICS,sizeof(ui),&ui,0)) return 5;
    std::wstring systemui=ui.lfMessageFont.lfFaceName;
    for(const auto& n:std::vector<std::wstring>{L"Fira Code Retina",L"Fira Code",L"微软雅黑",L"Microsoft YaHei",L"宋体",L"SimSun",L"Consolas",systemui})
        std::cout << "font\t" << utf8(n) << "\t" << has(sys.Get(), n) << "\n";
    if (!has(sys.Get(), L"Fira Code Retina") || !has(sys.Get(), L"Fira Code") ||
        !has(sys.Get(), L"Microsoft YaHei") ||
        !has(sys.Get(), L"\u5fae\u8f6f\u96c5\u9ed1")) {
        std::cout << "result\tenvironment-missing-font\n";
        return 10;
    }

    const wchar_t* sample = L"\u5236\u5ea6 A\u5236\u5ea6B 012";
    ComPtr<IDWriteGdiInterop> gdi;
    ok(f->GetGdiInterop(&gdi));
    ComPtr<IDWriteRenderingParams> params;ok(f->CreateRenderingParams(&params));
    std::vector<std::pair<std::string,std::vector<std::wstring>>> cases={
        {"retina",{L"Fira Code Retina",L"微软雅黑",L"Consolas",systemui}},
        {"regular",{L"Fira Code",L"微软雅黑",L"Consolas",systemui}},
        {"yahei",{L"微软雅黑",L"Consolas",systemui}},
    };
    for(const auto& c:cases) for(int w:{400,700}) for(int dpi:{96,120,144}) {
        std::vector<std::wstring> active;
        for (const auto& n : c.second) {
            if (has(sys.Get(), n)) active.push_back(n);
        }
        const auto& p = active.at(0);
        std::cout<<"case\t"<<c.first<<"\t"<<w<<"\t"<<dpi<<"\t"<<utf8(p)<<"\n";
        ComPtr<IDWriteTextFormat> format;ok(f->CreateTextFormat(p.c_str(),sys.Get(),(DWRITE_FONT_WEIGHT)w,DWRITE_FONT_STYLE_NORMAL,DWRITE_FONT_STRETCH_NORMAL,16,L"",&format));
        if(active.size()>1) {
            ComPtr<IDWriteFontFallbackBuilder> b;ok(f->CreateFontFallbackBuilder(&b)); DWRITE_UNICODE_RANGE all={0,0x10ffff};
            for(size_t i=1;i<active.size();i++){const wchar_t* n=active[i].c_str();ok(b->AddMapping(&all,1,&n,1,sys.Get(),nullptr,nullptr,1));}
            ComPtr<IDWriteFontFallback> systemFallback,fb;ok(f->GetSystemFontFallback(&systemFallback));ok(b->AddMappings(systemFallback.Get()));ok(b->CreateFontFallback(&fb));
            ComPtr<IDWriteTextFormat1> form1;ok(format.As(&form1));ok(form1->SetFontFallback(fb.Get()));
        }
        ComPtr<IDWriteTextLayout> layout;ok(f->CreateTextLayout(sample,(UINT32)wcslen(sample),format.Get(),1000,100,&layout));
        auto range=DWRITE_TEXT_RANGE{0,(UINT32)wcslen(sample)};ok(layout->SetFontFamilyName(p.c_str(),range));
        ComPtr<IDWriteBitmapRenderTarget> target;ok(gdi->CreateBitmapRenderTarget(nullptr,620,90,&target));
        ok(target->SetPixelsPerDip(dpi/96.f)); RECT full={0,0,620,90}; FillRect(target->GetMemoryDC(),&full,(HBRUSH)GetStockObject(WHITE_BRUSH));
        Render rend(target.Get(),params.Get(),sample,dpi/96.f);ok(layout->Draw(nullptr,&rend,8,8));
        bitmap(target.Get(),std::filesystem::path(argv[1])/(c.first+"-"+std::to_string(w)+"-"+std::to_string(dpi)+".bmp"));
    }
}
