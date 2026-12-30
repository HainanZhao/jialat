//! Journal and command result files have protected single-user ACLs at creation.
//! A directory handle without delete sharing pins the root during publication.
use crate::{privacy, toolkit};
use anyhow::{ensure, Result};
use cap_std::fs::Dir;
use std::{
    ffi::{c_void, OsString},
    fs::{self, File, OpenOptions},
    io::{self, Write},
    mem::size_of,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::{addr_of_mut, null_mut},
};
use windows_sys::Win32::{
    Foundation::{LocalFree, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE},
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
        },
        EqualSid, GetAce, GetSecurityDescriptorControl, GetTokenInformation, IsValidAcl,
        IsValidSid, TokenUser, ACCESS_ALLOWED_ACE, DACL_SECURITY_INFORMATION, INHERIT_ONLY_ACE,
        OWNER_SECURITY_INFORMATION, SECURITY_ATTRIBUTES, SECURITY_MAX_SID_SIZE, SE_DACL_PROTECTED,
        TOKEN_QUERY, TOKEN_USER,
    },
    Storage::FileSystem::{
        CreateDirectoryW, CreateFileW, GetFileInformationByHandle, GetFinalPathNameByHandleW,
        MoveFileExW, BY_HANDLE_FILE_INFORMATION, CREATE_NEW, FILE_ALL_ACCESS,
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_NAME_NORMALIZED, FILE_SHARE_READ, FILE_SHARE_WRITE,
        MOVEFILE_WRITE_THROUGH, OPEN_ALWAYS,
    },
    System::{
        SystemServices::ACCESS_ALLOWED_ACE_TYPE,
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

struct Local(*mut c_void);
impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: only used with owned Win32 LocalAlloc results.
        unsafe {
            LocalFree(self.0);
        }
    }
}

// TokenUser contains a pointer into its own buffer. Keep the allocation
// fixed for the entire lifetime of every SID comparison.
fn user() -> Result<Box<[usize]>> {
    let mut handle = null_mut();
    let mut size = 0;
    let capacity = size_of::<TOKEN_USER>() + SECURITY_MAX_SID_SIZE as usize;
    let mut buffer = vec![0usize; capacity.div_ceil(size_of::<usize>())].into_boxed_slice();
    // SAFETY: the token is an owned handle and the aligned buffer has space
    // for the header and the maximum size SID. No pointer escapes the box.
    unsafe {
        check(OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_QUERY,
            &mut handle,
        ))?;
        let token = OwnedHandle::from_raw_handle(handle);
        check(GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            capacity as u32,
            &mut size,
        ))?;
    }
    Ok(buffer)
}

fn user_descriptor(make_rule: impl FnOnce(&str) -> Result<String>) -> Result<Local> {
    let token = user()?;
    let mut sid = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: token holds TOKEN_USER from GetTokenInformation. The SID
    // string is NUL-terminated and valid until its Local allocation drops.
    unsafe {
        check(ConvertSidToStringSidW(
            (*token.as_ptr().cast::<TOKEN_USER>()).User.Sid,
            &mut sid,
        ))?;
        let _sid = Local(sid.cast());
        let mut len = 0;
        while *sid.add(len) != 0 {
            len += 1;
        }
        let id = String::from_utf16(std::slice::from_raw_parts(sid, len))?;
        let rule = make_rule(&id)?;
        let sddl: Vec<_> = rule.encode_utf16().chain([0]).collect();
        check(ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        ))?;
    }
    Ok(Local(descriptor))
}

fn validate_package(package: &str) -> Result<()> {
    ensure!(
        package.starts_with("S-1-15-2-")
            && package[9..]
                .bytes()
                .all(|b| b.is_ascii_digit() || b == b'-')
            && package != ALL_PACKAGES,
        "invalid AppContainer SID"
    );
    Ok(())
}

