//! The installed app hands a verified MSIX to a process outside its package.
//! Neither process forces any package process to close.

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, process::CommandExt},
    path::{Component, Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::Duration,
};
use windows::{
    Foundation::Uri,
    Management::Deployment::{DeploymentOptions, PackageManager},
    Win32::{
        Foundation::{
            APPMODEL_ERROR_NO_PACKAGE, CloseHandle, E_INVALIDARG, ERROR_INSUFFICIENT_BUFFER,
            ERROR_SUCCESS, FILETIME, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT, WIN32_ERROR,
        },
        Storage::{
            FileSystem::FILE_SHARE_READ,
            Packaging::Appx::{
                APPX_PACKAGE_ARCHITECTURE_X64, AppxFactory, GetApplicationUserModelId,
                GetCurrentPackageFullName, GetPackageFamilyName, GetPackageFullName, IAppxFactory,
            },
        },
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER, CoCreateInstance, CoTaskMemFree,
                IStream, STGM_READ, STGM_SHARE_DENY_WRITE,
            },
            Threading::{
                CREATE_NO_WINDOW, GetCurrentProcess, GetExitCodeProcess, GetProcessTimes,
                OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
                WaitForSingleObject,
            },
            WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
        },
        UI::Shell::{
            AO_NONE, ApplicationActivationManager, IApplicationActivationManager,
            SHCreateStreamOnFileEx,
        },
    },
    core::{HSTRING, IUnknown, PCWSTR, PWSTR},
};

pub(crate) const HELPER_FLAG: &str = "--internal-apply-msix";
pub(crate) const RECEIPT: &str = "msix-update-result.json";
pub(crate) const RELAUNCH_ERROR: &str = "msix-relaunch-error.txt";
const MAX_MESSAGE: usize = 16 * 1024;
const READY_TIMEOUT: Duration = Duration::from_secs(30);
const EXIT_TIMEOUT_MS: u32 = 120_000;
const CONFIRM: u8 = b'Y';

#[derive(Debug, Deserialize, PartialEq, Eq, Serialize)]
struct Owner {
    pid: u32,
    creation: u64,
    family: String,
    full_name: String,
    aumid: String,
}

#[derive(Deserialize, Serialize)]
struct Request {
    owner: Owner,
    name: String,
    bytes: u64,
    sha256: [u8; 32],
    version: [u16; 4],
}

#[derive(Deserialize, Serialize)]
struct Ready {
    error: Option<String>,
}

#[derive(Serialize)]
struct Receipt<'a> {
    version: [u16; 4],
    installed: bool,
    error: Option<&'a str>,
}

#[derive(Deserialize)]
pub(crate) struct UpdateResult {
    version: [u16; 4],
    pub(crate) installed: bool,
    pub(crate) error: Option<String>,
    pub(crate) relaunch_error: Option<String>,
}

pub(crate) fn read_result(stage: &str, expected: [u16; 4]) -> Option<UpdateResult> {
    let parts = stage.strip_prefix("texzi-update-")?.split('-');
    if parts.clone().count() != 3
        || !parts
            .clone()
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return None;
    }
    let stage = std::env::temp_dir().join(stage);
    if !fs::symlink_metadata(&stage).ok().is_some_and(|metadata| {
        use std::os::windows::fs::MetadataExt;
        metadata.is_dir() && metadata.file_attributes() & 0x400 == 0
    }) {
        return None;
    }
    let mut result: UpdateResult =
        serde_json::from_slice(&read_result_file(&stage, RECEIPT)?).ok()?;
    if result.version != expected || result.installed == result.error.is_some() {
        return None;
    }
    result.relaunch_error =
        read_result_file(&stage, RELAUNCH_ERROR).and_then(|body| String::from_utf8(body).ok());
    Some(result)
}

