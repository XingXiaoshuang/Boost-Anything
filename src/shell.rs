//! Windows 桌面、通知区域及当前用户的登录启动设置。所有窗口操作都在 GPUI 主线程执行。
use async_channel::Sender;
use std::{
    cell::{Cell, OnceCell},
    mem::size_of,
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_registry::CURRENT_USER;
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::GetDpiForWindow, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*,
        },
    },
    core::w,
};

const SETTINGS: &str = r"Software\Boost-Anything";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const NAME: &str = "Boost-Anything";
const TRAY: u32 = WM_APP + 71;
const BOOST: usize = 1;
const DESKTOP: usize = 2;
const DOCK: usize = 3;
const STARTUP: usize = 4;
const EXIT: usize = 5;
pub const DIAMETER: i32 = 76;
pub const PILL: (i32, i32) = (102, 36);

pub enum Event {
    Boost,
    Mode(bool),
    Reposition,
    Quit,
}
#[derive(Clone, Copy)]
struct Drag {
    start: POINT,
    origin: POINT,
    moved: bool,
}

thread_local! {
    static EVENTS: OnceCell<Sender<Event>> = const { OnceCell::new() };
    static DOCKED: Cell<bool> = const { Cell::new(false) };
    static DRAG: Cell<Option<Drag>> = const { Cell::new(None) };
    static LAST_CLICK: Cell<Option<(Instant,POINT)>> = const { Cell::new(None) };
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
}
fn emit(event: Event) {
    EVENTS.with(|events| {
        if let Some(tx) = events.get() {
            let _ = tx.try_send(event);
        }
    });
}

pub fn docked() -> bool {
    CURRENT_USER
        .open(SETTINGS)
        .and_then(|key| key.get_u32("Docked"))
        .unwrap_or_default()
        != 0
}
fn startup_command() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    Some(format!("\"{}\"", exe.to_str()?))
}
fn startup_enabled() -> bool {
    let Ok(command) = CURRENT_USER.open(RUN).and_then(|key| key.get_string(NAME)) else {
        return false;
    };
    startup_command().is_some_and(|expected| command.eq_ignore_ascii_case(&expected))
}
fn toggle_startup() -> bool {
    let Some(command) = startup_command() else {
        return false;
    };
    let Ok(key) = CURRENT_USER.create(RUN) else {
        return false;
    };
    if startup_enabled() {
        key.remove_value(NAME).is_ok()
    } else {
        key.set_string(NAME, command).is_ok()
    }
}

pub fn error(message: &str) {
    let text: Vec<_> = message.encode_utf16().chain([0]).collect();
    // SAFETY: 同步提示框结束前文本缓冲区一直有效。
    unsafe {
        MessageBoxW(
            null_mut(),
            text.as_ptr(),
            w!("Boost-Anything"),
            MB_OK | MB_ICONERROR,
        );
    }
}

fn command(id: usize) {
    match id {
        BOOST => emit(Event::Boost),
        DESKTOP | DOCK => {
            let dock = id == DOCK;
            if CURRENT_USER
                .create(SETTINGS)
                .and_then(|k| k.set_u32("Docked", dock.into()))
                .is_err()
            {
                error("未能保存浮窗模式。");
            }
            emit(Event::Mode(dock));
        }
        STARTUP => {
            if !toggle_startup() {
                error("未能更新当前用户的开机自启设置。");
            }
        }
        EXIT => emit(Event::Quit),
        _ => (),
    }
}
fn cursor() -> POINT {
    let mut point = POINT::default();
    // SAFETY: 返回值写入栈上的 POINT。
    unsafe {
        GetCursorPos(&mut point);
    }
    point
}
fn menu(hwnd: HWND) {
    let p = cursor();
    let check = |yes| if yes { MF_CHECKED } else { MF_UNCHECKED };
    // SAFETY: 在窗口所属线程创建、跟踪并释放弹出菜单，菜单标题均为静态字符串。
    let selected = unsafe {
        let popup = CreatePopupMenu();
        if popup.is_null() {
            return;
        }
        AppendMenuW(popup, MF_STRING, BOOST, w!("立即加速\t双击"));
        AppendMenuW(popup, MF_SEPARATOR, 0, null());
        AppendMenuW(popup, check(!DOCKED.get()), DESKTOP, w!("桌面加速球"));
        AppendMenuW(popup, check(DOCKED.get()), DOCK, w!("状态栏加速球"));
        AppendMenuW(popup, MF_SEPARATOR, 0, null());
        AppendMenuW(popup, check(startup_enabled()), STARTUP, w!("开机自启"));
        AppendMenuW(popup, MF_STRING, EXIT, w!("退出 Boost-Anything"));
        SetForegroundWindow(hwnd);
        let selection = TrackPopupMenu(
            popup,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            p.x,
            p.y,
            0,
            hwnd,
            null(),
        );
        DestroyMenu(popup);
        PostMessageW(hwnd, WM_NULL, 0, 0);
        selection
    };
    command(selected as usize);
}

