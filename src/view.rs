//! GPUI 只在内存占用变化、模式切换、加速动画或结果更新时重绘。
use crate::{
    boost,
    shell::{self, Event},
};
use gpui::{
    Context, FontWeight, PathBuilder, Timer, Window, canvas, div, linear_color_stop,
    linear_gradient, point, prelude::*, px, rgb,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    f32::consts::TAU,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::Shell::{NIM_DELETE, NIM_MODIFY},
};

pub struct Ball {
    hwnd: HWND,
    dock: bool,
    load: Option<u32>,
    busy: bool,
    result: Option<(String, String, Instant)>,
    phase: f32,
}
impl Ball {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let hwnd = match window.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Win32(handle)) => handle.hwnd.get() as HWND,
            _ => std::ptr::null_mut(),
        };
        let (tx, rx) = async_channel::unbounded();
        let dock = shell::docked();
        if hwnd.is_null() || !shell::attach(hwnd, tx) {
            shell::error("无法初始化加速球窗口。");
            cx.quit();
        }
        // 窗口建好后再应用物理像素位置，防止创建期间同步收到尺寸变化。
        cx.spawn(async move |this, cx| {
            shell::layout(hwnd, dock);
            while let Ok(event) = rx.recv().await {
                if matches!(event, Event::Quit) {
                    shell::tray(hwnd, NIM_DELETE, "");
                    let _ = cx.update(|app| app.quit());
                    break;
                }
                // SetWindowPos 同步发送 WM_SIZE。先释放实体和 App 借用，确保 GPUI 能更新视口。
                let Ok(mode) = this.update(cx, |ball, cx| match event {
                    Event::Mode(dock) => {
                        ball.dock = dock;
                        cx.notify();
                        Some(dock)
                    }
                    Event::Reposition => Some(ball.dock),
                    Event::Boost => {
                        ball.start(cx);
                        None
                    }
                    Event::Quit => None,
                }) else {
                    break;
                };
                if let Some(dock) = mode {
                    shell::layout(hwnd, dock);
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                Timer::after(Duration::from_secs(1)).await;
                if this
                    .update(cx, |ball, cx| {
                        let load = boost::memory().map(|m| m.dwMemoryLoad);
                        let expired = ball
                            .result
                            .as_ref()
                            .is_some_and(|(_, _, until)| Instant::now() >= *until);
                        if expired {
                            ball.result = None;
                        }
                        if expired || load != ball.load {
                            ball.load = load;
                            ball.refresh(cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let ball = Self {
            hwnd,
            dock,
            load: boost::memory().map(|m| m.dwMemoryLoad),
            busy: false,
            result: None,
            phase: 0.,
        };
        ball.refresh(cx);
        ball
    }
    fn labels(&self) -> (String, String) {
        if self.busy {
            return ("加速中".into(), String::new());
        }
        if let Some((number, label, _)) = &self.result {
            return (number.clone(), label.clone());
        }
        (
            self.load
                .map_or_else(|| "--".to_string(), |n| format!("{n}%")),
            "内存".into(),
        )
    }
    fn refresh(&self, cx: &mut Context<Self>) {
        let (value, label) = self.labels();
        shell::tray(self.hwnd, NIM_MODIFY, &format!("{label} {value}"));
        cx.notify();
    }
    fn start(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.result = None;
        self.refresh(cx);
        // 工作进程等待和 UAC 均在后台，保持右键菜单和拖动可用。
        let task = cx.background_spawn(async { boost::run() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |ball, cx| {
                ball.busy = false;
                ball.load = boost::memory().map(|m| m.dwMemoryLoad);
                let (value, label) = match result {
                    Ok((mib, partial)) => {
                        let value = if mib >= 1024 {
                            format!("{:.1}G", mib as f64 / 1024.)
                        } else {
                            format!("{mib}M")
                        };
                        (value, if partial { "部分释放" } else { "已释放" })
                    }
                    Err(message) => (message.to_string(), ""),
                };
                ball.result = Some((value, label.into(), Instant::now() + Duration::from_secs(4)));
                ball.refresh(cx);
            });
        })
        .detach();
    }
}

/// 环形表盘共用同一套几何。正常时弧长表示物理内存负载，处理期间显示旋转短弧。
fn gauge(diameter: f32, progress: f32, phase: f32, color: u32) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let center = bounds.center();
            let width = if diameter > 40. { 4. } else { 2.5 };
            let radius = diameter * 0.5 - width * 0.5;
            for (fraction, tint) in [(1., 0x324962), (progress, color)] {
                if fraction <= 0. {
                    continue;
                }
                let mut path = PathBuilder::stroke(px(width));
                let steps = (fraction * 128.).ceil() as usize;
                for i in 0..=steps {
                    let angle = TAU * (phase + fraction * i as f32 / steps as f32 - 0.25);
                    let p = point(
                        center.x + px(radius * angle.cos()),
                        center.y + px(radius * angle.sin()),
                    );
                    if i == 0 {
                        path.move_to(p);
                    } else {
                        path.line_to(p);
                    }
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, rgb(tint));
                }
            }
        },
    )
    .size(px(diameter))
}

impl Render for Ball {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        if self.busy {
            self.phase = (self.phase + 0.016) % 1.;
            window.request_animation_frame();
        }
        let (value, label) = self.labels();
        let load = self.load.unwrap_or(0);
        let color = match load {
            90.. => 0xff837b,
            75.. => 0xffc85c,
            _ => 0x49ebcf,
        };
        let progress = if self.busy { 0.29 } else { load as f32 / 100. };
        let phase = if self.busy { self.phase } else { 0. };
        let compact = self.dock;
        let result = self.result.is_some() || self.busy;
        let font_size = if compact {
            if result { 13. } else { 17. }
        } else if result {
            13.
        } else {
            21.
        };
        let mut surface = div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .relative()
            .font_family("Microsoft YaHei UI")
            .cursor_pointer()
            .bg(linear_gradient(
                155.,
                linear_color_stop(rgb(0x213e5a), 0.),
                linear_color_stop(rgb(0x0b162a), 1.),
            ));
        if compact {
            surface = surface
                .gap(px(8.))
                .child(gauge(22., progress, phase, color));
        } else {
            surface = surface.child(
                div()
                    .absolute()
                    .top(px(4.))
                    .left(px(4.))
                    .child(gauge(68., progress, phase, color)),
            );
        }
        surface.child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(font_size))
                        .line_height(px(font_size + 3.))
                        .text_color(rgb(0xf4faff))
                        .child(value),
                )
                .when(!label.is_empty() && (!compact || result), |view| {
                    view.child(
                        div()
                            .text_size(px(10.))
                            .line_height(px(12.))
                            .text_color(rgb(0xabc9df))
                            .child(label),
                    )
                }),
        )
    }
}
