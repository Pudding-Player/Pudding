//! 将已绑定的游戏窗口切到前台，确认其线程实际持有键盘焦点。
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use windows_sys::Win32::{
    Foundation::HWND,
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
            SendInput, VK_MENU,
        },
        WindowsAndMessaging::{
            GUITHREADINFO, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId,
            IsChild, IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindowAsync,
        },
    },
};

pub fn is_foreground(handle: isize) -> bool {
    let hwnd = handle as HWND;
    if hwnd.is_null() || unsafe { GetForegroundWindow() } != hwnd {
        return false;
    }
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        GetGUIThreadInfo(0, &mut info) != 0
            && info.hwndActive == hwnd
            && (info.hwndFocus == hwnd || IsChild(hwnd, info.hwndFocus) != 0)
            && GetForegroundWindow() == hwnd
    }
}

pub async fn focus_game_window(handle: isize, wait: Duration, cancel: &CancellationToken) -> bool {
    let mut process = 0;
    let thread = unsafe { GetWindowThreadProcessId(handle as HWND, &mut process) };
    if thread == 0 {
        return false;
    }
    let started = Instant::now();
    let mut restored = false;
    let mut sent_alt = false;
    loop {
        let hwnd = handle as HWND;
        let mut current_process = 0;
        if cancel.is_cancelled()
            || unsafe { GetWindowThreadProcessId(hwnd, &mut current_process) } != thread
            || current_process != process
        {
            return false;
        }
        if is_foreground(handle) {
            return true;
        }
        if !restored && unsafe { IsIconic(hwnd) } != 0 {
            unsafe { ShowWindowAsync(hwnd, SW_RESTORE) };
            restored = true;
        }
        unsafe { SetForegroundWindow(hwnd) };
        if !sent_alt
            && started.elapsed() >= Duration::from_millis(300)
            && unsafe { GetForegroundWindow() } != hwnd
            && unsafe { GetAsyncKeyState(VK_MENU as i32) } as u16 & 0x8000 == 0
        {
            sent_alt = true;
            let event = |flags| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VK_MENU,
                        dwFlags: flags,
                        ..Default::default()
                    },
                },
            };
            let keys = [event(0), event(KEYEVENTF_KEYUP)];
            unsafe {
                if SendInput(2, keys.as_ptr(), size_of::<INPUT>() as i32) == 1 {
                    SendInput(1, &keys[1], size_of::<INPUT>() as i32);
                }
                SetForegroundWindow(hwnd);
            }
        }
        if is_foreground(handle) {
            return true;
        }
        let remaining = wait.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return false;
        }
        tokio::select! {
            _ = cancel.cancelled() => return false,
            _ = tokio::time::sleep(remaining.min(Duration::from_millis(100))) => {}
        }
    }
}