/// 通知区图标在 Explorer 重启后重新注册。共享图标由系统管理。
pub fn tray(hwnd: HWND, action: u32, label: &str) {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: TRAY,
        ..Default::default()
    };
    let tip = format!("Boost-Anything · {label}\n双击加速，右键设置");
    for (target, c) in data.szTip.iter_mut().take(127).zip(tip.encode_utf16()) {
        *target = c;
    }
    // SAFETY: LoadIconW 接受资源整数 ID，结构在 Shell 调用结束前有效。
    unsafe {
        data.hIcon = LoadIconW(GetModuleHandleW(null()), std::ptr::without_provenance(1));
        if Shell_NotifyIconW(action, &data) == 0 && action == NIM_MODIFY {
            Shell_NotifyIconW(NIM_ADD, &data);
        }
    }
}

fn work_area(point: POINT) -> MONITORINFO {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: 请求最近的已连接显示器，涵盖拔下副屏和负坐标桌面。
    unsafe {
        GetMonitorInfoW(MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST), &mut info);
    }
    info
}
fn saved_position() -> Option<POINT> {
    let pos = CURRENT_USER.open(SETTINGS).ok()?.get_u64("Position").ok()?;
    Some(POINT {
        x: pos as i32,
        y: (pos >> 32) as i32,
    })
}
fn save_position(p: POINT) {
    let pos = p.x as u32 as u64 | ((p.y as u32 as u64) << 32);
    if let Ok(key) = CURRENT_USER.create(SETTINGS) {
        let _ = key.set_u64("Position", pos);
    }
}
fn clamp(p: POINT, rect: RECT, width: i32, height: i32) -> POINT {
    POINT {
        x: p.x.clamp(rect.left, (rect.right - width).max(rect.left)),
        y: p.y.clamp(rect.top, (rect.bottom - height).max(rect.top)),
    }
}

/// 状态栏模式紧贴主屏任务栏通知端的工作区边缘，保留系统图标和时钟的点击区域。
pub fn layout(hwnd: HWND, dock: bool) {
    DOCKED.set(dock);
    LAST_CLICK.set(None);
    let saved = if dock { None } else { saved_position() };
    let monitor = work_area(saved.unwrap_or_default());
    let area = monitor.rcWork;
    // SAFETY: 仅操作自己的 HWND，SetWindowRgn 成功后区域所有权移交给系统。
    unsafe {
        let dpi = GetDpiForWindow(hwnd).max(96) as i32;
        let scale = |n: i32| (n * dpi + 48) / 96;
        let (width, height) = if dock { PILL } else { (DIAMETER, DIAMETER) };
        let (width, height) = (scale(width), scale(height));
        let gap = scale(if dock { 6 } else { 26 });
        let mut p = saved.unwrap_or(POINT {
            x: area.right - width - gap,
            y: area.bottom - height - if dock { gap } else { scale(114) },
        });
        if dock && area.top > monitor.rcMonitor.top {
            p.y = area.top + gap;
        }
        if dock && area.left > monitor.rcMonitor.left {
            p.x = area.left + gap;
        }
        let p = clamp(p, area, width, height);
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            p.x,
            p.y,
            width,
            height,
            SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_SHOWWINDOW,
        );
        let region = CreateRoundRectRgn(0, 0, width + 1, height + 1, height, height);
        if !region.is_null() && SetWindowRgn(hwnd, region, 1) == 0 {
            DeleteObject(region);
        }
    }
}

