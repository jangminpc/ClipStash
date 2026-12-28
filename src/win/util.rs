//! 자잘한 Win32 도우미 함수들.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;

use clipstash::template::LocalTime;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows_sys::Win32::System::SystemInformation::{GetLocalTime, OSVERSIONINFOW};
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Rust 문자열 → NUL 로 끝나는 UTF-16
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 고정 크기 버퍼(szTip 등)에 문자열을 잘라서 복사
pub fn copy_to_buf(buf: &mut [u16], s: &str) {
    let w: Vec<u16> = s.encode_utf16().take(buf.len() - 1).collect();
    buf[..w.len()].copy_from_slice(&w);
    buf[w.len()] = 0;
}

pub fn from_wide(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn local_time() -> LocalTime {
    let st = unsafe {
        let mut st = std::mem::zeroed();
        GetLocalTime(&mut st);
        st
    };
    LocalTime {
        year: st.wYear,
        month: st.wMonth as u8,
        day: st.wDay as u8,
        hour: st.wHour as u8,
        minute: st.wMinute as u8,
        second: st.wSecond as u8,
        weekday: st.wDayOfWeek as u8,
    }
}

pub fn exe_path() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("clipstash.exe"))
}

/// 데이터 폴더. 실행 파일 옆에 `data` 폴더나 `portable.txt` 가 있으면 휴대용 모드로
/// 그 폴더를 쓰고, 아니면 `%APPDATA%\ClipStash` 를 씁니다.
pub fn data_dir() -> PathBuf {
    let exe = exe_path();
    if let Some(dir) = exe.parent() {
        if dir.join("data").is_dir() || dir.join("portable.txt").exists() {
            return dir.join("data");
        }
    }
    match std::env::var_os("APPDATA") {
        Some(a) => PathBuf::from(a).join("ClipStash"),
        None => exe.parent().map(|d| d.join("data")).unwrap_or_else(|| PathBuf::from("data")),
    }
}

/// 창을 만든 프로세스의 실행 파일 이름(예: "chrome.exe")
pub fn process_name_of_window(hwnd: HWND) -> Option<String> {
    if hwnd.is_null() {
        return None;
    }
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 {
            return None;
        }
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
        CloseHandle(h);
        if ok == 0 {
            return None;
        }
        let full = OsString::from_wide(&buf[..len as usize]);
        Path::new(&full).file_name().map(|n| n.to_string_lossy().into_owned())
    }
}

pub fn class_name(hwnd: HWND) -> String {
    let mut cls = [0u16; 128];
    let n = unsafe { GetClassNameW(hwnd, cls.as_mut_ptr(), cls.len() as i32) };
    from_wide(&cls[..n.max(0) as usize])
}

/// 창 안에서 실제로 키를 받는 자식 창(PuTTY 를 품은 SuperPuTTY 처럼 다른 프로그램의 창일 수도 있음)
pub fn focused_child(top: HWND) -> Option<HWND> {
    unsafe {
        let tid = GetWindowThreadProcessId(top, null_mut());
        let mut gi: GUITHREADINFO = std::mem::zeroed();
        gi.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
        (GetGUIThreadInfo(tid, &mut gi) != 0 && !gi.hwndFocus.is_null() && gi.hwndFocus != top).then_some(gi.hwndFocus)
    }
}

/// 프로세스가 관리자 권한인지. 권한이 모자라 물어볼 수 없으면 `Err`.
unsafe fn elevated(process: HANDLE) -> Result<bool, ()> {
    let mut token: HANDLE = null_mut();
    if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
        return if GetLastError() == ERROR_ACCESS_DENIED { Err(()) } else { Ok(false) };
    }
    let mut e = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut n = 0u32;
    let size = std::mem::size_of::<TOKEN_ELEVATION>() as u32;
    let ok = GetTokenInformation(token, TokenElevation, &mut e as *mut _ as *mut _, size, &mut n);
    CloseHandle(token);
    Ok(ok != 0 && e.TokenIsElevated != 0)
}

