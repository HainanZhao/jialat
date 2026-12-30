//! Read-only containment for the execution phase. Refuse an unavailable
//! backend instead of quietly continuing with language checks alone.
#[cfg(not(windows))]
use anyhow::{ensure, Result};
#[cfg(not(windows))]
use cap_std::fs::Dir;

#[cfg(any(windows, test))]
pub(crate) mod broker;
#[cfg(windows)]
pub(crate) mod windows;

#[cfg(target_os = "macos")]
pub fn enter(root: Option<&Dir>, path: Option<&str>) -> Result<()> {
    use std::ffi::CString;
    #[link(name = "sandbox")]
    unsafe extern "C" {
        fn sandbox_init(
            profile: *const libc::c_char,
            flags: u64,
            error: *mut *mut libc::c_char,
        ) -> libc::c_int;
        fn sandbox_free_error(error: *mut libc::c_char);
    }
    let mut rules = String::from("(version 1)(deny default)");
    if let Some(dir) = root {
        let canonical =
            std::fs::canonicalize(path.ok_or_else(|| anyhow::anyhow!("missing root"))?)?;
        let text = canonical
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("expected UTF-8 root"))?;
        ensure!(!text.chars().any(char::is_control), "unsupported root");
        ensure!(
            crate::retained::identity(&canonical.metadata()?, false)?
                == crate::retained::identity(&dir.try_clone()?.into_std_file().metadata()?, false)?,
            "root changed"
        );
        rules.push_str(&format!(
            "(allow file-read* (subpath {}))",
            serde_json::to_string(text)?
        ));
    }
    let profile = CString::new(rules)?;
    let mut error = std::ptr::null_mut();
    // SAFETY: profile is NUL-terminated and remains live for the call.
    // Only the native library owns its diagnostic buffer.
    let rc = unsafe { sandbox_init(profile.as_ptr(), 0, &mut error) };
    if !error.is_null() {
        unsafe { sandbox_free_error(error) }
    }
    ensure!(rc == 0, "macOS isolation unavailable");
    Ok(())
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub fn enter(root: Option<&Dir>, _: Option<&str>) -> Result<()> {
    use landlock::{
        Access, AccessFs, CompatLevel, Compatible, PathBeneath, Ruleset, RulesetAttr,
        RulesetCreatedAttr, RulesetStatus, ABI,
    };
    use seccompiler::{BpfProgram, SeccompAction, SeccompFilter};
    let mut rules = Ruleset::default()
        .set_compatibility(CompatLevel::HardRequirement)
        .handle_access(AccessFs::from_all(ABI::V3))?
        .create()?;
    if let Some(root) = root {
        rules = rules.add_rule(PathBeneath::new(
            root.try_clone()?.into_std_file(),
            AccessFs::ReadFile | AccessFs::ReadDir,
        ))?;
    }
    let denied = [
        libc::SYS_socket,
        libc::SYS_socketpair,
        libc::SYS_connect,
        libc::SYS_bind,
        libc::SYS_execve,
        libc::SYS_execveat,
        libc::SYS_clone,
        libc::SYS_clone3,
        libc::SYS_io_uring_setup,
    ];
    let denied = denied.into_iter();
    #[cfg(target_arch = "x86_64")]
    let denied = denied.chain([libc::SYS_fork, libc::SYS_vfork]);
    let filter: BpfProgram = SeccompFilter::new(
        denied.map(|n| (n, vec![])).collect(),
        SeccompAction::Allow,
        SeccompAction::Errno(libc::EPERM as u32),
        std::env::consts::ARCH.try_into()?,
    )?
    .try_into()?;
    let status = rules.restrict_self()?;
    ensure!(
        status.ruleset == RulesetStatus::FullyEnforced && status.no_new_privs,
        "Linux isolation unavailable"
    );
    seccompiler::apply_filter(&filter)?;
    Ok(())
}

#[cfg(not(any(
    windows,
    target_os = "macos",
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
)))]
pub fn enter(_: Option<&Dir>, _: Option<&str>) -> Result<()> {
    ensure!(false, "OS isolation unavailable on this platform");
    Ok(())
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
#[test]
fn kernel_denies_outside_reads_writes_and_network() {
    use std::{env, fs, process::Command};
    let key = "JIALAT_TEST_CONFINEMENT";
    if let Some(path) = env::var_os(key) {
        let dir = Dir::open_ambient_dir(&path, cap_std::ambient_authority()).unwrap();
        let outside = env::current_exe().unwrap();
        assert!(fs::File::open(&outside).is_ok());
        enter(Some(&dir), path.to_str()).unwrap();
        assert_eq!(dir.read_to_string("allowed").unwrap(), "ok");
        assert!(fs::File::open(outside).is_err());
        assert!(dir.write("denied", "no").is_err());
        assert!(std::net::TcpListener::bind("127.0.0.1:0").is_err());
        return;
    }
    let root = env::temp_dir().join(format!(
        "jialat isolation-{:x}",
        crate::toolkit::nonce().unwrap()
    ));
    fs::create_dir(&root).unwrap();
    fs::write(root.join("allowed"), "ok").unwrap();
    let result = Command::new(env::current_exe().unwrap())
        .env(key, &root)
        .args([
            "--exact",
            "isolate::kernel_denies_outside_reads_writes_and_network",
            "--nocapture",
        ])
        .output()
        .unwrap();
    fs::remove_dir_all(root).unwrap();
    assert!(
        result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
        "{result:?}"
    );
}
