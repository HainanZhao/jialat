//! The AppContainer has no capabilities or workspace handles. The trusted
//! parent mediates repository requests and owns the kill-on-close job.
use super::broker::{self, Channel, Task};
use crate::{control, limits, permissions::Policy, runtime::Grants, toolkit};
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    mem::{size_of, size_of_val},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::PathBuf,
    ptr::{null, null_mut},
    sync::Mutex,
};
use windows_sys::Win32::{
    Foundation::{
        LocalFree, SetHandleInformation, ERROR_ACCESS_DENIED, GENERIC_ALL, HANDLE,
        HANDLE_FLAG_INHERIT, WAIT_OBJECT_0,
    },
    Networking::WinSock::{WSACleanup, WSAStartup, WSADATA, WSAEACCES, WSASYSCALLFAILURE},
    Security::{
        Authorization::ConvertSidToStringSidW,
        EqualSid, FreeSid, GetTokenInformation, IsValidSid,
        Isolation::{CreateAppContainerProfile, DeleteAppContainerProfile},
        TokenAppContainerSid, TokenCapabilities, TokenIsAppContainer, PSID, SECURITY_CAPABILITIES,
        TOKEN_APPCONTAINER_INFORMATION, TOKEN_QUERY,
    },
    System::{
        Com::CoTaskMemFree,
        JobObjects::*,
        Pipes::CreatePipe,
        StationsAndDesktops::*,
        Threading::*,
        WindowsProgramming::{
            PROCESS_CREATION_ALL_APPLICATION_PACKAGES_OPT_OUT,
            PROCESS_CREATION_CHILD_PROCESS_RESTRICTED,
        },
    },
    UI::{
        Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath},
        WindowsAndMessaging::CWF_CREATE_ONLY,
    },
};

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

// CreateProcessW resolves the AppContainer's private profile against this
// known folder, even when the launching CLI itself has a cleared environment.
pub(crate) fn local_app_data() -> Result<OsString> {
    let mut text = null_mut();
    // SAFETY: the known folder API returns a terminated string on success.
    // Its output allocation must be released even on failure.
    unsafe {
        let status = SHGetKnownFolderPath(&FOLDERID_LocalAppData, 0, null_mut(), &mut text);
        if status < 0 || text.is_null() {
            CoTaskMemFree(text.cast());
            anyhow::bail!("cannot resolve Windows profile folder ({status:#x})");
        }
        let mut len = 0;
        while *text.add(len) != 0 {
            len += 1;
        }
        let path = OsString::from_wide(std::slice::from_raw_parts(text, len));
        CoTaskMemFree(text.cast());
        ensure!(
            std::path::Path::new(&path).is_absolute(),
            "invalid Windows profile folder"
        );
        Ok(path)
    }
}

fn environment_block() -> Result<Vec<u16>> {
    let mut local = OsString::from("LOCALAPPDATA=");
    local.push(local_app_data()?);
    let mut system = OsString::from("SystemRoot=");
    system.push(std::env::var_os("SystemRoot").context("missing SystemRoot")?);
    // Sorted variables, NUL after each entry and a second final NUL.
    let mut block = wide(&local);
    block.extend(wide(&system));
    block.push(0);
    Ok(block)
}

struct Sid(PSID);
impl Drop for Sid {
    fn drop(&mut self) {
        // SAFETY: CreateAppContainerProfile returns a SID owned by this guard.
        unsafe {
            FreeSid(self.0);
        }
    }
}
impl Sid {
    fn text(&self) -> Result<String> {
        let mut text = null_mut();
        // SAFETY: ConvertSidToStringSid returns an owned NUL-terminated
        // string. Copy it before releasing its LocalAlloc allocation.
        unsafe {
            check(ConvertSidToStringSidW(self.0, &mut text))?;
            let mut len = 0;
            while *text.add(len) != 0 {
                len += 1;
            }
            let result = String::from_utf16(std::slice::from_raw_parts(text, len));
            LocalFree(text.cast());
            Ok(result?)
        }
    }
}

