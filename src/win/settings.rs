//! 설정 창: 자주 바꾸는 설정을 클릭으로 바꿉니다. 저장하면 config.toml 의 해당 줄만 바꾸고
//! (주석·템플릿·제외 목록은 그대로) 곧바로 다시 읽어 적용합니다.

use std::cell::RefCell;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use clipstash::config::{set_top_level_values, Config, PopupPosition, Theme, DEFAULT_CONFIG_TOML};
use clipstash::hotkey;
use toml::Value;

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::Input::Ime::ImmAssociateContext;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::{SHBrowseForFolderW, SHGetPathFromIDListW, BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::manager::{round, text, ACCENT, ACCENT_HOT, ACCENT_TEXT, BG, HOVER, LINE, MUTED, PANEL, PANEL2, TEXT};
use super::util::{self, wide};
use super::{app, App};

const CLASS: &str = "ClipStashSettings";

static HWND_NOW: AtomicIsize = AtomicIsize::new(0);
/// 단축키 칸에서 새 키를 누르는 동안 등록된 단축키를 잠시 풀어 둠
static HOTKEYS_OFF: AtomicBool = AtomicBool::new(false);
static HOTKEY_PROC: AtomicIsize = AtomicIsize::new(0);

/// 창에 그릴 것들(단추·입력 칸은 자식 창, 나머지는 직접 그림)
struct Ui {
    dpi: i32,
    font: HFONT,
    font_title: HFONT,
    bg: HBRUSH,
    field: HBRUSH,
    /// 묶음 제목과 상자
    cards: Vec<(RECT, &'static str)>,
    /// 자리, 글, 흐리게 그릴지(단위 등)
    labels: Vec<(RECT, String, bool)>,
    /// 입력 칸의 테두리(칸 id)
    fields: Vec<(RECT, i32)>,
    separators: Vec<&'static str>,
}

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

// 컨트롤 id
const ID_MANAGER: i32 = 114;
const ID_SYNC_FIND: i32 = 132;
const ID_HOTKEY: i32 = 101;
const ID_CAPTURE: i32 = 102;
const ID_POSITION: i32 = 103;
const ID_THEME: i32 = 104;
const ID_OPACITY: i32 = 105;
const ID_WIDTH: i32 = 106;
const ID_HEIGHT: i32 = 107;
const ID_FONT_SIZE: i32 = 108;
const ID_MAX_ITEMS: i32 = 109;
const ID_POPUP_ROWS: i32 = 113;
const ID_SEPARATOR: i32 = 110;
const ID_AI_KEY: i32 = 111;
const ID_SYNC: i32 = 112;
const ID_PASTE_AFTER: i32 = 121;
const ID_PLAIN: i32 = 122;
const ID_TO_TOP: i32 = 123;
const ID_PREVIEW: i32 = 124;
const ID_DOUBLE_COPY: i32 = 125;
const ID_IMAGES: i32 = 126;
const ID_AUTOSTART: i32 = 127;
const ID_AUTO_UPDATE: i32 = 128;
const ID_OPEN_FILE: i32 = 131;

const POSITIONS: [(&str, PopupPosition, &str); 3] = [
    ("입력 커서 옆", PopupPosition::Caret, "caret"),
    ("마우스 위치", PopupPosition::Mouse, "mouse"),
    ("화면 가운데", PopupPosition::Center, "center"),
];
const THEMES: [(&str, Theme, &str); 2] = [("어둡게", Theme::Dark, "dark"), ("밝게", Theme::Light, "light")];
const SEPARATORS: [(&str, &str); 5] =
    [("줄바꿈", "\n"), ("빈 줄 하나", "\n\n"), ("쉼표 (, )", ", "), ("탭", "\t"), ("띄어쓰기", " ")];

/// 설정 창이 떠 있으면 그 창(메시지 루프에서 Tab/Enter/Esc 처리용)
pub fn dialog_hwnd() -> HWND {
    HWND_NOW.load(Ordering::Relaxed) as HWND
}

pub fn register(hinst: HINSTANCE) {
    unsafe {
        let cls = wide(CLASS);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(proc_),
            hInstance: hinst,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hIcon: LoadIconW(hinst, 1 as _),
            lpszClassName: cls.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassExW(&wc);
    }
}

/// 창을 채우면서 칸을 위에서 아래로 놓는 도우미
struct Builder {
    hwnd: HWND,
    ui: Ui,
    x: i32,
    y: i32,
    card_top: i32,
    card_title: &'static str,
}

impl Builder {
    fn s(&self, v: i32) -> i32 {
        v * self.ui.dpi / 96
    }
    fn begin(&mut self, title: &'static str) {
        self.card_top = self.y;
        self.card_title = title;
        self.y += self.s(CARD_HEAD);
    }
    fn end(&mut self) {
        self.y += self.s(8);
        let r = RECT { left: self.x, top: self.card_top, right: self.x + self.s(COL_W), bottom: self.y };
        self.ui.cards.push((r, self.card_title));
        self.y += self.s(GAP);
    }
    /// 이름표를 놓고 오른쪽 칸의 자리를 돌려줍니다.
    fn row(&mut self, label: &str) -> RECT {
        let (l, r) = (self.x + self.s(16), self.x + self.s(COL_W - 14));
        let mid = l + self.s(LABEL_W);
        self.ui.labels.push((RECT { left: l, top: self.y, right: mid, bottom: self.y + self.s(ROW_H) }, label.to_string(), false));
        let f = RECT { left: mid, top: self.y + self.s(3), right: r, bottom: self.y + self.s(ROW_H - 3) };
        self.y += self.s(ROW_H);
        f
    }
    unsafe fn edit(&mut self, id: i32, value: &str, r: RECT, style: u32) -> HWND {
        let line = self.ui_font_height();
        let pad = (r.bottom - r.top - line) / 2;
        let e = child(self.hwnd, "EDIT", value, ES_AUTOHSCROLL as u32 | WS_TABSTOP | style, RECT { left: r.left + self.s(9), top: r.top + pad, right: r.right - self.s(9), bottom: r.top + pad + line }, id);
        SendMessageW(e, WM_SETFONT, self.ui.font as usize, 0);
        self.ui.fields.push((r, id));
        e
    }
    unsafe fn ui_font_height(&self) -> i32 {
        let dc = GetDC(self.hwnd);
        let old = SelectObject(dc, self.ui.font as HGDIOBJ);
        let mut tm: TEXTMETRICW = std::mem::zeroed();
        GetTextMetricsW(dc, &mut tm);
        SelectObject(dc, old);
        ReleaseDC(self.hwnd, dc);
        tm.tmHeight
    }
    unsafe fn text_row(&mut self, label: &str, id: i32, value: &str, style: u32) {
        let r = self.row(label);
        self.edit(id, value, r, style);
    }
    /// 숫자 칸(뒤에 단위)
    unsafe fn number_row(&mut self, label: &str, id: i32, value: usize, unit: &str) {
        let mut r = self.row(label);
        let full = r.right;
        r.right = r.left + self.s(76);
        self.edit(id, &value.to_string(), r, ES_NUMBER as u32);
        self.ui.labels.push((RECT { left: r.right + self.s(8), top: r.top, right: full, bottom: r.bottom }, unit.to_string(), true));
    }
    /// 키를 눌러 정하는 단축키 칸
    unsafe fn hotkey_row(&mut self, label: &str, id: i32, value: &str) {
        let r = self.row(label);
        let e = self.edit(id, value, r, 0);
        SendMessageW(e, EM_SETCUEBANNER, 1, wide("누르고 싶은 키를 누르세요").as_ptr() as LPARAM);
        // 한글 입력 상태에서도 키를 그대로 받도록
        ImmAssociateContext(e, null_mut());
        let old = SetWindowLongPtrW(e, GWLP_WNDPROC, hotkey_proc as *const () as isize);
        HOTKEY_PROC.store(old, Ordering::Relaxed);
    }
    /// 누르면 메뉴로 고르는 칸. 고른 번호는 단추의 GWLP_USERDATA 에 둡니다.
    unsafe fn choice_row(&mut self, label: &str, id: i32, sel: usize) {
        let r = self.row(label);
        let b = child(self.hwnd, "BUTTON", label, BS_OWNERDRAW as u32 | WS_TABSTOP, r, id);
        SetWindowLongPtrW(b, GWLP_USERDATA, sel as isize);
    }
    unsafe fn toggle(&mut self, label: &str, id: i32, on: bool) {
        let r = RECT { left: self.x + self.s(8), top: self.y, right: self.x + self.s(COL_W - 6), bottom: self.y + self.s(ROW_H) };
        let b = child(self.hwnd, "BUTTON", label, BS_OWNERDRAW as u32 | WS_TABSTOP, r, id);
        SetWindowLongPtrW(b, GWLP_USERDATA, on as isize);
        self.y += self.s(ROW_H);
    }
}

// 96dpi 기준 치수
const COL_W: i32 = 400;
const GAP: i32 = 14;
const ROW_H: i32 = 34;
const CARD_HEAD: i32 = 38;
const LABEL_W: i32 = 150;

pub fn open(a: &mut App) {
    super::popup::hide(a);
    let existing = dialog_hwnd();
    unsafe {
        if !existing.is_null() {
            ShowWindow(existing, SW_RESTORE);
            SetForegroundWindow(existing);
            return;
        }
        let dpi = GetDpiForSystem().max(96) as i32;
        let s = |v: i32| v * dpi / 96;
        let mk = |pt: i32, weight: u32| {
            CreateFontW(-(pt * dpi / 72), 0, 0, 0, weight as i32, 0, 0, 0, DEFAULT_CHARSET as u32, 0, 0, CLEARTYPE_QUALITY as u32, 0, wide("맑은 고딕").as_ptr())
        };

        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
        let cls = wide(CLASS);
        let title = wide("ClipStash 설정");
        let hwnd = CreateWindowExW(0, cls.as_ptr(), title.as_ptr(), style, 0, 0, 100, 100, null_mut(), null_mut(), a.hinst, null());
        if hwnd.is_null() {
            return;
        }
        HWND_NOW.store(hwnd as isize, Ordering::Relaxed);
        let dark: u32 = 1;
        DwmSetWindowAttribute(hwnd, 20, &dark as *const u32 as *const _, 4);

        let mut b = Builder {
            hwnd,
            ui: Ui {
                dpi,
                font: mk(9, FW_NORMAL),
                font_title: mk(10, FW_SEMIBOLD),
                bg: CreateSolidBrush(PANEL),
                field: CreateSolidBrush(PANEL2),
                cards: Vec::new(),
                labels: Vec::new(),
                fields: Vec::new(),
                separators: SEPARATORS.iter().map(|s| s.0).collect(),
            },
            x: s(GAP),
            y: s(GAP),
            card_top: 0,
            card_title: "",
        };
        let c = &a.config;

        // 왼쪽
        b.begin("단축키");
        b.hotkey_row("팝업 열기", ID_HOTKEY, &c.hotkey);
        b.hotkey_row("매니저 열기", ID_MANAGER, &c.manager_hotkey);
        b.hotkey_row("화면 캡처", ID_CAPTURE, &c.capture_hotkey);
        b.toggle("Ctrl+C 를 빠르게 두 번 눌러도 팝업 열기", ID_DOUBLE_COPY, c.double_copy_ms > 0);
        b.end();
        b.begin("팝업 모양");
        b.choice_row("여는 위치", ID_POSITION, POSITIONS.iter().position(|p| p.1 == c.popup_position).unwrap_or(0));
        b.choice_row("색", ID_THEME, THEMES.iter().position(|t| t.1 == c.theme).unwrap_or(0));
        // 가로 × 세로
        let r = b.row("가장 큰 크기");
        let w = s(76);
        b.edit(ID_WIDTH, &c.popup_width.to_string(), RECT { right: r.left + w, ..r }, ES_NUMBER as u32);
        b.ui.labels.push((RECT { left: r.left + w + s(8), right: r.left + w + s(26), ..r }, "×".to_string(), true));
        b.edit(ID_HEIGHT, &c.popup_height.to_string(), RECT { left: r.left + w + s(26), right: r.left + w * 2 + s(26), ..r }, ES_NUMBER as u32);
        b.number_row("글자 크기", ID_FONT_SIZE, c.font_size as usize, "pt");
        b.number_row("보일 항목 수", ID_POPUP_ROWS, c.popup_rows, "개");
        b.number_row("불투명도", ID_OPACITY, c.popup_opacity as usize, "%  (100 = 비치지 않음)");
        b.toggle("열 때 미리보기 칸도 켜기", ID_PREVIEW, c.show_preview);
        b.end();
        let left_h = b.y;

        // 오른쪽
        b.x = s(GAP * 2 + COL_W);
        b.y = s(GAP);
        b.begin("붙여넣기");
        b.toggle("고르면 바로 붙여넣기 (끄면 복사만)", ID_PASTE_AFTER, c.paste_after_select);
        b.toggle("기본으로 서식 없이 글자만 붙여넣기", ID_PLAIN, c.plain_text_by_default);
        b.toggle("붙여넣은 항목을 맨 위로 올리기", ID_TO_TOP, c.move_to_top_on_paste);
        let sep = SEPARATORS.iter().position(|s| s.1 == c.merge_separator).unwrap_or_else(|| {
            b.ui.separators.push("지금 값 그대로 (설정 파일)");
            SEPARATORS.len()
        });
        b.choice_row("여러 개 합칠 때 사이에", ID_SEPARATOR, sep);
        b.end();
        b.begin("기록");
        b.number_row("보관할 개수", ID_MAX_ITEMS, c.max_items, "개  (고정·태그는 따로 보관)");
        b.toggle("이미지도 기록하기", ID_IMAGES, c.capture_images);
        let mut r = b.row("동기화 폴더 (선택)");
        let find = RECT { left: r.right - s(52), ..r };
        r.right = find.left - s(6);
        b.edit(ID_SYNC, &c.sync_folder, r, 0);
        child(hwnd, "BUTTON", "찾기", BS_OWNERDRAW as u32 | WS_TABSTOP, find, ID_SYNC_FIND);
        b.end();
        b.begin("프로그램");
        b.toggle("Windows 시작할 때 자동 실행", ID_AUTOSTART, util::autostart_enabled());
        b.toggle("새 버전 확인하기 (하루 한 번)", ID_AUTO_UPDATE, c.auto_update);
        b.text_row("AI 글자 추출 키 (선택)", ID_AI_KEY, &c.anthropic_api_key, ES_PASSWORD as u32);
        b.end();

        // 아래 단추
        let client_w = s(GAP * 3 + COL_W * 2);
        let top = left_h.max(b.y);
        let bottom = top + s(34);
        let button = |t: &str, x: i32, w: i32, id: i32| {
            child(hwnd, "BUTTON", t, BS_OWNERDRAW as u32 | WS_TABSTOP, RECT { left: x, top, right: x + w, bottom }, id);
        };
        button("설정 파일 직접 열기", s(GAP), s(160), ID_OPEN_FILE);
        button("취소", client_w - s(GAP + 100 + 8 + 100), s(100), IDCANCEL);
        button("저장", client_w - s(GAP + 100), s(100), IDOK);
        UI.with(|u| *u.borrow_mut() = Some(b.ui));

        // 마우스가 있는 화면의 가운데에
        let mut r = RECT { left: 0, top: 0, right: client_w, bottom: bottom + s(GAP) };
        AdjustWindowRectEx(&mut r, style, 0, 0);
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST), &mut mi);
        let wa = mi.rcWork;
        let x = (wa.left + (wa.right - wa.left - w) / 2).max(wa.left);
        let y = (wa.top + (wa.bottom - wa.top - h) / 2).max(wa.top);
        SetWindowPos(hwnd, null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        // 단축키 칸이 아닌 곳에서 시작(무심코 누른 키로 단축키가 바뀌지 않게)
        SetFocus(GetDlgItem(hwnd, IDOK));
    }
}

/// CI 점검용: 캡처 단축키 칸에서 Ctrl+Shift+F9 를 실제로 눌러 봅니다.
pub fn press_test_keys() {
    unsafe {
        SetFocus(GetDlgItem(dialog_hwnd(), ID_CAPTURE));
        let keys = [(VK_CONTROL, 0), (VK_SHIFT, 0), (VK_F9, 0), (VK_F9, KEYEVENTF_KEYUP), (VK_SHIFT, KEYEVENTF_KEYUP), (VK_CONTROL, KEYEVENTF_KEYUP)];
        for (vk, flags) in keys {
            keybd_event(vk as u8, 0, flags, 0);
        }
    }
}

/// CI 점검용: `press_test_keys` 가 칸에 들어갔는지
pub fn test_keys_ok() -> bool {
    unsafe { text_of(dialog_hwnd(), ID_CAPTURE) == "Ctrl+Shift+F9" }
}

unsafe fn child(parent: HWND, class: &str, caption: &str, style: u32, r: RECT, id: i32) -> HWND {
    let (c, t) = (wide(class), wide(caption));
    CreateWindowExW(
        0,
        c.as_ptr(),
        t.as_ptr(),
        WS_CHILD | WS_VISIBLE | style,
        r.left,
        r.top,
        r.right - r.left,
        r.bottom - r.top,
        parent,
        id as isize as HMENU,
        null_mut(),
        null(),
    )
}

// ── 단축키 칸 ──────────────────────────────────────────────────

fn is_hotkey_id(id: i32) -> bool {
    matches!(id, ID_HOTKEY | ID_MANAGER | ID_CAPTURE)
}

fn resume_hotkeys() {
    if HOTKEYS_OFF.swap(false, Ordering::Relaxed) {
        app().register_hotkey();
    }
}

unsafe extern "system" fn hotkey_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let down = |vk: VIRTUAL_KEY| GetKeyState(vk as i32) < 0;
    let mods = || {
        let mut m = 0;
        for (vk, bit) in [(VK_CONTROL, hotkey::MOD_CONTROL), (VK_MENU, hotkey::MOD_ALT), (VK_SHIFT, hotkey::MOD_SHIFT), (VK_LWIN, hotkey::MOD_WIN), (VK_RWIN, hotkey::MOD_WIN)] {
            if down(vk) {
                m |= bit;
            }
        }
        m
    };
    match msg {
        WM_SETFOCUS => {
            // 지금 쓰는 단축키(예: Alt+C)도 이 칸에서 누를 수 있도록
            if !HOTKEYS_OFF.swap(true, Ordering::Relaxed) {
                app().unregister_hotkeys();
            }
        }
        WM_KILLFOCUS => {
            let next = wp as HWND;
            if next.is_null() || GetParent(next) != GetParent(hwnd) || !is_hotkey_id(GetDlgCtrlID(next)) {
                resume_hotkeys();
            }
        }
        WM_GETDLGCODE => {
            // 보조 키 없는 Tab·Enter·Esc 는 창 이동/저장/취소로 쓰고, 나머지는 직접 받습니다.
            let plain = mods() & !hotkey::MOD_SHIFT == 0 && matches!(wp as VIRTUAL_KEY, VK_TAB | VK_RETURN | VK_ESCAPE);
            return if plain { DLGC_HASSETSEL as LRESULT } else { DLGC_WANTALLKEYS as LRESULT };
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let vk = wp as VIRTUAL_KEY;
            let m = mods();
            if vk == VK_F4 && m == hotkey::MOD_ALT {
                return DefWindowProcW(hwnd, msg, wp, lp); // 창 닫기
            }
            if m == 0 && matches!(vk, VK_BACK | VK_DELETE) {
                SetWindowTextW(hwnd, wide("").as_ptr());
            } else if let Some(t) = hotkey::format(m, vk as u32) {
                SetWindowTextW(hwnd, wide(&t).as_ptr());
                SendMessageW(hwnd, EM_SETSEL, usize::MAX, -1);
            }
            return 0;
        }
        // 직접 입력·붙여넣기·메뉴는 막습니다.
        WM_CHAR | WM_SYSCHAR | WM_SYSKEYUP | WM_PASTE | WM_CUT | WM_CONTEXTMENU => return 0,
        _ => {}
    }
    let old: WNDPROC = std::mem::transmute(HOTKEY_PROC.load(Ordering::Relaxed));
    CallWindowProcW(old, hwnd, msg, wp, lp)
}

