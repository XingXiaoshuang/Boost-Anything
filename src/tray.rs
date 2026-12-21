//! 通知区保留固定的操作入口，百分比圆球单独嵌入任务栏。
use std::{mem::size_of, ptr::null};
use windows_sys::Win32::{
    Foundation::HWND,
    System::LibraryLoader::GetModuleHandleW,
    UI::{Shell::*, WindowsAndMessaging::*},
};

pub const CALLBACK: u32 = WM_APP + 71;

pub fn load_color(load: u32) -> u32 {
    match load {
        90.. => 0xff837b,
        75.. => 0xffc85c,
        _ => 0x49ebcf,
    }
}

fn data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    }
}

pub fn remove(hwnd: HWND) {
    // SAFETY: 由所属窗口线程按 HWND 和图标 ID 注销。
    unsafe {
        Shell_NotifyIconW(NIM_DELETE, &data(hwnd));
    }
}

pub fn update(hwnd: HWND, label: &str) -> bool {
    let mut icon = data(hwnd);
    icon.uFlags = NIF_MESSAGE | NIF_TIP | NIF_ICON;
    icon.uCallbackMessage = CALLBACK;
    let tip = format!("Boost-Anything · {label}\n双击加速，右键设置");
    for (target, c) in icon.szTip.iter_mut().take(127).zip(tip.encode_utf16()) {
        *target = c;
    }
    // SAFETY: 窗口属于本线程，应用图标由系统共享并管理生命周期。
    unsafe {
        icon.hIcon = LoadIconW(GetModuleHandleW(null()), std::ptr::without_provenance(1));
        if icon.hIcon.is_null() {
            return false;
        }
        Shell_NotifyIconW(NIM_MODIFY, &icon) != 0 || Shell_NotifyIconW(NIM_ADD, &icon) != 0
    }
}