fn window_rect(hwnd: HWND) -> RECT {
    let mut rect = RECT::default();
    // SAFETY: hwnd 是当前回调所属窗口。
    unsafe {
        GetWindowRect(hwnd, &mut rect);
    }
    rect
}
fn move_ball(hwnd: HWND, mut drag: Drag) {
    if DOCKED.get() {
        return;
    }
    let p = cursor();
    let (dx, dy) = (p.x - drag.start.x, p.y - drag.start.y);
    if !drag.moved && dx.abs() < 4 && dy.abs() < 4 {
        return;
    }
    drag.moved = true;
    DRAG.set(Some(drag));
    let r = window_rect(hwnd);
    let origin = clamp(
        POINT {
            x: drag.origin.x + dx,
            y: drag.origin.y + dy,
        },
        work_area(p).rcWork,
        r.right - r.left,
        r.bottom - r.top,
    );
    // SAFETY: 拖动期间只改位置，保持窗口层级、尺寸和焦点。
    unsafe {
        SetWindowPos(
            hwnd,
            null_mut(),
            origin.x,
            origin.y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}
fn finish_click(hwnd: HWND) {
    let Some(drag) = DRAG.take() else {
        return;
    };
    // SAFETY: 主线程已在按下时捕获鼠标。先取出拖动状态以免释放时重入。
    unsafe {
        ReleaseCapture();
    }
    if drag.moved {
        let r = window_rect(hwnd);
        save_position(POINT {
            x: r.left,
            y: r.top,
        });
        LAST_CLICK.set(None);
        return;
    }
    let now = Instant::now();
    let p = cursor();
    // SAFETY: 用户设置的系统双击时间和容差均为无指针查询。
    let double = LAST_CLICK.take().is_some_and(|(time, prev)| unsafe {
        now.duration_since(time) <= Duration::from_millis(GetDoubleClickTime() as u64)
            && (prev.x - p.x).abs() <= GetSystemMetrics(SM_CXDOUBLECLK) / 2
            && (prev.y - p.y).abs() <= GetSystemMetrics(SM_CYDOUBLECLK) / 2
    });
    if double {
        emit(Event::Boost);
    } else {
        LAST_CLICK.set(Some((now, p)));
    }
}

/// 通过消息通道交给 GPUI 更新视图，避免在 Win32 同步回调中重入 App 的可变借用。
unsafe extern "system" fn subclass(
    hwnd: HWND,
    msg: u32,
    wp: usize,
    lp: isize,
    _id: usize,
    _data: usize,
) -> isize {
    // SAFETY: 由 ComCtl32 在安装子类的窗口线程调用。未消费的消息原样传递。
    unsafe {
        match msg {
            WM_NCCALCSIZE => return 0,
            WM_NCHITTEST => return HTCLIENT as isize,
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                let r = window_rect(hwnd);
                DRAG.set(Some(Drag {
                    start: cursor(),
                    origin: POINT {
                        x: r.left,
                        y: r.top,
                    },
                    moved: false,
                }));
                SetCapture(hwnd);
                return 0;
            }
            WM_MOUSEMOVE if DRAG.get().is_some() => {
                if let Some(drag) = DRAG.get() {
                    move_ball(hwnd, drag);
                }
                return 0;
            }
            WM_CAPTURECHANGED => DRAG.set(None),
            WM_LBUTTONUP => {
                finish_click(hwnd);
                return 0;
            }
            WM_RBUTTONUP => {
                menu(hwnd);
                return 0;
            }
            TRAY => {
                match lp as u32 {
                    WM_LBUTTONDBLCLK => emit(Event::Boost),
                    WM_RBUTTONUP => menu(hwnd),
                    _ => (),
                }
                return 0;
            }
            WM_COMMAND if lp == 0 => {
                command(wp & 0xffff);
                return 0;
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED | WM_SETTINGCHANGE => emit(Event::Reposition),
            WM_CLOSE => {
                emit(Event::Quit);
                return 0;
            }
            WM_NCDESTROY => {
                tray(hwnd, NIM_DELETE, "");
                RemoveWindowSubclass(hwnd, Some(subclass), 1);
            }
            _ if msg != 0 && msg == TASKBAR_CREATED.get() => {
                tray(hwnd, NIM_ADD, "内存");
                emit(Event::Reposition);
            }
            _ => (),
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

pub fn attach(hwnd: HWND, tx: Sender<Event>) -> bool {
    EVENTS.with(|slot| {
        let _ = slot.set(tx);
    });
    // SAFETY: 只在本进程 GPUI 线程挂接自有窗口，移除标题栏后重新计算客户区。
    unsafe {
        if SetWindowSubclass(hwnd, Some(subclass), 1, 0) == 0 {
            return false;
        }
        TASKBAR_CREATED.set(RegisterWindowMessageW(w!("TaskbarCreated")));
        SetWindowLongW(hwnd, GWL_STYLE, (WS_POPUP | WS_CLIPCHILDREN) as i32);
        SetWindowTextW(hwnd, w!("Boost-Anything"));
    }
    tray(hwnd, NIM_ADD, "内存");
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recover_offscreen_position_on_left_monitor() {
        let area = RECT {
            left: -1600,
            top: 0,
            right: 0,
            bottom: 860,
        };
        let p = clamp(POINT { x: 1920, y: 1024 }, area, 76, 76);
        assert_eq!((p.x, p.y), (-76, 784));
    }
}