// ── 값 읽기 ────────────────────────────────────────────────────

unsafe fn text_of(hwnd: HWND, id: i32) -> String {
    window_text(GetDlgItem(hwnd, id))
}

unsafe fn window_text(h: HWND) -> String {
    let n = GetWindowTextLengthW(h).max(0) as usize;
    let mut buf = vec![0u16; n + 1];
    GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32);
    util::from_wide(&buf).trim().to_string()
}

unsafe fn checked(hwnd: HWND, id: i32) -> bool {
    GetWindowLongPtrW(GetDlgItem(hwnd, id), GWLP_USERDATA) != 0
}

unsafe fn combo_sel(hwnd: HWND, id: i32) -> usize {
    GetWindowLongPtrW(GetDlgItem(hwnd, id), GWLP_USERDATA).max(0) as usize
}

unsafe fn number(hwnd: HWND, id: i32, name: &str, lo: i64, hi: i64) -> Result<Value, String> {
    let t = text_of(hwnd, id);
    let n: i64 = t.parse().map_err(|_| format!("{} 에는 숫자를 넣어 주세요.", name))?;
    Ok(Value::Integer(n.clamp(lo, hi)))
}

/// 창의 값을 모아 설정 파일에 씁니다. 잘못된 값이 있으면 그 이유를 돌려줍니다.
unsafe fn save(a: &mut App, hwnd: HWND) -> Result<(), String> {
    let keys = [
        (text_of(hwnd, ID_HOTKEY), "팝업 열기"),
        (text_of(hwnd, ID_MANAGER), "매니저 열기"),
        (text_of(hwnd, ID_CAPTURE), "화면 캡처"),
    ];
    for (i, (k, name)) in keys.iter().enumerate() {
        if k.is_empty() {
            continue;
        }
        let parsed = hotkey::parse(k).map_err(|e| format!("{} 단축키를 알아볼 수 없습니다: {}\n예: Alt+C, Ctrl+Shift+V", name, e))?;
        if let Some((_, other)) = keys[..i].iter().find(|(o, _)| hotkey::parse(o).is_ok_and(|o| o == parsed)) {
            return Err(format!("{} 단축키와 {} 단축키가 같습니다({}). 하나를 바꿔 주세요.", other, name, k));
        }
    }
    let [(hk, _), (mgr, _), (cap, _)] = keys;
    let mut v: Vec<(&str, Value)> = vec![
        ("hotkey", Value::String(hk)),
        ("manager_hotkey", Value::String(mgr)),
        ("capture_hotkey", Value::String(cap)),
        ("popup_position", Value::String(POSITIONS[combo_sel(hwnd, ID_POSITION).min(2)].2.into())),
        ("theme", Value::String(THEMES[combo_sel(hwnd, ID_THEME).min(1)].2.into())),
        ("popup_opacity", number(hwnd, ID_OPACITY, "불투명도", 50, 100)?),
        ("popup_width", number(hwnd, ID_WIDTH, "팝업 가로", 240, 2000)?),
        ("popup_height", number(hwnd, ID_HEIGHT, "팝업 세로", 200, 2000)?),
        ("font_size", number(hwnd, ID_FONT_SIZE, "글자 크기", 6, 40)?),
        ("max_items", number(hwnd, ID_MAX_ITEMS, "보관 개수", 10, 100_000)?),
        ("popup_rows", number(hwnd, ID_POPUP_ROWS, "팝업에 보일 개수", 5, 2000)?),
        ("anthropic_api_key", Value::String(text_of(hwnd, ID_AI_KEY))),
        ("sync_folder", Value::String(text_of(hwnd, ID_SYNC))),
        ("paste_after_select", Value::Boolean(checked(hwnd, ID_PASTE_AFTER))),
        ("plain_text_by_default", Value::Boolean(checked(hwnd, ID_PLAIN))),
        ("move_to_top_on_paste", Value::Boolean(checked(hwnd, ID_TO_TOP))),
        ("show_preview", Value::Boolean(checked(hwnd, ID_PREVIEW))),
        ("capture_images", Value::Boolean(checked(hwnd, ID_IMAGES))),
        ("auto_update", Value::Boolean(checked(hwnd, ID_AUTO_UPDATE))),
    ];
    if let Some(sep) = SEPARATORS.get(combo_sel(hwnd, ID_SEPARATOR)) {
        v.push(("merge_separator", Value::String(sep.1.into())));
    }
    let double = match (checked(hwnd, ID_DOUBLE_COPY), a.config.double_copy_ms) {
        (false, _) => 0,
        (true, 0) => 400,
        (true, ms) => ms,
    };
    v.push(("double_copy_ms", Value::Integer(double as i64)));

    let path = a.data_dir.join(clipstash::storage::CONFIG_FILE);
    let old = std::fs::read_to_string(&path).unwrap_or_else(|_| DEFAULT_CONFIG_TOML.to_string());
    let new = set_top_level_values(&old, &v);
    Config::from_toml(&new).map_err(|e| format!("설정을 만들지 못했습니다: {}", e))?;
    if new != old {
        clipstash::storage::write_atomic(&path, new.as_bytes()).map_err(|e| format!("설정 파일에 쓰지 못했습니다: {}", e))?;
    }

    let want_auto = checked(hwnd, ID_AUTOSTART);
    if want_auto != util::autostart_enabled() && !util::set_autostart(want_auto) {
        return Err("자동 실행 설정을 바꾸지 못했습니다(레지스트리에 쓸 수 없음).".into());
    }
    a.reload_config(false);
    Ok(())
}

