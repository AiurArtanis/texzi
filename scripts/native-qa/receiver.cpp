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
std::wstring side, directory;
bool isSource=false, routed=false;
DWORD dstTid=0;
RECT initial{};
bool havePoint=false;
ULONGLONG completion=0;
struct Fact {
    LONGLONG qpc;
    BYTE front, active, focus, caret, point, related, kind, reserved;
};
static_assert(sizeof(Fact)==16,"event ABI");
Fact facts[10]{};
enum Slot { RootCommand, EditCommand, RootLost, EditLost, ReceiverCommand,
            App, Position, NonClient, Activation, Focus };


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

bool samePair() {
    DWORD a=0,b=0,c=0;
    if(!peer || WaitForSingleObject(peer,0)!=WAIT_TIMEOUT ||
       GetProcessId(peer)!=(isSource?pair.receiver:pair.source) ||
       born(peer)!=(isSource?pair.selfTime:pair.sourceTime) ||
       GetWindowThreadProcessId(src,&a)!=tid || a!=pair.source ||
       GetWindowThreadProcessId(edit,&b)!=tid || b!=a ||
       GetWindowThreadProcessId(dst,&c)!=dstTid || c!=pair.receiver ||
       GetDlgItem(src,15)!=edit || GetParent(edit)!=src ||
       !IsWindowVisible(edit) || !IsWindowEnabled(edit) ||
       (GetWindowLongW(edit,GWL_STYLE)&(ES_PASSWORD|ES_READONLY)))return false;
    for(HWND w:{dst,src}){
        if(!IsWindowVisible(w)||!IsWindowEnabled(w)||IsIconic(w)||GetAncestor(w,GA_ROOT)!=w||
            GetWindow(w,GW_OWNER)||(GetWindowLongW(w,GWL_EXSTYLE)&WS_EX_TOPMOST)||
            (GetWindowLongW(w,GWL_STYLE)&WS_POPUP)||GetLastActivePopup(w)!=w)return false;
    }
    return true;
}

BOOL CALLBACK onlyOwnVisible(HWND w,LPARAM) {
    return w==(isSource?src:dst) || !IsWindowVisible(w);
}

bool eligible() {
    GUITHREADINFO g{sizeof g};
    return samePair() && EnumThreadWindows(GetCurrentThreadId(),onlyOwnVisible,0) &&
        GetForegroundWindow()==src && GetGUIThreadInfo(tid,&g) &&
        g.hwndActive==src && g.hwndFocus==edit && !g.hwndCapture && !g.hwndMenuOwner &&
        !(g.flags&0x1e) && GetForegroundWindow()==src;
}

bool bindPair(HANDLE file) {
    DWORD n=0,first=0,second=0;
    if(GetFileSize(file,nullptr)!=sizeof pair || !ReadFile(file,&pair,sizeof pair,&n,nullptr) ||
       n!=sizeof pair || !pair.at || GetTickCount64()-pair.at>2000 ||
       !pair.receiver || !pair.source || pair.receiver==pair.source ||
       pair.receiver>MAXDWORD || pair.source>MAXDWORD || !pair.selfTime || !pair.sourceTime ||
       !ProcessIdToSessionId(DWORD(pair.receiver),&first) || !first ||
       !ProcessIdToSessionId(DWORD(pair.source),&second) || first!=second ||
       GetCurrentProcessId()!=(isSource?pair.source:pair.receiver) ||
       born(GetCurrentProcess())!=(isSource?pair.sourceTime:pair.selfTime))return false;
    if(isSource){
        if(pair.src!=uintptr_t(src) || pair.edit!=uintptr_t(edit))return false;
        dst=reinterpret_cast<HWND>(pair.dst);
    }else{
        if(pair.dst!=uintptr_t(dst))return false;
        src=reinterpret_cast<HWND>(pair.src);
        edit=reinterpret_cast<HWND>(pair.edit);
    }
    tid=GetWindowThreadProcessId(src,nullptr);
    dstTid=GetWindowThreadProcessId(dst,nullptr);
    if(!tid || !dstTid || (isSource?tid:dstTid)!=GetCurrentThreadId())return false;
    peer=OpenProcess(Rights,FALSE,DWORD(isSource?pair.receiver:pair.source));
    LUID a{},b{};
    if(!peer || !medium(GetCurrentProcess(),a) || !medium(peer,b) ||
        a.HighPart!=b.HighPart || a.LowPart!=b.LowPart || !eligible())return false;
    wchar_t image[MAX_PATH]{}, s[64]{},e[64]{},d[64]{};
    DWORD cap=MAX_PATH;
    if(!QueryFullProcessImageNameW(peer,0,image,&cap) ||
        _wcsicmp((directory+(isSource?L"receiver.exe":L"source.exe")).c_str(),image)!=0 ||
        !GetClassNameW(src,s,64) || wcscmp(s,L"TXHostedSource")!=0 ||
        !GetClassNameW(edit,e,64) || wcscmp(e,L"Edit")!=0 ||
        !GetClassNameW(dst,d,64) || wcscmp(d,L"TXHostedNativeBaseline")!=0)return false;
    GUITHREADINFO g{sizeof g};
    havePoint=GetGUIThreadInfo(tid,&g) && g.hwndFocus==edit && g.hwndCaret==edit &&
              g.rcCaret.bottom>g.rcCaret.top;
    if(havePoint)initial=g.rcCaret;
    return eligible();
}

