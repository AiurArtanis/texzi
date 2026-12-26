// Disposable Windows hosted fixture only. One gated zero-delta trial in the receiver only.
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
DWORD tid=0,receiverTid=0;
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
        GetWindowThreadProcessId(dst,&self)!=receiverTid || self!=pair.receiver ||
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


// Only this executable's isolated main window and its pinned blank editor.
// The worker shares immutable state for one invocation, never activates a window.
POINT pointerAtArm{};
RECT caretAtArm{};
DWORD posted=0;
LARGE_INTEGER started{}, freq{};
bool exact(DWORD targetThread, bool snapshot) {
    GUITHREADINFO g{sizeof g};
    POINT ptr{};
    if(!valid() || !GetGUIThreadInfo(targetThread,&g) || g.hwndActive!=src ||
       g.hwndFocus!=edit || g.hwndCaret!=edit || g.hwndCapture || g.hwndMenuOwner ||
       g.hwndMoveSize || (g.flags&0x1e) || g.rcCaret.bottom<=g.rcCaret.top ||
       !GetCursorPos(&ptr))return false;
    if(snapshot){ pointerAtArm=ptr;caretAtArm=g.rcCaret; }
    return ptr.x==pointerAtArm.x && ptr.y==pointerAtArm.y &&
        EqualRect(&caretAtArm,&g.rcCaret) && GetForegroundWindow()==src;
}
bool released() {
    for(int k : {VK_LBUTTON,VK_RBUTTON,VK_MBUTTON,VK_XBUTTON1,VK_XBUTTON2,
                 VK_CONTROL,VK_MENU,VK_SHIFT,VK_LWIN,VK_RWIN,VK_F9})
        if(GetAsyncKeyState(k)&0x8000)return false;
    return true;
}
bool emptyPoint() {
    for(UINT msg : {UINT(WM_GETTEXTLENGTH),UINT(EM_GETSEL)}){
        DWORD_PTR value=1;
        if(!SendMessageTimeoutW(edit,msg,0,0,SMTO_ABORTIFHUNG|SMTO_BLOCK,4,&value) || value)return false;
    }
    return true;
}
bool timely() {
    LARGE_INTEGER q{};
    return QueryPerformanceCounter(&q) && q.QuadPart>=started.QuadPart &&
        (q.QuadPart-started.QuadPart)*1000<freq.QuadPart*20 &&
        (GetTickCount()-posted)<120 && GetTickCount64()-pair.at<=8000;
}
DWORD WINAPI panel(void*) {
    // The receiver thread alone may check valid() and activate. On this worker
    // independently revalidate all handles and the real input thread.
    if(!timely() || !released() || !exact(tid,false) || !timely())return 2;
    INPUT event{};
    event.type=INPUT_MOUSE;
    return SendInput(1,&event,sizeof event)==1?1:0;
}


HANDLE renderDue=nullptr;
bool pending=false, painted=false;
LARGE_INTEGER received{};
LASTINPUTINFO entryInput{sizeof entryInput};
int elapsedTenths() {
    LARGE_INTEGER q{};
    if(!QueryPerformanceCounter(&q)||q.QuadPart<received.QuadPart || freq.QuadPart<=0)return -1;
    return int((q.QuadPart-received.QuadPart)*10000/freq.QuadPart);
}
bool continuing() {
    return GetTickCount()-posted<120 && GetTickCount64()-pair.at<=8000 &&
        exact(tid,false) && released() && emptyPoint() && exact(tid,false);
}
void retire(){
    if(armed){UnregisterHotKey(dst,Key);armed=false;}
}

LRESULT CALLBACK route(HWND h,UINT event,WPARAM key,LPARAM chord) {
    if(event==WM_TIMER && h==dst && key==1){
        if(consumed){KillTimer(h,1);return 0;}
        if(armed){
            if(GetTickCount64()-pair.at>8000 || !exact(tid,false)){
                retire();consumed=true;SetWindowTextW(h,L"NF expired");
            }
            return 0;
        }
        HANDLE file=CreateFileW(side.c_str(),GENERIC_READ,FILE_SHARE_READ,nullptr,OPEN_EXISTING,
                                 FILE_FLAG_OPEN_REPARSE_POINT,nullptr);
        if(file==INVALID_HANDLE_VALUE)return 0;
        bool ok=bind_pair(file);
        CloseHandle(file);
        armed=ok && exact(tid,true) && emptyPoint() && RegisterHotKey(h,Key,Mods|MOD_NOREPEAT,VK_F9);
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
        posted=DWORD(GetMessageTime());
        retire();
        // Leave this message stack. Only one timer, no synthetic activation messages.
        if(!QueryPerformanceFrequency(&freq)||freq.QuadPart<=0 || !QueryPerformanceCounter(&received) ||
           !GetLastInputInfo(&entryInput) || !continuing()){
            SetWindowTextW(h,L"NF precheck");return 0;
        }
        const int elapsed=elapsedTenths();
        LARGE_INTEGER delay{};
        delay.QuadPart=-1000LL*(520-elapsed);
        if(elapsed<0||elapsed>=510 || !SetWaitableTimer(renderDue,&delay,0,nullptr,nullptr,FALSE) ||
           !InvalidateRect(h,nullptr,TRUE)){
            SetWindowTextW(h,L"NF unavailable");return 0;
        }
        pending=true;
        return 0;
    }
    if(event==WM_PAINT && h==dst && pending){
        auto result=DefWindowProcW(h,event,key,chord);
        painted=true;
        return result;
    }
    if(event==WM_DESTROY){retire();PostQuitMessage(0);return 0;}
    return DefWindowProcW(h,event,key,chord);
}

