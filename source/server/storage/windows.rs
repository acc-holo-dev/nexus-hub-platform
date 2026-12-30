use std::{
    fs::{self, File, OpenOptions},
    io,
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr::null_mut,
};

use windows_sys::Win32::{
    Foundation::*,
    Security::{Authorization::*, *},
    Storage::FileSystem::*,
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

fn denied() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "Нужны приватные права Windows ACL для каталога и файлов хранилища.",
    )
}

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

struct Descriptor(PSECURITY_DESCRIPTOR);

impl Drop for Descriptor {
    fn drop(&mut self) {
        // Дескриптор и все вложенные SID/ACL принадлежат одному блоку.
        unsafe { LocalFree(self.0) };
    }
}

// SID пользователя процесса, а не изменяемое имя из окружения.
fn with_user<T>(action: impl FnOnce(PSID) -> io::Result<T>) -> io::Result<T> {
    unsafe {
        let mut raw = null_mut();
        check(OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw))?;
        let token = OwnedHandle::from_raw_handle(raw);
        let mut bytes = 0;
        GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut bytes);
        if bytes < size_of::<TOKEN_USER>() as u32 {
            return Err(denied());
        }
        let mut buffer = vec![0usize; (bytes as usize).div_ceil(size_of::<usize>())];
        let info = buffer.as_mut_ptr().cast();
        check(GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            info,
            bytes,
            &mut bytes,
        ))?;
        // Выравнивание usize достаточно для TOKEN_USER. Буфер жив до возврата.
        action((*info.cast::<TOKEN_USER>()).User.Sid)
    }
}

pub(super) fn create(path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut name: Vec<u16> = path.as_os_str().encode_wide().collect();
    if name.contains(&0) {
        return Err(denied());
    }
    name.push(0);
    // Задаём защищённую DACL при создании, не меняя существующие разрешения.
    with_user(|user| unsafe {
        let mut text = null_mut();
        check(ConvertSidToStringSidW(user, &mut text))?;
        let mut len = 0;
        while *text.add(len) != 0 {
            len += 1;
        }
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text.cast());
        let acl = format!("D:P(A;OICI;FA;;;{sid})(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)");
        let sddl: Vec<_> = acl.encode_utf16().chain([0]).collect();
        let mut raw = null_mut();
        check(ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut raw,
            null_mut(),
        ))?;
        let descriptor = Descriptor(raw);
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: 0,
        };
        match check(CreateDirectoryW(name.as_ptr(), &attributes)) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            result => result,
        }
    })
}

pub(super) fn directory(path: &Path) -> io::Result<()> {
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    verify(&dir, true)
}

pub(super) fn read(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    verify(&file, false)?;
    Ok(file)
}

pub(super) fn verify(file: &File, directory: bool) -> io::Result<()> {
    let metadata = file.metadata()?;
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || metadata.is_dir() != directory
    {
        return Err(denied());
    }
    // Проверяем тот же дескриптор, по которому будем читать или писать данные.
    with_user(|user| unsafe {
        let mut owner = null_mut();
        let mut acl = null_mut();
        let mut raw = null_mut();
        let status = GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut acl,
            null_mut(),
            &mut raw,
        );
        if status != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        let descriptor = Descriptor(raw);
        if acl.is_null() || IsValidAcl(acl) == 0 || (*acl).AceCount == 0 {
            return Err(denied());
        }
        if directory {
            let mut control = 0;
            let mut revision = 0;
            check(GetSecurityDescriptorControl(
                descriptor.0,
                &mut control,
                &mut revision,
            ))?;
            if control & SE_DACL_PROTECTED == 0 {
                return Err(denied());
            }
        }
        let trusted = |sid: PSID| {
            !sid.is_null()
                && IsValidSid(sid) != 0
                && (EqualSid(sid, user) != 0
                    || IsWellKnownSid(sid, WinLocalSystemSid) != 0
                    || IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0)
        };
        if !trusted(owner) {
            return Err(denied());
        }
        for index in 0..u32::from((*acl).AceCount) {
            let mut raw = null_mut();
            check(GetAce(acl, index, &mut raw))?;
            let header = &*raw.cast::<ACE_HEADER>();
            // Только обычные ACCESS_ALLOWED_ACE (тип 0), включая наследуемые.
            let size = usize::from(header.AceSize);
            if header.AceType != 0 || size < size_of::<ACCESS_ALLOWED_ACE>() {
                return Err(denied());
            }
            let ace = raw.cast::<ACCESS_ALLOWED_ACE>();
            if !trusted((&raw mut (*ace).SidStart).cast()) {
                return Err(denied());
            }
        }
        Ok(())
    })
}