BYTE same(bool x){return x?1:2;}

// Capture on entry in this process. No pointer from a window message is
// dereferenced, no title or ID is exported, no message is sent to the peer.
void note(Slot index,BYTE related=0,BYTE kind=0) {
    Fact& row=facts[index];
    if(row.qpc)return;
    LARGE_INTEGER clock{};
    QueryPerformanceCounter(&clock);
    row.qpc=clock.QuadPart;
    row.related=related;
    row.kind=kind;
    HWND front=GetForegroundWindow();
    row.front=front==src?1:(front==dst?2:(front?3:0));
    GUITHREADINFO g{sizeof g};
    DWORD owner=0;
    if(WaitForSingleObject(peer,0)==WAIT_TIMEOUT &&
       GetWindowThreadProcessId(edit,&owner)==tid && owner==pair.source &&
       GetParent(edit)==src && GetGUIThreadInfo(tid,&g)){
        row.active=same(g.hwndActive==src);
        row.focus=same(g.hwndFocus==edit);
        row.caret=same(g.hwndCaret==edit);
        if(havePoint && g.hwndCaret==edit && g.rcCaret.bottom>g.rcCaret.top)
            row.point=same(EqualRect(&initial,&g.rcCaret)!=FALSE);
    }
    if(index==EditLost || index==Focus)completion=GetTickCount64();
}

LRESULT CALLBACK childRoute(HWND h,UINT msg,WPARAM key,LPARAM info,UINT_PTR,DWORD_PTR) {
    if(isSource && armed && h==edit){
        if(msg==WM_SYSCOMMAND && (key&0xFFF0)==SC_HOTKEY)
            note(EditCommand,same(reinterpret_cast<HWND>(info)==dst));
        if(msg==WM_KILLFOCUS)note(EditLost);
    }
    return DefSubclassProc(h,msg,key,info);
}

void observe(UINT msg,WPARAM key,LPARAM info) {
    if(msg==WM_SYSCOMMAND && (key&0xFFF0)==SC_HOTKEY)
        note(isSource?RootCommand:ReceiverCommand,same(reinterpret_cast<HWND>(info)==dst));
    if(isSource){
        if(msg==WM_KILLFOCUS)note(RootLost);
        return;
    }
    if(msg==WM_ACTIVATEAPP && key)note(App,same(static_cast<DWORD>(info)==tid));
    if(msg==WM_WINDOWPOSCHANGING)note(Position);
    if(msg==WM_NCACTIVATE && key)note(NonClient);
    if(msg==WM_ACTIVATE && LOWORD(key)!=WA_INACTIVE)
        note(Activation,same(reinterpret_cast<HWND>(info)==src),LOWORD(key)==WA_ACTIVE?1:2);
    if(msg==WM_SETFOCUS)note(Focus);
}

bool exact() {
    return SendMessageW(dst,WM_GETHOTKEY,0,0)==static_cast<LRESULT>(Packed);
}

bool retire() {
    armed=false;
    consumed=true;
    if(isSource)return true;
    SendMessageW(dst,WM_SETHOTKEY,0,0);
    return SendMessageW(dst,WM_GETHOTKEY,0,0)==0;
}

// Local-only marker. Both files are create-once, with no raw wall time,
// HWND, process ID, text, coordinate, key value or window information.
bool publish() {
    const std::wstring tmp=side+L".partial", marker=side+L".events";
    HANDLE file=CreateFileW(tmp.c_str(),GENERIC_WRITE,0,nullptr,CREATE_NEW,
                             FILE_ATTRIBUTE_NORMAL,nullptr);
    if(file==INVALID_HANDLE_VALUE)return false;
    DWORD n=0;
    bool ok=WriteFile(file,facts,sizeof facts,&n,nullptr) && n==sizeof facts;
    CloseHandle(file);
    return ok && MoveFileW(tmp.c_str(),marker.c_str());
}

void stop(HWND h,const wchar_t* label,bool record=false) {
    if(!retire()){DestroyWindow(h);return;}
    if(record && !publish())label=L"NF no-marker";
    SetWindowTextW(h,label);
}