LRESULT afterPaint(HWND h) {
        auto stop=[&](const wchar_t* state)->LRESULT{SetWindowTextW(h,state);return 0;};
        LASTINPUTINFO before{sizeof before}, after{sizeof after};
        if(!exact(tid,false)||!released()||!emptyPoint()||!GetLastInputInfo(&before)||
           GetTickCount()-posted>=120 || !QueryPerformanceFrequency(&freq) || freq.QuadPart<=0 ||
           !QueryPerformanceCounter(&started))return stop(L"NF precheck");
        const int elapsed=elapsedTenths();
        if(!painted||elapsed<510||elapsed>=1200)return stop(L"NF interval");
        HANDLE worker=CreateThread(nullptr,0,panel,nullptr,0,nullptr);
        if(!worker)return stop(L"NF unavailable");
        DWORD rc=9;
        bool done=WaitForSingleObject(worker,20)==WAIT_OBJECT_0 && GetExitCodeThread(worker,&rc);
        CloseHandle(worker);
        if(!done || !timely())return stop(L"NF timeout");
        if(rc==2)return stop(L"NF recheck");
        if(rc!=1)return stop(L"NF unaccepted");
        if(!GetLastInputInfo(&after) || !emptyPoint() || !released() ||
           !exact(tid,false)||!timely())return stop(L"NF changed");
        const bool updated=before.dwTime!=after.dwTime;
        const BOOL result=SetForegroundWindow(h);
        bool fg=GetForegroundWindow()==h;
        bool focus=fg && GetFocus()==h && GetActiveWindow()==h;
        retire();
        wchar_t marker[40]{};
        swprintf_s(marker,40,L"NF result 00000 %04d",elapsed);
        marker[14]=(entryInput.dwTime!=before.dwTime)?L'1':L'0';
        marker[13]=updated?L'1':L'0';
        marker[10]=result?L'1':L'0';marker[11]=fg?L'1':L'0';marker[12]=focus?L'1':L'0';
        SetWindowTextW(h,marker);
        return 0;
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
    receiverTid=GetCurrentThreadId();
    dst=CreateWindowExW(0,type.lpszClassName,L"NF waiting",WS_OVERLAPPEDWINDOW,
        24,24,480,220,nullptr,nullptr,instance,nullptr);
    if(!dst || !SetTimer(dst,1,50,nullptr))return 4;
    ShowWindow(dst,SW_SHOWNOACTIVATE);
    UpdateWindow(dst);
    // Window-local paint + single deadline. This is not a DWM presentation timestamp.
    renderDue=CreateWaitableTimerExW(nullptr,nullptr,0x00000002,TIMER_MODIFY_STATE|SYNCHRONIZE);
    if(!renderDue)return 5;
    MSG msg{};
    for(;;) {
        if(!pending){
            if(GetMessageW(&msg,nullptr,0,0)<=0)break;
            DispatchMessageW(&msg);
            continue;
        }
        if(!continuing()){
            pending=false;
            SetWindowTextW(dst,L"NF changed");
            continue;
        }
        const DWORD result=MsgWaitForMultipleObjectsEx(1,&renderDue,2,QS_ALLINPUT,MWMO_INPUTAVAILABLE);
        if(result==WAIT_OBJECT_0) {
            pending=false;
            if(!painted||!continuing())SetWindowTextW(dst,L"NF changed");
            else afterPaint(dst);
        } else if(result==WAIT_OBJECT_0+1) {
            if(PeekMessageW(&msg,nullptr,0,0,PM_REMOVE)){
                if(msg.message==WM_QUIT)break;
                DispatchMessageW(&msg);
            }
        } else if(result!=WAIT_TIMEOUT){
            pending=false;
            SetWindowTextW(dst,L"NF unavailable");
        }
    }
    CloseHandle(renderDue);
    // Process teardown also closes the lifetime-pinned peer.
    return 0;
}
