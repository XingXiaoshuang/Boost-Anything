//! 将圆球作为主任务栏的子窗口绘制。使用独立消息队列，避免 Explorer 的窗口布局阻塞 GPUI。
use crate::tray;
use std::{
    mem::size_of,
    ptr::{null, null_mut},
    sync::mpsc,
    thread,
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{
            LibraryLoader::GetModuleHandleW,
            Threading::{AttachThreadInput, GetCurrentThreadId},
        },
        UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
    },
    core::w,
};

const CLASS: *const u16 = w!("BoostAnythingTaskbarBall");
const REDRAW: u32 = WM_APP + 92;
pub const VISIBILITY: u32 = WM_APP + 93;

/// 线程只接收显示所需的值，双击和右键通过主窗口的消息队列分派。
#[derive(Clone, PartialEq)]
pub struct Reading {
    pub text: String,
    pub load: u32,
}

pub struct Taskbar {
    thread_id: u32,
    sender: mpsc::Sender<Reading>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Taskbar {
    pub fn start(owner: HWND) -> Option<Self> {
        let (tx, rx) = mpsc::channel();
        let (ready, started) = mpsc::sync_channel(1);
        let owner = owner as isize;
        let worker = thread::Builder::new()
            .name("taskbar".into())
            .spawn(move || {
                // SAFETY: 只在工作线程创建和销毁任务栏子窗口。PeekMessage 建好队列后才通知主线程。
                unsafe {
                    let mut msg = MSG::default();
                    PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
                    let timer = SetTimer(null_mut(), 0, 500, None);
                    if timer == 0 || ready.send(GetCurrentThreadId()).is_err() {
                        return;
                    }
                    let mut panel = Panel::default();
                    let mut current = None;
                    // 模式切换先隐藏桌面球，给 Explorer 和相邻组件留出一次重排的时间。
                    let mut visible = true;
                    let mut missing_since = None;
                    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                        if msg.hwnd.is_null() && matches!(msg.message, WM_TIMER | REDRAW) {
                            for reading in rx.try_iter() {
                                current = Some(reading);
                            }
                            if let Some(reading) = &current {
                                panel.sync(owner as HWND, reading);
                                let shown =
                                    !panel.window.is_null() && IsWindowVisible(panel.window) != 0;
                                if shown {
                                    missing_since = None;
                                } else if missing_since
                                    .get_or_insert_with(std::time::Instant::now)
                                    .elapsed()
                                    < std::time::Duration::from_secs(2)
                                {
                                    continue;
                                }
                                if visible != shown {
                                    PostMessageW(owner as HWND, VISIBILITY, usize::from(shown), 0);
                                    visible = shown;
                                }
                            }
                        } else {
                            DispatchMessageW(&msg);
                        }
                    }
                    KillTimer(null_mut(), timer);
                    panel.detach();
                }
            })
            .ok()?;
        Some(Self {
            thread_id: started.recv().ok()?,
            sender: tx,
            worker: Some(worker),
        })
    }
    pub fn update(&self, reading: Reading) {
        if self.sender.send(reading).is_ok() {
            // SAFETY: 消息只唤醒本进程的工作线程，数据通过通道传递。
            unsafe {
                PostThreadMessageW(self.thread_id, REDRAW, 0, 0);
            }
        }
    }
}
impl Drop for Taskbar {
    fn drop(&mut self) {
        // SAFETY: 切换模式及退出时先归还预留区域，避免旧窗口与下一实例同时调整布局。
        unsafe {
            PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0);
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn rect(hwnd: HWND) -> Option<RECT> {
    let mut r = RECT::default();
    // SAFETY: 只读取窗口矩形。Explorer 重建期间窗口可能已经无效。
    (!hwnd.is_null()
        && unsafe { GetWindowRect(hwnd, &mut r) } != 0
        && r.right > r.left
        && r.bottom > r.top)
        .then_some(r)
}

fn end(r: RECT, vertical: bool) -> i32 {
    if vertical { r.bottom } else { r.right }
}
fn start(r: RECT, vertical: bool) -> i32 {
    if vertical { r.top } else { r.left }
}

/// 经典任务栏的 ReBar 是任务按钮整条带的父容器。在其末端留位，已有监控组件会随父容器向前排布。
/// 只恢复本程序实际设置过的长度，Explorer 自己重排或重启后丢弃过期记录。
#[derive(Clone, Copy)]
struct Space {
    strip: HWND,
    vertical: bool,
    original: i32,
    applied: i32,
}
impl Space {
    fn resize(&self, length: i32) -> bool {
        let Some(r) = rect(self.strip) else {
            return false;
        };
        let (width, height) = if self.vertical {
            (r.right - r.left, length)
        } else {
            (length, r.bottom - r.top)
        };
        // SAFETY: 仅改变经典任务带长度，保持原来的位置、焦点和层级。
        unsafe {
            SetWindowPos(
                self.strip,
                null_mut(),
                0,
                0,
                width,
                height,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            ) != 0
        }
    }
    fn restore(self, host: HWND) {
        // 只有仍属于原任务栏的同一个条带才能恢复。
        if self.strip != child(host, w!("ReBarWindow32")) {
            return;
        }
        if let Some(r) = rect(self.strip)
            && end(r, self.vertical) - start(r, self.vertical) == self.applied
        {
            // 通知区可能在退出前刚好变宽，恢复时也要为它保留最新的空间。
            let maximum = rect(child(host, w!("TrayNotifyWnd")))
                .map(|tray| start(tray, self.vertical) - start(r, self.vertical))
                .unwrap_or(self.original);
            if maximum > self.applied {
                self.resize(self.original.min(maximum));
            }
        }
    }
}

fn child(host: HWND, class: *const u16) -> HWND {
    // SAFETY: 调用方传入静态 NUL 结尾类名。找不到直接子窗口时返回空句柄。
    unsafe { FindWindowExW(host, null_mut(), class, null()) }
}

#[derive(Default)]
struct Panel {
    host: HWND,
    window: HWND,
    space: Option<Space>,
    drawn: Option<(i32, Reading)>,
}

impl Panel {
    fn detach(&mut self) {
        // SAFETY: 只销毁本线程创建且仍位于当前任务栏内的窗口。
        unsafe {
            if !self.window.is_null()
                && GetWindowThreadProcessId(self.window, null_mut()) == GetCurrentThreadId()
            {
                DestroyWindow(self.window);
            }
        }
        if let Some(space) = self.space.take() {
            space.restore(self.host);
        }
        *self = Self::default();
    }

    fn reserve(&mut self, vertical: bool, limit: i32, span: i32) -> bool {
        let strip = child(self.host, w!("ReBarWindow32"));
        if self
            .space
            .is_some_and(|s| s.strip != strip || s.vertical != vertical)
            && let Some(s) = self.space.take()
        {
            s.restore(self.host);
        }
        // Windows 11 原生任务栏由合成器绘制，直接在通知区前方定位，不修改其内容窗口。
        let Some(r) = rect(strip) else {
            return true;
        };
        let length = end(r, vertical) - start(r, vertical);
        let target = limit - span - start(r, vertical);
        if target < span {
            return false;
        }
        let previous = self.space.filter(|s| s.applied == length);
        let original = previous.map_or(length, |s| s.original);
        let applied = target.min(original);
        if length != applied {
            let new = Space {
                strip,
                vertical,
                original,
                applied,
            };
            if !new.resize(applied) {
                return false;
            }
            self.space = Some(new);
        } else {
            self.space = previous;
        }
        rect(strip).is_some_and(|r| end(r, vertical) <= limit - span)
    }

    fn sync(&mut self, owner: HWND, reading: &Reading) {
        // SAFETY: Shell_TrayWnd 为主屏任务栏。每次重新查询以应对 Explorer 重启。
        let host = unsafe { FindWindowW(w!("Shell_TrayWnd"), null()) };
        if host != self.host || (!self.window.is_null() && child(host, CLASS) != self.window) {
            self.detach();
            self.host = host;
        }
        let Some(bar) = rect(host) else {
            self.detach();
            return;
        };
        let Some(tray) = rect(child(host, w!("TrayNotifyWnd"))) else {
            self.detach();
            return;
        };
        let vertical = bar.bottom - bar.top > bar.right - bar.left;
        let limit = start(tray, vertical);
        let depth = end(bar, !vertical) - start(bar, !vertical);
        // SAFETY: 当前布局使用任务栏自己的 DPI，独立于桌面球所在屏幕。
        let dpi = unsafe { GetDpiForWindow(host) }.max(96) as i32;
        let gap = (2 * dpi + 48) / 96;
        let side = (depth - 2 * gap).min(44 * dpi / 96);
        let span = side + 2 * gap;
        if side < 16
            || limit - start(bar, vertical) < 2 * span
            || !self.reserve(vertical, limit, span)
        {
            self.detach();
            return;
        }
        let along = limit - side - gap;
        // 现有监控组件按各自的周期跟随任务带重排。等它让出位置后再显示，避免遮住最右一列。
        let argus = child(host, w!("ArgusTaskbarMonitor"));
        // SAFETY: 只读取可见组件的边界，隐藏组件不占位。
        if !argus.is_null()
            && unsafe { IsWindowVisible(argus) } != 0
            && let Some(other) = rect(argus)
            && end(other, vertical) > along
            && start(other, vertical) < along + side
        {
            if !self.window.is_null() {
                // SAFETY: 只隐藏当前线程的圆球，保留已预留的任务栏空间。
                unsafe {
                    ShowWindow(self.window, SW_HIDE);
                }
            }
            return;
        }
        let across = start(bar, !vertical) + (depth - side) / 2;
        let (x, y) = if vertical {
            (across, along)
        } else {
            (along, across)
        };
        if self.window.is_null() {
            self.window = create_ball(host, owner);
            if self.window.is_null() {
                self.detach();
                return;
            }
        }
        let window = self.window;
        // SAFETY: 子窗口定位使用任务栏客户区坐标；用户点击始终由自身窗口接收。
        unsafe {
            if self
                .drawn
                .as_ref()
                .is_none_or(|(d, v)| *d != side || v != reading)
            {
                if !paint(window, side, reading) {
                    self.detach();
                    return;
                }
                self.drawn = Some((side, reading.clone()));
            }
            if rect(window).is_none_or(|r| r.left != x || r.top != y)
                || IsWindowVisible(window) == 0
            {
                let mut p = POINT { x, y };
                ScreenToClient(host, &mut p);
                SetWindowPos(
                    window,
                    HWND_TOP,
                    p.x,
                    p.y,
                    side,
                    side,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }
    }
}

fn create_ball(host: HWND, owner: HWND) -> HWND {
    // SAFETY: 私有类使用静态窗口过程，跨线程只传递主窗口句柄，不持有 GPUI 对象。
    unsafe {
        let instance = GetModuleHandleW(null());
        let class = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(ball_proc),
            hInstance: instance,
            hCursor: LoadCursorW(null_mut(), IDC_HAND),
            lpszClassName: CLASS,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            return null_mut();
        }
        let window = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_NOPARENTNOTIFY | WS_EX_NOACTIVATE,
            CLASS,
            w!("Boost-Anything"),
            WS_CHILD | WS_CLIPSIBLINGS,
            0,
            0,
            1,
            1,
            host,
            null_mut(),
            instance,
            null(),
        );
        if !window.is_null() {
            SetWindowLongPtrW(window, GWLP_USERDATA, owner as isize);
            // 跨线程父子关系可能把键鼠队列关联起来。解除关联，保持任务栏输入独立。
            let other = GetWindowThreadProcessId(host, null_mut());
            if other != 0 && other != GetCurrentThreadId() {
                AttachThreadInput(GetCurrentThreadId(), other, 0);
            }
        }
        window
    }
}

unsafe extern "system" fn ball_proc(window: HWND, message: u32, wp: usize, lp: isize) -> isize {
    // SAFETY: GWLP_USERDATA 仅保存创建时记录的 HWND，沿用托盘的双击和右键分派逻辑。
    unsafe {
        match message {
            WM_LBUTTONDBLCLK | WM_RBUTTONUP => {
                let owner = GetWindowLongPtrW(window, GWLP_USERDATA) as HWND;
                if !owner.is_null() {
                    PostMessageW(owner, tray::CALLBACK, 1, message as isize);
                }
                0
            }
            WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
            _ => DefWindowProcW(window, message, wp, lp),
        }
    }
}

/// GDI 绘制透明小窗时不会填写 alpha。先取得白字覆盖率，再合成抗锯齿圆环和深色圆心。
fn paint(window: HWND, side: i32, reading: &Reading) -> bool {
    let bitmap = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: side,
            biHeight: -side,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = null_mut();
    let text: Vec<u16> = reading.text.encode_utf16().collect();
    // SAFETY: 位图为自顶向下的 32 位 DIB，仅持有 side² 个像素。销毁前还原 DC 中的对象。
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return false;
        }
        let bmp = CreateDIBSection(dc, &bitmap, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bmp.is_null() {
            DeleteDC(dc);
            return false;
        }
        let old = SelectObject(dc, bmp);
        let mut rect = RECT {
            right: side,
            bottom: side,
            ..Default::default()
        };
        let size = if !reading.text.is_ascii() {
            (side * 3 / 4 / text.len().max(1) as i32).max(6)
        } else if text.len() >= 4 {
            side * 30 / 100
        } else {
            side * 36 / 100
        };
        let font = CreateFontW(
            -size,
            0,
            0,
            0,
            FW_BOLD as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            ANTIALIASED_QUALITY as u32,
            0,
            if reading.text.is_ascii() {
                w!("Segoe UI")
            } else {
                w!("Microsoft YaHei UI")
            },
        );
        let previous = SelectObject(dc, font);
        SetTextColor(dc, 0xffffff);
        SetBkColor(dc, 0);
        PatBlt(dc, 0, 0, side, side, BLACKNESS);
        DrawTextW(
            dc,
            text.as_ptr(),
            text.len() as i32,
            &mut rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        GdiFlush();
        let pixels = std::slice::from_raw_parts_mut(bits.cast::<u32>(), (side * side) as usize);
        circle(pixels, side, reading.load);
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let ok = UpdateLayeredWindow(
            window,
            null_mut(),
            null(),
            &SIZE { cx: side, cy: side },
            dc,
            &POINT::default(),
            0,
            &blend,
            ULW_ALPHA,
        ) != 0;
        SelectObject(dc, previous);
        DeleteObject(font);
        SelectObject(dc, old);
        DeleteObject(bmp);
        DeleteDC(dc);
        ok
    }
}

fn circle(pixels: &mut [u32], side: i32, load: u32) {
    let radius = side as f32 / 2.;
    let color = tray::load_color(load);
    for (i, pixel) in pixels.iter_mut().enumerate() {
        let x = (i as i32 % side) as f32 + 0.5 - radius;
        let y = (i as i32 / side) as f32 + 0.5 - radius;
        let inset = radius - x.hypot(y);
        let alpha = (inset + 0.5).clamp(0., 1.);
        let angle = x.atan2(-y).rem_euclid(std::f32::consts::TAU);
        let ring = if angle * 100. <= load as f32 * std::f32::consts::TAU {
            color
        } else {
            0x496681
        };
        let rim = (radius * 0.13 + 0.5 - inset).clamp(0., 1.);
        let text = (*pixel & 255) as f32 / 255.;
        let channel = |shift: u32, base: f32| {
            let center = base + (255. - base) * text;
            let value = center + (((ring >> shift) & 255) as f32 - center) * rim;
            ((value * alpha).round() as u32) << shift
        };
        *pixel = ((alpha * 255.).round() as u32) << 24
            | channel(16, 15.)
            | channel(8, 36.)
            | channel(0, 57.);
    }
}
