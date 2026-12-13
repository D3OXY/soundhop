use std::{
    ptr::{null, null_mut},
    sync::Mutex,
};
use windows_sys::Win32::{
    Foundation::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{Shell::*, WindowsAndMessaging::*},
};

static STATUS: Mutex<&str> = Mutex::new("Starting…");
const EVENT: u32 = WM_APP + 1;
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
pub fn status(text: &'static str) {
    *STATUS.lock().unwrap() = text;
}
pub fn error(text: &str) {
    unsafe {
        MessageBoxW(
            null_mut(),
            wide(text).as_ptr(),
            wide("Soundhop").as_ptr(),
            MB_ICONERROR,
        );
    }
}
fn on_login() -> bool {
    windows_registry::CURRENT_USER
        .open(RUN)
        .and_then(|k| k.get_string("Soundhop"))
        .is_ok()
}
fn toggle_login() {
    let Ok(path) = std::env::current_exe() else {
        return;
    };
    let result = windows_registry::CURRENT_USER.create(RUN).and_then(|key| {
        if on_login() {
            key.remove_value("Soundhop")
        } else {
            key.set_string("Soundhop", format!("\"{}\"", path.display()))
        }
    });
    if result.is_err() {
        error("Could not update launch at sign-in.")
    }
}
// Small high-contrast waveform for the notification area.
fn waveform() -> HICON {
    let mut pixels = [0u32; 16 * 16];
    for (bar, height) in [4, 10, 14, 8, 4].into_iter().enumerate() {
        for y in (16 - height) / 2..(16 + height) / 2 {
            let x = 1 + bar * 3;
            pixels[y * 16 + x..y * 16 + x + 2].fill(0xff24bfa5);
        }
    }
    unsafe {
        CreateIcon(
            GetModuleHandleW(null()),
            16,
            16,
            1,
            32,
            [0u8; 32].as_ptr(),
            pixels.as_ptr().cast(),
        )
    }
}

fn notify(hwnd: HWND, action: u32) -> bool {
    unsafe {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_TIP | NIF_MESSAGE,
            uCallbackMessage: EVENT,
            hIcon: waveform(),
            ..Default::default()
        };
        let title = wide("Soundhop");
        data.szTip[..title.len()].copy_from_slice(&title);
        let ok = Shell_NotifyIconW(action, &data) != 0;
        DestroyIcon(data.hIcon);
        ok
    }
}
unsafe extern "system" fn window(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            EVENT if matches!(l as u32, WM_LBUTTONUP | WM_RBUTTONUP) => {
                let menu = CreatePopupMenu();
                let info = format!("Soundhop  ·  {}", *STATUS.lock().unwrap());
                AppendMenuW(menu, MF_GRAYED, 0, wide(&info).as_ptr());
                AppendMenuW(menu, MF_SEPARATOR, 0, null());
                AppendMenuW(
                    menu,
                    if on_login() { MF_CHECKED } else { 0 },
                    1,
                    wide("Launch at sign-in").as_ptr(),
                );
                AppendMenuW(menu, 0, 2, wide("Quit Soundhop").as_ptr());
                let mut pt = POINT::default();
                GetCursorPos(&mut pt);
                SetForegroundWindow(hwnd);
                let action = TrackPopupMenu(
                    menu,
                    TPM_RETURNCMD | TPM_RIGHTBUTTON,
                    pt.x,
                    pt.y,
                    0,
                    hwnd,
                    null(),
                );
                DestroyMenu(menu);
                match action {
                    1 => toggle_login(),
                    2 => {
                        DestroyWindow(hwnd);
                    }
                    _ => {}
                }
                0
            }
            WM_DESTROY => {
                notify(hwnd, NIM_DELETE);
                PostQuitMessage(0);
                0
            }
            _ if msg >= 0xc000
                && msg == RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) =>
            {
                notify(hwnd, NIM_ADD);
                0
            }
            _ => DefWindowProcW(hwnd, msg, w, l),
        }
    }
}
pub fn run() {
    unsafe {
        let name = wide("Soundhop");
        let instance = GetModuleHandleW(null());
        let class = WNDCLASSW {
            lpfnWndProc: Some(window),
            hInstance: instance,
            lpszClassName: name.as_ptr(),
            ..Default::default()
        };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(
            0,
            name.as_ptr(),
            name.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() || !notify(hwnd, NIM_ADD) {
            return error("Could not add the Soundhop tray icon.");
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