struct Profile(Vec<u16>);
impl Drop for Profile {
    fn drop(&mut self) {
        // SAFETY: only a successful exclusive creation constructs this guard.
        unsafe {
            DeleteAppContainerProfile(self.0.as_ptr());
        }
    }
}

struct Image(PathBuf);
const PROBE: &str = "package.probe";
impl Drop for Image {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0.join(PROBE));
        let _ = fs::remove_file(self.0.join("jialat.exe"));
        let _ = fs::remove_dir(&self.0);
    }
}

fn stage() -> Result<(Profile, Sid, Image)> {
    let label = format!("Jialat.{:032x}", toolkit::nonce()?);
    let name = wide(OsStr::new(&label));
    let mut raw = null_mut();
    // SAFETY: the names are terminated, no capabilities are requested,
    // and the SID out-parameter is writable.
    let status = unsafe {
        CreateAppContainerProfile(
            name.as_ptr(),
            name.as_ptr(),
            name.as_ptr(),
            null(),
            0,
            &mut raw,
        )
    };
    ensure!(
        status == 0 && !raw.is_null(),
        "cannot create isolated Windows profile ({status:#x})"
    );
    let profile = Profile(name);
    let sid = Sid(raw);
    let path = std::env::temp_dir().join(label);
    control::windows::create_dir(&path, Some(&sid.text()?))?;
    let image = Image(path);
    control::windows::package_probe(&image.0.join(PROBE))?;
    // Create a new file under the private DACL. Do not copy the caller's
    // security descriptor, change workspace ACLs or stage any user files.
    let mut output = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(image.0.join("jialat.exe"))?;
    io::copy(&mut File::open(std::env::current_exe()?)?, &mut output)?;
    output.sync_all()?;
    Ok((profile, sid, image))
}

fn job() -> Result<OwnedHandle> {
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
        | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
    info.BasicLimitInformation.ActiveProcessLimit = 1;
    // SAFETY: unnamed job, owned once, with a correctly sized limit block.
    unsafe {
        let raw = CreateJobObjectW(null(), null());
        check(i32::from(!raw.is_null()))?;
        let handle = OwnedHandle::from_raw_handle(raw);
        check(SetInformationJobObject(
            raw,
            JobObjectExtendedLimitInformation,
            (&raw const info).cast(),
            size_of_val(&info) as u32,
        ))?;
        Ok(handle)
    }
}

fn pipe() -> Result<(File, File)> {
    let (mut r, mut w) = (null_mut(), null_mut());
    // SAFETY: the two handles are owned by the caller on success.
    unsafe {
        check(CreatePipe(&mut r, &mut w, null(), 0))?;
        Ok((File::from_raw_handle(r), File::from_raw_handle(w)))
    }
}

struct Attributes(Vec<usize>);
impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: the buffer was initialized and has not moved.
        unsafe {
            DeleteProcThreadAttributeList(self.0.as_mut_ptr().cast());
        }
    }
}

struct Worker {
    process: OwnedHandle,
    job: OwnedHandle,
    _image: Image,
    _profile: Profile,
}
impl Drop for Worker {
    fn drop(&mut self) {
        // SAFETY: the job contains only our child and both handles are live.
        unsafe {
            TerminateJobObject(self.job.as_raw_handle(), 1);
            WaitForSingleObject(self.process.as_raw_handle(), 1000);
        }
    }
}

struct Display {
    station: HWINSTA,
    desktop: HDESK,
    name: Vec<u16>,
}

impl Drop for Display {
    fn drop(&mut self) {
        // SAFETY: the station was exclusively created. Close its desktop first.
        unsafe {
            if !self.desktop.is_null() {
                CloseDesktop(self.desktop);
            }
            CloseWindowStation(self.station);
        }
    }
}