// ── 그리기 ─────────────────────────────────────────────────────

unsafe fn paint(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let dc = BeginPaint(hwnd, &mut ps);
    let mut rc: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut rc);
    let b = CreateSolidBrush(BG);
    FillRect(dc, &rc, b);
    DeleteObject(b as HGDIOBJ);
    let focus = GetDlgCtrlID(GetFocus());
    UI.with(|u| {
        let u = u.borrow();
        let Some(u) = u.as_ref() else { return };
        let s = |v: i32| v * u.dpi / 96;
        for (r, title) in &u.cards {
            round(dc, r, s(10), PANEL, Some(LINE));
            let t = RECT { left: r.left + s(16), top: r.top + s(4), right: r.right, bottom: r.top + s(CARD_HEAD) };
            text(dc, title, &t, ACCENT_TEXT, u.font_title, DT_SINGLELINE | DT_VCENTER);
        }
        for (r, label, dim) in &u.labels {
            text(dc, label, r, if *dim { MUTED } else { TEXT }, u.font, DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS);
        }
        for (r, id) in &u.fields {
            round(dc, r, s(7), PANEL2, Some(if *id == focus { ACCENT } else { LINE }));
        }
    });
    EndPaint(hwnd, &ps);
}

fn choices(u: &Ui, id: i32) -> Option<Vec<&'static str>> {
    Some(match id {
        ID_POSITION => POSITIONS.iter().map(|p| p.0).collect(),
        ID_THEME => THEMES.iter().map(|t| t.0).collect(),
        ID_SEPARATOR => u.separators.clone(),
        _ => return None,
    })
}