fn read_result_file(stage: &Path, name: &str) -> Option<Vec<u8>> {
    use std::os::windows::fs::MetadataExt;
    let path = stage.join(name);
    let metadata = fs::symlink_metadata(&path).ok()?;
    if !metadata.is_file() || metadata.file_attributes() & 0x400 != 0 {
        return None;
    }
    let mut body = Vec::new();
    File::open(path)
        .ok()?
        .take(MAX_MESSAGE as u64 + 1)
        .read_to_end(&mut body)
        .ok()?;
    (body.len() <= MAX_MESSAGE).then_some(body)
}

/// Keep this value until the app can commit to a normal, whole-process exit.
/// Dropping it before commitment closes the pipe and cancels the request.
pub(crate) struct PreparedUpdate {
    input: ChildStdin,
    worker: Worker,
}

impl PreparedUpdate {
    pub(crate) fn commit(mut self) -> Result<(), String> {
        self.input
            .write_all(&[CONFIRM])
            .map_err(|error| format!("无法向更新助手确认安装：{error}"))?;
        self.worker.committed = true;
        Ok(())
    }
}

struct Worker {
    executable: PathBuf,
    child: Option<Child>,
    committed: bool,
}

impl Drop for Worker {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        if let Some(mut child) = self.child.take() {
            // The caller closes the input pipe before this drops. Retire the
            // cancelled image off-thread once Windows releases its handle.
            let executable = self.executable.clone();
            let _ = std::thread::Builder::new()
                .name("texzi-update-retire".into())
                .spawn(move || {
                    let _ = child.wait();
                    let _ = fs::remove_file(executable);
                });
        } else {
            let _ = fs::remove_file(&self.executable);
        }
    }
}

/// `package` must be the verified file in a fresh app-owned staging folder.
/// Run away from the UI thread because the helper rechecks it before replying.
pub(crate) fn prepare(
    package: &Path,
    bytes: u64,
    sha256: [u8; 32],
    version: [u16; 4],
) -> Result<PreparedUpdate, String> {
    if !package.is_absolute() || bytes == 0 {
        return Err("更新包的本地路径或长度无效。".into());
    }
    let package = package
        .canonicalize()
        .map_err(|error| format!("找不到已验证的更新包：{error}"))?;
    let name = package
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| valid_package_name(name))
        .ok_or("暂存的更新包必须是独立的 MSIX 文件。")?;
    let stage = package.parent().ok_or("找不到更新暂存目录。")?;
    let request = Request {
        owner: read_owner(unsafe { GetCurrentProcess() }, std::process::id())?,
        name: name.into(),
        bytes,
        sha256,
        version,
    };

    let source = std::env::current_exe()
        .map_err(|error| format!("无法定位已安装的更新助手：{error}"))?
        .with_file_name("texzi.exe");
    static NEXT_WORKER: AtomicU64 = AtomicU64::new(0);
    let serial = NEXT_WORKER.fetch_add(1, Ordering::Relaxed);
    let executable = stage.join(format!("texzi-update-{}-{serial}.exe", std::process::id()));
    let mut source =
        File::open(source).map_err(|error| format!("无法读取已安装的更新助手：{error}"))?;
    let mut destination = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&executable)
        .map_err(|error| format!("无法暂存更新助手：{error}"))?;
    let mut worker = Worker {
        executable,
        child: None,
        committed: false,
    };
    let copied = io::copy(&mut source, &mut destination).and_then(|_| destination.sync_all());
    drop(destination);
    copied.map_err(|error| format!("无法暂存更新助手：{error}"))?;

    let child = Command::new(&worker.executable)
        .arg(HELPER_FLAG)
        .current_dir(stage)
        .creation_flags(CREATE_NO_WINDOW.0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("无法启动更新助手：{error}"))?;
    let child = worker.child.insert(child);
    let mut input = child.stdin.take().ok_or("缺少更新助手输入通道。")?;
    let mut output = child.stdout.take().ok_or("缺少更新助手回执通道。")?;
    write_packet(&mut input, &request)?;
    let (send, receive) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("texzi-update-ready".into())
        .spawn(move || {
            let _ = send.send(read_packet::<Ready>(&mut output));
        })
        .map_err(|error| format!("无法等候更新助手：{error}"))?;
    let ready = receive
        .recv_timeout(READY_TIMEOUT)
        .map_err(|_| "更新助手未及时完成预检。")??;
    if let Some(error) = ready.error {
        return Err(error);
    }
    Ok(PreparedUpdate { input, worker })
}