fn private_display(profile: &Profile, sid: &Sid) -> Result<Display> {
    // Station selection is process-wide. The CLI has no GUI threads.
    static SELECT: Mutex<()> = Mutex::new(());
    let _lock = SELECT.lock().unwrap();
    let mut name = profile.0.clone();
    name.pop();
    name.extend(wide(OsStr::new("\\Default")));
    control::windows::private_display(&sid.text()?, |station_acl, desktop_acl| {
        // SAFETY: names are terminated and descriptors live through creation.
        // No fallible return between selecting the station and restoring it.
        unsafe {
            let original = GetProcessWindowStation();
            check(i32::from(!original.is_null()))?;
            let station = CreateWindowStationW(
                profile.0.as_ptr(),
                CWF_CREATE_ONLY,
                GENERIC_ALL,
                station_acl,
            );
            check(i32::from(!station.is_null())).context("cannot create worker station")?;
            let mut display = Display {
                station,
                desktop: null_mut(),
                name,
            };
            check(SetProcessWindowStation(station)).context("cannot select worker station")?;
            display.desktop = CreateDesktopW(
                windows_sys::core::w!("Default"),
                null(),
                null(),
                0,
                GENERIC_ALL | DESKTOP_CREATEWINDOW,
                desktop_acl,
            );
            let created = check(i32::from(!display.desktop.is_null()));
            check(SetProcessWindowStation(original)).context("cannot restore caller station")?;
            created.context("cannot create worker desktop")?;
            Ok(display)
        }
    })
}

fn launch(command: &str) -> Result<(Worker, File, File, Display)> {
    let (profile, sid, image) = stage()?;
    let mut display = private_display(&profile, &sid)?;
    let job = job()?;
    let (input, writer) = pipe()?;
    let (reader, output) = pipe()?;
    let errors = OpenOptions::new().write(true).open("NUL")?;
    let handles = [
        input.as_raw_handle(),
        output.as_raw_handle(),
        errors.as_raw_handle(),
    ];
    let jobs = [job.as_raw_handle()];
    let security = SECURITY_CAPABILITIES {
        AppContainerSid: sid.0,
        ..Default::default()
    };
    let policy = PROCESS_CREATION_ALL_APPLICATION_PACKAGES_OPT_OUT;
    let children = PROCESS_CREATION_CHILD_PROCESS_RESTRICTED;
    let app = wide(image.0.join("jialat.exe").as_os_str());
    let cwd = wide(image.0.as_os_str());
    let mut args = wide(OsStr::new(command));
    let environment = environment_block()?;
    let mut startup = STARTUPINFOEXW::default();
    let mut child = PROCESS_INFORMATION::default();
    // SAFETY: every value passed to UpdateProcThreadAttribute stays alive
    // and at a stable address until CreateProcessW and list destruction.
    // Only the three standard handles can be inherited. Windows assigns
    // both the job and the restricted token at process creation.
    unsafe {
        for handle in handles {
            check(SetHandleInformation(
                handle,
                HANDLE_FLAG_INHERIT,
                HANDLE_FLAG_INHERIT,
            ))?;
        }
        let mut size = 0;
        InitializeProcThreadAttributeList(null_mut(), 5, 0, &mut size);
        ensure!(
            size > 0 && size < 1 << 20,
            "invalid Windows process attribute size"
        );
        let mut storage = vec![0usize; size.div_ceil(size_of::<usize>())];
        let list = storage.as_mut_ptr().cast();
        check(InitializeProcThreadAttributeList(list, 5, 0, &mut size))?;
        let _attrs = Attributes(storage);
        for (key, ptr, len) in [
            (
                PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
                (&raw const security).cast(),
                size_of_val(&security),
            ),
            (
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                handles.as_ptr().cast(),
                size_of_val(&handles),
            ),
            (
                PROC_THREAD_ATTRIBUTE_JOB_LIST,
                jobs.as_ptr().cast(),
                size_of_val(&jobs),
            ),
            (
                PROC_THREAD_ATTRIBUTE_ALL_APPLICATION_PACKAGES_POLICY,
                (&raw const policy).cast(),
                size_of_val(&policy),
            ),
            (
                PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY,
                (&raw const children).cast(),
                size_of_val(&children),
            ),
        ] {
            check(UpdateProcThreadAttribute(
                list,
                0,
                key as usize,
                ptr,
                len,
                null_mut(),
                null(),
            ))
            .with_context(|| format!("cannot apply isolation attribute {key}"))?;
        }
        startup.lpAttributeList = list;
        startup.StartupInfo.cb = size_of_val(&startup) as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.lpDesktop = display.name.as_mut_ptr();
        startup.StartupInfo.hStdInput = handles[0];
        startup.StartupInfo.hStdOutput = handles[1];
        startup.StartupInfo.hStdError = handles[2];
        check(CreateProcessW(
            app.as_ptr(),
            args.as_mut_ptr(),
            null(),
            null(),
            1,
            // The standard handles are explicit. Detach completely instead
            // of asking the restricted token to initialize a hidden console.
            EXTENDED_STARTUPINFO_PRESENT | DETACHED_PROCESS | CREATE_UNICODE_ENVIRONMENT,
            environment.as_ptr().cast(),
            cwd.as_ptr(),
            &startup.StartupInfo,
            &mut child,
        ))
        .context("Windows isolated process creation failed")?;
        drop(OwnedHandle::from_raw_handle(child.hThread));
        let process = OwnedHandle::from_raw_handle(child.hProcess);
        let worker = Worker {
            process,
            job,
            _image: image,
            _profile: profile,
        };
        verify(worker.process.as_raw_handle(), Some(&sid))?;
        Ok((worker, reader, writer, display))
    }
}

