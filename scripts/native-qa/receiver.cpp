// Disposable Windows hosted fixture only. No input simulation or focus helpers.
#define UNICODE
#define _UNICODE
#define WIN32_LEAN_AND_MEAN
#define _WIN32_WINNT 0x0A00
#include <windows.h>
#include <commctrl.h>
#include <stdint.h>
#include <cwchar>
#include <cstring>
#include <initializer_list>
#include <string>

namespace {
constexpr WPARAM Packed = VK_F9 | ((HOTKEYF_CONTROL | HOTKEYF_ALT) << 8);
constexpr DWORD Rights=PROCESS_QUERY_LIMITED_INFORMATION|SYNCHRONIZE;
struct Pair { uint64_t receiver, selfTime, dst, source, sourceTime, src, edit, at; };
static_assert(sizeof(Pair)==64 && sizeof(void*)==8, "x64 pair");
Pair pair{};
HANDLE peer=nullptr;
HWND dst=nullptr, src=nullptr, edit=nullptr;
DWORD tid=0;
bool armed=false, consumed=false;
std::wstring side;

uint64_t born(HANDLE h) {
    FILETIME a{},b{},c{},d{};
    return GetProcessTimes(h,&a,&b,&c,&d)? (uint64_t(a.dwHighDateTime)<<32)|a.dwLowDateTime : 0;
}
bool medium(HANDLE h, LUID& logon) {
    HANDLE tok{};
    if(!OpenProcessToken(h,TOKEN_QUERY,&tok))return false;
    DWORD n=0;
    alignas(void*) BYTE buf[128]{};
    TOKEN_STATISTICS stat{};
    bool ok=GetTokenInformation(tok,TokenIntegrityLevel,buf,sizeof buf,&n)
        && GetTokenInformation(tok,TokenStatistics,&stat,sizeof stat,&n);
    CloseHandle(tok);
    if(!ok)return false;
    logon=stat.AuthenticationId;
    PSID label=reinterpret_cast<TOKEN_MANDATORY_LABEL*>(buf)->Label.Sid;
    SID_IDENTIFIER_AUTHORITY authority=SECURITY_MANDATORY_LABEL_AUTHORITY;
    return IsValidSid(label) && *GetSidSubAuthorityCount(label)==1 &&
        !memcmp(GetSidIdentifierAuthority(label),&authority,sizeof authority) &&
        *GetSidSubAuthority(label,0)==SECURITY_MANDATORY_MEDIUM_RID;
}

bool valid() {
    DWORD other=0,self=0,child=0;
    if(!peer || WaitForSingleObject(peer,0)!=WAIT_TIMEOUT ||
        GetProcessId(peer)!=pair.source || born(peer)!=pair.sourceTime ||
        GetWindowThreadProcessId(src,&other)!=tid || other!=pair.source ||
        GetWindowThreadProcessId(edit,&child)!=tid || child!=other ||
        GetWindowThreadProcessId(dst,&self)!=GetCurrentThreadId() || self!=pair.receiver ||
        GetDlgItem(src,15)!=edit || GetParent(edit)!=src ||
        !IsWindowVisible(edit) || !IsWindowEnabled(edit) ||
        (GetWindowLongW(edit,GWL_STYLE)&(ES_PASSWORD|ES_READONLY)))return false;
    for(HWND w:{dst,src}){
        if(!IsWindowVisible(w)||!IsWindowEnabled(w)||IsIconic(w)||GetAncestor(w,GA_ROOT)!=w||
            GetWindow(w,GW_OWNER)||(GetWindowLongW(w,GWL_EXSTYLE)&WS_EX_TOPMOST))return false;
    }
    GUITHREADINFO g{sizeof g};
    return GetForegroundWindow()==src && GetGUIThreadInfo(tid,&g) &&
        g.hwndActive==src && g.hwndFocus==edit && !g.hwndCapture && !g.hwndMenuOwner && !(g.flags&0x1e) &&
        GetForegroundWindow()==src;
}

bool bind_pair(HANDLE file) {
    DWORD n=0,self=0,other=0;
    if(GetFileSize(file,nullptr)!=sizeof pair ||
       !ReadFile(file,&pair,sizeof pair,&n,nullptr)||n!=sizeof pair ||
       !pair.at || GetTickCount64()-pair.at>3000 ||
       pair.receiver!=GetCurrentProcessId() || !pair.selfTime || born(GetCurrentProcess())!=pair.selfTime ||
       pair.dst!=uintptr_t(dst) || !pair.source || pair.source>MAXDWORD || pair.source==pair.receiver ||
       !pair.sourceTime || !ProcessIdToSessionId(DWORD(pair.receiver),&self) || !self ||
       !ProcessIdToSessionId(DWORD(pair.source),&other) || self!=other)return false;
    peer=OpenProcess(Rights,FALSE,DWORD(pair.source));
    src=reinterpret_cast<HWND>(pair.src);
    edit=reinterpret_cast<HWND>(pair.edit);
    DWORD owner=0;
    tid=GetWindowThreadProcessId(src,&owner);
    LUID a{},b{};
    if(!tid||owner!=pair.source||!valid()||!medium(GetCurrentProcess(),a)||!medium(peer,b)||
        a.HighPart!=b.HighPart||a.LowPart!=b.LowPart)return false;
    wchar_t system[MAX_PATH]{}, image[MAX_PATH]{}, first[64]{}, second[64]{};
    DWORD cap=MAX_PATH;
    UINT count=GetSystemDirectoryW(system,MAX_PATH);
    if(!count || count>=MAX_PATH || !QueryFullProcessImageNameW(peer,0,image,&cap) ||
        _wcsicmp((std::wstring(system)+L"\\notepad.exe").c_str(),image)!=0 ||
        !GetClassNameW(src,first,64)||wcscmp(first,L"Notepad")!=0 ||
        !GetClassNameW(edit,second,64)||wcscmp(second,L"Edit")!=0)return false;
    return valid();
}

unsigned ordinal=0, sc=0, activation=0, focus=0;
wchar_t kind=L'-', selfTarget=L'-', fromSource=L'-', inEdit=L'-', samePoint=L'-';
RECT initial{};
bool havePoint=false;

BOOL CALLBACK ownVisible(HWND window,LPARAM) {
    return window==dst || !IsWindowVisible(window);
}

bool solo() {
    // This single-threaded fixture creates only one ordinary top-level window.
    return IsWindowVisible(dst) && IsWindowEnabled(dst) && !IsIconic(dst) &&
        !(GetWindowLongW(dst,GWL_STYLE)&WS_POPUP) &&
        !(GetWindowLongW(dst,GWL_EXSTYLE)&WS_EX_TOPMOST) &&
        !GetWindow(dst,GW_OWNER) && GetLastActivePopup(dst)==dst &&
        EnumThreadWindows(GetCurrentThreadId(),ownVisible,0);
}

bool exact() {
    return SendMessageW(dst,WM_GETHOTKEY,0,0)==static_cast<LRESULT>(Packed);
}

bool releaseKey() {
    armed=false;
    consumed=true;
    SendMessageW(dst,WM_SETHOTKEY,0,0);
    return SendMessageW(dst,WM_GETHOTKEY,0,0)==0;
}

void finish(const wchar_t* label) {
    if(releaseKey())SetWindowTextW(dst,label);
    else DestroyWindow(dst);
}

void associate() {
    if(!solo() || !valid() || SendMessageW(dst,WM_GETHOTKEY,0,0)!=0){
        finish(L"NF unbound");
        return;
    }
    GUITHREADINFO g{sizeof g};
    havePoint=GetGUIThreadInfo(tid,&g) && g.hwndFocus==edit && g.hwndCaret==edit &&
              g.rcCaret.bottom>g.rcCaret.top;
    if(havePoint)initial=g.rcCaret;
    const LRESULT rc=SendMessageW(dst,WM_SETHOTKEY,Packed,0);
    if(rc!=1){finish(rc==2?L"NF conflict":L"NF rejected");return;}
    if(!exact() || !solo() || !valid()){finish(L"NF mismatch");return;}
    armed=true;
    SetWindowTextW(dst,L"NF ready");
}

// Only this receiver's own WndProc can contribute. Never inspect the
// window from lParam. A missing command here says nothing about the source.
void observe(UINT event,WPARAM key,LPARAM param) {
    if(event==WM_SYSCOMMAND && (key&0xFFF0)==SC_HOTKEY && !sc){
        sc=++ordinal;
        selfTarget=reinterpret_cast<HWND>(param)==dst?L'1':L'0';
        fromSource=GetForegroundWindow()==src?L'1':L'0';
        GUITHREADINFO g{sizeof g};
        DWORD owner=0;
        if(WaitForSingleObject(peer,0)==WAIT_TIMEOUT &&
           GetWindowThreadProcessId(edit,&owner)==tid && owner==pair.source &&
           GetParent(edit)==src && GetGUIThreadInfo(tid,&g)){
            inEdit=g.hwndFocus==edit?L'1':L'0';
            if(havePoint && g.hwndCaret==edit && g.rcCaret.bottom>g.rcCaret.top)
                samePoint=EqualRect(&initial,&g.rcCaret)?L'1':L'0';
        }
    }
    if(event==WM_ACTIVATE && LOWORD(key)!=WA_INACTIVE && !activation){
        activation=++ordinal;
        kind=LOWORD(key)==WA_ACTIVE?L'1':(LOWORD(key)==WA_CLICKACTIVE?L'2':L'?');
    }
    if(event==WM_SETFOCUS && !focus)focus=++ordinal;
}

LRESULT CALLBACK route(HWND h,UINT event,WPARAM key,LPARAM chord) {
    if(h==dst && armed)observe(event,key,chord);
    if(event==WM_TIMER && h==dst && key==1){
        if(consumed){KillTimer(h,1);return 0;}
        if(armed){
            if(!exact() || !solo() || WaitForSingleObject(peer,0)!=WAIT_TIMEOUT){
                finish(L"NF invalid");
            }else if((sc && activation && focus) || GetTickCount64()-pair.at>=5500){
                // Freeze receiver events before removing the association.
                wchar_t marker[]=L"NF final 000-----";
                marker[9]=wchar_t(L'0'+sc);
                marker[10]=wchar_t(L'0'+activation);
                marker[11]=wchar_t(L'0'+focus);
                marker[12]=kind;
                marker[13]=selfTarget;
                marker[14]=fromSource;
                marker[15]=inEdit;
                marker[16]=samePoint;
                finish(marker);
            }
            return 0;
        }
        HANDLE file=CreateFileW(side.c_str(),GENERIC_READ,FILE_SHARE_READ,nullptr,OPEN_EXISTING,
                                FILE_FLAG_OPEN_REPARSE_POINT,nullptr);
        if(file==INVALID_HANDLE_VALUE)return 0;
        const bool ok=bind_pair(file);
        CloseHandle(file);
        if(ok)associate();
        else {consumed=true;SetWindowTextW(h,L"NF unbound");}
        return 0;
    }
    if(event==WM_DESTROY){
        if(armed)releaseKey();
        PostQuitMessage(0);
        return 0;
    }
    return DefWindowProcW(h,event,key,chord);
}
}

