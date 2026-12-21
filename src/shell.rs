//! Windows 桌面球、通知区菜单和当前用户登录启动设置。任务栏子窗口由 taskbar 线程管理。
use crate::{taskbar, tray};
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
        UI::{
            Controls::WM_MOUSELEAVE, HiDpi::GetDpiForWindow, Input::KeyboardAndMouse::*, Shell::*,
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

const SETTINGS: &str = r"Software\Boost-Anything";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const NAME: &str = "Boost-Anything";
// v1.0.1：通知区回调由 tray 模块统一定义；贴边计时器独立于 GPUI 的窗口消息循环。
const FOLD_TIMER: usize = 0xba01;
const FOLD_DELAY_MS: u32 = 600;
const SNAP_DISTANCE: i32 = 8;
const BOOST: usize = 1;
const DESKTOP: usize = 2;
const DOCK: usize = 3;
const STARTUP: usize = 4;
const EXIT: usize = 5;
pub const DIAMETER: i32 = 76;
// v1.0.0: pub const PILL: (i32, i32) = (102, 36);
// v1.0.1：状态栏使用独立的任务栏子窗口；下列尺寸只用于桌面球缩起后的把手。
const TAB_WIDTH: i32 = 12;
const TAB_LENGTH: i32 = 40;

pub enum Event {
    Boost,
    Mode(bool),
    Reposition,
    TaskbarVisible(bool),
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
    // 仅保存展开的矩形。收起状态不写入注册表，防止反复收缩时坐标漂移。
    static EXPANDED: Cell<Option<RECT>> = const { Cell::new(None) };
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

// v1.0.1：原 tray(hwnd, action, label) 由 tray::update 和 tray::remove 接管。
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

/// 所有边缘判定均在当前显示器的工作区内进行，避免收起到任务栏后面。
#[derive(Clone, Copy, Debug, PartialEq)]
enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

fn scale(hwnd: HWND, value: i32) -> i32 {
    // SAFETY: 窗口属于本线程，GetDpiForWindow 在窗口失效时返回 0。
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as i32;
    (value * dpi + 48) / 96
}

/// 拐角优先选择距离最近的边；距离相等时优先左右边。
fn nearest_edge(r: RECT, area: RECT, threshold: i32) -> Option<Edge> {
    [
        (r.left - area.left, Edge::Left),
        (area.right - r.right, Edge::Right),
        (r.top - area.top, Edge::Top),
        (area.bottom - r.bottom, Edge::Bottom),
    ]
    .into_iter()
    .filter(|(distance, _)| (0..=threshold).contains(distance))
    .min_by_key(|(distance, _)| *distance)
    .map(|(_, edge)| edge)
}

fn bounds(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

fn tab_rect(r: RECT, area: RECT, edge: Edge, thickness: i32, length: i32) -> RECT {
    let x = r.left + (r.right - r.left - length) / 2;
    let y = r.top + (r.bottom - r.top - length) / 2;
    match edge {
        Edge::Left => bounds(area.left, y, thickness, length),
        Edge::Right => bounds(area.right - thickness, y, thickness, length),
        Edge::Top => bounds(x, area.top, length, thickness),
        Edge::Bottom => bounds(x, area.bottom - thickness, length, thickness),
    }
}

fn area_at(r: RECT) -> RECT {
    work_area(POINT {
        x: r.left + (r.right - r.left) / 2,
        y: r.top + (r.bottom - r.top) / 2,
    })
    .rcWork
}

/// 窗口与命中区域一起缩小。把手只占用自身区域，旁边的应用仍可接收鼠标操作。
fn place(hwnd: HWND, r: RECT) {
    let (width, height) = (r.right - r.left, r.bottom - r.top);
    let radius = width.min(height);
    // SAFETY: 仅操作本窗口。SetWindowRgn 成功后区域所有权移交给系统。
    unsafe {
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            r.left,
            r.top,
            width,
            height,
            SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_SHOWWINDOW,
        );
        let region = CreateRoundRectRgn(0, 0, width + 1, height + 1, radius, radius);
        if !region.is_null() && SetWindowRgn(hwnd, region, 1) == 0 {
            DeleteObject(region);
        }
    }
}

fn cancel_fold(hwnd: HWND) {
    // SAFETY: 此计时器仅由本窗口使用，未启用时没有副作用。
    unsafe {
        KillTimer(hwnd, FOLD_TIMER);
    }
}

fn schedule_fold(hwnd: HWND) {
    if DOCKED.get() || DRAG.get().is_some() || EXPANDED.get().is_some() {
        return;
    }
    let r = window_rect(hwnd);
    if nearest_edge(r, area_at(r), scale(hwnd, SNAP_DISTANCE)).is_some() {
        // SAFETY: 使用 WM_TIMER 消息，计时器与 HWND 同生命周期，无跨线程回调。
        unsafe {
            SetTimer(hwnd, FOLD_TIMER, FOLD_DELAY_MS, None);
        }
    }
}

fn fold(hwnd: HWND) {
    cancel_fold(hwnd);
    if DOCKED.get() || DRAG.get().is_some() || EXPANDED.get().is_some() {
        return;
    }
    let r = window_rect(hwnd);
    let area = area_at(r);
    let Some(edge) = nearest_edge(r, area, scale(hwnd, SNAP_DISTANCE)) else {
        return;
    };
    // 释放鼠标后，指针可能仍在圆球内。等移出后再收起，避免双击中途改变命中位置。
    // SAFETY: 按实际圆形命中区判断，鼠标停在矩形四角时也能正常收起。
    if unsafe { WindowFromPoint(cursor()) } == hwnd {
        schedule_fold(hwnd);
        return;
    }
    EXPANDED.set(Some(r));
    LAST_CLICK.set(None);
    place(
        hwnd,
        tab_rect(
            r,
            area,
            edge,
            scale(hwnd, TAB_WIDTH),
            scale(hwnd, TAB_LENGTH),
        ),
    );
}

fn expand(hwnd: HWND) {
    if let Some(r) = EXPANDED.take() {
        place(hwnd, r);
        schedule_fold(hwnd);
    }
}

pub fn layout(hwnd: HWND, dock: bool) {
    cancel_fold(hwnd);
    DOCKED.set(dock);
    LAST_CLICK.set(None);
    EXPANDED.set(None);
    if dock {
        // v1.0.1：隐藏桌面窗口，保留其消息循环接收 Explorer 的双击和右键回调。
        // SAFETY: 主线程操作自己的 GPUI 窗口，隐藏时不会销毁 HWND。
        unsafe {
            ShowWindow(hwnd, SW_HIDE);
        }
        return;
    }
    let saved = saved_position();
    let area = work_area(saved.unwrap_or_default()).rcWork;
    let side = scale(hwnd, DIAMETER);
    let p = saved.unwrap_or(POINT {
        x: area.right - side - scale(hwnd, 26),
        y: area.bottom - side - scale(hwnd, 114),
    });
    let p = clamp(p, area, side, side);
    place(hwnd, bounds(p.x, p.y, side, side));
    schedule_fold(hwnd);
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
                expand(hwnd);
                cancel_fold(hwnd);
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
            WM_MOUSEMOVE => expand(hwnd),
            WM_MOUSELEAVE => schedule_fold(hwnd),
            WM_TIMER if wp == FOLD_TIMER => {
                fold(hwnd);
                return 0;
            }
            WM_CAPTURECHANGED => {
                if DRAG.take().is_some() {
                    schedule_fold(hwnd);
                }
            }
            WM_LBUTTONUP => {
                finish_click(hwnd);
                schedule_fold(hwnd);
                return 0;
            }
            WM_RBUTTONUP => {
                cancel_fold(hwnd);
                menu(hwnd);
                schedule_fold(hwnd);
                return 0;
            }
            tray::CALLBACK => {
                match lp as u32 {
                    WM_LBUTTONDBLCLK => emit(Event::Boost),
                    WM_RBUTTONUP => menu(hwnd),
                    _ => (),
                }
                return 0;
            }
            taskbar::VISIBILITY => {
                emit(Event::TaskbarVisible(wp != 0));
                return 0;
            }
            WM_COMMAND if lp == 0 => {
                command(wp & 0xffff);
                return 0;
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED | WM_SETTINGCHANGE if DRAG.get().is_none() => {
                emit(Event::Reposition)
            }
            WM_CLOSE => {
                emit(Event::Quit);
                return 0;
            }
            WM_NCDESTROY => {
                cancel_fold(hwnd);
                tray::remove(hwnd);
                RemoveWindowSubclass(hwnd, Some(subclass), 1);
            }
            _ if msg != 0 && msg == TASKBAR_CREATED.get() => {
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
    emit(Event::Reposition);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_stays_on_the_work_area_edge_and_centers_on_the_ball() {
        // 模拟负坐标副屏，底部工作区边界上方为加速球可用区域。
        let area = bounds(-1600, 20, 1600, 840);
        for (x, y, edge, tab) in [
            (-1592, 200, Edge::Left, (-1600, 218, 12, 40)),
            (-76, 200, Edge::Right, (-12, 218, 12, 40)),
            (-800, 21, Edge::Top, (-782, 20, 40, 12)),
            (-800, 784, Edge::Bottom, (-782, 848, 40, 12)),
        ] {
            let r = bounds(x, y, 76, 76);
            assert_eq!(nearest_edge(r, area, 8), Some(edge));
            let t = tab_rect(r, area, edge, 12, 40);
            assert_eq!((t.left, t.top, t.right - t.left, t.bottom - t.top), tab);
        }
        assert_eq!(nearest_edge(bounds(-1591, 200, 76, 76), area, 8), None);
        assert_eq!(
            nearest_edge(bounds(-1596, 21, 76, 76), area, 8),
            Some(Edge::Top)
        );
    }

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
