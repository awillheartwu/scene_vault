//! Process ownership is deliberately independent of the performance monitor.
//! Dropping tracking handles must never terminate a user's game.
use std::path::Path;

pub struct ActivitySample {
    pub system_idle_ms: u32,
    pub game_in_foreground: bool,
}

#[cfg(not(windows))]
pub use portable::TrackedGame;
#[cfg(windows)]
pub use windows::TrackedGame;

#[cfg(not(windows))]
mod portable {
    use super::*;

    pub struct TrackedGame {
        child: Option<std::process::Child>,
        pid: u32,
    }

    impl TrackedGame {
        pub fn spawn(executable: &Path, root: &Path) -> std::io::Result<Self> {
            let child = std::process::Command::new(executable)
                .current_dir(root)
                .spawn()?;
            crate::services::process_resource_service::register_external_game(&child);
            Ok(Self {
                pid: child.id(),
                child: Some(child),
            })
        }

        pub fn pid(&self) -> u32 {
            self.pid
        }
        pub fn mode(&self) -> &'static str {
            "child_wait"
        }
        pub fn sample_activity(&mut self) -> Option<ActivitySample> {
            None
        }
        pub fn is_alive(&mut self) -> std::io::Result<bool> {
            match self.child.as_mut() {
                Some(child) => Ok(child.try_wait()?.is_none()),
                None => Ok(false),
            }
        }
    }

    impl Drop for TrackedGame {
        fn drop(&mut self) {
            // Child::drop never kills, but does not reap either. A detached
            // waiter owns the child after manual stop or a failed DB insertion.
            if let Some(mut child) = self.child.take() {
                if !matches!(child.try_wait(), Ok(Some(_))) {
                    if let Err(error) = std::thread::Builder::new()
                        .name("play-session-reaper".into())
                        .spawn(move || {
                            let _ = child.wait();
                        })
                    {
                        crate::services::log_service::warn(
                            "play_session.detach",
                            error.to_string(),
                        );
                    }
                }
            }
        }
    }
}