/// 관리자 권한 창이라서 우리가 보내는 키를 Windows 가 막는지
pub fn blocks_our_keys(hwnd: HWND) -> bool {
    unsafe {
        if elevated(GetCurrentProcess()) == Ok(true) {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return false;
        }
        let r = elevated(h);
        CloseHandle(h);
        r != Ok(false)
    }
}

/// 붙여넣을 수 있는 보통 작업 창인지(작업 표시줄, 바탕 화면, 우리 창 등은 아님)
pub fn is_paste_window(h: HWND) -> bool {
    unsafe {
        if h.is_null() || IsWindowVisible(h) == 0 || is_own_window(h) || IsIconic(h) != 0 {
            return false;
        }
        let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
        if ex & WS_EX_TOOLWINDOW != 0 {
            return false;
        }
        !matches!(
            class_name(h).as_str(),
            "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "NotifyIconOverflowWindow" | "Progman" | "WorkerW"
                | "TopLevelWindowForOverflowXamlIsland" | "Windows.UI.Core.CoreWindow" | "XamlExplorerHostIslandWindow"
        ) && GetWindowTextLengthW(h) > 0
    }
}

/// 작업 표시줄·트레이 같은 창이면, 그 아래에 있는 실제 작업 창을 찾아 붙여넣을 곳으로 씁니다.
/// (트레이 아이콘을 누르면 앞 창이 작업 표시줄이 되기 때문)
pub fn paste_target(fg: HWND) -> HWND {
    unsafe {
        if is_paste_window(fg) {
            return fg;
        }
        let mut h = GetTopWindow(null_mut());
        while !h.is_null() {
            if is_paste_window(h) {
                return h;
            }
            h = GetWindow(h, GW_HWNDNEXT);
        }
        null_mut()
    }
}

