use std::{
    env, fs, io,
    mem::{size_of, size_of_val},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    time::{Duration, Instant},
};

use windows_sys::Win32::{
    Foundation::*,
    Security::{Authorization::*, Isolation::*, *},
    Storage::FileSystem::CreateDirectoryW,
    System::{Console::*, JobObjects::*, Threading::*},
};

use super::{CPU_SECONDS, MEMORY};

#[track_caller]
fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        let error = io::Error::last_os_error();
        let line = std::panic::Location::caller().line();
        Err(io::Error::other(format!("Win32 line {line}, {error}")))
    } else {
        Ok(())
    }
}

fn wide(value: &Path) -> Vec<u16> {
    value.as_os_str().encode_wide().chain([0]).collect()
}

struct Sid(PSID, Vec<u16>);

impl Drop for Sid {
    fn drop(&mut self) {
        unsafe {
            FreeSid(self.0);
            DeleteAppContainerProfile(self.1.as_ptr());
        }
    }
}

struct Image(PathBuf);

impl Drop for Image {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0.join("scan.exe"));
        let _ = fs::remove_dir(&self.0);
    }
}

// Копия в отдельном каталоге не требует выдавать контейнеру доступ к проекту.
// DACL задаётся при создании. В каталоге нет конфигурации, DLL и данных сайта.
fn image(name: &str, sid: &Sid) -> io::Result<Image> {
    let path = env::current_dir()?.join(name);
    unsafe {
        let mut text = null_mut();
        check(ConvertSidToStringSidW(sid.0, &mut text))?;
        let mut len = 0;
        while *text.add(len) != 0 {
            len += 1;
        }
        let id = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text.cast());
        let acl = format!("D:P(A;OICI;FA;;;OW)(A;OICI;FA;;;SY)(A;OICI;GRGX;;;{id})");
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            ..Default::default()
        };
        check(ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide(Path::new(&acl)).as_ptr(),
            SDDL_REVISION_1,
            &mut attributes.lpSecurityDescriptor,
            null_mut(),
        ))?;
        let result = check(CreateDirectoryW(wide(&path).as_ptr(), &attributes));
        LocalFree(attributes.lpSecurityDescriptor);
        result?;
    }
    let dir = Image(path);
    let mut source = fs::File::open(env::current_exe()?)?;
    let mut target = fs::File::create_new(dir.0.join("scan.exe"))?;
    io::copy(&mut source, &mut target)?;
    Ok(dir)
}

fn job() -> io::Result<OwnedHandle> {
    let limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
        BasicLimitInformation: JOBOBJECT_BASIC_LIMIT_INFORMATION {
            LimitFlags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
                | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
                | JOB_OBJECT_LIMIT_PROCESS_TIME
                | JOB_OBJECT_LIMIT_PROCESS_MEMORY,
            ActiveProcessLimit: 1,
            PerProcessUserTimeLimit: (CPU_SECONDS * 10_000_000) as i64,
            ..Default::default()
        },
        ProcessMemoryLimit: MEMORY,
        ..Default::default()
    };
    unsafe {
        let raw = CreateJobObjectW(null(), null());
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = OwnedHandle::from_raw_handle(raw);
        check(SetInformationJobObject(
            raw,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        ))?;
        Ok(job)
    }
}

struct Attributes(Vec<usize>);

impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.0.as_mut_ptr().cast()) };
    }
}

