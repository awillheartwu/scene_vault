use chrono::{SecondsFormat, Utc};

use crate::models::resource::{ProcessResourceGroup, ProcessResourceStatus};

/// The dev launcher pins its build tools. Only the application restores the
/// system mask before spawning runtime threads or WebView/Python children.
pub fn restore_dev_runtime_affinity() -> std::io::Result<Option<(usize, usize)>> {
    if std::env::var("SCENE_VAULT_DEV_RESTORE_AFFINITY").as_deref() != Ok("1") {
        return Ok(None);
    }
    std::env::remove_var("SCENE_VAULT_DEV_RESTORE_AFFINITY");
    #[cfg(windows)]
    {
        platform::restore_runtime_affinity()
    }
    #[cfg(not(windows))]
    {
        Ok(None)
    }
}

pub fn register_external_game(child: &std::process::Child) {
    platform::register_external_game(child);
}

#[cfg(windows)]
pub fn register_external_game_raw(pid: u32, handle: *mut std::ffi::c_void) {
    platform::register_external_game_raw(pid, handle);
}

pub fn sample() -> ProcessResourceStatus {
    platform::sample()
}

pub fn sample_for_monitor() -> (ProcessResourceStatus, Option<ProcessResourceGroup>) {
    platform::sample_for_monitor()
}

pub fn monitor_details() -> serde_json::Value {
    platform::monitor_details()
}

#[cfg(not(windows))]
mod platform {
    use super::*;

    pub fn register_external_game(_child: &std::process::Child) {}

    pub fn sample_for_monitor() -> (ProcessResourceStatus, Option<ProcessResourceGroup>) {
        (sample(), None)
    }

    pub fn monitor_details() -> serde_json::Value {
        serde_json::json!({ "supported": false })
    }

    pub fn sample() -> ProcessResourceStatus {
        ProcessResourceStatus {
            captured_at: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
            approximate: true,
            logical_processors: std::thread::available_parallelism()
                .map(|value| value.get() as u32)
                .unwrap_or(1),
            groups: vec![ProcessResourceGroup {
                role: "rust".to_owned(),
                process_count: 1,
                pids: vec![std::process::id()],
                cpu_percent: None,
                working_set_bytes: 0,
                peak_working_set_bytes: 0,
                private_bytes: None,
            }],
            total_cpu_percent: None,
            total_working_set_bytes: 0,
            total_private_bytes: None,
        }
    }
}

#[cfg(windows)]
mod platform {
    use std::{
        collections::{BTreeMap, HashMap, HashSet},
        mem::{size_of, zeroed},
        os::windows::io::AsRawHandle,
        sync::{Mutex, OnceLock},
        time::Instant,
    };