#[cfg(windows)]
mod windows {
    use super::*;
    use crate::services::{log_service, process_resource_service};
    use std::{
        collections::HashMap,
        ffi::c_void,
        io,
        mem::{size_of, zeroed},
        os::windows::ffi::OsStrExt,
        ptr,
    };
    use windows_sys::Win32::{
        Foundation::{
            CloseHandle, GetLastError, ERROR_MORE_DATA, ERROR_NO_MORE_FILES, FILETIME, HANDLE,
            INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
        },
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
                TH32CS_SNAPPROCESS,
            },
            JobObjects::{
                AssignProcessToJobObject, JobObjectBasicProcessIdList, QueryInformationJobObject,
                JOBOBJECT_BASIC_PROCESS_ID_LIST,
            },
            Threading::{
                GetProcessTimes, OpenProcess, ResumeThread, WaitForSingleObject, CREATE_SUSPENDED,
                PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
                STARTUPINFOW,
            },
        },
    };

    // windows-sys gates these two entrypoints on Win32_Security, although
    // default (NULL) security attributes need no security APIs. Keep the exact
    // Win32 ABI here rather than enabling another dependency feature.
    #[repr(C)]
    struct SecurityAttributes {
        length: u32,
        security_descriptor: *mut c_void,
        inherit_handle: i32,
    }
    #[repr(C)]
    struct LastInputInfo {
        cb_size: u32,
        dw_time: u32,
    }
    #[link(name = "user32")]
    extern "system" {
        fn GetLastInputInfo(info: *mut LastInputInfo) -> i32;
        fn GetForegroundWindow() -> *mut c_void;
        fn GetWindowThreadProcessId(window: *mut c_void, process_id: *mut u32) -> u32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetTickCount() -> u32;
        fn CreateProcessW(
            application: *const u16,
            command_line: *mut u16,
            process_attributes: *const SecurityAttributes,
            thread_attributes: *const SecurityAttributes,
            inherit_handles: i32,
            flags: u32,
            environment: *const c_void,
            directory: *const u16,
            startup: *const STARTUPINFOW,
            information: *mut PROCESS_INFORMATION,
        ) -> i32;
        fn CreateJobObjectW(attributes: *const SecurityAttributes, name: *const u16) -> HANDLE;
    }

    struct OwnedHandle(HANDLE);
    // An owned kernel handle can move across threads; only the tracker uses it.
    unsafe impl Send for OwnedHandle {}
    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    struct SuspendedThread(OwnedHandle);
    impl Drop for SuspendedThread {
        fn drop(&mut self) {
            // Also runs on every error path after CreateProcessW succeeds.
            if unsafe { ResumeThread(self.0 .0) } == u32::MAX {
                log_service::warn(
                    "play_session.resume",
                    io::Error::last_os_error().to_string(),
                );
            }
        }
    }

    struct Identity {
        handle: OwnedHandle,
        created: u64,
    }
    fn ticks(time: FILETIME) -> u64 {
        (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
    }
    fn times(handle: HANDLE) -> io::Result<(u64, u64)> {
        let (mut creation, mut exit, mut kernel, mut user) =
            unsafe { (zeroed(), zeroed(), zeroed(), zeroed()) };
        if unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok((ticks(creation), ticks(exit)))
    }
    fn live(handle: HANDLE) -> io::Result<bool> {
        match unsafe { WaitForSingleObject(handle, 0) } {
            WAIT_OBJECT_0 => Ok(false),
            WAIT_TIMEOUT => Ok(true),
            _ => Err(io::Error::last_os_error()),
        }
    }
    fn wide(path: &Path) -> io::Result<Vec<u16>> {
        let mut value: Vec<u16> = path.as_os_str().encode_wide().collect();
        if value.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "path contains NUL",
            ));
        }
        value.push(0);
        Ok(value)
    }

    pub struct TrackedGame {
        pid: u32,
        job: Option<OwnedHandle>,
        known: HashMap<u32, Identity>,
    }
    impl TrackedGame {
        pub fn spawn(executable: &Path, root: &Path) -> io::Result<Self> {
            let application = wide(executable)?;
            let directory = wide(root)?;
            // argv[0] is the only argument. Windows paths cannot contain a quote;
            // quoting the entire absolute filename handles spaces and Unicode.
            if application.contains(&(b'"' as u16)) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "executable contains quote",
                ));
            }
            let mut command = vec![b'"' as u16];
            command.extend_from_slice(&application[..application.len() - 1]);
            command.extend([b'"' as u16, 0]);
            let mut startup: STARTUPINFOW = unsafe { zeroed() };
            startup.cb = size_of::<STARTUPINFOW>() as u32;
            let mut pi: PROCESS_INFORMATION = unsafe { zeroed() };
            if unsafe {
                CreateProcessW(
                    application.as_ptr(),
                    command.as_mut_ptr(),
                    ptr::null(),
                    ptr::null(),
                    0,
                    CREATE_SUSPENDED,
                    ptr::null(),
                    directory.as_ptr(),
                    &startup,
                    &mut pi,
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            let process = OwnedHandle(pi.hProcess);
            let thread = SuspendedThread(OwnedHandle(pi.hThread));
            let created = times(process.0)?.0;
            let raw_job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
            let job = if raw_job.is_null() {
                log_service::warn(
                    "play_session.job_fallback",
                    io::Error::last_os_error().to_string(),
                );
                None
            } else {
                let job = OwnedHandle(raw_job);
                // Never configure limits: in particular, closing this job must
                // NEVER kill its processes (including when Scene Vault exits).
                if unsafe { AssignProcessToJobObject(job.0, process.0) } == 0 {
                    log_service::warn(
                        "play_session.job_fallback",
                        io::Error::last_os_error().to_string(),
                    );
                    None // closes only the job handle
                } else {
                    Some(job)
                }
            };
            process_resource_service::register_external_game_raw(pi.dwProcessId, process.0);
            let mut known = HashMap::new();
            known.insert(
                pi.dwProcessId,
                Identity {
                    handle: process,
                    created,
                },
            );
            drop(thread); // Resume first, then CloseHandle, including on errors above.
            Ok(Self {
                pid: pi.dwProcessId,
                job,
                known,
            })
        }
        pub fn pid(&self) -> u32 {
            self.pid
        }
        pub fn mode(&self) -> &'static str {
            if self.job.is_some() {
                "job_object"
            } else {
                "process_tree"
            }
        }
        pub fn is_alive(&mut self) -> io::Result<bool> {
            if let Some(job) = &self.job {
                return Ok(!job_pids(job.0)?.is_empty());
            }
            self.tree_alive()
        }
        pub fn sample_activity(&mut self) -> Option<ActivitySample> {
            let mut info = LastInputInfo {
                cb_size: size_of::<LastInputInfo>() as u32,
                dw_time: 0,
            };
            if unsafe { GetLastInputInfo(&mut info) } == 0 {
                return None;
            }
            let system_idle_ms = unsafe { GetTickCount() }.wrapping_sub(info.dw_time);
            let window = unsafe { GetForegroundWindow() };
            let mut fg_pid = 0;
            if !window.is_null() && unsafe { GetWindowThreadProcessId(window, &mut fg_pid) } == 0 {
                return None;
            }
            let game_in_foreground = if let Some(job) = &self.job {
                fg_pid != 0 && job_pids(job.0).ok()?.contains(&fg_pid)
            } else {
                self.tree_alive().ok()?;
                fg_pid != 0
                    && self
                        .known
                        .get(&fg_pid)
                        .map(|identity| live(identity.handle.0))
                        .transpose()
                        .ok()?
                        .unwrap_or(false)
            };
            Some(ActivitySample {
                system_idle_ms,
                game_in_foreground,
            })
        }
        fn tree_alive(&mut self) -> io::Result<bool> {
            let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
            if raw == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            let snapshot = OwnedHandle(raw);
            let mut entry: PROCESSENTRY32W = unsafe { zeroed() };
            entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            let mut entries = Vec::new();
            let mut present = unsafe { Process32FirstW(snapshot.0, &mut entry) } != 0;
            while present {
                entries.push((entry.th32ProcessID, entry.th32ParentProcessID));
                present = unsafe { Process32NextW(snapshot.0, &mut entry) } != 0;
            }
            if unsafe { GetLastError() } != ERROR_NO_MORE_FILES {
                return Err(io::Error::last_os_error());
            }
            // Retain discovered descendants even after their launcher exits.
            // Retained handles freeze PID identity. Parent exit time bounds
            // prevent attaching unrelated children of a recycled parent PID.
            loop {
                let mut added = false;
                for &(pid, parent_pid) in &entries {
                    if self.known.contains_key(&pid) {
                        continue;
                    }
                    let Some(parent) = self.known.get(&parent_pid) else {
                        continue;
                    };
                    let (_, parent_exit) = times(parent.handle.0)?;
                    let raw = unsafe {
                        OpenProcess(
                            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                            0,
                            pid,
                        )
                    };
                    if raw.is_null() {
                        continue;
                    }
                    let handle = OwnedHandle(raw);
                    let Ok((created, _)) = times(handle.0) else {
                        continue;
                    };
                    if created < parent.created || (parent_exit != 0 && created > parent_exit) {
                        continue;
                    }
                    self.known.insert(pid, Identity { handle, created });
                    added = true;
                }
                if !added {
                    break;
                }
            }
            for process in self.known.values() {
                if live(process.handle.0)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
    }

    fn job_pids(job: HANDLE) -> io::Result<Vec<u32>> {
        // usize allocation guarantees alignment for the trailing PID array on
        // both Win32 and Win64. The first two fields are DWORD counters.
        let mut buffer = vec![0usize; 32];
        loop {
            let bytes = u32::try_from(buffer.len() * size_of::<usize>())
                .map_err(|_| io::Error::other("job process list is too large"))?;
            let success = unsafe {
                QueryInformationJobObject(
                    job,
                    JobObjectBasicProcessIdList,
                    buffer.as_mut_ptr().cast(),
                    bytes,
                    ptr::null_mut(),
                )
            };
            let list = buffer.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>();
            if success != 0 {
                let count = unsafe { (*list).NumberOfProcessIdsInList } as usize;
                let capacity = buffer.len() - 2 * size_of::<u32>() / size_of::<usize>();
                if count > capacity {
                    return Err(io::Error::other("invalid job process list length"));
                }
                let pids =
                    unsafe { std::slice::from_raw_parts((*list).ProcessIdList.as_ptr(), count) };
                return Ok(pids.iter().map(|pid| *pid as u32).collect());
            }
            if unsafe { GetLastError() } != ERROR_MORE_DATA {
                return Err(io::Error::last_os_error());
            }
            let needed = unsafe { (*list).NumberOfAssignedProcesses } as usize;
            buffer.resize(buffer.len().saturating_mul(2).max(needed + 2), 0);
        }
    }
}