pub(crate) fn run_helper() -> Result<(), String> {
    let mut input = io::stdin().lock();
    let request: Request = read_packet(&mut input)?;
    let apartment = Apartment::new();
    let prepared = apartment.as_ref().map_err(Clone::clone).and_then(|_| {
        let mut length = 0;
        // Packaged helpers would keep the old registration busy themselves.
        if unsafe { GetCurrentPackageFullName(&mut length, None) } != APPMODEL_ERROR_NO_PACKAGE {
            return Err("更新助手仍在应用包内，无法安全退出后升级。".into());
        }
        prepare_helper(&request)
    });
    write_packet(
        &mut io::stdout().lock(),
        &Ready {
            error: prepared.as_ref().err().cloned(),
        },
    )?;
    let (parent, verified, manager) = prepared?;
    if !confirmed(&mut input)? {
        return Ok(());
    }
    drop(input);
    apply_after_exit(&request, &parent, &verified, &manager)
}

struct Process(HANDLE);

impl Drop for Process {
    fn drop(&mut self) {
        // This handle came from a successful OpenProcess.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

struct Apartment;

impl Apartment {
    fn new() -> Result<Self, String> {
        // The standalone helper owns this thread and can wait on WinRT there.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }
            .map_err(|error| format!("无法初始化 Windows 部署 API：{error}"))?;
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

struct Verified {
    path: PathBuf,
    full_name: String,
    // Denies both writes and deletion through the install operation.
    _locked_file: File,
}

fn prepare_helper(request: &Request) -> Result<(Process, Verified, PackageManager), String> {
    if !valid_package_name(&request.name) || request.bytes == 0 {
        return Err("更新助手收到了无效的本地文件名或长度。".into());
    }
    let parent = Process(
        unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                false,
                request.owner.pid,
            )
        }
        .map_err(|error| format!("无法确认等待退出的 Texzi 进程：{error}"))?,
    );
    if read_owner(parent.0, request.owner.pid)? != request.owner {
        return Err("要退出的 Texzi 进程身份已变化。".into());
    }
    let helper = std::env::current_exe().map_err(|error| error.to_string())?;
    let stage = helper.parent().ok_or("找不到更新助手的暂存目录。")?;
    let payload = stage.join(&request.name);
    let path = payload.canonicalize().map_err(|error| error.to_string())?;
    if path.parent()
        != Some(
            stage
                .canonicalize()
                .map_err(|error| error.to_string())?
                .as_path(),
        )
    {
        return Err("更新包已移出暂存目录。".into());
    }
    let mut locked_file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .open(&path)
        .map_err(|error| format!("无法锁定暂存的更新包：{error}"))?;
    verify_bytes(&mut locked_file, request.bytes, request.sha256)?;
    let full_name = manifest_identity(&path, &request.owner, request.version)
        .map_err(|error| format!("更新包的 Windows 安装标识不匹配：{error}"))?;
    let manager =
        PackageManager::new().map_err(|error| format!("无法打开 Windows 包管理器：{error}"))?;
    let installed = registered(&manager, &request.owner.full_name)
        .map_err(|error| format!("当前 Windows 安装已变化：{error}"))?;
    if request.version <= installed {
        return Err("更新包的安装版本必须高于当前版本。".into());
    }
    let verified = Verified {
        path,
        full_name,
        _locked_file: locked_file,
    };
    Ok((parent, verified, manager))
}

fn read_owner(handle: HANDLE, pid: u32) -> Result<Owner, String> {
    let appmodel_string = |read: &dyn Fn(&mut u32, Option<PWSTR>) -> WIN32_ERROR| {
        let mut units = 0;
        if read(&mut units, None) != ERROR_INSUFFICIENT_BUFFER || !(2..=4096).contains(&units) {
            return Err("当前进程没有可确认的 Windows 安装标识。".to_owned());
        }
        let mut text = vec![0u16; units as usize];
        if read(&mut units, Some(PWSTR(text.as_mut_ptr()))) != ERROR_SUCCESS {
            return Err("无法读取当前 Windows 安装标识。".to_owned());
        }
        let chars = text
            .get(..units as usize)
            .and_then(|text| text.strip_suffix(&[0]))
            .filter(|text| !text.is_empty() && !text.contains(&0))
            .ok_or("Windows 安装标识的长度无效。")?;
        String::from_utf16(chars).map_err(|_| "Windows 安装标识包含无效字符。".into())
    };
    let family = appmodel_string(&|len, out| unsafe { GetPackageFamilyName(handle, len, out) })?;
    let full_name = appmodel_string(&|len, out| unsafe { GetPackageFullName(handle, len, out) })?;
    let aumid =
        appmodel_string(&|len, out| unsafe { GetApplicationUserModelId(handle, len, out) })?;
    let mut created = FILETIME::default();
    let mut exited = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    unsafe { GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) }
        .map_err(|error| format!("无法确认 Texzi 进程的创建时间：{error}"))?;
    let creation = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
    if !aumid
        .split_once('!')
        .is_some_and(|(prefix, id)| prefix.eq_ignore_ascii_case(&family) && !id.is_empty())
    {
        return Err("Windows 应用标识与安装包不一致。".into());
    }
    Ok(Owner {
        pid,
        creation,
        family,
        full_name,
        aumid,
    })
}

fn manifest_identity(
    path: &Path,
    owner: &Owner,
    version: [u16; 4],
) -> windows::core::Result<String> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // The verified file remains open without write/delete sharing.
    unsafe {
        let stream = SHCreateStreamOnFileEx(
            PCWSTR(wide.as_ptr()),
            STGM_READ.0 | STGM_SHARE_DENY_WRITE.0,
            0,
            false,
            None::<&IStream>,
        )?;
        let factory: IAppxFactory =
            CoCreateInstance(&AppxFactory, None::<&IUnknown>, CLSCTX_INPROC_SERVER)?;
        let manifest = factory.CreatePackageReader(&stream)?.GetManifest()?;
        let id = manifest.GetPackageId()?;
        let family = take_string(id.GetPackageFamilyName()?)?;
        let resource = take_string(id.GetResourceId()?)?;
        if !family.eq_ignore_ascii_case(&owner.family)
            || !resource.is_empty()
            || id.GetArchitecture()? != APPX_PACKAGE_ARCHITECTURE_X64
            || id.GetVersion()? != packed_version(version)
        {
            return Err(windows::core::Error::new(E_INVALIDARG, "MSIX identity"));
        }
        let applications = manifest.GetApplications()?;
        while applications.GetHasCurrent()?.as_bool() {
            let aumid = take_string(applications.GetCurrent()?.GetAppUserModelId()?)?;
            if aumid == owner.aumid {
                return take_string(id.GetPackageFullName()?);
            }
            let _ = applications.MoveNext()?;
        }
    }
    Err(windows::core::Error::new(E_INVALIDARG, "MSIX app entry"))
}

