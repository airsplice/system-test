//! What a running tool is using: from `/proc` on Linux, from the
//! system's process information on a Mac (type-checked, never run),
//! from the process itself on Windows (type-checked, never run).

#[cfg(target_os = "linux")]
use std::path::Path;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    /// Memory in use (resident), in MiB.
    pub memory: f64,
    /// Processor seconds used since it started.
    pub cpu_seconds: f64,
    pub threads: u64,
    pub open_files: u64,
}

#[cfg(any(target_os = "linux", test))]
/// The fields of `/proc/<pid>/stat` after the name, which may itself hold
/// spaces and brackets.
fn after_name(stat: &str) -> Option<Vec<&str>> {
    Some(stat.get(stat.rfind(')')? + 1..)?.split_whitespace().collect())
}

#[cfg(any(target_os = "linux", test))]
fn parse(stat: &str, ticks: f64, page: f64) -> Option<Usage> {
    let f = after_name(stat)?;
    // Counting from 1 as proc(5) does: utime 14, stime 15, threads 20, rss
    // 24. The first two fields are before `f`.
    let n = |i: usize| f.get(i - 3)?.parse::<f64>().ok();
    Some(Usage { memory: n(24)? * page / (1024.0 * 1024.0), cpu_seconds: (n(14)? + n(15)?) / ticks, threads: n(20)? as u64, open_files: 0 })
}

/// What process `pid` is using; none once it has gone.
#[cfg(target_os = "linux")]
pub fn usage(pid: u32) -> Option<Usage> {
    let dir = Path::new("/proc").join(pid.to_string());
    let stat = std::fs::read_to_string(dir.join("stat")).ok()?;
    // SAFETY: sysconf with valid names only reads.
    let (ticks, page) = unsafe { (libc::sysconf(libc::_SC_CLK_TCK) as f64, libc::sysconf(libc::_SC_PAGESIZE) as f64) };
    let mut u = parse(&stat, ticks, page)?;
    u.open_files = std::fs::read_dir(dir.join("fd")).map_or(0, |d| d.count() as u64);
    Some(u)
}

/// Whether process `pid` draws with Mesa's software Vulkan driver, as the
/// tools do on a computer with no GPU: it has the driver's own threads,
/// which are named `llvmpipe-0` and up. The driver's library says
/// nothing, since every installed driver is loaded to be asked what it
/// has.
#[cfg(target_os = "linux")]
pub fn draws_in_software(pid: u32) -> bool {
    let Ok(tasks) = std::fs::read_dir(Path::new("/proc").join(pid.to_string()).join("task")) else { return false };
    tasks.flatten().any(|t| std::fs::read_to_string(t.path().join("comm")).is_ok_and(|name| name.starts_with("llvmpipe")))
}

/// Only Linux has the software driver.
#[cfg(not(target_os = "linux"))]
pub fn draws_in_software(_pid: u32) -> bool {
    false
}

/// What the system clock's ticks are in nanoseconds, as a fraction.
#[cfg(target_os = "macos")]
#[repr(C)]
struct Timebase {
    numer: u32,
    denom: u32,
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn mach_timebase_info(info: *mut Timebase) -> libc::c_int;
}