fn descriptor(worker: Option<&str>) -> Result<Local> {
    user_descriptor(|id| {
        let rule = if worker == Some(ALL_PACKAGES) {
            // Non-inheritable read access to the empty probe file only.
            format!("O:{id}D:P(A;;FA;;;{id})(A;;GR;;;{ALL_PACKAGES})")
        } else if let Some(package) = worker {
            validate_package(package)?;
            // Only a freshly created staging directory receives inheritable
            // read/execute access for this one worker. Never modify existing ACLs.
            format!("O:{id}D:P(A;OICI;FA;;;{id})(A;OICI;GRGX;;;{package})")
        } else {
            format!("O:{id}D:P(A;;FA;;;{id})")
        };
        Ok(rule)
    })
}

pub(crate) fn private_display<T>(
    worker: &str,
    create: impl FnOnce(&SECURITY_ATTRIBUTES, &SECURITY_ATTRIBUTES) -> Result<T>,
) -> Result<T> {
    validate_package(worker)?;
    // A low mandatory label permits USER32 initialization on these two new
    // objects only. Never grant a package access to the caller's desktop.
    let descriptor = |rights: u32| {
        user_descriptor(|id| {
            Ok(format!(
                "O:{id}D:P(A;;GA;;;{id})(A;;{rights:#x};;;{worker})S:(ML;;NW;;;LW)"
            ))
        })
    };
    let station = descriptor(0x20327)?;
    let desktop = descriptor(0x201ff)?;
    create(&attributes(&station), &attributes(&desktop))
}

fn attributes(d: &Local) -> SECURITY_ATTRIBUTES {
    SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: d.0,
        bInheritHandle: 0,
    }
}

fn wide(path: &Path) -> Result<Vec<u16>> {
    let mut text: Vec<_> = path.as_os_str().encode_wide().collect();
    ensure!(!text.contains(&0), "invalid Windows path");
    text.push(0);
    Ok(text)
}

pub(super) fn create(path: &str) -> Result<()> {
    create_dir(Path::new(path), None)
}

pub(crate) fn create_dir(path: &Path, worker: Option<&str>) -> Result<()> {
    let d = descriptor(worker)?;
    let path = wide(path)?;
    // SAFETY: both inputs remain valid for the synchronous creation call.
    unsafe {
        check(CreateDirectoryW(path.as_ptr(), &attributes(&d)))?;
    }
    Ok(())
}

fn info(file: &File) -> Result<BY_HANDLE_FILE_INFORMATION> {
    let mut details = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the output points at a full writable structure.
    unsafe {
        check(GetFileInformationByHandle(
            file.as_raw_handle(),
            &mut details,
        ))?;
    }
    ensure!(
        details.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "journal cannot use reparse points"
    );
    Ok(details)
}

pub(crate) fn verify(file: &File, directory: bool) -> Result<()> {
    let details = info(file)?;
    ensure!(
        (details.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) == directory
            && (directory || details.nNumberOfLinks == 1),
        "invalid journal entry"
    );
    let token = user()?;
    let (mut owner, mut acl, mut descriptor) = (null_mut(), null_mut(), null_mut());
    let mut control = 0;
    let mut revision = 0;
    let mut entry = null_mut();
    // SAFETY: GetSecurityInfo owns all returned fields through descriptor.
    // Check validity, count and ACE layout before reading the inline SID.
    unsafe {
        let rc = GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut acl,
            null_mut(),
            &mut descriptor,
        );
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc as i32).into());
        }
        let _d = Local(descriptor);
        let sid = (*token.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        check(GetSecurityDescriptorControl(
            descriptor,
            &mut control,
            &mut revision,
        ))?;
        ensure!(
            !owner.is_null()
                && EqualSid(sid, owner) != 0
                && control & SE_DACL_PROTECTED != 0
                && !acl.is_null()
                && IsValidAcl(acl) != 0
                && (*acl).AceCount == 1,
            "expected a private journal created with journal init"
        );
        check(GetAce(acl, 0, &mut entry))?;
        let ace = entry.cast::<ACCESS_ALLOWED_ACE>();
        ensure!(
            u32::from((*ace).Header.AceType) == ACCESS_ALLOWED_ACE_TYPE
                && usize::from((*ace).Header.AceSize) >= size_of::<ACCESS_ALLOWED_ACE>()
                && u32::from((*ace).Header.AceFlags) & INHERIT_ONLY_ACE == 0
                && (*ace).Mask == FILE_ALL_ACCESS,
            "expected a single owner access rule"
        );
        let trustee = addr_of_mut!((*ace).SidStart).cast();
        ensure!(
            IsValidSid(trustee) != 0 && EqualSid(sid, trustee) != 0,
            "unexpected journal trustee"
        );
    }
    Ok(())
}