    use windows_sys::Win32::{
        Foundation::{
            CloseHandle, GetLastError, ERROR_NO_MORE_FILES, FILETIME, HANDLE, INVALID_HANDLE_VALUE,
            WAIT_OBJECT_0, WAIT_TIMEOUT,
        },
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
                TH32CS_SNAPPROCESS,
            },
            ProcessStatus::{
                GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
            },
            SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
            Threading::{
                GetCurrentProcess, GetProcessAffinityMask, GetProcessHandleCount, GetProcessTimes,
                OpenProcess, SetProcessAffinityMask, WaitForSingleObject,
                PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
                PROCESS_VM_READ,
            },
        },
    };

    use super::*;

    #[derive(Clone)]
    struct ProcessEntry {
        pid: u32,
        parent_pid: u32,
        name: String,
        threads: u32,
    }

    #[derive(Clone, Copy)]
    struct CpuSample {
        creation_ticks: u64,
        cpu_ticks: u64,
        observed_at: Instant,
    }

    #[derive(Default)]
    struct Aggregate {
        pids: Vec<u32>,
        cpu: Vec<f64>,
        working_set: u64,
        peak_working_set: u64,
        private_bytes: u64,
        measured_count: usize,
    }

    static CPU_SAMPLES: OnceLock<Mutex<HashMap<u32, CpuSample>>> = OnceLock::new();
    static MONITOR_CPU_SAMPLES: OnceLock<Mutex<HashMap<u32, CpuSample>>> = OnceLock::new();
    /// PIDs of external games launched via `game_launch_service`, paired with
    /// their Windows creation timestamp to guard against PID reuse.
    static EXTERNAL_GAME_PIDS: OnceLock<Mutex<HashMap<u32, u64>>> = OnceLock::new();

    pub fn register_external_game(child: &std::process::Child) {
        register_external_game_raw(child.id(), child.as_raw_handle());
    }

    pub fn register_external_game_raw(pid: u32, handle: *mut std::ffi::c_void) {
        // Borrow the original handle to freeze identity before a launcher exits.
        let Some(creation) = creation_ticks_from_handle(handle) else {
            return;
        };
        let map = EXTERNAL_GAME_PIDS.get_or_init(|| Mutex::new(HashMap::new()));
        map.lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(pid, creation);
    }

    fn external_game_snapshot() -> HashMap<u32, u64> {
        EXTERNAL_GAME_PIDS
            .get()
            .map(|map| map.lock().unwrap_or_else(|e| e.into_inner()).clone())
            .unwrap_or_default()
    }

    fn active_external_game_roots(
        entries: &[ProcessEntry],
        frozen: &HashMap<u32, u64>,
    ) -> HashSet<u32> {
        let live_pids: HashSet<u32> = entries.iter().map(|entry| entry.pid).collect();
        let mut active = HashSet::new();
        let mut stale = Vec::new();
        // All Windows queries run outside the registration mutex.
        for (&pid, &expected) in frozen {
            if !live_pids.contains(&pid) {
                stale.push((pid, expected));
                continue;
            }
            match query_process_identity(pid) {
                Some((actual, true)) if actual == expected => {
                    active.insert(pid);
                }
                Some(_) => stale.push((pid, expected)),
                // Access failure is not proof of exit or identity. Keep the
                // registration for a later sample, but never exclude this PID.
                None => {}
            }
        }
        if let Some(map) = EXTERNAL_GAME_PIDS.get() {
            let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
            for (pid, expected) in stale {
                if guard.get(&pid) == Some(&expected) {
                    guard.remove(&pid);
                }
            }
        }
        active
    }

    fn expand_descendants(
        entries: &[ProcessEntry],
        seeds: HashSet<u32>,
        excluded: &HashSet<u32>,
    ) -> HashSet<u32> {
        let mut set = seeds;
        let mut creation = HashMap::new();
        loop {
            let previous = set.len();
            for entry in entries {
                if set.contains(&entry.pid)
                    || excluded.contains(&entry.pid)
                    || !set.contains(&entry.parent_pid)
                {
                    continue;
                }
                let parent = *creation.entry(entry.parent_pid).or_insert_with(|| {
                    query_process_identity(entry.parent_pid).map(|(ticks, _)| ticks)
                });
                let child = *creation
                    .entry(entry.pid)
                    .or_insert_with(|| query_process_identity(entry.pid).map(|(ticks, _)| ticks));
                if matches!((parent, child), (Some(parent), Some(child)) if child < parent) {
                    continue;
                }
                set.insert(entry.pid);
            }
            if set.len() == previous {
                break;
            }
        }
        set
    }

    fn creation_ticks_from_handle(handle: HANDLE) -> Option<u64> {
        unsafe {
            let mut creation: FILETIME = zeroed();
            let mut exit: FILETIME = zeroed();
            let mut kernel: FILETIME = zeroed();
            let mut user: FILETIME = zeroed();
            if GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) == 0 {
                return None;
            }
            let ticks = filetime_ticks(creation);
            (ticks != 0).then_some(ticks)
        }
    }

    fn query_process_identity(pid: u32) -> Option<(u64, bool)> {
        unsafe {
            let handle = OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                pid,
            );
            if handle.is_null() {
                return None;
            }
            let result = creation_ticks_from_handle(handle).and_then(|ticks| {
                match WaitForSingleObject(handle, 0) {
                    WAIT_TIMEOUT => Some((ticks, true)),
                    WAIT_OBJECT_0 => Some((ticks, false)),
                    _ => None,
                }
            });
            CloseHandle(handle);
            result
        }
    }

    pub fn restore_runtime_affinity() -> std::io::Result<Option<(usize, usize)>> {
        unsafe {
            let handle = GetCurrentProcess();
            let mut inherited = 0;
            let mut available = 0;
            if GetProcessAffinityMask(handle, &mut inherited, &mut available) == 0 {
                return Err(std::io::Error::last_os_error());
            }
            if available == 0 {
                return Err(std::io::Error::other(
                    "cannot determine the dev application's available CPUs",
                ));
            }
            if inherited == available {
                return Ok(None);
            }
            if SetProcessAffinityMask(handle, available) == 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(Some((inherited, available)))
        }
    }

    pub fn sample() -> ProcessResourceStatus {
        sample_with(&CPU_SAMPLES).0
    }

    pub fn sample_for_monitor() -> (ProcessResourceStatus, Option<ProcessResourceGroup>) {
        sample_with(&MONITOR_CPU_SAMPLES)
    }

    fn sample_with(
        cpu_samples: &OnceLock<Mutex<HashMap<u32, CpuSample>>>,
    ) -> (ProcessResourceStatus, Option<ProcessResourceGroup>) {
        let logical = std::thread::available_parallelism()
            .map(|value| value.get() as u32)
            .unwrap_or(1);
        // Freeze registrations before the process snapshot. Only this frozen
        // set may be pruned; games launched during enumeration remain registered.
        let frozen_games = external_game_snapshot();
        let enumerated = enumerate_processes();
        let enumeration_ok = enumerated.is_some();
        let mut entries = enumerated.unwrap_or_default();
        let own_pid = std::process::id();
        if !entries.iter().any(|entry| entry.pid == own_pid) {
            entries.push(ProcessEntry {
                pid: own_pid,
                parent_pid: 0,
                name: "scene_vault.exe".to_owned(),
                threads: 0,
            });
        }
        let external_roots = if enumeration_ok {
            active_external_game_roots(&entries, &frozen_games)
        } else {
            HashSet::new()
        };
        let external_pids = if external_roots.is_empty() {
            HashSet::new()
        } else {
            expand_descendants(&entries, external_roots, &HashSet::new())
        };
        let included = expand_descendants(&entries, HashSet::from([own_pid]), &external_pids);

        let now = Instant::now();
        let samples = cpu_samples.get_or_init(|| Mutex::new(HashMap::new()));
        let mut previous = samples
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut aggregates: BTreeMap<&str, Aggregate> = BTreeMap::new();
        for entry in entries.iter().filter(|entry| included.contains(&entry.pid)) {
            let role = classify(entry, own_pid);
            let aggregate = aggregates.entry(role).or_default();
            aggregate.pids.push(entry.pid);
            if let Some((memory, cpu)) = inspect_process(entry.pid, now, logical, &mut previous) {
                aggregate.working_set = aggregate.working_set.saturating_add(memory.0);
                aggregate.peak_working_set = aggregate.peak_working_set.saturating_add(memory.1);
                aggregate.private_bytes = aggregate.private_bytes.saturating_add(memory.2);
                aggregate.measured_count += 1;
                if let Some(cpu) = cpu {
                    aggregate.cpu.push(cpu);
                }
            }
        }
        let mut external_aggregate = Aggregate::default();
        for entry in entries
            .iter()
            .filter(|entry| external_pids.contains(&entry.pid))
        {
            external_aggregate.pids.push(entry.pid);
            if let Some((memory, cpu)) = inspect_process(entry.pid, now, logical, &mut previous) {
                external_aggregate.working_set =
                    external_aggregate.working_set.saturating_add(memory.0);
                external_aggregate.peak_working_set =
                    external_aggregate.peak_working_set.saturating_add(memory.1);
                external_aggregate.private_bytes =
                    external_aggregate.private_bytes.saturating_add(memory.2);
                external_aggregate.measured_count += 1;
                if let Some(cpu) = cpu {
                    external_aggregate.cpu.push(cpu);
                }
            }
        }
        previous.retain(|pid, _| included.contains(pid) || external_pids.contains(pid));

        let build_group = |role: &str, mut aggregate: Aggregate| -> ProcessResourceGroup {
            aggregate.pids.sort_unstable();
            let process_count = aggregate.pids.len();
            let private_complete = aggregate.measured_count == process_count;
            ProcessResourceGroup {
                role: role.to_owned(),
                process_count: process_count as u32,
                pids: aggregate.pids,
                cpu_percent: (!aggregate.cpu.is_empty()).then(|| aggregate.cpu.iter().sum()),
                working_set_bytes: aggregate.working_set,
                peak_working_set_bytes: aggregate.peak_working_set,
                private_bytes: private_complete.then_some(aggregate.private_bytes),
            }
        };

        let role_order = ["rust", "webview", "python", "helper"];
        let groups = role_order
            .into_iter()
            .filter_map(|role| aggregates.remove(role).map(|aggregate| (role, aggregate)))
            .map(|(role, aggregate)| build_group(role, aggregate))
            .collect::<Vec<_>>();
        let external_game = (!external_aggregate.pids.is_empty())
            .then(|| build_group("external_game", external_aggregate));
        let cpu_values = groups
            .iter()
            .filter_map(|group| group.cpu_percent)
            .collect::<Vec<_>>();
        let private_values = groups
            .iter()
            .filter_map(|group| group.private_bytes)
            .collect::<Vec<_>>();
        let approximate =
            !enumeration_ok || groups.iter().any(|group| group.private_bytes.is_none());
        let status = ProcessResourceStatus {
            captured_at: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
            approximate,
            logical_processors: logical,
            total_cpu_percent: (!cpu_values.is_empty()).then(|| cpu_values.iter().sum()),
            total_working_set_bytes: groups.iter().map(|group| group.working_set_bytes).sum(),
            total_private_bytes: (!groups.is_empty() && private_values.len() == groups.len())
                .then(|| private_values.iter().sum()),
            groups,
        };
        (status, external_game)
    }

    pub fn monitor_details() -> serde_json::Value {
        let threads = enumerate_processes()
            .unwrap_or_default()
            .into_iter()
            .find(|entry| entry.pid == std::process::id())
            .map(|entry| entry.threads);
        unsafe {
            let handle = GetCurrentProcess();
            let mut handles = 0;
            let handles = (GetProcessHandleCount(handle, &mut handles) != 0).then_some(handles);
            let mut memory: MEMORYSTATUSEX = zeroed();
            memory.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
            let memory_ok = GlobalMemoryStatusEx(&mut memory) != 0;
            let mut creation: FILETIME = zeroed();
            let mut exit: FILETIME = zeroed();
            let mut kernel: FILETIME = zeroed();
            let mut user: FILETIME = zeroed();
            let time_ok =
                GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) != 0;
            serde_json::json!({
                "supported": true,
                "rustThreads": threads,
                "rustHandles": handles,
                "rustCpuSeconds": time_ok.then(|| (filetime_ticks(kernel) + filetime_ticks(user)) as f64 / 10_000_000.0),
                "systemFreePhysicalBytes": memory_ok.then_some(memory.ullAvailPhys),
                "systemTotalPhysicalBytes": memory_ok.then_some(memory.ullTotalPhys),
            })
        }
    }

    fn classify(entry: &ProcessEntry, own_pid: u32) -> &'static str {
        if entry.pid == own_pid {
            return "rust";
        }
        let name = entry.name.to_ascii_lowercase();
        if name == "msedgewebview2.exe" {
            "webview"
        } else if matches!(
            name.as_str(),
            "python.exe" | "pythonw.exe" | "ai-worker.exe" | "scene-vault-ai.exe"
        ) || name.starts_with("scene-vault-ai-")
        {
            "python"
        } else {
            "helper"
        }
    }

    fn enumerate_processes() -> Option<Vec<ProcessEntry>> {
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snapshot == INVALID_HANDLE_VALUE {
                return None;
            }
            let mut entry: PROCESSENTRY32W = zeroed();
            entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            let mut result = Vec::new();
            if Process32FirstW(snapshot, &mut entry) == 0 {
                CloseHandle(snapshot);
                return None;
            }
            loop {
                let length = entry
                    .szExeFile
                    .iter()
                    .position(|value| *value == 0)
                    .unwrap_or(entry.szExeFile.len());
                result.push(ProcessEntry {
                    pid: entry.th32ProcessID,
                    parent_pid: entry.th32ParentProcessID,
                    name: String::from_utf16_lossy(&entry.szExeFile[..length]),
                    threads: entry.cntThreads,
                });
                if Process32NextW(snapshot, &mut entry) == 0 {
                    break;
                }
            }
            let complete = GetLastError() == ERROR_NO_MORE_FILES;
            CloseHandle(snapshot);
            complete.then_some(result)
        }
    }

    fn filetime_ticks(value: FILETIME) -> u64 {
        ((value.dwHighDateTime as u64) << 32) | value.dwLowDateTime as u64
    }

    fn inspect_process(
        pid: u32,
        now: Instant,
        logical: u32,
        previous: &mut HashMap<u32, CpuSample>,
    ) -> Option<((u64, u64, u64), Option<f64>)> {
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, pid);
            if handle.is_null() {
                return None;
            }
            let mut counters: PROCESS_MEMORY_COUNTERS_EX = zeroed();
            counters.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
            let memory_ok = GetProcessMemoryInfo(
                handle,
                &mut counters as *mut PROCESS_MEMORY_COUNTERS_EX as *mut PROCESS_MEMORY_COUNTERS,
                counters.cb,
            ) != 0;
            let mut creation: FILETIME = zeroed();
            let mut exit: FILETIME = zeroed();
            let mut kernel: FILETIME = zeroed();
            let mut user: FILETIME = zeroed();
            let time_ok =
                GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) != 0;
            CloseHandle(handle);
            if !memory_ok {
                return None;
            }
            let cpu = if time_ok {
                let current = CpuSample {
                    creation_ticks: filetime_ticks(creation),
                    cpu_ticks: filetime_ticks(kernel).saturating_add(filetime_ticks(user)),
                    observed_at: now,
                };
                let value = previous.get(&pid).and_then(|old| {
                    if old.creation_ticks != current.creation_ticks {
                        return None;
                    }
                    let elapsed = current
                        .observed_at
                        .duration_since(old.observed_at)
                        .as_secs_f64();
                    (elapsed > 0.0).then(|| {
                        let process_seconds =
                            current.cpu_ticks.saturating_sub(old.cpu_ticks) as f64 / 10_000_000.0;
                        (process_seconds / elapsed / logical.max(1) as f64 * 100.0)
                            .clamp(0.0, 100.0)
                    })
                });
                previous.insert(pid, current);
                value
            } else {
                None
            };
            Some((
                (
                    counters.WorkingSetSize as u64,
                    counters.PeakWorkingSetSize as u64,
                    counters.PrivateUsage as u64,
                ),
                cpu,
            ))
        }
    }
}