pub fn is_own_window(hwnd: HWND) -> bool {
    if hwnd.is_null() {
        return false;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    pid == std::process::id()
}

pub fn shell_open(file: &str, params: Option<&str>) {
    let op = wide("open");
    let f = wide(file);
    let p = params.map(wide);
    unsafe {
        ShellExecuteW(
            null_mut(),
            op.as_ptr(),
            f.as_ptr(),
            p.as_ref().map_or(std::ptr::null(), |p| p.as_ptr()),
            std::ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}

pub fn message_box(hwnd: HWND, text: &str, flags: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    let t = wide(text);
    let c = wide("ClipStash");
    unsafe { MessageBoxW(hwnd, t.as_ptr(), c.as_ptr(), flags) }
}

// ── 시작 프로그램 등록(HKCU\...\Run) ───────────────────────────

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_VALUE: &str = "ClipStash";

fn open_run_key(access: REG_SAM_FLAGS) -> Option<HKEY> {
    let key = wide(RUN_KEY);
    let mut h: HKEY = null_mut();
    let r = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, key.as_ptr(), 0, access, &mut h) };
    (r == ERROR_SUCCESS).then_some(h)
}

fn autostart_command() -> String {
    format!("\"{}\"", exe_path().display())
}

pub fn autostart_enabled() -> bool {
    let Some(h) = open_run_key(KEY_QUERY_VALUE) else { return false };
    let name = wide(RUN_VALUE);
    let mut buf = [0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    let r = unsafe {
        let r = RegQueryValueExW(
            h,
            name.as_ptr(),
            null_mut(),
            null_mut(),
            buf.as_mut_ptr() as *mut u8,
            &mut size,
        );
        RegCloseKey(h);
        r
    };
    // 실행 파일을 옮겼다면 꺼진 것으로 봅니다(다시 켜면 새 경로로 등록).
    r == ERROR_SUCCESS && from_wide(&buf).eq_ignore_ascii_case(&autostart_command())
}

/// 자동 실행에 ClipStash 가 등록돼 있는지(경로와 상관없이)
pub fn autostart_registered() -> bool {
    let Some(h) = open_run_key(KEY_QUERY_VALUE) else { return false };
    let name = wide(RUN_VALUE);
    let r = unsafe {
        let r = RegQueryValueExW(h, name.as_ptr(), null_mut(), null_mut(), null_mut(), null_mut());
        RegCloseKey(h);
        r
    };
    r == ERROR_SUCCESS
}

pub fn set_autostart(enable: bool) -> bool {
    let Some(h) = open_run_key(KEY_SET_VALUE) else { return false };
    let name = wide(RUN_VALUE);
    let r = unsafe {
        let r = if enable {
            let v = wide(&autostart_command());
            RegSetValueExW(h, name.as_ptr(), 0, REG_SZ, v.as_ptr() as *const u8, (v.len() * 2) as u32)
        } else {
            let r = RegDeleteValueW(h, name.as_ptr());
            if r == ERROR_FILE_NOT_FOUND { ERROR_SUCCESS } else { r }
        };
        RegCloseKey(h);
        r
    };
    r == ERROR_SUCCESS
}

/// 오른쪽 클릭 메뉴 등을 어둡게/밝게(Windows 10 1903 이상). 이전 Windows 에서는 아무 일도 하지 않습니다.
pub fn set_dark_menus(dark: bool) {
    unsafe {
        let ntdll = GetModuleHandleW(wide("ntdll.dll").as_ptr());
        let Some(f) = GetProcAddress(ntdll, c"RtlGetVersion".as_ptr() as *const u8) else { return };
        let rtl_get_version: unsafe extern "system" fn(*mut OSVERSIONINFOW) -> i32 = std::mem::transmute(f);
        let mut v: OSVERSIONINFOW = std::mem::zeroed();
        v.dwOSVersionInfoSize = std::mem::size_of::<OSVERSIONINFOW>() as u32;
        if rtl_get_version(&mut v) != 0 || v.dwBuildNumber < 18362 {
            return;
        }
        let ux = LoadLibraryExW(wide("uxtheme.dll").as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if ux.is_null() {
            return;
        }
        // 이름 없이 번호로만 있는 함수: 135 = SetPreferredAppMode, 136 = FlushMenuThemes
        if let Some(f) = GetProcAddress(ux, 135 as *const u8) {
            let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(f);
            set_mode(if dark { 2 } else { 3 }); // 2 = 항상 어둡게, 3 = 항상 밝게
        }
        if let Some(f) = GetProcAddress(ux, 136 as *const u8) {
            let flush: unsafe extern "system" fn() = std::mem::transmute(f);
            flush();
        }
    }
}

// ── 마우스가 올라간 줄 표시 ─────────────────────────────────────

pub const WM_MOUSELEAVE: u32 = 0x02A3;

/// 마우스가 창을 벗어나면 `WM_MOUSELEAVE` 를 받도록 합니다.
pub fn track_leave(hwnd: HWND) {
    let mut t = TRACKMOUSEEVENT {
        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    unsafe { TrackMouseEvent(&mut t) };
}

/// 목록에서 마우스 아래 줄이 바뀌었으면 그 줄들만 다시 그립니다. `lp` 가 None 이면 벗어난 것.
pub fn update_hot_row(list: HWND, hot: &mut Option<usize>, lp: Option<LPARAM>) {
    let now = lp.and_then(|lp| {
        let r = unsafe { SendMessageW(list, LB_ITEMFROMPOINT, 0, lp) };
        ((r >> 16) & 0xFFFF == 0).then_some((r & 0xFFFF) as usize)
    });
    if lp.is_some() {
        track_leave(list);
    }
    if now == *hot {
        return;
    }
    for i in [*hot, now].into_iter().flatten() {
        unsafe {
            let mut r: RECT = std::mem::zeroed();
            if SendMessageW(list, LB_GETITEMRECT, i, &mut r as *mut RECT as LPARAM) != LB_ERR as isize {
                InvalidateRect(list, &r, 0);
            }
        }
    }
    *hot = now;
}