unsafe fn take_string(value: PWSTR) -> windows::core::Result<String> {
    // These AppX reader methods return strings allocated with CoTaskMemAlloc.
    if value.is_null() {
        return Ok(String::new());
    }
    let result = unsafe { value.to_string() };
    unsafe { CoTaskMemFree(Some(value.0.cast())) };
    result.map_err(|_| windows::core::Error::new(E_INVALIDARG, "MSIX identity string"))
}

fn packed_version(version: [u16; 4]) -> u64 {
    version
        .into_iter()
        .fold(0, |value, component| (value << 16) | u64::from(component))
}

fn registered(manager: &PackageManager, full_name: &str) -> windows::core::Result<[u16; 4]> {
    let package = manager
        .FindPackageByUserSecurityIdPackageFullName(&HSTRING::new(), &HSTRING::from(full_name))?;
    let version = package.Id()?.Version()?;
    Ok([
        version.Major,
        version.Minor,
        version.Build,
        version.Revision,
    ])
}

fn update(manager: &PackageManager, verified: &Verified, request: &Request) -> Result<(), String> {
    let installed = registered(manager, &request.owner.full_name)
        .map_err(|error| format!("退出后无法确认原有安装：{error}"))?;
    if request.version <= installed {
        return Err("退出后已安装版本不再符合升级条件。".into());
    }
    let url = url::Url::from_file_path(&verified.path).map_err(|_| "无法构造本地更新地址。")?;
    let uri = Uri::CreateUri(&HSTRING::from(url.as_str())).map_err(|error| error.to_string())?;
    let result = manager
        .UpdatePackageAsync(&uri, None, DeploymentOptions::None)
        .and_then(|operation| operation.join())
        .map_err(|error| format!("Windows 安装更新失败：{error}"))?;
    if let Err(error) = result
        .ExtendedErrorCode()
        .map_err(|error| error.to_string())?
        .ok()
    {
        let detail = result
            .ErrorText()
            .map(|text| text.to_string())
            .unwrap_or_default();
        return Err(format!("Windows 安装更新失败：{error} {detail}"));
    }
    if registered(manager, &verified.full_name).ok() != Some(request.version) {
        return Err("Windows 未确认当前用户已注册确切的新版本。".into());
    }
    Ok(())
}