fn cpu_ticks(process: &OwnedHandle) -> io::Result<u64> {
    let mut created = FILETIME::default();
    let mut exited = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: дескриптор открыт до возврата, выходные буферы независимы.
    unsafe {
        check(GetProcessTimes(
            process.as_raw_handle(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        ))?;
    }
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    Ok(ticks(kernel) + ticks(user))
}

// Windows проверяет пользовательское время Job периодически. Дополнительно
// ограничиваем сумму времени ядра и приложения, включая последний интервал.
fn supervise(process: &OwnedHandle, job: &OwnedHandle, probe: bool) -> io::Result<u32> {
    let start = Instant::now();
    let handle = process.as_raw_handle();
    let budget = CPU_SECONDS * 10_000_000;
    loop {
        // SAFETY: посредник удерживает оба дескриптора на протяжении ожидания.
        let finished = match unsafe { WaitForSingleObject(handle, 50) } {
            WAIT_OBJECT_0 => true,
            WAIT_TIMEOUT => false,
            _ => return Err(io::Error::last_os_error()),
        };
        let exhausted = cpu_ticks(process)? >= budget;
        let expired = start.elapsed() >= Duration::from_secs(25);
        if !finished {
            if !exhausted && !expired {
                continue;
            }
            unsafe {
                check(TerminateJobObject(job.as_raw_handle(), 1))?;
                if WaitForSingleObject(handle, 1_000) != WAIT_OBJECT_0 {
                    return Err(io::ErrorKind::TimedOut.into());
                }
            }
        }
        if expired {
            return Err(io::ErrorKind::TimedOut.into());
        }
        if probe {
            eprintln!("cpu_ms={}", cpu_ticks(process)? / 10_000);
        }
        if exhausted {
            return Ok(1);
        }
        let mut code = 0;
        unsafe { check(GetExitCodeProcess(handle, &mut code))? };
        return Ok(code);
    }
}

// Посредник не читает stdin. Ядро применяет Job и AppContainer одновременно
// при создании процесса. Дескриптор Job остаётся только у посредника.
pub(super) fn launch(probe: bool) -> io::Result<()> {
    let name = format!("Nexus.Scan.{}", uuid::Uuid::now_v7().simple());
    let mut raw = null_mut();
    let profile = wide(Path::new(&name));
    let hr = unsafe {
        CreateAppContainerProfile(
            profile.as_ptr(),
            profile.as_ptr(),
            profile.as_ptr(),
            null(),
            0,
            &mut raw,
        )
    };
    if hr < 0 {
        return Err(io::Error::other(format!("AppContainer HRESULT {hr:#x}")));
    }
    let sid = Sid(raw, profile);
    let dir = image(&name, &sid)?;
    let executable = wide(&dir.0.join("scan.exe"));
    let mut command = wide(Path::new(if probe {
        "scan.exe __scan-contained-probe"
    } else {
        "scan.exe __scan-contained"
    }));
    // CreateProcessW использует LOCALAPPDATA именно из блока дочернего
    // процесса для построения частных путей AppContainer. Не наследуем PATH.
    let mut environment = Vec::new();
    for key in ["LOCALAPPDATA", "SystemRoot"] {
        let value = env::var_os(key).ok_or(io::ErrorKind::NotFound)?;
        environment.extend(key.encode_utf16());
        environment.push(b'=' as u16);
        environment.extend(value.encode_wide());
        environment.push(0);
    }
    environment.push(0);
    let job = job()?;
    let jobs = [job.as_raw_handle()];
    let caps = SECURITY_CAPABILITIES {
        AppContainerSid: sid.0,
        ..Default::default()
    };
    // SAFETY: буферы, SID, массивы и дескрипторы действуют до удаления списка.
    // Единственные наследуемые объекты — два канала и NUL.
    let status = unsafe {
        let handles = [
            GetStdHandle(STD_INPUT_HANDLE),
            GetStdHandle(STD_OUTPUT_HANDLE),
            GetStdHandle(STD_ERROR_HANDLE),
        ];
        for handle in handles {
            check(SetHandleInformation(
                handle,
                HANDLE_FLAG_INHERIT,
                HANDLE_FLAG_INHERIT,
            ))?;
        }
        let mut size = 0;
        InitializeProcThreadAttributeList(null_mut(), 3, 0, &mut size);
        if size == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buffer = vec![0usize; size.div_ceil(size_of::<usize>())];
        let list = buffer.as_mut_ptr().cast();
        check(InitializeProcThreadAttributeList(list, 3, 0, &mut size))?;
        let _attributes = Attributes(buffer);
        for (key, data, length) in [
            (
                PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
                (&raw const caps).cast(),
                size_of_val(&caps),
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
        ] {
            check(UpdateProcThreadAttribute(
                list,
                0,
                key as usize,
                data,
                length,
                null_mut(),
                null(),
            ))?;
        }
        let startup = STARTUPINFOEXW {
            StartupInfo: STARTUPINFOW {
                cb: size_of::<STARTUPINFOEXW>() as u32,
                dwFlags: STARTF_USESTDHANDLES,
                hStdInput: handles[0],
                hStdOutput: handles[1],
                hStdError: handles[2],
                ..Default::default()
            },
            lpAttributeList: list,
        };
        let mut info = PROCESS_INFORMATION::default();
        check(CreateProcessW(
            executable.as_ptr(),
            command.as_mut_ptr(),
            null(),
            null(),
            1,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
            environment.as_ptr().cast(),
            wide(&dir.0).as_ptr(),
            &startup.StartupInfo,
            &mut info,
        ))?;
        let _thread = OwnedHandle::from_raw_handle(info.hThread);
        let process = OwnedHandle::from_raw_handle(info.hProcess);
        supervise(&process, &job, probe)?
    };
    drop(job);
    drop(dir);
    drop(sid);
    std::process::exit(status as i32)
}

pub(super) fn verify() -> io::Result<()> {
    let mut container: u32 = 0;
    let mut length = 0;
    let mut in_job = 0;
    unsafe {
        let mut raw = null_mut();
        check(OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw))?;
        let token = OwnedHandle::from_raw_handle(raw);
        check(GetTokenInformation(
            token.as_raw_handle(),
            TokenIsAppContainer,
            (&raw mut container).cast(),
            size_of_val(&container) as u32,
            &mut length,
        ))?;
        check(IsProcessInJob(GetCurrentProcess(), null_mut(), &mut in_job))?;
    }
    if container != 1 || in_job == 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}