void tick(HWND h) {
    if(consumed){KillTimer(h,1);return;}
    // The blank source's only input receives its initial focus after the
    // launcher has settled, before the peer exists. Never refocus it.
    static const ULONGLONG firstTick=GetTickCount64();
    if(isSource && !routed && !pair.at && !armed && !peer && h==src && edit &&
       GetTickCount64()-firstTick>=3400 && GetForegroundWindow()==src && GetActiveWindow()==src &&
       (GetFocus()==src || !GetFocus() || GetFocus()==edit) && !GetCapture() &&
       IsWindowVisible(edit) && IsWindowEnabled(edit) && GetDlgItem(src,15)==edit){
        routed=true;
        if(GetFocus()!=edit)SetFocus(edit);
    }
    if(armed){
        if(!samePair() || !EnumThreadWindows(GetCurrentThreadId(),onlyOwnVisible,0) ||
           (!isSource && !exact())){stop(h,L"NF invalid");return;}
        const ULONGLONG now=GetTickCount64();
        if((completion && now-completion>=350) || now-pair.at>=5500)
            stop(h,L"NF final",true);
        return;
    }
    HANDLE file=CreateFileW(side.c_str(),GENERIC_READ,FILE_SHARE_READ,nullptr,OPEN_EXISTING,
                            FILE_FLAG_OPEN_REPARSE_POINT,nullptr);
    if(file==INVALID_HANDLE_VALUE)return;
    const bool ok=bindPair(file);
    CloseHandle(file);
    if(!ok){consumed=true;SetWindowTextW(h,L"NF unbound");return;}
    if(!isSource){
        if(SendMessageW(dst,WM_GETHOTKEY,0,0)!=0){stop(h,L"NF mismatch");return;}
        const LRESULT rc=SendMessageW(dst,WM_SETHOTKEY,Packed,0);
        if(rc!=1){stop(h,rc==2?L"NF conflict":L"NF rejected");return;}
        if(!exact() || !eligible()){stop(h,L"NF mismatch");return;}
    }
    SetWindowTextW(h,L"NF ready");
    armed=true;
}

LRESULT CALLBACK route(HWND h,UINT msg,WPARAM key,LPARAM info) {
    if(armed && h==(isSource?src:dst))observe(msg,key,info);
    if(msg==WM_TIMER && key==1 && h==(isSource?src:dst)){tick(h);return 0;}
    if(msg==WM_DESTROY){
        if(armed)retire();
        PostQuitMessage(0);
        return 0;
    }
    return DefWindowProcW(h,msg,key,info);
}
}

int WINAPI wWinMain(HINSTANCE instance,HINSTANCE,PWSTR args,int) {
    wchar_t path[MAX_PATH]{}, flag[8]{};
    DWORD n=GetModuleFileNameW(nullptr,path,MAX_PATH);
    LUID l{};
    if(!n || n>=MAX_PATH || *args || !medium(GetCurrentProcess(),l) ||
       GetEnvironmentVariableW(L"TX_HOSTED_NF",flag,8)!=1 || flag[0]!=L'1')return 2;
    const wchar_t* leaf=wcsrchr(path,L'\\');
    if(!leaf)return 3;
    directory.assign(path,static_cast<size_t>(leaf-path)+1);
    isSource=_wcsicmp(leaf+1,L"source.exe")==0;
    if(!isSource && _wcsicmp(leaf+1,L"receiver.exe")!=0)return 3;
    side=std::wstring(path)+L".pair";
    WNDCLASSW type{};
    type.lpfnWndProc=route;type.hInstance=instance;
    type.lpszClassName=isSource?L"TXHostedSource":L"TXHostedNativeBaseline";
    type.hbrBackground=GetSysColorBrush(COLOR_WINDOW);
    type.hCursor=LoadCursorW(nullptr,IDC_ARROW);
    if(!RegisterClassW(&type))return 3;
    HWND root=CreateWindowExW(0,type.lpszClassName,L"NF waiting",WS_OVERLAPPEDWINDOW,
        isSource?280:24,isSource?140:24,480,220,nullptr,nullptr,instance,nullptr);
    if(!root)return 4;
    if(isSource){
        src=root;
        edit=CreateWindowExW(WS_EX_CLIENTEDGE,L"Edit",L"",
            WS_VISIBLE|WS_CHILD|WS_TABSTOP|ES_MULTILINE|ES_AUTOVSCROLL,8,8,420,120,
            root,reinterpret_cast<HMENU>(INT_PTR(15)),instance,nullptr);
        if(!edit || !SetWindowSubclass(edit,childRoute,1,0))return 5;
    }else dst=root;
    if(!SetTimer(root,1,50,nullptr))return 4;
    ShowWindow(root,SW_SHOWNOACTIVATE);
    UpdateWindow(root);
    MSG msg{};
    while(GetMessageW(&msg,nullptr,0,0)>0)DispatchMessageW(&msg);
    if(peer)CloseHandle(peer);
    return 0;
}