/// What process `pid` is using; none once it has gone.
#[cfg(target_os = "macos")]
pub fn usage(pid: u32) -> Option<Usage> {
    /// PROC_PIDLISTFDS, and the size of one entry of what it lists.
    const LIST_FILES: libc::c_int = 1;
    const ONE_FILE: libc::c_int = 8;
    // SAFETY: each call is given a buffer of the size it is told, or
    // none and a size of 0 to ask how much there is.
    unsafe {
        let mut info: libc::proc_taskinfo = std::mem::zeroed();
        let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
        if libc::proc_pidinfo(pid as libc::c_int, libc::PROC_PIDTASKINFO, 0, (&raw mut info).cast(), size) != size {
            return None;
        }
        // Times are in the clock's own ticks, which are not nanoseconds
        // on Apple's processors.
        let mut base = Timebase { numer: 1, denom: 1 };
        mach_timebase_info(&mut base);
        let nanos = (info.pti_total_user + info.pti_total_system) as f64 * base.numer as f64 / base.denom.max(1) as f64;
        // Asked with no buffer it says how much room the list could
        // need, which is the size of the process's table of files and
        // moves in steps (45, 70, 84 entries) however many are open.
        // Filled into a buffer of that size it says how many there are.
        let room = libc::proc_pidinfo(pid as libc::c_int, LIST_FILES, 0, std::ptr::null_mut(), 0).max(0);
        let mut list = vec![0u8; room as usize];
        let files = if room > 0 { libc::proc_pidinfo(pid as libc::c_int, LIST_FILES, 0, list.as_mut_ptr().cast(), room).max(0) / ONE_FILE } else { 0 };
        Some(Usage { memory: info.pti_resident_size as f64 / (1024.0 * 1024.0), cpu_seconds: nanos / 1e9, threads: info.pti_threadnum as u64, open_files: files as u64 })
    }
}

/// What process `pid` is using; none once it has gone. Memory is its
/// working set, and open files are its handles: files, and with them
/// the sockets, threads, events and registry keys it holds.
#[cfg(target_os = "windows")]
pub fn usage(pid: u32) -> Option<Usage> {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE, STILL_ACTIVE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next};
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, GetProcessHandleCount, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    /// A FILETIME in seconds: it counts tenths of a microsecond.
    fn seconds(t: FILETIME) -> f64 {
        (((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64) as f64 / 1e7
    }
    // SAFETY: each call is given a structure of the size it is told, and
    // both handles opened here are closed here.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let read = (|| {
            // A process that has ended can still be opened for as long
            // as anyone holds a handle to it, as the rig does to a tool.
            let mut code = 0u32;
            if GetExitCodeProcess(process, &mut code) == 0 || code != STILL_ACTIVE as u32 {
                return None;
            }
            let mut memory: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
            memory.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            if K32GetProcessMemoryInfo(process, &mut memory, memory.cb) == 0 {
                return None;
            }
            let none = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
            let (mut made, mut ended, mut kernel, mut user) = (none, none, none, none);
            if GetProcessTimes(process, &mut made, &mut ended, &mut kernel, &mut user) == 0 {
                return None;
            }
            let mut handles = 0u32;
            GetProcessHandleCount(process, &mut handles);
            Some(Usage { memory: memory.WorkingSetSize as f64 / (1024.0 * 1024.0), cpu_seconds: seconds(kernel) + seconds(user), threads: 0, open_files: handles as u64 })
        })();
        CloseHandle(process);
        let mut u = read?;
        // The snapshot lists every thread on the computer, whatever
        // process is named: those of this one are counted out of it.
        let threads = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if threads != INVALID_HANDLE_VALUE {
            let mut entry: THREADENTRY32 = std::mem::zeroed();
            entry.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
            let mut more = Thread32First(threads, &mut entry) != 0;
            while more {
                if entry.th32OwnerProcessID == pid {
                    u.threads += 1;
                }
                more = Thread32Next(threads, &mut entry) != 0;
            }
            CloseHandle(threads);
        }
        Some(u)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stat_line_is_read_past_a_name_with_spaces_and_brackets() {
        let stat = "4242 (air (splice) x) S 1 4242 4242 0 -1 4194304 100 0 0 0 250 50 0 0 20 0 7 0 1000 123456789 2560 18446744073709551615 1 1 0 0 0 0 0 0 0 0 0 0 17 3 0 0 0 0 0";
        let u = parse(stat, 100.0, 4096.0).unwrap();
        assert_eq!((u.cpu_seconds, u.threads), (3.0, 7));
        assert_eq!(u.memory, 10.0);
    }

    #[test]
    fn this_process_is_using_something() {
        let u = usage(std::process::id()).unwrap();
        assert!(u.memory > 0.5 && u.threads >= 1 && u.open_files >= 3);
        assert_eq!(usage(u32::MAX - 7), None);
    }
}