unsafe fn draw_button(dis: &DRAWITEMSTRUCT) {
    let id = dis.CtlID as i32;
    let (dc, rc) = (dis.hDC, dis.rcItem);
    let focus = dis.itemState & ODS_FOCUS != 0 && dis.itemState & ODS_NOFOCUSRECT == 0;
    let pressed = dis.itemState & ODS_SELECTED != 0;
    let value = GetWindowLongPtrW(dis.hwndItem, GWLP_USERDATA);
    let caption = window_text(dis.hwndItem);
    UI.with(|u| {
        let u = u.borrow();
        let Some(u) = u.as_ref() else { return };
        let s = |v: i32| v * u.dpi / 96;
        let bottom_row = matches!(id, IDOK | IDCANCEL | ID_OPEN_FILE);
        let b = CreateSolidBrush(if bottom_row { BG } else { PANEL });
        FillRect(dc, &rc, b);
        DeleteObject(b as HGDIOBJ);
        let border = Some(if focus { ACCENT_TEXT } else { LINE });
        if let Some(items) = choices(u, id) {
            round(dc, &rc, s(7), if pressed { HOVER } else { PANEL2 }, border);
            let t = RECT { left: rc.left + s(10), right: rc.right - s(26), ..rc };
            text(dc, items.get(value.max(0) as usize).copied().unwrap_or(""), &t, TEXT, u.font, DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS);
            text(dc, "▾", &RECT { left: rc.right - s(24), ..rc }, MUTED, u.font, DT_SINGLELINE | DT_VCENTER | DT_CENTER);
        } else if bottom_row || id == ID_SYNC_FIND {
            let primary = id == IDOK;
            let fill = match (primary, pressed) {
                (true, false) => ACCENT,
                (true, true) => ACCENT_HOT,
                (false, false) => PANEL2,
                (false, true) => HOVER,
            };
            round(dc, &rc, s(8), fill, if primary && !focus { None } else { border });
            text(dc, &caption, &rc, if primary { rgb(255, 255, 255) } else { TEXT }, u.font, DT_SINGLELINE | DT_VCENTER | DT_CENTER);
        } else {
            // 켜고 끄는 줄: 글자 + 오른쪽 스위치
            if focus || pressed {
                round(dc, &rc, s(8), HOVER, None);
            }
            let on = value != 0;
            text(dc, &caption, &RECT { left: rc.left + s(8), right: rc.right - s(54), ..rc }, TEXT, u.font, DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS);
            let (w, h) = (s(36), s(20));
            let sw = RECT { left: rc.right - s(8) - w, top: (rc.top + rc.bottom - h) / 2, right: rc.right - s(8), bottom: (rc.top + rc.bottom - h) / 2 + h };
            round(dc, &sw, h, if on { ACCENT } else { LINE }, None);
            let k = h - s(6);
            let left = if on { sw.right - s(3) - k } else { sw.left + s(3) };
            round(dc, &RECT { left, top: sw.top + s(3), right: left + k, bottom: sw.top + s(3) + k }, k, if on { rgb(255, 255, 255) } else { MUTED }, None);
        }
    });
}

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}

