#![windows_subsystem = "windows"]

mod boost;
mod shell;
mod taskbar;
mod tray;
mod view;

use gpui::{AppContext, Application, Bounds, WindowBounds, WindowKind, WindowOptions, px, size};
use windows_sys::{
    Win32::{Foundation::*, System::Threading::CreateMutexW},
    core::w,
};

fn main() {
    // 只有双击或菜单发起的工作进程会进入此分支。登录启动与普通启动都只显示浮窗。
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--boost-once")
    {
        std::process::exit(boost::worker() as i32);
    }
    // SAFETY: 互斥量仅用于同一桌面会话内的单实例检测，进程退出时自动关闭。
    let _instance = unsafe {
        let raw = CreateMutexW(std::ptr::null(), 0, w!("Local\\Boost-Anything.UI"));
        if raw.is_null() || GetLastError() == ERROR_ALREADY_EXISTS {
            return;
        }
        boost::Handle(raw)
    };
    Application::new().run(|cx| {
        let side = px(shell::DIAMETER as f32);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(side, side),
                cx,
            ))),
            titlebar: None,
            kind: WindowKind::PopUp,
            focus: false,
            show: false,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        };
        if let Err(err) = cx.open_window(options, |window, cx| {
            cx.new(|cx| view::Ball::new(window, cx))
        }) {
            shell::error(&format!("无法创建加速球窗口。{err}"));
            cx.quit();
        }
    });
}
