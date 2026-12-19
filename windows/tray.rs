use super::microphone;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::{
    ptr::{null, null_mut},
    sync::Mutex,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::{CreateFontW, DeleteObject, FW_SEMIBOLD},
    System::LibraryLoader::GetModuleHandleW,
    UI::{Shell::*, WindowsAndMessaging::*},
};

static STATUS: Mutex<&str> = Mutex::new("Starting…");
static MIC: Mutex<(&str, bool)> = Mutex::new(("Waiting for a Mac app to use the mic", false));
static WINDOW: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(null_mut());
const MIC_CHANGED: u32 = WM_APP + 2;

pub fn mic_status(text: &'static str, active: bool) {
    *MIC.lock().unwrap() = (text, active);
    let hwnd = WINDOW.load(Ordering::Acquire);
    if !hwnd.is_null() {
        unsafe {
            PostMessageW(hwnd, MIC_CHANGED, 0, 0);
        }
    }
}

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
fn waveform(active: bool) -> HICON {
    let mut pixels = [0u32; 16 * 16];
    for (bar, height) in [4, 10, 14, 8, 4].into_iter().enumerate() {
        for y in (16 - height) / 2..(16 + height) / 2 {
            let x = 1 + bar * 3;
            pixels[y * 16 + x..y * 16 + x + 2].fill(if active { 0xffff9f38 } else { 0xff24bfa5 });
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
        let active = MIC.lock().unwrap().1;
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_TIP | NIF_MESSAGE,
            uCallbackMessage: EVENT,
            hIcon: waveform(active),
            ..Default::default()
        };
        let title = wide(if active {
            "Soundhop · Sharing microphone"
        } else {
            "Soundhop"
        });
        data.szTip[..title.len()].copy_from_slice(&title);
        let ok = Shell_NotifyIconW(action, &data) != 0;
        DestroyIcon(data.hIcon);
        ok
    }
}
fn pair(hwnd: HWND) {
    unsafe {
        let dialog = DialogBoxParamW(
            GetModuleHandleW(null()),
            101usize as *const u16,
            hwnd,
            Some(pair_dialog),
            0,
        );
        if dialog == -1 {
            error("Could not open the Soundhop pairing window.");
        }
    }
}