/// 고르는 칸을 누르면 바로 아래에 메뉴로 보여 줍니다.
unsafe fn choose(hwnd: HWND, id: i32) {
    let btn = GetDlgItem(hwnd, id);
    let Some(items) = UI.with(|u| u.borrow().as_ref().and_then(|u| choices(u, id))) else { return };
    let cur = combo_sel(hwnd, id);
    let menu = CreatePopupMenu();
    for (i, it) in items.iter().enumerate() {
        AppendMenuW(menu, MF_STRING | if i == cur { MF_CHECKED } else { 0 }, i + 1, wide(it).as_ptr());
    }
    let mut r: RECT = std::mem::zeroed();
    GetWindowRect(btn, &mut r);
    let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY, r.left, r.bottom, 0, hwnd, null());
    DestroyMenu(menu);
    if cmd > 0 {
        SetWindowLongPtrW(btn, GWLP_USERDATA, cmd as isize - 1);
        InvalidateRect(btn, null(), 0);
    }
}

unsafe fn pick_folder(hwnd: HWND) {
    let title = wide("다른 PC 와 함께 쓰는 폴더를 고르세요 (예: OneDrive, Google Drive 안의 폴더)");
    let mut name = [0u16; MAX_PATH as usize];
    let hr = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
    let bi = BROWSEINFOW {
        hwndOwner: hwnd,
        pszDisplayName: name.as_mut_ptr(),
        lpszTitle: title.as_ptr(),
        ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
        ..std::mem::zeroed()
    };
    let pidl = SHBrowseForFolderW(&bi);
    if !pidl.is_null() {
        let mut path = [0u16; MAX_PATH as usize];
        if SHGetPathFromIDListW(pidl, path.as_mut_ptr()) != 0 {
            SetWindowTextW(GetDlgItem(hwnd, ID_SYNC), path.as_ptr());
        }
        CoTaskMemFree(pidl as *const _);
    }
    if hr >= 0 {
        CoUninitialize();
    }
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            paint(hwnd);
            0
        }
        WM_ERASEBKGND => 1,
        WM_DRAWITEM => {
            draw_button(&*(lp as *const DRAWITEMSTRUCT));
            1
        }
        WM_CTLCOLOREDIT | WM_CTLCOLORBTN => {
            let dc = wp as HDC;
            SetTextColor(dc, TEXT);
            SetBkColor(dc, PANEL2);
            UI.with(|u| u.borrow().as_ref().map_or(0, |u| if msg == WM_CTLCOLOREDIT { u.field as LRESULT } else { u.bg as LRESULT }))
        }
        // 입력 칸 테두리 안쪽(글자 바깥)을 눌러도 그 칸으로
        WM_LBUTTONDOWN => {
            let pt = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
            let hit = UI.with(|u| u.borrow().as_ref().and_then(|u| u.fields.iter().find(|(r, _)| PtInRect(r, pt) != 0).map(|f| f.1)));
            if let Some(id) = hit {
                SetFocus(GetDlgItem(hwnd, id));
            }
            0
        }
        WM_COMMAND => {
            let id = (wp & 0xFFFF) as i32;
            let code = ((wp >> 16) & 0xFFFF) as u32;
            match id {
                _ if code == EN_SETFOCUS || code == EN_KILLFOCUS => {
                    InvalidateRect(hwnd, null(), 0);
                }
                IDOK => {
                    let a = app();
                    match save(a, hwnd) {
                        Ok(()) => {
                            DestroyWindow(hwnd);
                            a.notify("설정을 저장했습니다", &format!("팝업 열기: {}", a.config.shortcut_label()));
                        }
                        Err(e) => {
                            util::message_box(hwnd, &e, MB_OK | MB_ICONWARNING);
                        }
                    }
                }
                IDCANCEL => {
                    DestroyWindow(hwnd);
                }
                ID_OPEN_FILE => {
                    DestroyWindow(hwnd);
                    app().open_config_file();
                }
                ID_SYNC_FIND => pick_folder(hwnd),
                ID_POSITION | ID_THEME | ID_SEPARATOR => choose(hwnd, id),
                ID_PASTE_AFTER | ID_PLAIN | ID_TO_TOP | ID_PREVIEW | ID_DOUBLE_COPY | ID_IMAGES | ID_AUTOSTART | ID_AUTO_UPDATE => {
                    let b = GetDlgItem(hwnd, id);
                    SetWindowLongPtrW(b, GWLP_USERDATA, (!checked(hwnd, id)) as isize);
                    InvalidateRect(b, null(), 0);
                }
                _ => {}
            }
            0
        }
        // Enter 를 눌렀을 때 누를 단추: 다른 단추에 있으면 그 단추, 아니면 저장
        DM_GETDEFID => {
            let f = GetDlgCtrlID(GetFocus());
            let id = if matches!(f, IDCANCEL | ID_OPEN_FILE | ID_SYNC_FIND) { f } else { IDOK };
            ((DC_HASDEFID as isize) << 16) | id as isize
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            HWND_NOW.store(0, Ordering::Relaxed);
            resume_hotkeys();
            0
        }
        // 자식 창까지 모두 닫힌 뒤에 글꼴 등을 놓습니다.
        WM_NCDESTROY => {
            if let Some(u) = UI.with(|u| u.borrow_mut().take()) {
                for h in [u.font as HGDIOBJ, u.font_title as HGDIOBJ, u.bg as HGDIOBJ, u.field as HGDIOBJ] {
                    DeleteObject(h);
                }
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
