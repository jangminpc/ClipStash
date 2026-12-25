//! 대상 창으로 돌아가서 붙여넣기 키(보통 Ctrl+V, 터미널은 Shift+Insert 등)를 보냅니다.

use clipstash::config::PasteKey;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    let extended = matches!(
        vk,
        VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_INSERT | VK_DELETE | VK_RCONTROL | VK_RMENU | VK_LWIN | VK_RWIN
    );
    let mut flags = if up { KEYEVENTF_KEYUP } else { 0 };
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    // 원격 데스크톱·가상 머신·일부 터미널은 스캔 코드를 보므로 같이 채웁니다.
    let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16;
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 },
        },
    }
}

fn send(inputs: &[INPUT]) {
    if inputs.is_empty() {
        return;
    }
    unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32) };
}

/// 아무 기능도 배정되지 않은 가상 키
const NO_KEY: VIRTUAL_KEY = 0xE8;

/// 사용자가 아직 누르고 있는 Shift/Ctrl/Alt/Win 을 떼어 줍니다(안 그러면 Ctrl+Shift+V 처럼 섞임).
fn release_modifiers() {
    let mut v = Vec::new();
    for vk in [VK_LSHIFT, VK_RSHIFT, VK_LCONTROL, VK_RCONTROL, VK_LMENU, VK_RMENU, VK_LWIN, VK_RWIN] {
        if unsafe { GetAsyncKeyState(vk as i32) } as u16 & 0x8000 != 0 {
            // Alt/Win 만 눌렀다 뗀 것으로 보이면 메뉴 막대나 시작 메뉴가 열리므로, 아무 일도 안 하는 키를 끼웁니다.
            if v.is_empty() && matches!(vk, VK_LMENU | VK_RMENU | VK_LWIN | VK_RWIN) {
                v.extend([key(NO_KEY, false), key(NO_KEY, true)]);
            }
            v.push(key(vk, true));
        }
    }
    send(&v);
}

/// 대상 창을 앞으로 가져옵니다.
pub fn focus(target: HWND) -> bool {
    unsafe {
        if target.is_null() || IsWindow(target) == 0 {
            return false;
        }
        if IsIconic(target) != 0 {
            ShowWindow(target, SW_RESTORE);
        }
        SetForegroundWindow(target);
        // 포커스가 넘어갈 시간을 잠깐 줍니다.
        for _ in 0..20 {
            if GetForegroundWindow() == target {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
        GetForegroundWindow() == target
    }
}

/// 콘솔 창 메뉴의 "붙여넣기" 명령 번호(ID_CONSOLE_PASTE)
const CONSOLE_PASTE: usize = 0xFFF1;

fn chord(mods: &[VIRTUAL_KEY], vk: VIRTUAL_KEY) -> Vec<INPUT> {
    let mut v: Vec<INPUT> = mods.iter().map(|m| key(*m, false)).collect();
    v.extend([key(vk, false), key(vk, true)]);
    v.extend(mods.iter().rev().map(|m| key(*m, true)));
    v
}

pub fn send_paste(target: HWND, how: PasteKey, cursor_back: Option<usize>) {
    release_modifiers();
    match how {
        PasteKey::CtrlV => send(&chord(&[VK_CONTROL], b'V' as u16)),
        PasteKey::ShiftInsert => send(&chord(&[VK_SHIFT], VK_INSERT)),
        PasteKey::CtrlShiftV => send(&chord(&[VK_CONTROL, VK_SHIFT], b'V' as u16)),
        PasteKey::ConsoleMenu => unsafe {
            PostMessageW(target, WM_SYSCOMMAND, CONSOLE_PASTE, 0);
        },
    }
    if let Some(n) = cursor_back.filter(|&n| n > 0) {
        // 붙여넣기가 끝날 때까지 잠깐 기다린 뒤 커서를 옮깁니다.
        std::thread::sleep(std::time::Duration::from_millis(60));
        let mut v = Vec::new();
        for _ in 0..n.min(5000) {
            v.push(key(VK_LEFT, false));
            v.push(key(VK_LEFT, true));
        }
        send(&v);
    }
}

/// 순차 붙여넣기: 사용자가 Ctrl 을 아직 누르고 있으면 그 상태에 맞춰 나머지 키만 보냅니다.
pub fn queue_paste(target: HWND, how: PasteKey) {
    let ctrl_held = unsafe { GetAsyncKeyState(VK_CONTROL as i32) } as u16 & 0x8000 != 0;
    let v = match how {
        PasteKey::ConsoleMenu => {
            unsafe { PostMessageW(target, WM_SYSCOMMAND, CONSOLE_PASTE, 0) };
            return;
        }
        PasteKey::ShiftInsert if ctrl_held => {
            let mut v = vec![key(VK_CONTROL, true)];
            v.extend(chord(&[VK_SHIFT], VK_INSERT));
            v.push(key(VK_CONTROL, false));
            v
        }
        PasteKey::ShiftInsert => chord(&[VK_SHIFT], VK_INSERT),
        PasteKey::CtrlShiftV if ctrl_held => chord(&[VK_SHIFT], b'V' as u16),
        PasteKey::CtrlShiftV => chord(&[VK_CONTROL, VK_SHIFT], b'V' as u16),
        PasteKey::CtrlV if ctrl_held => chord(&[], b'V' as u16),
        PasteKey::CtrlV => chord(&[VK_CONTROL], b'V' as u16),
    };
    send(&v);
}