fn apply_after_exit(
    request: &Request,
    parent: &Process,
    verified: &Verified,
    manager: &PackageManager,
) -> Result<(), String> {
    let stage = verified.path.parent().ok_or("找不到更新暂存目录。")?;
    if let Err(error) = wait_for_exit(parent) {
        write_receipt(stage, request.version, Err(&error))?;
        return Err(error);
    }
    let installed = update(manager, verified, request);
    // Publish before activation so the next app instance can present the result.
    let receipt = write_receipt(
        stage,
        request.version,
        installed.as_ref().map_err(String::as_str).copied(),
    );
    let may_activate = installed.is_ok() || registered(manager, &request.owner.full_name).is_ok();
    if may_activate {
        if let Err(error) = activate(&request.owner.aumid) {
            let error = format!("无法启动已安装的 Texzi：{error}");
            let _ = durable_file(stage, RELAUNCH_ERROR, error.as_bytes());
            return Err(error);
        }
    }
    receipt?;
    installed
}

fn wait_for_exit(parent: &Process) -> Result<(), String> {
    let status = unsafe { WaitForSingleObject(parent.0, EXIT_TIMEOUT_MS) };
    if status == WAIT_TIMEOUT {
        return Err("Texzi 没有在等待时间内正常退出，更新已取消。".into());
    }
    if status != WAIT_OBJECT_0 {
        return Err("Windows 无法确认原 Texzi 进程退出。".into());
    }
    let mut code = 0u32;
    unsafe { GetExitCodeProcess(parent.0, &mut code) }
        .map_err(|error| format!("无法读取 Texzi 的退出状态：{error}"))?;
    if code != 0 {
        return Err(format!("Texzi 未正常退出（0x{code:08X}），更新已取消。"));
    }
    Ok(())
}