fn verify(process: HANDLE, expected: Option<&Sid>) -> Result<()> {
    let mut token = null_mut();
    // SAFETY: token is an owned query handle. Windows returns the SID in
    // the aligned package buffer, which lives through the comparison.
    unsafe {
        check(OpenProcessToken(process, TOKEN_QUERY, &mut token))?;
        let _token = OwnedHandle::from_raw_handle(token);
        let mut n = 0;
        let mut value = 0u32;
        check(GetTokenInformation(
            token,
            TokenIsAppContainer,
            (&raw mut value).cast(),
            4,
            &mut n,
        ))?;
        ensure!(n == 4 && value == 1, "expected an AppContainer token");
        if let Some(sid) = expected {
            let mut package = [0usize; 32];
            check(GetTokenInformation(
                token,
                TokenAppContainerSid,
                package.as_mut_ptr().cast(),
                size_of_val(&package) as u32,
                &mut n,
            ))?;
            ensure!(
                n as usize >= size_of::<TOKEN_APPCONTAINER_INFORMATION>(),
                "missing AppContainer SID"
            );
            let actual =
                (*package.as_ptr().cast::<TOKEN_APPCONTAINER_INFORMATION>()).TokenAppContainer;
            ensure!(
                !actual.is_null() && IsValidSid(actual) != 0 && EqualSid(actual, sid.0) != 0,
                "unexpected AppContainer SID"
            );
        }
        let mut groups = [0usize; 32];
        check(GetTokenInformation(
            token,
            TokenCapabilities,
            groups.as_mut_ptr().cast(),
            size_of_val(&groups) as u32,
            &mut n,
        ))?;
        ensure!(
            n >= 4 && groups[0] as u32 == 0,
            "unexpected Windows isolation capabilities"
        );
    }
    Ok(())
}

static ACTIVE: Mutex<Option<Worker>> = Mutex::new(None);

pub fn worker_peak() -> Option<u64> {
    match ACTIVE.lock().unwrap().as_ref() {
        None => Some(0),
        Some(w) => limits::windows_peak(w.process.as_raw_handle()),
    }
}