unsafe extern "system" fn pair_dialog(hwnd: HWND, msg: u32, w: WPARAM, _: LPARAM) -> isize {
    use crate::pairing::{self, Progress};
    use std::sync::atomic::Ordering;
    unsafe {
        match msg {
            WM_INITDIALOG | WM_COMMAND if msg == WM_INITDIALOG || w as u16 == 103 => {
                if msg == WM_INITDIALOG {
                    let title = format!("This PC   ·   {}", soundhop::discovery::computer_name());
                    SetDlgItemTextW(hwnd, 104, wide(&title).as_ptr());
                    SendDlgItemMessageW(hwnd, 105, BM_SETCHECK, 1, 0);
                    pairing::DISCOVERABLE.store(true, Ordering::Relaxed);
                    let mut size = RECT {
                        bottom: 15,
                        ..Default::default()
                    };
                    MapDialogRect(hwnd, &mut size);
                    let font = CreateFontW(
                        -size.bottom,
                        0,
                        0,
                        0,
                        FW_SEMIBOLD as i32,
                        0,
                        0,
                        0,
                        1,
                        0,
                        0,
                        0,
                        0,
                        wide("Segoe UI").as_ptr(),
                    );
                    if !font.is_null() {
                        SetWindowLongPtrW(hwnd, GWLP_USERDATA, font as isize);
                        SendDlgItemMessageW(hwnd, 101, WM_SETFONT, font as usize, 1);
                    }
                }
                SetDlgItemTextW(hwnd, 101, wide(&pairing::generate()).as_ptr());
                SetDlgItemTextW(
                    hwnd,
                    102,
                    wide("Valid for two minutes. Keep this code private.").as_ptr(),
                );
                SetTimer(hwnd, 1, 500, None);
            }
            WM_COMMAND if w as u16 == 105 => {
                let checked = SendDlgItemMessageW(hwnd, 105, BM_GETCHECK, 0, 0) == 1;
                pairing::DISCOVERABLE.store(checked, Ordering::Relaxed);
            }
            WM_DESTROY => {
                let font = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
                if font != 0 {
                    DeleteObject(font as _);
                }
                return 0;
            }
            WM_TIMER => {
                let message = match pairing::progress() {
                    Progress::Waiting(left) => format!(
                        "Expires in {}:{:02}. Keep this code private.",
                        left / 60,
                        left % 60
                    ),
                    Progress::Paired => {
                        KillTimer(hwnd, 1);
                        SetDlgItemTextW(hwnd, 101, wide("Paired").as_ptr());
                        SetDlgItemTextW(hwnd, 2, wide("Done").as_ptr());
                        EnableWindow(GetDlgItem(hwnd, 103), 0);
                        EnableWindow(GetDlgItem(hwnd, 105), 0);
                        SetDlgItemTextW(
                            hwnd,
                            100,
                            wide("Ready to receive audio from your Mac.").as_ptr(),
                        );
                        "The new pairing is saved in Credential Manager.".to_owned()
                    }
                    state => {
                        KillTimer(hwnd, 1);
                        pairing::cancel();
                        SetDlgItemTextW(hwnd, 101, wide("").as_ptr());
                        if matches!(state, Progress::Failed) {
                            "Could not save the pairing. Check Credential Manager.".to_owned()
                        } else {
                            "This code expired. Choose New code to try again.".to_owned()
                        }
                    }
                };
                SetDlgItemTextW(hwnd, 102, wide(&message).as_ptr());
            }
            WM_CLOSE | WM_COMMAND if msg == WM_CLOSE || w as u16 == 2 => {
                KillTimer(hwnd, 1);
                pairing::cancel();
                EndDialog(hwnd, 0);
            }
            _ => return 0,
        }
        1
    }
}

unsafe extern "system" fn window(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            MIC_CHANGED => {
                notify(hwnd, NIM_MODIFY);
                0
            }
            EVENT if matches!(l as u32, WM_LBUTTONUP | WM_RBUTTONUP) => {
                let menu = CreatePopupMenu();
                let info = format!("Soundhop  ·  {}", *STATUS.lock().unwrap());
                AppendMenuW(menu, MF_GRAYED, 0, wide(&info).as_ptr());
                AppendMenuW(menu, MF_SEPARATOR, 0, null());
                let allowed = microphone::allowed();
                if allowed {
                    AppendMenuW(menu, MF_GRAYED, 0, wide(MIC.lock().unwrap().0).as_ptr());
                }
                AppendMenuW(
                    menu,
                    if allowed {
                        MF_CHECKED
                    } else if microphone::paired() {
                        0
                    } else {
                        MF_GRAYED
                    },
                    4,
                    wide("Allow microphone sharing").as_ptr(),
                );
                let choices = microphone::choices();
                let inputs = CreatePopupMenu();
                for (i, (_, name, checked)) in choices.iter().enumerate() {
                    AppendMenuW(
                        inputs,
                        if *checked { MF_CHECKED } else { 0 },
                        100 + i,
                        wide(name).as_ptr(),
                    );
                }
                AppendMenuW(menu, MF_POPUP, inputs as usize, wide("Microphone").as_ptr());
                AppendMenuW(menu, MF_SEPARATOR, 0, null());
                AppendMenuW(menu, 0, 3, wide("Pair with Mac…").as_ptr());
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
                    3 => pair(hwnd),
                    4 => microphone::allow(!allowed),
                    i if i >= 100 => {
                        if let Some((id, _, _)) = choices.get((i - 100) as usize) {
                            microphone::select(id.clone());
                        }
                    }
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
pub fn run(needs_pairing: bool) {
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
        WINDOW.store(hwnd, Ordering::Release);
        if needs_pairing {
            pair(hwnd);
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