int WINAPI wWinMain(HINSTANCE instance,HINSTANCE,PWSTR args,int) {
    wchar_t path[MAX_PATH]{}, flag[8]{};
    DWORD n=GetModuleFileNameW(nullptr,path,MAX_PATH);
    LUID l{};
    if(!n || n>=MAX_PATH || *args || !medium(GetCurrentProcess(),l) ||
       GetEnvironmentVariableW(L"TX_HOSTED_NF",flag,8)!=1 || flag[0]!=L'1')return 2;
    side=std::wstring(path)+L".pair";
    WNDCLASSW type{};
    type.lpfnWndProc=route;type.hInstance=instance;type.lpszClassName=L"TXHostedNativeBaseline";
    type.hbrBackground=GetSysColorBrush(COLOR_WINDOW);
    type.hCursor=LoadCursorW(nullptr,IDC_ARROW);
    if(!RegisterClassW(&type))return 3;
    dst=CreateWindowExW(0,type.lpszClassName,L"NF waiting",WS_OVERLAPPEDWINDOW,
        24,24,480,220,nullptr,nullptr,instance,nullptr);
    if(!dst || !SetTimer(dst,1,50,nullptr))return 4;
    ShowWindow(dst,SW_SHOWNOACTIVATE);
    UpdateWindow(dst);
    MSG msg{};
    while(GetMessageW(&msg,nullptr,0,0)>0)DispatchMessageW(&msg);
    if(peer)CloseHandle(peer);
    return 0;
}
