//! Boost-Anything 内存管理。系统清理仅在短生命周期的子进程中执行。
use std::{ffi::c_void, mem::size_of, os::windows::ffi::OsStrExt, ptr::null_mut};
use windows_sys::{
    Win32::{
        Foundation::*,
        Security::*,
        System::{
            Diagnostics::ToolHelp::*, Memory::SetSystemFileCacheSize, SystemInformation::*,
            Threading::*, WindowsProgramming::GetPrivateProfileIntW,
        },
        UI::{Shell::*, WindowsAndMessaging::SW_HIDE},
    },
    core::w,
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Combine,
    FileCache,
    MemoryList(u32),
    Processes,
}

/// 根据清理模式生成有序操作列表。完整备用页和修改页仅在扩展开关开启时处理。
fn plan(mode: i32, freeze: i32) -> &'static [Step] {
    use Step::*;
    const SYSTEM: &[Step] = &[
        Combine,
        FileCache,
        MemoryList(2),
        MemoryList(5),
        MemoryList(4),
        MemoryList(3),
    ];
    if mode == 0 {
        &[Processes]
    } else if freeze == 0 {
        &SYSTEM[..4]
    } else {
        SYSTEM
    }
}

fn configured_plan() -> &'static [Step] {
    // SAFETY: 宽字符串均为静态、以 NUL 结尾。缺省时启用系统清理，关闭扩展操作。
    unsafe {
        let path = w!("C:\\config.ini");
        let mode = GetPrivateProfileIntW(w!("config"), w!("pcm_memoryclear_type"), 1, path);
        let freeze =
            GetPrivateProfileIntW(w!("config"), w!("pcm_memoryclear_enable_freeze"), 0, path);
        plan(mode, freeze)
    }
}

pub fn memory() -> Option<MEMORYSTATUSEX> {
    let mut value = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: 结构大小已初始化，返回成功后才使用系统填写的字段。
    (unsafe { GlobalMemoryStatusEx(&mut value) } != 0).then_some(value)
}

/// 只拥有非空且有效的内核句柄，确保中途返回也释放快照、令牌和进程句柄。
pub struct Handle(pub HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: 此包装独占句柄，不包装伪句柄。
        unsafe {
            CloseHandle(self.0);
        }
    }
}

fn trim_processes() -> bool {
    // SAFETY: 逐项使用 ToolHelp 填写的 PID，仅请求 SET_QUOTA。不可访问或已退出的进程跳过。
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return false;
        }
        let snapshot = Handle(snapshot);
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snapshot.0, &mut entry);
        let mut any = false;
        while more != 0 {
            let handle = OpenProcess(PROCESS_SET_QUOTA, 0, entry.th32ProcessID);
            if !handle.is_null() {
                let process = Handle(handle);
                any |= SetProcessWorkingSetSize(process.0, usize::MAX, usize::MAX) != 0;
            }
            more = Process32NextW(snapshot.0, &mut entry);
        }
        any
    }
}

fn enable_memory_privileges() {
    // SAFETY: 仅启用当前子进程已有的两项内存管理权限，子进程完成一个任务后立即退出。
    unsafe {
        let mut raw = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &mut raw) == 0 {
            return;
        }
        let token = Handle(raw);
        for name in [SE_INCREASE_QUOTA_NAME, SE_PROF_SINGLE_PROCESS_NAME] {
            let mut state = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                ..Default::default()
            };
            if LookupPrivilegeValueW(std::ptr::null(), name, &mut state.Privileges[0].Luid) != 0 {
                state.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
                AdjustTokenPrivileges(token.0, 0, &state, 0, null_mut(), null_mut());
            }
        }
    }
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtSetSystemInformation(class: u32, data: *mut c_void, length: u32) -> i32;
}

/// x64 的句柄、页数是指针宽度，末尾的标志为 ULONG，结构按本机 ABI 对齐。
#[repr(C)]
#[derive(Default)]
struct CombineInfo {
    event: usize,
    pages: usize,
    flags: u32,
}