pub fn stop() {
    let worker = ACTIVE.lock().unwrap().take();
    drop(worker);
}

fn verify_access() -> Result<()> {
    // SAFETY: pseudo-handle for the current process, valid for this call.
    verify(unsafe { GetCurrentProcess() }, None)?;
    // The LPAC token class is not queryable on every Windows release.
    // Test the effective exclusion of ALL APPLICATION PACKAGES directly.
    let image = std::env::current_exe()?;
    File::open(&image).context("cannot read worker image")?;
    ensure!(
        File::open(image.with_file_name(PROBE)).is_err_and(|e| e.raw_os_error() == Some(5)),
        "Windows package group exclusion unavailable"
    );
    Ok(())
}

fn catalog_access() -> u32 {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE,
    };
    let key = windows_sys::core::w!(
        r"SYSTEM\CurrentControlSet\Services\WinSock2\Parameters\Protocol_Catalog9"
    );
    let mut handle = null_mut();
    // SAFETY: only request query access to this fixed system key. No
    // registry data is read. Close the returned handle only on success.
    unsafe {
        let code = RegOpenKeyExW(HKEY_LOCAL_MACHINE, key, 0, KEY_QUERY_VALUE, &mut handle);
        if code == 0 {
            RegCloseKey(handle);
        }
        code
    }
}

#[derive(Debug)]
enum Probe {
    Startup(i32),
    Connection(i32),
}

fn probe_loopback(port: u16) -> Probe {
    // Check initialization explicitly. Rust's socket initialization assumes
    // Winsock is available, which need not hold inside a restricted process.
    let mut data = WSADATA::default();
    // SAFETY: the output is a complete WSADATA. Balance only our own startup.
    let status = unsafe { WSAStartup(0x0202, &mut data) };
    if status != 0 {
        return Probe::Startup(status);
    }
    let result = std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        std::time::Duration::from_secs(2),
    )
    .map(drop);
    // SAFETY: one successful startup above, no socket retained.
    unsafe { WSACleanup() };
    Probe::Connection(result.err().map_or(0, |e| e.raw_os_error().unwrap_or(-1)))
}

fn network_status(result: Probe, catalog: impl FnOnce() -> u32) -> [u8; 4] {
    match result {
        Probe::Connection(WSAEACCES) | Probe::Startup(WSAEACCES) => *b"LPAC",
        // A capability-free LPAC may be denied registry access before
        // Winsock can create any sockets. Require independent ACL evidence
        // and a readable host control. Never accept 10107 on connect.
        Probe::Startup(WSASYSCALLFAILURE) if catalog() == ERROR_ACCESS_DENIED => *b"CAT!",
        Probe::Connection(0) => *b"OPEN",
        _ => *b"FAIL",
    }
}

fn confirm(rx: &mut impl Read, tx: &mut impl Write, port: u16) -> Result<()> {
    tx.write_all(&port.to_be_bytes())?;
    tx.flush()?;
    let mut ready = [0; 4];
    rx.read_exact(&mut ready)
        .context("Windows worker did not confirm isolation")?;
    match &ready {
        b"LPAC" => Ok(()),
        b"CAT!" if catalog_access() == 0 => Ok(()),
        b"OPEN" => anyhow::bail!("Windows network isolation unavailable, loopback permitted"),
        b"FAIL" => anyhow::bail!("Windows network isolation could not be verified"),
        _ => anyhow::bail!("Windows worker did not confirm isolation"),
    }
}

pub fn worker() -> Result<()> {
    verify_access()?;
    let mut port = [0; 2];
    io::stdin().read_exact(&mut port)?;
    let status = network_status(probe_loopback(u16::from_be_bytes(port)), catalog_access);
    let mut output = io::stdout();
    output.write_all(&status)?;
    output.flush()?;
    ensure!(
        matches!(&status, b"LPAC" | b"CAT!"),
        "network isolation unconfirmed"
    );
    broker::worker(Channel::new(io::stdin(), io::stdout()), io::stdout())
}

