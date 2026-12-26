// Disposable Windows hosted fixture only. No input simulation or focus helpers.
#define UNICODE
#define _UNICODE
#define WIN32_LEAN_AND_MEAN
#define _WIN32_WINNT 0x0A00
#include <windows.h>
#include <stdint.h>
#include <cwchar>
#include <cstring>
#include <initializer_list>
#include <string>

namespace {
constexpr int Key=721;
constexpr UINT Mods=MOD_CONTROL|MOD_ALT;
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

void retire(){
    if(armed){UnregisterHotKey(dst,Key);armed=false;}
}

LRESULT CALLBACK route(HWND h,UINT event,WPARAM key,LPARAM chord) {
    if(event==WM_TIMER && h==dst && key==1){
        if(consumed){KillTimer(h,1);return 0;}
        if(armed){
            if(GetTickCount64()-pair.at>8000 || !valid()){
                retire();consumed=true;SetWindowTextW(h,L"NF expired");
            }
            return 0;
        }
        HANDLE file=CreateFileW(side.c_str(),GENERIC_READ,FILE_SHARE_READ,nullptr,OPEN_EXISTING,
                                 FILE_FLAG_OPEN_REPARSE_POINT,nullptr);
        if(file==INVALID_HANDLE_VALUE)return 0;
        bool ok=bind_pair(file);
        CloseHandle(file);
        armed=ok && RegisterHotKey(h,Key,Mods|MOD_NOREPEAT,VK_F9);
        consumed=!armed;
        SetWindowTextW(h,armed?L"NF ready":(ok?L"NF busy":L"NF unbound"));
        return 0;
    }
    if(event==WM_HOTKEY && h==dst){
        if(!armed || consumed)return 0;
        consumed=true;
        DWORD age=GetTickCount()-DWORD(GetMessageTime());
        if(key!=Key || (LOWORD(chord)&~MOD_NOREPEAT)!=Mods || HIWORD(chord)!=VK_F9 ||
           age>=120 || GetTickCount64()-pair.at>8000 || !valid()){
            retire();SetWindowTextW(h,L"NF refused");return 0;
        }
        // One fixed sequence on the already visible, owned receiver. These
        // return values have different meanings; none establishes focus.
        const BOOL brought=BringWindowToTop(h);
        const BOOL previouslyVisible=ShowWindow(h,SW_SHOW);
        const bool previousActive=SetActiveWindow(h)!=nullptr;
        const bool fg=GetForegroundWindow()==h;
        const bool active=GetActiveWindow()==h;
        const bool focus=GetFocus()==h;
        retire();
        wchar_t marker[]=L"NF result 000000";
        marker[10]=brought?L'1':L'0';
        marker[11]=previouslyVisible?L'1':L'0';
        marker[12]=previousActive?L'1':L'0';
        marker[13]=fg?L'1':L'0';
        marker[14]=active?L'1':L'0';
        marker[15]=focus?L'1':L'0';
        SetWindowTextW(h,marker);
        return 0;
    }
    if(event==WM_DESTROY){retire();PostQuitMessage(0);return 0;}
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