fn perform(step: Step) -> bool {
    // SAFETY: 两个 NT 类别分别传入对应的可写结构与 32 位命令，系统调用期间缓冲区有效。
    unsafe {
        match step {
            Step::Combine => {
                let mut info = CombineInfo::default();
                NtSetSystemInformation(130, (&raw mut info).cast(), size_of::<CombineInfo>() as u32)
                    >= 0
            }
            Step::FileCache => SetSystemFileCacheSize(usize::MAX, usize::MAX, 0) != 0,
            Step::MemoryList(mut command) => {
                NtSetSystemInformation(80, (&raw mut command).cast(), 4) >= 0
            }
            Step::Processes => trim_processes(),
        }
    }
}

// 子进程退出码携带测量结果，避免将 UAC 等待和加载 GPUI 时的内存波动计入释放量。
const COMPLETE: u32 = 0x41000000;
const PARTIAL: u32 = 0x42000000;
const MIB_MASK: u32 = 0x00ffffff;
fn measure(
    steps: &[Step],
    mut execute: impl FnMut(Step) -> bool,
    mut available: impl FnMut() -> Option<u64>,
) -> u32 {
    let before = available();
    let successes = steps.iter().filter(|&&step| execute(step)).count();
    let after = available();
    if successes == 0 {
        return 1;
    }
    let Some((start, end)) = before.zip(after) else {
        return 2;
    };
    let mib = (end.saturating_sub(start) >> 20).min(MIB_MASK as u64) as u32;
    let tag = if successes == steps.len() {
        COMPLETE
    } else {
        PARTIAL
    };
    tag | mib
}

pub fn worker() -> u32 {
    let steps = configured_plan();
    if steps != [Step::Processes] {
        enable_memory_privileges();
    }
    measure(steps, perform, || memory().map(|m| m.ullAvailPhys))
}

pub fn run() -> Result<(u32, bool), &'static str> {
    let exe = std::env::current_exe().map_err(|_| "路径错误")?;
    let path: Vec<_> = exe.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: 仅启动本程序的固定工作入口。执行参数和路径内存存活到 ShellExecuteExW 返回。
    let code = unsafe {
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpVerb: if configured_plan() == [Step::Processes] || IsUserAnAdmin() != 0 {
                w!("open")
            } else {
                w!("runas")
            },
            lpFile: path.as_ptr(),
            lpParameters: w!("--boost-once"),
            nShow: SW_HIDE,
            ..Default::default()
        };
        if ShellExecuteExW(&mut info) == 0 {
            return Err(if GetLastError() == ERROR_CANCELLED {
                "已取消"
            } else {
                "启动失败"
            });
        }
        if info.hProcess.is_null() {
            return Err("启动失败");
        }
        let child = Handle(info.hProcess);
        let mut code = 0;
        if WaitForSingleObject(child.0, INFINITE) != WAIT_OBJECT_0
            || GetExitCodeProcess(child.0, &mut code) == 0
        {
            return Err("读取失败");
        }
        code
    };
    match code & !MIB_MASK {
        COMPLETE => Ok((code & MIB_MASK, false)),
        PARTIAL => Ok((code & MIB_MASK, true)),
        _ if code == 2 => Err("统计失败"),
        _ => Err("清理失败"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cleanup_order_and_switches() {
        use Step::*;
        assert_eq!(
            plan(1, 0),
            [Combine, FileCache, MemoryList(2), MemoryList(5)]
        );
        assert_eq!(
            plan(1, 1),
            [
                Combine,
                FileCache,
                MemoryList(2),
                MemoryList(5),
                MemoryList(4),
                MemoryList(3)
            ]
        );
        assert_eq!(plan(0, 1), [Processes]);
        assert_eq!(size_of::<CombineInfo>(), 24);
    }
    #[test]
    fn continue_after_failure_and_clamp_a_drop_in_available_memory() {
        let mut snapshots = [40 << 20, 32 << 20].into_iter();
        let mut executed = Vec::new();
        let code = measure(
            plan(1, 0),
            |s| {
                executed.push(s);
                s != Step::Combine
            },
            || snapshots.next(),
        );
        assert_eq!(executed, plan(1, 0));
        assert_eq!(code, PARTIAL);
        let mut snapshots = [0, 300 << 20].into_iter();
        assert_eq!(
            measure(plan(1, 0), |_| true, || snapshots.next()),
            COMPLETE | 300
        );
        assert_eq!(measure(plan(1, 0), |_| false, || Some(0)), 1);
        assert_eq!(measure(plan(1, 0), |_| true, || None), 2);
    }
}