pub fn execute(
    task: Task,
    grants: &Grants,
    methods: &Policy,
    preview: bool,
    complete: bool,
    phase: &mut &'static str,
) -> Result<Value> {
    // The listener is host-owned and never receives application data.
    // Keep it open through the worker handshake so that a closed port
    // cannot be mistaken for a sandbox refusal.
    let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let (worker, mut rx, mut tx, _display) = launch("jialat.exe --internal-isolated-worker")?;
    let handle = worker.process.try_clone()?;
    *ACTIVE.lock().unwrap() = Some(worker);
    if let Err(error) = confirm(&mut rx, &mut tx, port) {
        stop();
        return Err(error);
    }
    if !listener
        .accept()
        .is_err_and(|e| e.kind() == io::ErrorKind::WouldBlock)
    {
        stop();
        anyhow::bail!("Windows network isolation probe was not clear");
    }
    drop(listener);
    *phase = "execute";
    let result = broker::serve(
        Channel::new(rx, tx),
        &task,
        grants,
        methods,
        preview,
        complete,
    );
    limits::checkpoint();
    if result.is_ok() {
        let mut code = 1;
        // SAFETY: the duplicated process handle stays valid until this call ends.
        let clean = unsafe {
            WaitForSingleObject(handle.as_raw_handle(), 3000) == WAIT_OBJECT_0
                && GetExitCodeProcess(handle.as_raw_handle(), &mut code) != 0
                && code == 0
        };
        if !clean {
            stop();
            anyhow::bail!("isolated worker failed to exit cleanly");
        }
    }
    stop();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn station_name() -> String {
        let mut name = [0u16; 256];
        let mut len = 0;
        // SAFETY: the process owns its current station. The output length is in bytes.
        unsafe {
            check(GetUserObjectInformationW(
                GetProcessWindowStation(),
                UOI_NAME,
                name.as_mut_ptr().cast(),
                size_of_val(&name) as u32,
                &mut len,
            ))
            .unwrap();
        }
        String::from_utf16(&name[..len as usize / 2 - 1]).unwrap()
    }

    #[test]
    fn profile_launch_has_no_ambient_environment() {
        let block = environment_block().unwrap();
        let entries: Vec<_> = block.split(|v| *v == 0).collect();
        assert_eq!(entries.len(), 4);
        assert!(entries[0].starts_with(&"LOCALAPPDATA=".encode_utf16().collect::<Vec<_>>()));
        assert!(entries[1].starts_with(&"SystemRoot=".encode_utf16().collect::<Vec<_>>()));
        assert!(entries[2].is_empty() && entries[3].is_empty());
    }

    #[test]
    fn worker_handshake_needs_explicit_network_denial() {
        for response in [b"OPEN", b"FAIL", b"????", b"LP\0\0"] {
            let mut sent = Vec::new();
            assert!(confirm(&mut &response[..], &mut sent, 42001).is_err());
            assert_eq!(sent, 42001u16.to_be_bytes());
        }
        assert!(confirm(&mut &b"LPAC"[..], &mut Vec::new(), 42001).is_ok());
        assert_eq!(catalog_access(), 0);
        assert!(confirm(&mut &b"CAT!"[..], &mut Vec::new(), 42001).is_ok());
        for (code, expected) in [
            (0, b"OPEN"),
            (10013, b"LPAC"),
            (10060, b"FAIL"),
            (10061, b"FAIL"),
            (10107, b"FAIL"),
        ] {
            assert_eq!(network_status(Probe::Connection(code), || 5), *expected);
        }
        // A generic error never grants admission. Require a separate
        // access denial on the catalog before Winsock can initialize.
        assert_eq!(network_status(Probe::Startup(10107), || 5), *b"CAT!");
        for access in [0, 2, 3, 87] {
            assert_eq!(network_status(Probe::Startup(10107), || access), *b"FAIL");
        }
        assert_eq!(network_status(Probe::Startup(10060), || 5), *b"FAIL");
    }

    #[test]
    fn native_boundary() {
        // The staged executable is this test harness. Only the broker can
        // pass it a test path over the explicit inherited input handle.
        if std::env::current_exe().unwrap().file_name().unwrap() == "jialat.exe" {
            println!("worker started");
            // SAFETY: the query has no arguments and returns zero without
            // an attached console. The broker supplies only pipe handles.
            assert_eq!(
                unsafe { windows_sys::Win32::System::Console::GetConsoleCP() },
                0
            );
            // Inspect the launch parameters without initializing USER32
            // inside the worker. It has no GUI and must never need one.
            let mut startup = STARTUPINFOW::default();
            let mut expected = std::env::current_dir()
                .unwrap()
                .file_name()
                .unwrap()
                .to_owned();
            expected.push("\\Default");
            // SAFETY: GetStartupInfoW supplies a process-lifetime, terminated
            // desktop name. Compare in order and stop at the first mismatch.
            unsafe {
                GetStartupInfoW(&mut startup);
                assert!(!startup.lpDesktop.is_null());
                for (index, unit) in wide(&expected).into_iter().enumerate() {
                    assert_eq!(*startup.lpDesktop.add(index), unit);
                }
            }
            verify_access().unwrap();
            println!("access checked");
            let (outside, port): (PathBuf, u16) = serde_json::from_reader(io::stdin()).unwrap();
            assert!(File::open(outside.join("data")).is_err());
            assert!(File::create(outside.join("outside-write")).is_err());
            assert!(File::create("inside-write").is_err());
            println!("file boundary checked");
            let connection = probe_loopback(port);
            let access = catalog_access();
            println!("network probe {connection:?}, catalog access {access}");
            assert!(matches!(
                &network_status(connection, || access),
                b"LPAC" | b"CAT!"
            ));
            println!("network boundary checked");
            assert!(std::process::Command::new(std::env::current_exe().unwrap())
                .arg("--list")
                .output()
                .is_err());
            println!("confirmed-lpac");
            return;
        }
        let folder =
            std::env::temp_dir().join(format!("jialat-probe-{:x}", toolkit::nonce().unwrap()));
        control::windows::create_dir(&folder, None).unwrap();
        fs::write(folder.join("data"), "private").unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        assert_eq!(catalog_access(), 0);
        let caller = station_name();
        let (worker, mut reader, mut writer, _display) =
            launch("jialat.exe --exact isolate::windows::tests::native_boundary --nocapture")
                .unwrap();
        assert_eq!(station_name(), caller);
        writer
            .write_all(
                &serde_json::to_vec(&(&folder, listener.local_addr().unwrap().port())).unwrap(),
            )
            .unwrap();
        drop(writer);
        let mut code = 1;
        // SAFETY: both process queries use a live worker handle.
        unsafe {
            assert_eq!(
                WaitForSingleObject(worker.process.as_raw_handle(), 10000),
                WAIT_OBJECT_0
            );
            check(GetExitCodeProcess(
                worker.process.as_raw_handle(),
                &mut code,
            ))
            .unwrap();
        }
        let mut text = String::new();
        reader.read_to_string(&mut text).unwrap();
        listener.set_nonblocking(true).unwrap();
        let connected = listener.accept().is_ok();
        assert!(
            !connected && code == 0 && text.contains("confirmed-lpac"),
            "worker status {code:#x}, loopback connected {connected}: {text}"
        );
        assert!(!folder.join("outside-write").exists());
        let stage = worker._image.0.clone();
        drop(worker);
        assert!(!stage.exists());
        fs::remove_dir_all(folder).unwrap();
    }
}
