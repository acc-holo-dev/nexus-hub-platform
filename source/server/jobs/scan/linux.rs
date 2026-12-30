use std::io;

use libc::{sock_filter, sock_fprog};

use super::{CPU_SECONDS, MEMORY};

#[cfg(target_arch = "x86_64")]
const AUDIT_ARCH: u32 = 0xc000003e;
#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
const AUDIT_ARCH: u32 = 0xc00000b7;
#[cfg(not(any(
    target_arch = "x86_64",
    all(target_arch = "aarch64", target_endian = "little")
)))]
const AUDIT_ARCH: u32 = 0;

fn check(status: libc::c_long) -> io::Result<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn instruction(code: u16, k: u32, skip: u8) -> sock_filter {
    sock_filter {
        code,
        jt: 0,
        jf: skip,
        k,
    }
}

pub(super) fn enter() -> io::Result<()> {
    if AUDIT_ARCH == 0 {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let memory = libc::rlimit {
        rlim_cur: MEMORY as _,
        rlim_max: MEMORY as _,
    };
    let cpu = libc::rlimit {
        rlim_cur: CPU_SECONDS as _,
        rlim_max: CPU_SECONDS as _,
    };
    let zero = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // cBPF: смещения полей arch и nr в seccomp_data. Чужой ABI запрещён.
    const LOAD: u16 = 0x20;
    const EQ: u16 = 0x15;
    const RET: u16 = 0x06;
    let mut filter = vec![
        instruction(LOAD, 4, 0),
        sock_filter {
            code: EQ,
            jt: 1,
            jf: 0,
            k: AUDIT_ARCH,
        },
        instruction(RET, libc::SECCOMP_RET_KILL_PROCESS, 0),
        instruction(LOAD, 0, 0),
    ];
    for syscall in [
        libc::SYS_read,
        libc::SYS_write,
        libc::SYS_close,
        libc::SYS_brk,
        libc::SYS_mmap,
        libc::SYS_munmap,
        libc::SYS_mremap,
        libc::SYS_mprotect,
        libc::SYS_madvise,
        libc::SYS_futex,
        libc::SYS_getrandom,
        libc::SYS_clock_gettime,
        libc::SYS_rt_sigreturn,
        libc::SYS_sigaltstack,
        libc::SYS_exit,
        libc::SYS_exit_group,
    ] {
        filter.push(instruction(EQ, syscall as u32, 1));
        filter.push(instruction(RET, libc::SECCOMP_RET_ALLOW, 0));
    }
    let deny = libc::SECCOMP_RET_ERRNO | libc::EPERM as u32;
    filter.push(instruction(RET, deny, 0));
    let program = sock_fprog {
        len: filter.len() as u16,
        filter: filter.as_mut_ptr(),
    };
    // SAFETY: процесс однопоточный. Все структуры живут до возврата из ядра.
    // После закрытия лишних дескрипторов остаются только каналы и /dev/null.
    unsafe {
        check(libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 0u32))?;
        check(libc::setrlimit(libc::RLIMIT_CORE, &zero).into())?;
        check(libc::setrlimit(libc::RLIMIT_AS, &memory).into())?;
        check(libc::setrlimit(libc::RLIMIT_CPU, &cpu).into())?;
        check(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0).into())?;
        check(libc::syscall(
            libc::SYS_seccomp,
            libc::SECCOMP_SET_MODE_FILTER,
            0,
            &program,
        ))
    }
}