pub(crate) fn open_directory(path: &Path) -> Result<File> {
    Ok(OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?)
}

fn path_of(file: &impl AsRawHandle) -> Result<PathBuf> {
    let mut path = vec![0u16; 32768];
    // SAFETY: the supplied buffer length is in UTF-16 code units.
    let len = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            path.as_mut_ptr(),
            path.len() as u32,
            FILE_NAME_NORMALIZED,
        )
    } as usize;
    ensure!(len > 0 && len < path.len(), "cannot resolve journal path");
    Ok(PathBuf::from(OsString::from_wide(&path[..len])))
}

pub(crate) fn private(path: &str) -> Result<Dir> {
    let file = open_directory(Path::new(path))?;
    verify(&file, true)?;
    let canonical = path_of(&file)?;
    let name = canonical
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("expected UTF-8 workspace"))?;
    privacy::path(name)?;
    ensure!(
        matches!(canonical.components().next(),Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::VerbatimDisk(_))),
        "expected a local journal volume"
    );
    Ok(Dir::from_std_file(file))
}

pub(crate) fn directory_id(path: &Path, expected: Option<&Dir>) -> Result<(u32, u32, u32)> {
    let key = |f: &File| -> Result<_> {
        let m = info(f)?;
        Ok((m.dwVolumeSerialNumber, m.nFileIndexHigh, m.nFileIndexLow))
    };
    let id = key(&open_directory(path)?)?;
    if let Some(dir) = expected {
        ensure!(
            id == key(&dir.try_clone()?.into_std_file())?,
            "journal changed"
        );
    }
    Ok(id)
}

fn member(path: &Path, create: u32, d: &Local) -> Result<File> {
    let path = wide(path)?;
    // SAFETY: pointers remain valid for CreateFileW. Transfer ownership of
    // a successful handle to File exactly once, including error paths.
    let file = unsafe {
        let h = CreateFileW(
            path.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            &attributes(d),
            create,
            FILE_FLAG_OPEN_REPARSE_POINT,
            null_mut(),
        );
        if h == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error().into());
        }
        File::from_raw_handle(h)
    };
    Ok(file)
}

// An empty sentinel with a protected ACL. Unlike the executable it grants
// access to ALL APPLICATION PACKAGES, never to the worker's individual SID.
const ALL_PACKAGES: &str = "S-1-15-2-1";
pub(crate) fn package_probe(path: &Path) -> Result<()> {
    let d = descriptor(Some(ALL_PACKAGES))?;
    drop(member(path, CREATE_NEW, &d)?);
    Ok(())
}

fn open_member(path: &Path, create: u32) -> Result<File> {
    let file = member(path, create, &descriptor(None)?)?;
    verify(&file, false)?;
    Ok(file)
}
pub(crate) fn lock_file(root: &Dir) -> Result<File> {
    open_member(
        &path_of(root)?.join(".jialat-receipt-cache.lock"),
        OPEN_ALWAYS,
    )
}

pub(crate) fn publish(root: &Dir, target: &str, bytes: &[u8]) -> Result<()> {
    ensure!(
        (target.starts_with(".jialat-receipt-") || target.starts_with(".jialat-result-"))
            && target
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.')),
        "invalid journal name"
    );
    let path = path_of(root)?;
    let staging = path.join(format!(".jialat-stage-{:032x}", toolkit::nonce()?));
    let mut file = open_member(&staging, CREATE_NEW)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = written.map_err(anyhow::Error::from).and_then(|()| {
        let from = wide(&staging)?;
        let to = wide(&path.join(target))?;
        // SAFETY: same pinned directory, generated leaf names, no replace
        // or copy flag. Both NUL-terminated paths remain live for the call.
        unsafe {
            check(MoveFileExW(
                from.as_ptr(),
                to.as_ptr(),
                MOVEFILE_WRITE_THROUGH,
            ))?;
        }
        Ok(())
    });
    if result.is_err() {
        let _ = fs::remove_file(staging);
    }
    result
}