fn activate(aumid: &str) -> windows::core::Result<()> {
    let wide: Vec<u16> = aumid.encode_utf16().chain([0]).collect();
    unsafe {
        let manager: IApplicationActivationManager = CoCreateInstance(
            &ApplicationActivationManager,
            None::<&IUnknown>,
            CLSCTX_LOCAL_SERVER,
        )?;
        manager.ActivateApplication(PCWSTR(wide.as_ptr()), PCWSTR::null(), AO_NONE)?;
    }
    Ok(())
}

fn write_receipt(stage: &Path, version: [u16; 4], result: Result<(), &str>) -> Result<(), String> {
    let receipt = Receipt {
        version,
        installed: result.is_ok(),
        error: result.err(),
    };
    let text = serde_json::to_vec(&receipt).map_err(|error| error.to_string())?;
    durable_file(stage, RECEIPT, &text)
}

fn durable_file(stage: &Path, name: &str, content: &[u8]) -> Result<(), String> {
    let temporary = stage.join(format!("{name}.writing"));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|error| format!("无法创建更新回执：{error}"))?;
    file.write_all(content)
        .and_then(|()| file.sync_all())
        .map_err(|error| format!("无法持久保存更新回执：{error}"))?;
    drop(file);
    fs::rename(temporary, stage.join(name)).map_err(|error| format!("无法发布更新回执：{error}"))
}

fn verify_bytes(
    mut source: impl Read,
    expected_bytes: u64,
    expected_hash: [u8; 32],
) -> Result<(), String> {
    let mut hash = Sha256::new();
    let bytes = io::copy(
        &mut source.by_ref().take(expected_bytes.saturating_add(1)),
        &mut hash,
    )
    .map_err(|error| format!("无法读取暂存更新包：{error}"))?;
    let digest: [u8; 32] = hash.finalize().into();
    if bytes != expected_bytes || digest != expected_hash {
        return Err("暂存更新包的长度或 SHA-256 已变化。".into());
    }
    Ok(())
}

fn valid_package_name(name: &str) -> bool {
    let path = Path::new(name);
    let mut parts = path.components();
    matches!(parts.next(), Some(Component::Normal(part)) if part == name)
        && parts.next().is_none()
        && path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("msix"))
        && !name.contains([':', '\0'])
}

fn confirmed(mut input: impl Read) -> Result<bool, String> {
    let mut flag = [0];
    match input.read_exact(&mut flag) {
        Ok(()) if flag == [CONFIRM] => Ok(true),
        Ok(()) => Err("更新助手收到了无效的确认。".into()),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(error) => Err(format!("无法读取更新确认：{error}")),
    }
}

fn write_packet(mut output: impl Write, packet: &impl Serialize) -> Result<(), String> {
    let bytes = serde_json::to_vec(packet).map_err(|error| error.to_string())?;
    if bytes.len() > MAX_MESSAGE {
        return Err("更新助手消息过长。".into());
    }
    output
        .write_all(&(bytes.len() as u32).to_le_bytes())
        .and_then(|()| output.write_all(&bytes))
        .and_then(|()| output.flush())
        .map_err(|error| format!("无法发送更新助手消息：{error}"))
}

fn read_packet<T: DeserializeOwned>(mut input: impl Read) -> Result<T, String> {
    let mut len = [0; 4];
    input
        .read_exact(&mut len)
        .map_err(|error| format!("无法读取更新助手消息：{error}"))?;
    let len = u32::from_le_bytes(len) as usize;
    if len > MAX_MESSAGE {
        return Err("更新助手消息过长。".into());
    }
    let mut bytes = vec![0; len];
    input
        .read_exact(&mut bytes)
        .map_err(|error| format!("无法读取完整更新助手消息：{error}"))?;
    serde_json::from_slice(&bytes).map_err(|error| format!("无法解释更新助手消息：{error}"))
}

#[cfg(test)]
#[path = "update_deploy/tests.rs"]
mod tests;
