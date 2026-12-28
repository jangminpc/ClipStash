//! 클립보드 매니저 창: 왼쪽 분류·즐겨찾기·태그, 가운데 검색·탭·목록, 오른쪽 미리보기·상세 정보,
//! 아래 도구 막대. 빠른 붙여넣기용 Alt+C 팝업과는 따로 동작합니다.

use std::collections::HashMap;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use clipstash::config::app_display_name;
use clipstash::history::{format_datetime, relative_time, Category, ClipContent, ClipItem};
use clipstash::search::Query;
use clipstash::{bmp, storage};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::Controls::Dialogs::*;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::util::{self, wide};
use super::{app, clip, App};

const CLASS: &str = "ClipStashManager";
const PROMPT_CLASS: &str = "ClipStashPrompt";
const ID_LIST: i32 = 10;
const ID_SEARCH: i32 = 11;

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}

pub(super) const BG: COLORREF = rgb(13, 17, 27);
const SIDE: COLORREF = rgb(18, 23, 36);
pub(super) const PANEL: COLORREF = rgb(17, 25, 44);
pub(super) const PANEL2: COLORREF = rgb(24, 35, 60);
const SEL: COLORREF = rgb(29, 52, 104);
pub(super) const HOVER: COLORREF = rgb(23, 33, 55);
pub(super) const LINE: COLORREF = rgb(36, 48, 76);
pub(super) const TEXT: COLORREF = rgb(230, 235, 245);
pub(super) const MUTED: COLORREF = rgb(139, 151, 176);
pub(super) const ACCENT: COLORREF = rgb(47, 107, 255);
pub(super) const ACCENT_HOT: COLORREF = rgb(78, 131, 255);
pub(super) const ACCENT_TEXT: COLORREF = rgb(120, 165, 255);
const DANGER: COLORREF = rgb(248, 113, 113);
const STAR: COLORREF = rgb(250, 190, 40);
const TAG_COLORS: [COLORREF; 8] = [
    rgb(52, 211, 153),
    rgb(190, 210, 60),
    rgb(167, 139, 250),
    rgb(244, 114, 182),
    rgb(96, 165, 250),
    rgb(251, 146, 60),
    rgb(45, 212, 191),
    rgb(250, 204, 21),
];

// 아이콘 글꼴(Segoe Fluent Icons / Segoe MDL2 Assets)의 글자
const IC_ALL: char = '\u{E8A9}';
const IC_IMAGE: char = '\u{E91B}';
const IC_TEXT: char = '\u{E8D2}';
const IC_FOLDER: char = '\u{E8B7}';
const IC_FILE: char = '\u{E8A5}';
const IC_LINK: char = '\u{E71B}';
const IC_HTML: char = '\u{E774}';
const IC_CODE: char = '\u{E943}';
const IC_STAR: char = '\u{E734}';
const IC_STAR_FILL: char = '\u{E735}';
const IC_TAG: char = '\u{E8EC}';
const IC_ADD: char = '\u{E710}';
const IC_SETTINGS: char = '\u{E713}';
const IC_SEARCH: char = '\u{E721}';
const IC_MORE: char = '\u{E712}';
const IC_COPY: char = '\u{E8C8}';
const IC_PASTE: char = '\u{E77F}';
const IC_DELETE: char = '\u{E74D}';
const IC_PIN: char = '\u{E718}';
const IC_TEMPLATE: char = '\u{E8F1}';
const IC_OPEN: char = '\u{E8A7}';
const IC_SAVE: char = '\u{E74E}';
const IC_CHECK: char = '\u{E73E}';
const IC_DOWN: char = '\u{E70D}';

#[derive(Clone, PartialEq, Debug, Default)]
pub enum Side {
    #[default]
    All,
    Cat(Category),
    Favorites,
    Tag(String),
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Tab {
    #[default]
    History,
    Pinned,
    Templates,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum RowRef {
    Clip(u64),
    Template(usize),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tool {
    Copy,
    Paste,
    Favorite,
    Tag,
    Delete,
    More,
}

#[derive(Clone, PartialEq, Debug)]
enum Hit {
    Side(Side),
    AddTag,
    Settings,
    Tab(Tab),
    AppFilter,
    Tool(Tool),
    HeaderMore,
    PvOpen,
    PvCopy,
    PvSave,
    DetailAddTag,
    DetailTag(String),
}

struct Preview {
    id: u64,
    area: (i32, i32),
    bmp: HBITMAP,
    size: (i32, i32),
}

pub struct Manager {
    pub hwnd: HWND,
    list: HWND,
    search: HWND,
    dpi: i32,
    font: HFONT,
    font_bold: HFONT,
    font_small: HFONT,
    font_title: HFONT,
    icons: HFONT,
    icons_small: HFONT,
    side: Side,
    tab: Tab,
    app_filter: Option<String>,
    query: String,
    rows: Vec<RowRef>,
    /// 체크한 항목(체크한 순서)
    checks: Vec<u64>,
    hits: Vec<(RECT, Hit)>,
    thumbs: HashMap<u64, (HBITMAP, i32, i32)>,
    /// 미리보기 칸 크기에 맞춰 줄여 둔 이미지(항목 id, 칸 크기, 비트맵과 크기)
    preview: Option<Preview>,
    /// 항목별 종류(내용을 매번 훑지 않도록)
    cats: HashMap<u64, Category>,
    cat_counts: HashMap<Category, usize>,
    /// 마우스가 올라간 단추와 목록 줄
    hot: Option<Hit>,
    hot_row: Option<usize>,
    /// 아래쪽에 잠깐 보여 줄 알림
    status: Option<String>,
    maximized: bool,
    /// 붙여넣을 창(매니저를 열기 전에 쓰던 창)
    pub target: HWND,
    storage_bytes: u64,
    panel_brush: HBRUSH,
    bg_brush: HBRUSH,
}

impl Default for Manager {
    fn default() -> Self {
        Manager {
            hwnd: null_mut(),
            list: null_mut(),
            search: null_mut(),
            dpi: 96,
            font: null_mut(),
            font_bold: null_mut(),
            font_small: null_mut(),
            font_title: null_mut(),
            icons: null_mut(),
            icons_small: null_mut(),
            side: Side::All,
            tab: Tab::History,
            app_filter: None,
            query: String::new(),
            rows: Vec::new(),
            checks: Vec::new(),
            hits: Vec::new(),
            thumbs: HashMap::new(),
            preview: None,
            cats: HashMap::new(),
            cat_counts: HashMap::new(),
            hot: None,
            hot_row: None,
            status: None,
            maximized: false,
            target: null_mut(),
            storage_bytes: 0,
            panel_brush: null_mut(),
            bg_brush: null_mut(),
        }
    }
}

impl Manager {
    fn s(&self, v: i32) -> i32 {
        v * self.dpi / 96
    }

    pub fn visible(&self) -> bool {
        !self.hwnd.is_null() && unsafe { IsWindowVisible(self.hwnd) } != 0
    }

    fn selected_index(&self) -> Option<usize> {
        let r = unsafe { SendMessageW(self.list, LB_GETCURSEL, 0, 0) };
        (r >= 0 && (r as usize) < self.rows.len()).then_some(r as usize)
    }

    fn current(&self) -> Option<RowRef> {
        self.selected_index().map(|i| self.rows[i])
    }

    /// 도구 막대가 다룰 항목: 체크한 것들, 없으면 지금 줄
    fn targets(&self) -> Vec<u64> {
        if !self.checks.is_empty() {
            return self.checks.clone();
        }
        match self.current() {
            Some(RowRef::Clip(id)) => vec![id],
            _ => Vec::new(),
        }
    }
}

static LIST_PROC: AtomicIsize = AtomicIsize::new(0);
static SEARCH_PROC: AtomicIsize = AtomicIsize::new(0);

pub fn register(hinst: HINSTANCE) {
    unsafe {
        let cls = wide(CLASS);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(proc_),
            hInstance: hinst,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: null_mut(),
            hIcon: LoadIconW(hinst, 1 as _),
            lpszClassName: cls.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassExW(&wc);
        let pc = wide(PROMPT_CLASS);
        let wc2 = WNDCLASSEXW {
            lpfnWndProc: Some(prompt_proc),
            lpszClassName: pc.as_ptr(),
            hbrBackground: GetSysColorBrush(COLOR_WINDOW),
            style: 0,
            ..wc
        };
        RegisterClassExW(&wc2);
    }
}

/// 매니저 창을 열거나(이미 열려 있으면 앞으로) 숨깁니다.
pub fn toggle(a: &mut App) {
    if a.manager.visible() && unsafe { GetForegroundWindow() } == a.manager.hwnd {
        hide(a);
    } else {
        open(a);
    }
}

pub fn hide(a: &mut App) {
    save_placement(a);
    unsafe { ShowWindow(a.manager.hwnd, SW_HIDE) };
}

const PLACEMENT_FILE: &str = "manager-window";

/// 창 위치와 크기를 기억합니다(다음에 열 때 그대로).
pub fn save_placement(a: &App) {
    let hwnd = a.manager.hwnd;
    if !a.manager.visible() {
        return;
    }
    unsafe {
        let mut wp: WINDOWPLACEMENT = std::mem::zeroed();
        wp.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
        if GetWindowPlacement(hwnd, &mut wp) == 0 {
            return;
        }
        let r = wp.rcNormalPosition;
        let max = IsZoomed(hwnd) != 0 || (IsIconic(hwnd) != 0 && wp.flags & WPF_RESTORETOMAXIMIZED != 0);
        let line = format!("{} {} {} {} {}", r.left, r.top, r.right, r.bottom, max as i32);
        let _ = std::fs::write(a.data_dir.join(PLACEMENT_FILE), line);
    }
}

unsafe fn restore_placement(a: &mut App) {
    let Ok(text) = std::fs::read_to_string(a.data_dir.join(PLACEMENT_FILE)) else { return };
    let v: Vec<i32> = text.split_whitespace().filter_map(|x| x.parse().ok()).collect();
    let [left, top, right, bottom, max] = v[..] else { return };
    let r = RECT { left, top, right, bottom };
    // 모니터를 뺐거나 값이 이상하면 기본 위치로
    if right - left < 300 || bottom - top < 200 || MonitorFromRect(&r, MONITOR_DEFAULTTONULL).is_null() {
        return;
    }
    let mut wp: WINDOWPLACEMENT = std::mem::zeroed();
    wp.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
    wp.showCmd = SW_HIDE as u32;
    wp.rcNormalPosition = r;
    SetWindowPlacement(a.manager.hwnd, &wp);
    a.manager.maximized = max != 0;
}

/// 창 아래쪽에 잠깐 알림을 보여 줍니다.
pub fn flash(a: &mut App, msg: &str) {
    a.manager.status = Some(msg.to_string());
    unsafe {
        SetTimer(a.manager.hwnd, TIMER_STATUS, 3500, None);
        InvalidateRect(a.manager.hwnd, null(), 0);
    }
}
const TIMER_STATUS: usize = 0x5B10;

pub fn open(a: &mut App) {
    super::popup::hide(a);
    unsafe {
        let fg = util::paste_target(GetForegroundWindow());
        if !fg.is_null() {
            a.manager.target = fg;
        }
        if a.manager.hwnd.is_null() {
            create(a);
            restore_placement(a);
        }
        let m = &mut a.manager;
        if m.hwnd.is_null() {
            return;
        }
        m.storage_bytes = storage_size(&a.data_dir);
        refresh(a);
        let m = &mut a.manager;
        m.status = None;
        if IsIconic(m.hwnd) != 0 {
            ShowWindow(m.hwnd, SW_RESTORE);
        } else if std::mem::take(&mut m.maximized) {
            ShowWindow(m.hwnd, SW_SHOWMAXIMIZED);
        } else {
            ShowWindow(m.hwnd, SW_SHOW);
        }
        SetForegroundWindow(m.hwnd);
        SetFocus(m.list);
    }
}

unsafe fn create(a: &mut App) {
    let cls = wide(CLASS);
    let title = wide("클립보드 매니저");
    let sys_dpi = windows_sys::Win32::UI::HiDpi::GetDpiForSystem().max(96) as i32;
    let (w, h) = (1140 * sys_dpi / 96, 760 * sys_dpi / 96);
    let sw = GetSystemMetrics(SM_CXSCREEN);
    let sh = GetSystemMetrics(SM_CYSCREEN);
    let (w, h) = (w.min(sw * 95 / 100), h.min(sh * 90 / 100));
    let hwnd = CreateWindowExW(
        0,
        cls.as_ptr(),
        title.as_ptr(),
        WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
        (sw - w) / 2,
        (sh - h) / 2,
        w,
        h,
        null_mut(),
        null_mut(),
        a.hinst,
        null(),
    );
    if hwnd.is_null() {
        return;
    }
    let m = &mut a.manager;
    m.hwnd = hwnd;
    m.dpi = (GetDpiForWindow(hwnd) as i32).max(96);
    // 어두운 제목 표시줄
    let dark: u32 = 1;
    DwmSetWindowAttribute(hwnd, 20, &dark as *const u32 as *const _, 4);
    let cap = BG;
    DwmSetWindowAttribute(hwnd, 35, &cap as *const u32 as *const _, 4);

    let lb = wide("LISTBOX");
    m.list = CreateWindowExW(
        0,
        lb.as_ptr(),
        null(),
        WS_CHILD
            | WS_VISIBLE
            | WS_VSCROLL
            | WS_TABSTOP
            | (LBS_OWNERDRAWFIXED | LBS_NOTIFY | LBS_NOINTEGRALHEIGHT | LBS_WANTKEYBOARDINPUT) as u32,
        0,
        0,
        10,
        10,
        hwnd,
        ID_LIST as isize as HMENU,
        a.hinst,
        null(),
    );
    let old = SetWindowLongPtrW(m.list, GWLP_WNDPROC, list_proc as *const () as isize);
    LIST_PROC.store(old, Ordering::Relaxed);
    let ed = wide("EDIT");
    m.search = CreateWindowExW(
        0,
        ed.as_ptr(),
        null(),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | ES_AUTOHSCROLL as u32,
        0,
        0,
        10,
        10,
        hwnd,
        ID_SEARCH as isize as HMENU,
        a.hinst,
        null(),
    );
    let old = SetWindowLongPtrW(m.search, GWLP_WNDPROC, search_proc as *const () as isize);
    SEARCH_PROC.store(old, Ordering::Relaxed);
    let cue = wide("검색 — 내용, 프로그램, 태그, 초성(ㅎㄱ)");
    SendMessageW(m.search, EM_SETCUEBANNER, 1, cue.as_ptr() as LPARAM);
    let theme = wide("DarkMode_Explorer");
    SetWindowTheme(m.list, theme.as_ptr(), null());
    m.panel_brush = CreateSolidBrush(PANEL);
    m.bg_brush = CreateSolidBrush(BG);
    make_fonts(m);
    layout(m);
}

unsafe fn make_fonts(m: &mut Manager) {
    for f in [m.font, m.font_bold, m.font_small, m.font_title, m.icons, m.icons_small] {
        if !f.is_null() {
            DeleteObject(f as HGDIOBJ);
        }
    }
    let mk = |pt: i32, weight: i32, face: &str| {
        let f = wide(face);
        CreateFontW(
            -(pt * m.dpi / 72),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            CLEARTYPE_QUALITY as u32,
            0,
            f.as_ptr(),
        )
    };
    m.font = mk(10, FW_NORMAL as i32, "맑은 고딕");
    m.font_bold = mk(10, FW_SEMIBOLD as i32, "맑은 고딕");
    m.font_small = mk(9, FW_NORMAL as i32, "맑은 고딕");
    m.font_title = mk(13, FW_BOLD as i32, "맑은 고딕");
    let face = if font_exists("Segoe Fluent Icons") { "Segoe Fluent Icons" } else { "Segoe MDL2 Assets" };
    m.icons = mk(11, FW_NORMAL as i32, face);
    m.icons_small = mk(9, FW_NORMAL as i32, face);
    SendMessageW(m.search, WM_SETFONT, m.font as usize, 0);
    SendMessageW(m.list, LB_SETITEMHEIGHT, 0, m.s(38) as LPARAM);
}

unsafe fn font_exists(face: &str) -> bool {
    let f = wide(face);
    let font = CreateFontW(12, 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET as u32, 0, 0, 0, 0, f.as_ptr());
    let dc = GetDC(null_mut());
    let old = SelectObject(dc, font as HGDIOBJ);
    let mut buf = [0u16; 64];
    let n = GetTextFaceW(dc, buf.len() as i32, buf.as_mut_ptr());
    SelectObject(dc, old);
    ReleaseDC(null_mut(), dc);
    DeleteObject(font as HGDIOBJ);
    n > 0 && util::from_wide(&buf).eq_ignore_ascii_case(face)
}

// ── 배치 ───────────────────────────────────────────────────────

struct Geo {
    side_w: i32,
    center: RECT,
    list_panel: RECT,
    right: RECT,
    bottom: RECT,
    search_box: RECT,
}

fn geo(m: &Manager) -> Geo {
    let mut rc: RECT = unsafe { std::mem::zeroed() };
    unsafe { GetClientRect(m.hwnd, &mut rc) };
    let dpi = m.dpi;
    let s = move |v: i32| v * dpi / 96;
    let side_w = s(200);
    let top_h = s(58);
    let pad = s(16);
    let right_w = s(320).min((rc.right - side_w) * 3 / 10);
    let bottom = RECT { left: side_w + pad, top: rc.bottom - s(54), right: rc.right - pad, bottom: rc.bottom - s(8) };
    let right = RECT { left: rc.right - pad - right_w, top: top_h, right: rc.right - pad, bottom: bottom.top - s(6) };
    let center = RECT { left: side_w + pad, top: top_h, right: right.left - s(16), bottom: bottom.top - s(6) };
    let list_panel = RECT { left: center.left, top: center.top + s(37), right: center.right, bottom: center.bottom };
    let search_box = RECT { left: side_w + pad, top: s(12), right: rc.right - pad - s(46), bottom: s(46) };
    Geo { side_w, center, list_panel, right, bottom, search_box }
}

unsafe fn layout(m: &mut Manager) {
    if m.hwnd.is_null() {
        return;
    }
    let g = geo(m);
    let lp = g.list_panel;
    MoveWindow(m.list, lp.left, lp.top + m.s(4), lp.right - lp.left, lp.bottom - lp.top - m.s(4), 1);
    let sb = g.search_box;
    let eh = m.s(22);
    MoveWindow(m.search, sb.left + m.s(40), (sb.top + sb.bottom - eh) / 2, sb.right - sb.left - m.s(120), eh, 1);
    InvalidateRect(m.hwnd, null(), 0);
}

// ── 목록 만들기 ─────────────────────────────────────────────────

pub fn on_history_changed(a: &mut App) {
    if a.manager.visible() {
        a.manager.storage_bytes = storage_size(&a.data_dir);
        refresh(a);
    }
}

fn storage_size(dir: &std::path::Path) -> u64 {
    let mut total = std::fs::metadata(dir.join(storage::HISTORY_FILE)).map(|m| m.len()).unwrap_or(0);
    if let Ok(rd) = std::fs::read_dir(dir.join(storage::IMAGE_DIR)) {
        total += rd.flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum::<u64>();
    }
    total
}

fn matches_side(item: &ClipItem, cat: Option<&Category>, side: &Side) -> bool {
    match side {
        Side::All => true,
        Side::Cat(c) => cat == Some(c),
        Side::Favorites => item.favorite,
        Side::Tag(t) => item.tags.iter().any(|x| x == t),
    }
}

pub fn refresh(a: &mut App) {
    let m = &mut a.manager;
    if m.hwnd.is_null() {
        return;
    }
    let history = &a.history;
    m.checks.retain(|id| history.get(*id).is_some());
    let gone: Vec<u64> = m.thumbs.keys().copied().filter(|id| history.get(*id).is_none()).collect();
    for id in gone {
        if let Some((b, _, _)) = m.thumbs.remove(&id) {
            unsafe { DeleteObject(b as HGDIOBJ) };
        }
    }
    if m.preview.as_ref().is_some_and(|p| history.get(p.id).is_none()) {
        drop_preview(m);
    }
    m.cat_counts.clear();
    let mut cats = HashMap::with_capacity(history.items.len());
    for i in &history.items {
        let c = m.cats.get(&i.id).copied().unwrap_or_else(|| i.category());
        cats.insert(i.id, c);
        *m.cat_counts.entry(c).or_default() += 1;
    }
    m.cats = cats;
    m.hot_row = None;
    // 다른 창(목록)에서 마지막 태그가 떼어졌으면 전체로
    if matches!(&m.side, Side::Tag(t) if !history.items.iter().any(|i| i.tags.contains(t))) {
        m.side = Side::All;
    }
    let q = Query::new(&m.query);
    let rows: Vec<RowRef> = match m.tab {
        Tab::Templates => a
            .config
            .templates
            .iter()
            .enumerate()
            .filter(|(_, t)| q.is_empty() || q.matches(&format!("{} {}", t.name, t.text)))
            .map(|(i, _)| RowRef::Template(i))
            .collect(),
        tab => history
            .items
            .iter()
            .filter(|i| tab != Tab::Pinned || i.pinned)
            .filter(|i| matches_side(i, m.cats.get(&i.id), &m.side))
            .filter(|i| match (&m.app_filter, &i.source_app) {
                (None, _) => true,
                (Some(f), Some(s)) => f.eq_ignore_ascii_case(s),
                (Some(_), None) => false,
            })
            .filter(|i| q.is_empty() || q.matches(&i.search_text()))
            .map(|i| RowRef::Clip(i.id))
            .collect(),
    };
    let prev = m.current();
    m.rows = rows;
    unsafe {
        SendMessageW(m.list, WM_SETREDRAW, 0, 0);
        SendMessageW(m.list, LB_RESETCONTENT, 0, 0);
        SendMessageW(m.list, LB_INITSTORAGE, m.rows.len(), 0);
        for i in 0..m.rows.len() {
            SendMessageW(m.list, LB_ADDSTRING, 0, i as LPARAM);
        }
        if !m.rows.is_empty() {
            let keep = prev.and_then(|r| m.rows.iter().position(|x| *x == r)).unwrap_or(0);
            SendMessageW(m.list, LB_SETCURSEL, keep, 0);
        }
        SendMessageW(m.list, WM_SETREDRAW, 1, 0);
        InvalidateRect(m.list, null(), 1);
        InvalidateRect(m.hwnd, null(), 0);
    }
}

// ── 그리기 도우미 ───────────────────────────────────────────────

unsafe fn fill(dc: HDC, rc: &RECT, color: COLORREF) {
    let b = CreateSolidBrush(color);
    FillRect(dc, rc, b);
    DeleteObject(b as HGDIOBJ);
}

pub(super) unsafe fn round(dc: HDC, rc: &RECT, radius: i32, fill_c: COLORREF, border: Option<COLORREF>) {
    let b = CreateSolidBrush(fill_c);
    let pen = CreatePen(PS_SOLID, 1, border.unwrap_or(fill_c));
    let ob = SelectObject(dc, b as HGDIOBJ);
    let op = SelectObject(dc, pen as HGDIOBJ);
    RoundRect(dc, rc.left, rc.top, rc.right, rc.bottom, radius, radius);
    SelectObject(dc, ob);
    SelectObject(dc, op);
    DeleteObject(b as HGDIOBJ);
    DeleteObject(pen as HGDIOBJ);
}

pub(super) unsafe fn text(dc: HDC, s: &str, rc: &RECT, color: COLORREF, font: HFONT, flags: DRAW_TEXT_FORMAT) {
    let mut w: Vec<u16> = s.encode_utf16().collect();
    let mut r = *rc;
    let old = SelectObject(dc, font as HGDIOBJ);
    SetTextColor(dc, color);
    SetBkMode(dc, TRANSPARENT as _);
    DrawTextW(dc, w.as_mut_ptr(), w.len() as i32, &mut r, flags | DT_NOPREFIX);
    SelectObject(dc, old);
}

unsafe fn line_text(dc: HDC, s: &str, rc: &RECT, color: COLORREF, font: HFONT) {
    text(dc, s, rc, color, font, DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS);
}

unsafe fn icon(dc: HDC, m: &Manager, c: char, rc: &RECT, color: COLORREF) {
    text(dc, &c.to_string(), rc, color, m.icons, DT_SINGLELINE | DT_VCENTER | DT_CENTER);
}

pub(super) unsafe fn text_w(dc: HDC, s: &str, font: HFONT) -> i32 {
    let mut w: Vec<u16> = s.encode_utf16().collect();
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let old = SelectObject(dc, font as HGDIOBJ);
    DrawTextW(dc, w.as_mut_ptr(), w.len() as i32, &mut r, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
    SelectObject(dc, old);
    r.right
}

unsafe fn buffered(dc: HDC, rc: &RECT, f: impl FnOnce(HDC)) {
    let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
    if w <= 0 || h <= 0 {
        return;
    }
    let mem = CreateCompatibleDC(dc);
    let bmp = CreateCompatibleBitmap(dc, w, h);
    let old = SelectObject(mem, bmp as HGDIOBJ);
    SetViewportOrgEx(mem, -rc.left, -rc.top, null_mut());
    f(mem);
    SetViewportOrgEx(mem, 0, 0, null_mut());
    BitBlt(dc, rc.left, rc.top, w, h, mem, 0, 0, SRCCOPY);
    SelectObject(mem, old);
    DeleteObject(bmp as HGDIOBJ);
    DeleteDC(mem);
}

fn tag_color(tag: &str) -> COLORREF {
    let h = tag.bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
    TAG_COLORS[(h % TAG_COLORS.len() as u32) as usize]
}


fn cat_icon(c: Category) -> char {
    match c {
        Category::Image => IC_IMAGE,
        Category::Text => IC_TEXT,
        Category::Files => IC_FOLDER,
        Category::Link => IC_LINK,
        Category::Html => IC_HTML,
        Category::Code => IC_CODE,
    }
}

fn item_icon(item: &ClipItem, cat: Category) -> char {
    match &item.content {
        ClipContent::Files { paths } if paths.len() == 1 => {
            // "V1.0" 처럼 숫자로 끝나는 이름은 확장자가 아니므로 폴더로 봅니다.
            let ext = std::path::Path::new(&paths[0]).extension().and_then(|e| e.to_str());
            if ext.is_some_and(|e| e.chars().any(char::is_alphabetic)) {
                IC_FILE
            } else {
                IC_FOLDER
            }
        }
        _ => cat_icon(cat),
    }
}

/// 현지 시간 - UTC (초)
fn utc_offset() -> i64 {
    let t = util::local_time();
    let local = clipstash::history::days_from_civil(t.year as i64, t.month as u32, t.day as u32) * 86_400
        + t.hour as i64 * 3600
        + t.minute as i64 * 60
        + t.second as i64;
    ((local - util::now_unix()) as f64 / 900.0).round() as i64 * 900
}

unsafe fn thumbnail(a: &mut App, id: u64, w: i32, h: i32) -> Option<(HBITMAP, i32, i32)> {
    if let Some(t) = a.manager.thumbs.get(&id) {
        return Some(*t);
    }
    let ClipContent::Image { file, .. } = &a.history.get(id)?.content else { return None };
    let data = std::fs::read(storage::image_path(&a.data_dir, file)).ok()?;
    let dib = bmp::bmp_to_dib(&data)?;
    let t = scaled_bitmap(dib, w, h)?;
    a.manager.thumbs.insert(id, t);
    Some(t)
}

unsafe fn scaled_bitmap(dib: &[u8], max_w: i32, max_h: i32) -> Option<(HBITMAP, i32, i32)> {
    let (w, h) = bmp::dib_size(dib)?;
    let off = bmp::pixel_offset(dib)? as usize;
    if w == 0 || h == 0 || off >= dib.len() {
        return None;
    }
    let s = (max_w as f64 / w as f64).min(max_h as f64 / h as f64).min(1.0);
    let tw = ((w as f64 * s) as i32).max(1);
    let th = ((h as f64 * s) as i32).max(1);
    let screen = GetDC(null_mut());
    let mem = CreateCompatibleDC(screen);
    let bmp = CreateCompatibleBitmap(screen, tw, th);
    let old = SelectObject(mem, bmp as HGDIOBJ);
    SetStretchBltMode(mem, HALFTONE);
    SetBrushOrgEx(mem, 0, 0, null_mut());
    StretchDIBits(
        mem,
        0,
        0,
        tw,
        th,
        0,
        0,
        w as i32,
        h as i32,
        dib.as_ptr().add(off) as *const _,
        dib.as_ptr() as *const BITMAPINFO,
        DIB_RGB_COLORS,
        SRCCOPY,
    );
    SelectObject(mem, old);
    DeleteDC(mem);
    ReleaseDC(null_mut(), screen);
    Some((bmp, tw, th))
}

unsafe fn blit(dc: HDC, bmp: HBITMAP, x: i32, y: i32, w: i32, h: i32) {
    let mem = CreateCompatibleDC(dc);
    let old = SelectObject(mem, bmp as HGDIOBJ);
    BitBlt(dc, x, y, w, h, mem, 0, 0, SRCCOPY);
    SelectObject(mem, old);
    DeleteDC(mem);
}

// ── 창 그리기 ───────────────────────────────────────────────────

unsafe fn paint(a: &mut App, dc: HDC) {
    let m = &mut a.manager;
    let mut rc: RECT = std::mem::zeroed();
    GetClientRect(m.hwnd, &mut rc);
    fill(dc, &rc, BG);
    m.hits.clear();
    let g = geo(m);
    paint_sidebar(a, dc, &g, rc);
    paint_header(a, dc, &g, rc);
    paint_center(a, dc, &g);
    paint_right(a, dc, &g);
    paint_bottom(a, dc, &g);
}

unsafe fn paint_sidebar(a: &mut App, dc: HDC, g: &Geo, rc: RECT) {
    let m = &mut a.manager;
    let dpi = m.dpi;
    let s = move |v: i32| v * dpi / 96;
    // 사이드바는 살짝 다른 바탕으로 구분만 합니다.
    fill(dc, &RECT { left: 0, top: 0, right: g.side_w, bottom: rc.bottom }, SIDE);

    let favs = a.history.items.iter().filter(|i| i.favorite).count();
    let total = a.history.items.len();
    let row_h = s(34);
    let x0 = s(10);
    let x1 = g.side_w - s(10);
    let mut y = s(14);
    side_row(m, dc, &mut y, row_h, x0, x1, &Side::All, IC_ALL, "전체", Some(total), None);
    side_row(m, dc, &mut y, row_h, x0, x1, &Side::Favorites, IC_STAR, "즐겨찾기", Some(favs), Some(STAR));

    // 종류: 항목이 있는 것만
    y += s(10);
    caption(m, dc, "종류", x0, &mut y, x1, None);
    for c in Category::ALL {
        let n = *m.cat_counts.get(&c).unwrap_or(&0);
        let side = Side::Cat(c);
        if n == 0 && m.side != side {
            continue;
        }
        side_row(m, dc, &mut y, row_h, x0, x1, &side, cat_icon(c), c.label(), Some(n), None);
    }

    // 태그
    y += s(10);
    caption(m, dc, "태그", x0, &mut y, x1, Some(Hit::AddTag));
    let tags = a.history.tag_counts();
    let bottom_reserved = rc.bottom - s(84);
    if tags.is_empty() {
        let r = RECT { left: x0 + s(12), top: y, right: x1, bottom: y + s(26) };
        line_text(dc, "+ 태그 추가", &r, MUTED, m.font_small);
        m.hits.push((r, Hit::AddTag));
    }
    for (t, n) in tags.iter() {
        if y + row_h > bottom_reserved {
            break;
        }
        let side = Side::Tag(t.clone());
        let r = RECT { left: x0, top: y, right: x1, bottom: y + row_h - s(2) };
        let active = m.side == side;
        side_bg(m, dc, &r, active, &Hit::Side(side.clone()));
        let dot = RECT { left: r.left + s(15), top: (r.top + r.bottom) / 2 - s(4), right: r.left + s(23), bottom: (r.top + r.bottom) / 2 + s(4) };
        round(dc, &dot, s(8), tag_color(t), None);
        line_text(dc, t, &RECT { left: r.left + s(38), right: r.right - s(36), ..r }, TEXT, if active { m.font_bold } else { m.font });
        text(dc, &n.to_string(), &RECT { right: r.right - s(10), ..r }, MUTED, m.font_small, DT_SINGLELINE | DT_VCENTER | DT_RIGHT);
        m.hits.push((r, Hit::Side(side)));
        y += row_h;
    }

    // 아래: 설정과 보관 개수
    let set = RECT { left: x0, top: rc.bottom - s(76), right: x1, bottom: rc.bottom - s(76) + row_h };
    hover_bg(m, dc, &set, &Hit::Settings);
    icon(dc, m, IC_SETTINGS, &RECT { left: set.left + s(8), right: set.left + s(30), ..set }, MUTED);
    line_text(dc, "설정", &RECT { left: set.left + s(38), ..set }, TEXT, m.font);
    m.hits.push((set, Hit::Settings));
    let mb = m.storage_bytes as f64 / 1_048_576.0;
    let info = format!("기록 {}개 · {:.1} MB", total, mb);
    line_text(dc, &info, &RECT { left: x0 + s(10), top: rc.bottom - s(36), right: x1, bottom: rc.bottom - s(12) }, MUTED, m.font_small);
}

/// 사이드바 묶음 제목(작은 회색 글자). `add` 가 있으면 오른쪽에 + 단추.
unsafe fn caption(m: &mut Manager, dc: HDC, label: &str, x0: i32, y: &mut i32, x1: i32, add: Option<Hit>) {
    let dpi = m.dpi;
    let s = move |v: i32| v * dpi / 96;
    let r = RECT { left: x0 + s(10), top: *y, right: x1, bottom: *y + s(24) };
    line_text(dc, label, &r, MUTED, m.font_small);
    if let Some(h) = add {
        let b = RECT { left: x1 - s(28), top: r.top, right: x1 - s(4), bottom: r.bottom };
        hover_bg(m, dc, &b, &h);
        text(dc, &IC_ADD.to_string(), &b, MUTED, m.icons_small, DT_SINGLELINE | DT_VCENTER | DT_CENTER);
        m.hits.push((b, h));
    }
    *y += s(26);
}

/// 마우스가 올라가 있으면 옅은 바탕
unsafe fn hover_bg(m: &Manager, dc: HDC, r: &RECT, hit: &Hit) {
    if m.hot.as_ref() == Some(hit) {
        round(dc, r, m.s(8), HOVER, None);
    }
}

unsafe fn side_bg(m: &Manager, dc: HDC, r: &RECT, active: bool, hit: &Hit) {
    if !active {
        hover_bg(m, dc, r, hit);
    }
    if active {
        let dpi = m.dpi;
        let s = move |v: i32| v * dpi / 96;
        round(dc, r, s(8), SEL, None);
        fill(dc, &RECT { left: r.left, top: r.top + s(8), right: r.left + s(3), bottom: r.bottom - s(8) }, ACCENT);
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn side_row(
    m: &mut Manager,
    dc: HDC,
    y: &mut i32,
    row_h: i32,
    x0: i32,
    x1: i32,
    side: &Side,
    ic: char,
    label: &str,
    count: Option<usize>,
    ic_color: Option<COLORREF>,
) {
    let dpi = m.dpi;
    let s = move |v: i32| v * dpi / 96;
    let r = RECT { left: x0, top: *y, right: x1, bottom: *y + row_h - s(2) };
    let active = m.side == *side;
    side_bg(m, dc, &r, active, &Hit::Side(side.clone()));
    icon(dc, m, ic, &RECT { left: r.left + s(8), right: r.left + s(30), ..r }, ic_color.unwrap_or(if active { TEXT } else { MUTED }));
    line_text(dc, label, &RECT { left: r.left + s(38), right: r.right - s(40), ..r }, TEXT, if active { m.font_bold } else { m.font });
    if let Some(n) = count {
        text(dc, &n.to_string(), &RECT { right: r.right - s(10), ..r }, if active { TEXT } else { MUTED }, m.font_small, DT_SINGLELINE | DT_VCENTER | DT_RIGHT);
    }
    m.hits.push((r, Hit::Side(side.clone())));
    *y += row_h;
}

unsafe fn paint_header(a: &mut App, dc: HDC, g: &Geo, rc: RECT) {
    let m = &mut a.manager;
    let dpi = m.dpi;
    let s = move |v: i32| v * dpi / 96;
    let sb = g.search_box;
    let focused = GetFocus() == m.search;
    round(dc, &sb, s(10), PANEL, if focused { Some(ACCENT) } else { None });
    icon(dc, m, IC_SEARCH, &RECT { left: sb.left + s(10), right: sb.left + s(36), ..sb }, MUTED);
    if !focused {
        text(dc, "Ctrl+F", &RECT { right: sb.right - s(14), ..sb }, MUTED, m.font_small, DT_SINGLELINE | DT_VCENTER | DT_RIGHT);
    }
    // 오른쪽: 더 보기(테두리 없는 아이콘)
    let r = RECT { left: rc.right - s(16) - s(38), top: sb.top, right: rc.right - s(16), bottom: sb.bottom };
    hover_bg(m, dc, &r, &Hit::HeaderMore);
    icon(dc, m, IC_MORE, &r, MUTED);
    m.hits.push((r, Hit::HeaderMore));
}

unsafe fn paint_center(a: &mut App, dc: HDC, g: &Geo) {
    let m = &mut a.manager;
    let dpi = m.dpi;
    let s = move |v: i32| v * dpi / 96;
    let c = g.center;
    // 탭: 글자만, 고른 탭에 밑줄
    let mut x = c.left + s(2);
    let tab_h = s(36);
    for (tab, label) in [(Tab::History, "기록"), (Tab::Pinned, "고정"), (Tab::Templates, "템플릿")] {
        let w = text_w(dc, label, m.font_bold) + s(24);
        let r = RECT { left: x, top: c.top, right: x + w, bottom: c.top + tab_h };
        let active = m.tab == tab;
        let hot = m.hot == Some(Hit::Tab(tab));
        text(dc, label, &r, if active || hot { TEXT } else { MUTED }, if active { m.font_bold } else { m.font }, DT_SINGLELINE | DT_VCENTER | DT_CENTER);
        if active {
            fill(dc, &RECT { left: r.left + s(8), top: r.bottom - s(2), right: r.right - s(8), bottom: r.bottom }, ACCENT);
        }
        m.hits.push((r, Hit::Tab(tab)));
        x += w + s(4);
    }
    // 개수와 프로그램 필터
    let label = match &m.app_filter {
        Some(f) => app_display_name(f).to_string(),
        None => "모든 프로그램".into(),
    };
    let w = text_w(dc, &label, m.font_small) + s(30);
    let r = RECT { left: c.right - w, top: c.top, right: c.right, bottom: c.top + tab_h };
    line_text(dc, &label, &RECT { right: r.right - s(18), ..r }, if m.app_filter.is_some() {
        ACCENT_TEXT
    } else if m.hot == Some(Hit::AppFilter) {
        TEXT
    } else {
        MUTED
    }, m.font_small);
    text(dc, &IC_DOWN.to_string(), &RECT { left: r.right - s(16), ..r }, MUTED, m.icons_small, DT_SINGLELINE | DT_VCENTER | DT_CENTER);
    m.hits.push((r, Hit::AppFilter));
    let count = format!("{}개", m.rows.len());
    let cw = text_w(dc, &count, m.font_small);
    text(dc, &count, &RECT { left: r.left - cw - s(16), right: r.left - s(12), ..r }, MUTED, m.font_small, DT_SINGLELINE | DT_VCENTER | DT_RIGHT);
    fill(dc, &RECT { left: c.left, top: c.top + tab_h, right: c.right, bottom: c.top + tab_h + 1 }, LINE);
    if m.rows.is_empty() {
        let msg = match (&m.side, m.tab) {
            _ if !m.query.is_empty() => "검색 결과가 없습니다\n\nEsc 를 누르면 검색어를 지웁니다",
            _ if m.app_filter.is_some() => "이 프로그램에서 복사한 항목이 없습니다\n\n오른쪽 위에서 다른 프로그램을 고르세요",
            (_, Tab::Templates) => "템플릿이 없습니다\n\n기록에서 항목을 오른쪽 클릭하고 '템플릿으로 저장'을 누르세요",
            (_, Tab::Pinned) => "고정한 항목이 없습니다\n\n기록에서 Ctrl+P 를 누르면 고정됩니다",
            (Side::Favorites, _) => "즐겨찾기한 항목이 없습니다\n\n목록 오른쪽 끝의 별을 누르면 추가됩니다",
            (Side::All, _) => "아직 항목이 없습니다\n\n아무 글이나 복사(Ctrl+C)해 보세요",
            _ => "이 분류에는 항목이 없습니다",
        };
        let r = RECT { top: g.list_panel.top + s(60), ..g.list_panel };
        text(dc, msg, &r, MUTED, m.font, DT_CENTER);
    }
}

unsafe fn paint_right(a: &mut App, dc: HDC, g: &Geo) {
    let dpi = a.manager.dpi;
    let s = move |v: i32| v * dpi / 96;
    let r = g.right;
    round(dc, &r, s(12), PANEL, None);
    let cur = a.manager.current();
    let item = match cur {
        Some(RowRef::Clip(id)) => a.history.get(id).cloned(),
        _ => None,
    };
    // 상세 정보 줄 수에 맞춰 아래쪽 높이를 정합니다.
    let detail_h = if item.is_some() { s(150) } else { 0 };
    let pv = RECT { bottom: r.bottom - detail_h, ..r };
    // 머리: 제목과 열기·복사·저장
    let head = RECT { left: pv.left + s(16), top: pv.top + s(10), right: pv.right - s(10), bottom: pv.top + s(42) };
    let title = match (&item, cur) {
        (Some(i), _) => match &i.content {
            ClipContent::Image { width, height, .. } => format!("이미지 {} × {}", width, height),
            ClipContent::Files { paths } => format!("파일 {}개", paths.len()),
            ClipContent::Text { text, .. } => format!("{} · {}자", i.category().label(), text.chars().count()),
        },
        (None, Some(RowRef::Template(_))) => "템플릿".to_string(),
        _ => "항목을 고르면 여기에 보입니다".to_string(),
    };
    {
        let m = &a.manager;
        line_text(dc, &title, &RECT { right: head.right - s(100), ..head }, if item.is_some() { TEXT } else { MUTED }, m.font_bold);
    }
    if item.is_some() {
        let mut x = head.right - s(96);
        for (ic, hit) in [(IC_OPEN, Hit::PvOpen), (IC_COPY, Hit::PvCopy), (IC_SAVE, Hit::PvSave)] {
            let b = RECT { left: x, top: head.top, right: x + s(30), bottom: head.bottom };
            hover_bg(&a.manager, dc, &b, &hit);
            icon(dc, &a.manager, ic, &b, if a.manager.hot.as_ref() == Some(&hit) { TEXT } else { MUTED });
            a.manager.hits.push((b, hit));
            x += s(32);
        }
    }
    let body = RECT { left: pv.left + s(16), top: head.bottom + s(6), right: pv.right - s(16), bottom: pv.bottom - s(12) };
    match (&item, cur) {
        (Some(i), _) => match &i.content {
            ClipContent::Image { file, .. } => {
                let area = (body.right - body.left, body.bottom - body.top);
                if !a.manager.preview.as_ref().is_some_and(|p| p.id == i.id && p.area == area) {
                    drop_preview(&mut a.manager);
                    let data = std::fs::read(storage::image_path(&a.data_dir, file)).ok();
                    let made = data.as_deref().and_then(bmp::bmp_to_dib).and_then(|d| scaled_bitmap(d, area.0, area.1));
                    a.manager.preview = made.map(|(bmp, w, h)| Preview { id: i.id, area, bmp, size: (w, h) });
                }
                match &a.manager.preview {
                    Some(p) => blit(dc, p.bmp, body.left + (area.0 - p.size.0) / 2, body.top + (area.1 - p.size.1) / 2, p.size.0, p.size.1),
                    None => text(dc, "이미지를 읽지 못했습니다", &body, MUTED, a.manager.font_small, DT_CENTER),
                }
            }
            ClipContent::Files { paths } => {
                let t: String = paths.iter().take(200).map(|p| format!("{}\n", p)).collect();
                text(dc, &t, &body, TEXT, a.manager.font_small, DT_WORDBREAK | DT_EDITCONTROL | DT_END_ELLIPSIS);
            }
            ClipContent::Text { text: t, .. } => {
                let t: String = t.chars().take(4000).collect();
                text(dc, &t, &body, TEXT, a.manager.font, DT_WORDBREAK | DT_EXPANDTABS | DT_EDITCONTROL | DT_END_ELLIPSIS);
            }
        },
        (None, Some(RowRef::Template(idx))) => {
            if let Some(t) = a.config.templates.get(idx) {
                text(dc, &t.text, &body, TEXT, a.manager.font, DT_WORDBREAK | DT_EXPANDTABS | DT_EDITCONTROL);
            }
        }
        _ => {}
    }

    // 상세 정보: "이름  값" 몇 줄
    let Some(i) = item else { return };
    let m = &mut a.manager;
    let dt = RECT { top: pv.bottom, ..r };
    fill(dc, &RECT { left: dt.left + s(16), top: dt.top, right: dt.right - s(16), bottom: dt.top + 1 }, LINE);
    let offset = utc_offset();
    let now = util::now_unix();
    let size = match &i.content {
        ClipContent::Image { file, .. } => {
            let kb = std::fs::metadata(storage::image_path(&a.data_dir, file)).map(|m| m.len() / 1024).unwrap_or(0);
            format!("{} KB", kb)
        }
        ClipContent::Files { paths } => format!("{}개", paths.len()),
        ClipContent::Text { text, .. } => format!("{}줄", text.lines().count().max(1)),
    };
    let rows: [(&str, String); 4] = [
        ("프로그램", i.source_app.as_deref().map(app_display_name).unwrap_or("알 수 없음").to_string()),
        ("복사한 때", {
            // 초는 빼고 "12-01 (화) 05:31 · 방금"
            let full = format_datetime(i.created, offset);
            let short = full.rsplit_once(':').map(|(h, _)| h.to_string()).unwrap_or(full);
            // 올해면 연도도 빼서 좁은 칸에서도 잘리지 않게
            let this_year = format!("{}-", util::local_time().year);
            let short = short.strip_prefix(&this_year).map(str::to_string).unwrap_or(short);
            let long = format!("{} · {}", short, relative_time(now, i.created));
            if text_w(dc, &long, m.font_small) <= dt.right - dt.left - s(16 + 72 + 14) { long } else { short }
        }),
        ("크기", size),
        ("사용", format!("{}번", i.use_count)),
    ];
    let label_w = s(72);
    let mut y = dt.top + s(10);
    let lh = s(22);
    for (label, value) in rows {
        let rr = RECT { left: dt.left + s(16), top: y, right: dt.right - s(14), bottom: y + lh };
        line_text(dc, label, &RECT { right: rr.left + label_w, ..rr }, MUTED, m.font_small);
        line_text(dc, &value, &RECT { left: rr.left + label_w, ..rr }, TEXT, m.font_small);
        y += lh;
    }
    // 태그 알약 + 추가
    let rr = RECT { left: dt.left + s(16), top: y + s(2), right: dt.right - s(14), bottom: y + s(26) };
    line_text(dc, "태그", &RECT { right: rr.left + label_w, ..rr }, MUTED, m.font_small);
    let mut x = rr.left + label_w;
    for t in &i.tags {
        let w = text_w(dc, t, m.font_small) + s(26);
        if x + w > rr.right {
            break;
        }
        let pill = RECT { left: x, top: rr.top + s(1), right: x + w, bottom: rr.bottom - s(1) };
        round(dc, &pill, s(20), PANEL2, None);
        round(dc, &RECT { left: pill.left + s(8), top: pill.top + s(8), right: pill.left + s(14), bottom: pill.top + s(14) }, s(6), tag_color(t), None);
        line_text(dc, t, &RECT { left: pill.left + s(18), ..pill }, TEXT, m.font_small);
        m.hits.push((pill, Hit::DetailTag(t.clone())));
        x += w + s(6);
    }
    let add = RECT { left: x, top: rr.top, right: (x + s(70)).min(rr.right), bottom: rr.bottom };
    if add.right > add.left + s(30) {
        line_text(dc, "+ 추가", &RECT { left: add.left + s(4), ..add }, ACCENT_TEXT, m.font_small);
        m.hits.push((add, Hit::DetailAddTag));
    }
}

unsafe fn paint_bottom(a: &mut App, dc: HDC, g: &Geo) {
    let m = &mut a.manager;
    let dpi = m.dpi;
    let s = move |v: i32| v * dpi / 96;
    let b = g.bottom;
    let n = m.checks.len();
    // 왼쪽: 지금 상태를 한 줄로
    let (msg, col) = if let Some(s) = &m.status {
        (s.clone(), ACCENT_TEXT)
    } else if let Some(h) = m.hot.as_ref().and_then(hint_for) {
        (h.to_string(), MUTED)
    } else if n > 1 {
        (format!("{}개 체크 · 체크한 순서대로 붙여넣기 · Esc 해제", n), ACCENT_TEXT)
    } else if n == 1 {
        ("1개 체크 · Enter 붙여넣기 · Esc 해제".to_string(), ACCENT_TEXT)
    } else {
        ("Enter 붙여넣기 · Space 체크 · Ctrl+F 검색".to_string(), MUTED)
    };
    // 오른쪽: 보조 단추(글자만) + 주 단추(붙여넣기)
    let buttons: [(Tool, char, &str, bool); 6] = [
        (Tool::Favorite, IC_STAR, "즐겨찾기", false),
        (Tool::Tag, IC_TAG, "태그", false),
        (Tool::Delete, IC_DELETE, "삭제", false),
        (Tool::More, IC_MORE, "", false),
        (Tool::Copy, IC_COPY, "복사", false),
        (Tool::Paste, IC_PASTE, if n > 1 { "모두 붙여넣기" } else { "붙여넣기" }, true),
    ];
    let widths: Vec<i32> = buttons
        .iter()
        .map(|(_, _, l, primary)| if l.is_empty() { s(38) } else { text_w(dc, l, if *primary { m.font_bold } else { m.font }) + s(if *primary { 52 } else { 40 }) })
        .collect();
    let total: i32 = widths.iter().sum::<i32>() + s(6) * (widths.len() as i32 - 1);
    let mut x = b.right - total;
    let hint_r = RECT { left: b.left + s(4), top: b.top, right: x - s(16), bottom: b.bottom };
    if hint_r.right - hint_r.left > s(80) {
        line_text(dc, &msg, &hint_r, col, m.font_small);
    }
    for ((tool, ic, label, primary), w) in buttons.into_iter().zip(widths) {
        let r = RECT { left: x, top: b.top + s(6), right: x + w, bottom: b.bottom - s(6) };
        let fg = if primary {
            TEXT
        } else if tool == Tool::Delete {
            DANGER
        } else {
            TEXT
        };
        let hot = m.hot == Some(Hit::Tool(tool));
        if primary {
            round(dc, &r, s(8), if hot { ACCENT_HOT } else { ACCENT }, None);
        } else if tool == Tool::Copy {
            round(dc, &r, s(8), if hot { SEL } else { PANEL2 }, None);
        } else {
            hover_bg(m, dc, &r, &Hit::Tool(tool));
        }
        if label.is_empty() {
            icon(dc, m, ic, &r, MUTED);
        } else {
            icon(dc, m, ic, &RECT { left: r.left + s(10), right: r.left + s(32), ..r }, if primary { TEXT } else { MUTED });
            line_text(dc, label, &RECT { left: r.left + s(34), ..r }, fg, if primary { m.font_bold } else { m.font });
        }
        m.hits.push((r, Hit::Tool(tool)));
        x += w + s(6);
    }
}

/// 목록 한 줄: [체크] [아이콘/썸네일] 제목 ……… 프로그램 · 시간 [고정] [별]
unsafe fn draw_row(a: &mut App, dis: &DRAWITEMSTRUCT) {
    let dc = dis.hDC;
    let rc = dis.rcItem;
    fill(dc, &rc, BG);
    if dis.itemID == u32::MAX {
        return;
    }
    let idx = dis.itemID as usize;
    let Some(row) = a.manager.rows.get(idx).copied() else { return };
    let dpi = a.manager.dpi;
    let s = move |v: i32| v * dpi / 96;
    let selected = dis.itemState & ODS_SELECTED != 0;
    let hot = a.manager.hot_row == Some(idx);
    let checked = matches!(row, RowRef::Clip(id) if a.manager.checks.contains(&id));
    if selected {
        round(dc, &RECT { left: rc.left, top: rc.top + s(1), right: rc.right, bottom: rc.bottom - s(1) }, s(8), SEL, None);
    } else if hot {
        round(dc, &RECT { left: rc.left, top: rc.top + s(1), right: rc.right, bottom: rc.bottom - s(1) }, s(8), HOVER, None);
    }
    let row_bg = if selected { SEL } else if hot { HOVER } else { BG };
    let cy = (rc.top + rc.bottom) / 2;
    // 체크 상자: 체크했거나 고른 줄에서만 진하게, 나머지는 옅은 테두리만
    if let RowRef::Clip(id) = row {
        let cb = RECT { left: rc.left + s(10), top: cy - s(8), right: rc.left + s(26), bottom: cy + s(8) };
        if checked {
            round(dc, &cb, s(5), ACCENT, None);
            let order = a.manager.checks.iter().position(|x| *x == id).unwrap_or(0);
            if a.manager.checks.len() > 1 {
                text(dc, &(order + 1).to_string(), &cb, TEXT, a.manager.font_small, DT_SINGLELINE | DT_VCENTER | DT_CENTER);
            } else {
                text(dc, &IC_CHECK.to_string(), &cb, TEXT, a.manager.icons_small, DT_SINGLELINE | DT_VCENTER | DT_CENTER);
            }
        } else {
            round(dc, &cb, s(5), row_bg, Some(if selected || hot { MUTED } else { LINE }));
        }
    }
    let w = rc.right - rc.left;
    let star_x = rc.right - s(32);
    let narrow = w < s(460);
    // 오른쪽 정보는 필요한 만큼만 차지하고, 나머지는 제목에 씁니다.
    let meta = match row {
        RowRef::Template(i) => a.config.templates.get(i).and_then(|t| t.group.clone()).unwrap_or_default(),
        RowRef::Clip(id) => a.history.get(id).map_or(String::new(), |item| {
            let when = relative_time(util::now_unix(), item.last_used);
            match (&item.source_app, narrow) {
                (Some(app), false) => format!("{}  ·  {}", app_display_name(app), when),
                _ => when,
            }
        }),
    };
    let meta_w = (text_w(dc, &meta, a.manager.font_small) + s(2)).min(if narrow { s(80) } else { s(200) });
    let meta_r = RECT { left: star_x - s(26) - meta_w, top: rc.top, right: star_x - s(26), bottom: rc.bottom };
    let thumb_box = RECT { left: rc.left + s(36), top: rc.top + s(3), right: rc.left + s(80), bottom: rc.bottom - s(3) };
    let title_r = RECT { left: thumb_box.right + s(10), top: rc.top, right: meta_r.left - s(12), bottom: rc.bottom };

    match row {
        RowRef::Template(i) => {
            let Some(t) = a.config.templates.get(i) else { return };
            icon(dc, &a.manager, IC_TEMPLATE, &thumb_box, ACCENT_TEXT);
            line_text(dc, &t.name, &title_r, TEXT, a.manager.font);
            text(dc, &meta, &meta_r, MUTED, a.manager.font_small, DT_SINGLELINE | DT_VCENTER | DT_RIGHT | DT_END_ELLIPSIS);
        }
        RowRef::Clip(id) => {
            let is_image = matches!(a.history.get(id).map(|i| &i.content), Some(ClipContent::Image { .. }));
            let thumb = if is_image { thumbnail(a, id, thumb_box.right - thumb_box.left, thumb_box.bottom - thumb_box.top) } else { None };
            let Some(item) = a.history.get(id) else { return };
            let m = &a.manager;
            let cat = m.cats.get(&id).copied().unwrap_or(Category::Text);
            if let Some((b, tw, th)) = thumb {
                let x = thumb_box.left + (thumb_box.right - thumb_box.left - tw) / 2;
                let y = thumb_box.top + (thumb_box.bottom - thumb_box.top - th) / 2;
                blit(dc, b, x, y, tw, th);
            } else {
                let col = match cat {
                    Category::Files => STAR,
                    Category::Link => ACCENT_TEXT,
                    Category::Html => rgb(251, 146, 60),
                    Category::Code => rgb(167, 139, 250),
                    _ => MUTED,
                };
                icon(dc, m, item_icon(item, cat), &thumb_box, col);
            }
            let title = match &item.content {
                ClipContent::Image { width, height, .. } => format!("이미지 {}×{}", width, height),
                ClipContent::Files { paths } if paths.len() == 1 => {
                    let p = &paths[0];
                    p.rsplit(['\\', '/']).next().unwrap_or(p).to_string()
                }
                ClipContent::Files { paths } => {
                    let p = paths.first().map(String::as_str).unwrap_or_default();
                    format!("{} 외 {}개", p.rsplit(['\\', '/']).next().unwrap_or(p), paths.len().saturating_sub(1))
                }
                _ => item.preview(300),
            };
            line_text(dc, &title, &title_r, TEXT, m.font);
            text(dc, &meta, &meta_r, MUTED, m.font_small, DT_SINGLELINE | DT_VCENTER | DT_RIGHT | DT_END_ELLIPSIS);
            if item.pinned {
                let pr = RECT { left: star_x - s(24), top: rc.top, right: star_x - s(2), bottom: rc.bottom };
                text(dc, &IC_PIN.to_string(), &pr, ACCENT_TEXT, m.icons_small, DT_SINGLELINE | DT_VCENTER | DT_CENTER);
            }
            let sr = RECT { left: star_x, top: rc.top, right: rc.right - s(6), bottom: rc.bottom };
            if item.favorite {
                icon(dc, m, IC_STAR_FILL, &sr, STAR);
            } else if selected || hot {
                icon(dc, m, IC_STAR, &sr, MUTED);
            }
        }
    }
}

// ── 동작 ────────────────────────────────────────────────────────

fn toggle_check(a: &mut App, id: u64) {
    let m = &mut a.manager;
    match m.checks.iter().position(|x| *x == id) {
        Some(i) => {
            m.checks.remove(i);
        }
        None => m.checks.push(id),
    }
    unsafe {
        InvalidateRect(m.list, null(), 0);
        InvalidateRect(m.hwnd, null(), 0);
    }
}

/// 클립보드에 넣기(여러 개면 체크한 순서대로 이어 붙임)
fn copy_targets(a: &mut App, ids: &[u64]) -> bool {
    if ids.len() > 1 && a.has_image(ids) {
        a.notify(
            "이미지는 여러 장을 한 번에 복사할 수 없습니다",
            "붙여넣기 버튼(Enter)을 쓰면 체크한 순서대로 하나씩 붙여넣습니다.");
        return false;
    }
    let ok = if ids.len() == 1 {
        a.write_item(ids[0], false)
    } else {
        match a.history.merge_text(ids, &a.config.merge_separator) {
            Some(t) => clip::write(a.main, &a.formats, clip::Payload::Text { text: &t, html: None }),
            None => false,
        }
    };
    if ok {
        let now = util::now_unix();
        for id in ids {
            a.history.mark_used(*id, now, false);
        }
        a.mark_dirty();
    } else {
        a.balloon("클립보드에 넣지 못했습니다", "이미지는 여러 개를 한 번에 넣을 수 없습니다. 하나씩 해 보세요.", true);
    }
    ok
}

fn do_copy(a: &mut App) {
    if let Some(RowRef::Template(i)) = a.manager.current() {
        if a.manager.checks.is_empty() {
            a.use_template(i, super::Action::CopyOnly);
            return;
        }
    }
    let ids = a.manager.targets();
    if !ids.is_empty() && copy_targets(a, &ids) {
        let n = ids.len();
        a.notify(&if n > 1 { format!("{}개를 합쳐서 복사했습니다", n) } else { "복사했습니다".into() }, "클립보드에 넣었습니다.");
    }
}

fn do_paste(a: &mut App) {
    let target = a.manager.target;
    if let (Some(RowRef::Template(i)), true) = (a.manager.current(), a.manager.checks.is_empty()) {
        a.popup.target = target;
        a.use_template(i, super::Action::Paste);
        return;
    }
    let ids = a.manager.targets();
    if ids.len() > 1 && a.has_image(&ids) {
        // 이미지가 섞여 있으면 체크한 순서대로 하나씩
        if !a.paste_sequence(&ids, target, false) {
            a.notify("붙여넣을 창을 찾지 못했습니다", "붙여넣을 창을 한 번 누른 뒤 매니저를 다시 열어 주세요.");
        }
        return;
    }
    if ids.is_empty() || !copy_targets(a, &ids) {
        return;
    }
    if target.is_null() || unsafe { IsWindow(target) } == 0 {
        a.notify("붙여넣을 창이 없어 복사만 했습니다", "붙여넣을 창을 찾지 못했습니다. 원하는 곳에서 Ctrl+V 를 누르세요.");
        return;
    }
    a.paste_to(target, None);
}

fn do_favorite(a: &mut App) {
    let ids = a.manager.targets();
    if ids.is_empty() {
        return;
    }
    let all_fav = ids.iter().all(|id| a.history.get(*id).is_some_and(|i| i.favorite));
    for id in &ids {
        if a.history.get(*id).is_some_and(|i| i.favorite == all_fav) {
            a.history.toggle_favorite(*id);
        }
    }
    a.mark_dirty();
    refresh(a);
}

fn do_delete(a: &mut App) {
    let ids = a.manager.targets();
    if ids.is_empty() {
        return;
    }
    if ids.len() > 1 {
        let r = util::message_box(a.manager.hwnd, &format!("{}개 항목을 지울까요?", ids.len()), MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2);
        if r != IDYES {
            return;
        }
    }
    a.manager.checks.clear();
    let at = a.manager.selected_index().unwrap_or(0);
    let n = a.delete_clips(&ids);
    refresh(a);
    // 지운 자리의 다음 항목을 이어서 고릅니다.
    if ids.len() == 1 && !a.manager.rows.is_empty() {
        unsafe { SendMessageW(a.manager.list, LB_SETCURSEL, at.min(a.manager.rows.len() - 1), 0) };
    }
    flash(a, &format!("{}개 지움 · Ctrl+Z 되돌리기", n));
}

fn do_undo(a: &mut App) {
    let n = a.undo_delete();
    flash(a, &if n > 0 { format!("{}개를 되돌렸습니다", n) } else { "되돌릴 항목이 없습니다".to_string() });
}

fn toggle_pin_current(a: &mut App) {
    if let Some(RowRef::Clip(id)) = a.manager.current() {
        a.toggle_pin(id);
        let on = a.history.get(id).is_some_and(|i| i.pinned);
        flash(a, if on { "고정했습니다" } else { "고정을 풀었습니다" });
    }
}

/// 그림만 있는 단추 위에 마우스를 올렸을 때의 설명
fn hint_for(h: &Hit) -> Option<&'static str> {
    Some(match h {
        Hit::PvOpen => "열기 (이미지·링크·파일 위치)",
        Hit::PvCopy => "이 항목을 클립보드에 복사",
        Hit::PvSave => "파일로 저장",
        Hit::HeaderMore => "백업, 업데이트, 자동 실행",
        Hit::AddTag | Hit::DetailAddTag => "고른 항목에 태그 붙이기",
        Hit::DetailTag(_) => "누르면 이 태그를 뗍니다",
        Hit::Tool(Tool::More) => "고정, 서식 없이 붙여넣기, 글자 추출",
        Hit::Tool(Tool::Favorite) => "즐겨찾기 (Ctrl+D)",
        Hit::Tool(Tool::Tag) => "태그 (Ctrl+T)",
        Hit::Tool(Tool::Delete) => "삭제 (Del) · Ctrl+Z 로 되돌리기",
        _ => return None,
    })
}

fn drop_preview(m: &mut Manager) {
    if let Some(p) = m.preview.take() {
        unsafe { DeleteObject(p.bmp as HGDIOBJ) };
    }
}

unsafe fn menu_at(a: &App, items: &[(usize, String, bool, bool)], pt: Option<POINT>) -> usize {
    let menu = CreatePopupMenu();
    for (id, label, checked, enabled) in items {
        if *id == 0 {
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            continue;
        }
        let w = wide(label);
        let mut f = MF_STRING;
        if *checked {
            f |= MF_CHECKED;
        }
        if !*enabled {
            f |= MF_GRAYED;
        }
        AppendMenuW(menu, f, *id, w.as_ptr());
    }
    let pt = pt.unwrap_or_else(|| {
        let mut p = POINT { x: 0, y: 0 };
        GetCursorPos(&mut p);
        p
    });
    let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY, pt.x, pt.y, 0, a.manager.hwnd, null()) as usize;
    DestroyMenu(menu);
    cmd
}

/// 태그 메뉴: 붙어 있는 태그는 체크 표시, 고르면 붙이기/떼기, "새 태그…"
fn tag_menu(a: &mut App) {
    let ids = a.manager.targets();
    if ids.is_empty() {
        return;
    }
    let tags = a.history.tag_counts();
    let mut items: Vec<(usize, String, bool, bool)> = Vec::new();
    for (i, (t, _)) in tags.iter().enumerate() {
        let all = ids.iter().all(|id| a.history.get(*id).is_some_and(|it| it.tags.contains(t)));
        items.push((100 + i, t.clone(), all, true));
    }
    if !items.is_empty() {
        items.push((0, String::new(), false, true));
    }
    items.push((1, "새 태그…".into(), false, true));
    let cmd = unsafe { menu_at(a, &items, None) };
    if cmd == 1 {
        new_tag_for(a, &ids);
    } else if cmd >= 100 {
        if let Some((t, _)) = tags.get(cmd - 100) {
            let all = ids.iter().all(|id| a.history.get(*id).is_some_and(|it| it.tags.contains(t)));
            for id in &ids {
                let has = a.history.get(*id).is_some_and(|it| it.tags.contains(t));
                if has == all {
                    a.history.toggle_tag(*id, t);
                }
            }
            a.mark_dirty();
            refresh(a);
        }
    }
}

fn new_tag_for(a: &mut App, ids: &[u64]) {
    let Some(name) = prompt(a.manager.hwnd, "새 태그", "태그 이름 (예: 업무, 서버, 교회)") else { return };
    let name = name.trim().to_string();
    if name.is_empty() {
        return;
    }
    for id in ids {
        let has = a.history.get(*id).is_some_and(|it| it.tags.contains(&name));
        if !has {
            a.history.toggle_tag(*id, &name);
        }
    }
    a.mark_dirty();
    refresh(a);
}

fn app_filter_menu(a: &mut App) {
    let mut apps: Vec<String> = Vec::new();
    for i in &a.history.items {
        if let Some(s) = &i.source_app {
            if !apps.iter().any(|x| x.eq_ignore_ascii_case(s)) {
                apps.push(s.clone());
            }
        }
    }
    apps.sort_by_key(|s| s.to_lowercase());
    let mut items = vec![(1usize, "모든 프로그램".to_string(), a.manager.app_filter.is_none(), true), (0, String::new(), false, true)];
    for (i, s) in apps.iter().enumerate().take(60) {
        let on = a.manager.app_filter.as_deref().is_some_and(|f| f.eq_ignore_ascii_case(s));
        items.push((100 + i, app_display_name(s).to_string(), on, true));
    }
    let cmd = unsafe { menu_at(a, &items, None) };
    if cmd == 1 {
        a.manager.app_filter = None;
    } else if cmd >= 100 {
        a.manager.app_filter = apps.get(cmd - 100).cloned();
    } else {
        return;
    }
    refresh(a);
}

/// 더 보기 메뉴. `full` 이면(오른쪽 클릭) 아래 단추에 있는 동작도 함께 보여 줍니다.
fn more_menu(a: &mut App, full: bool) {
    let cur = a.manager.current();
    let item = match cur {
        Some(RowRef::Clip(id)) => a.history.get(id).cloned(),
        _ => None,
    };
    let is_image = matches!(item.as_ref().map(|i| &i.content), Some(ClipContent::Image { .. }));
    let pinned = item.as_ref().is_some_and(|i| i.pinned);
    let n = a.manager.checks.len();
    let mut items: Vec<(usize, String, bool, bool)> = Vec::new();
    if full {
        let any = n > 0 || cur.is_some();
        let fav = item.as_ref().is_some_and(|i| i.favorite);
        items.extend([
            (11, if n > 1 { format!("체크한 {}개 붙여넣기\tEnter", n) } else { "붙여넣기\tEnter".into() }, false, any),
            (12, "복사\tCtrl+C".into(), false, any),
            (0, String::new(), false, true),
            (13, if fav { "즐겨찾기 해제\tCtrl+D".into() } else { "즐겨찾기\tCtrl+D".to_string() }, false, item.is_some()),
            (14, "태그…\tCtrl+T".into(), false, item.is_some()),
        ]);
    }
    items.extend([
        (1, if pinned { "고정 해제\tCtrl+P".to_string() } else { "고정\tCtrl+P".to_string() }, false, item.is_some()),
        (2, "서식 없이 붙여넣기".into(), false, item.is_some()),
        (3, "이미지에서 글자 추출 (OCR)".into(), false, is_image),
        (4, "템플릿으로 저장".into(), false, item.as_ref().is_some_and(|i| i.content.as_plain_text().is_some())),
        (0, String::new(), false, true),
        (5, "보이는 항목 모두 체크".into(), false, !a.manager.rows.is_empty()),
        (6, format!("체크 해제 ({}개)", n), false, n > 0),
        (0, String::new(), false, true),
    ]);
    if full {
        items.push((15, "삭제\tDel".into(), false, item.is_some() || n > 0));
    } else {
        items.push((16, "지운 항목 되돌리기\tCtrl+Z".into(), false, !a.last_deleted.is_empty()));
    }
    let cmd = unsafe { menu_at(a, &items, None) };
    let id = item.as_ref().map(|i| i.id);
    match (cmd, id) {
        (1, Some(_)) => toggle_pin_current(a),
        (11, _) => do_paste(a),
        (12, _) => do_copy(a),
        (13, _) => do_favorite(a),
        (14, _) => tag_menu(a),
        (15, _) => do_delete(a),
        (16, _) => do_undo(a),
        (2, Some(_)) => {
            let ids = a.manager.targets();
            if ids.len() == 1 && a.write_item(ids[0], true) {
                a.paste_to(a.manager.target, None);
            }
        }
        (3, Some(id)) => a.ocr_item(id, false),
        (4, Some(id)) => a.save_as_template(id),
        (5, _) => {
            a.manager.checks = a.manager.rows.iter().filter_map(|r| if let RowRef::Clip(id) = r { Some(*id) } else { None }).collect();
            refresh(a);
        }
        (6, _) => {
            a.manager.checks.clear();
            refresh(a);
        }
        _ => {}
    }
}

fn header_more_menu(a: &mut App) {
    let items = vec![
        (1, "설정 파일 직접 열기".to_string(), false, true),
        (2, "데이터 폴더 열기".into(), false, true),
        (0, String::new(), false, true),
        (3, "기록 백업 파일로 내보내기…".into(), false, true),
        (4, "백업 파일에서 가져오기…".into(), false, true),
        (0, String::new(), false, true),
        (5, format!("빠른 팝업 열기 ({})", a.config.shortcut_label()), false, true),
        (6, "Windows 시작 시 자동 실행".into(), util::autostart_enabled(), true),
        (0, String::new(), false, true),
        (7, format!("업데이트 확인 (지금 {})", clipstash::update::CURRENT), false, true),
    ];
    match unsafe { menu_at(a, &items, None) } {
        1 => a.open_config_file(),
        2 => util::shell_open(&a.data_dir.display().to_string(), None),
        3 => a.export_backup(),
        4 => a.import_backup(),
        5 => super::popup::show(a, a.manager.target, false),
        6 => {
            let want = !util::autostart_enabled();
            if util::set_autostart(want) {
                a.notify(if want { "자동 실행을 켰습니다" } else { "자동 실행을 껐습니다" }, "트레이 메뉴와 설정 창에서도 바꿀 수 있습니다.");
            } else {
                a.balloon("자동 실행 설정을 바꾸지 못했습니다", "레지스트리에 쓸 수 없습니다.", true);
            }
        }
        7 => a.check_update(true),
        _ => {}
    }
}

fn preview_open(a: &mut App) {
    let Some(RowRef::Clip(id)) = a.manager.current() else { return };
    let Some(item) = a.history.get(id).cloned() else { return };
    match &item.content {
        ClipContent::Image { file, .. } => util::shell_open(&storage::image_path(&a.data_dir, file).display().to_string(), None),
        ClipContent::Files { paths } => {
            if let Some(p) = paths.first() {
                util::shell_open("explorer.exe", Some(&format!("/select,\"{}\"", p)));
            }
        }
        ClipContent::Text { text, .. } => {
            let t = text.trim();
            if clipstash::history::is_link(t) {
                let url = if t.to_ascii_lowercase().starts_with("www.") { format!("https://{}", t) } else { t.to_string() };
                util::shell_open(&url, None);
            } else {
                a.notify("열 수 있는 링크가 아닙니다", "텍스트는 복사하거나 붙여넣어 쓰세요.");
            }
        }
    }
}

fn preview_save(a: &mut App) {
    let Some(RowRef::Clip(id)) = a.manager.current() else { return };
    let Some(item) = a.history.get(id).cloned() else { return };
    let (filter, ext, name, data): (&str, &str, String, Option<Vec<u8>>) = match &item.content {
        ClipContent::Image { file, .. } => (
            "비트맵 이미지 (*.bmp)\0*.bmp\0\0",
            "bmp",
            format!("클립보드-이미지-{}.bmp", id),
            std::fs::read(storage::image_path(&a.data_dir, file)).ok(),
        ),
        _ => (
            "텍스트 파일 (*.txt)\0*.txt\0\0",
            "txt",
            format!("클립보드-{}.txt", id),
            item.content.as_plain_text().map(|t| {
                let mut v = vec![0xEF, 0xBB, 0xBF];
                v.extend(t.replace("\r\n", "\n").replace('\n', "\r\n").into_bytes());
                v
            }),
        ),
    };
    let Some(data) = data else { return };
    let mut buf = [0u16; 1024];
    util::copy_to_buf(&mut buf, &name);
    let f: Vec<u16> = filter.encode_utf16().collect();
    let e = wide(ext);
    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = a.manager.hwnd;
    ofn.lpstrFilter = f.as_ptr();
    ofn.lpstrFile = buf.as_mut_ptr();
    ofn.nMaxFile = buf.len() as u32;
    ofn.lpstrDefExt = e.as_ptr();
    ofn.Flags = OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST | OFN_OVERWRITEPROMPT;
    if unsafe { GetSaveFileNameW(&mut ofn) } == 0 {
        return;
    }
    let path = util::from_wide(&buf);
    match std::fs::write(&path, data) {
        Ok(()) => a.notify("저장했습니다", &path),
        Err(e) => a.balloon("저장하지 못했습니다", &e.to_string(), true),
    }
}

fn on_hit(a: &mut App, hit: Hit) {
    match hit {
        Hit::Side(side) => {
            a.manager.side = if a.manager.side == side && side != Side::All { Side::All } else { side };
            if a.manager.tab == Tab::Templates {
                a.manager.tab = Tab::History;
            }
            refresh(a);
        }
        Hit::AddTag | Hit::DetailAddTag => {
            let ids = a.manager.targets();
            if ids.is_empty() {
                a.notify("태그를 붙일 항목을 먼저 고르세요", "목록에서 항목을 누르거나 체크한 뒤 태그를 추가하세요.");
            } else {
                new_tag_for(a, &ids);
            }
        }
        Hit::DetailTag(t) => {
            if let Some(RowRef::Clip(id)) = a.manager.current() {
                let r = util::message_box(a.manager.hwnd, &format!("이 항목에서 '{}' 태그를 뗄까요?", t), MB_YESNO | MB_ICONQUESTION);
                if r == IDYES {
                    a.history.toggle_tag(id, &t);
                    a.mark_dirty();
                    refresh(a);
                }
            }
        }
        Hit::Settings => super::settings::open(a),
        Hit::Tab(t) => {
            a.manager.tab = t;
            refresh(a);
        }
        Hit::AppFilter => app_filter_menu(a),
        Hit::HeaderMore => header_more_menu(a),
        Hit::Tool(t) => match t {
            Tool::Copy => do_copy(a),
            Tool::Paste => do_paste(a),
            Tool::Favorite => do_favorite(a),
            Tool::Tag => tag_menu(a),
            Tool::Delete => do_delete(a),
            Tool::More => more_menu(a, false),
        },
        Hit::PvOpen => preview_open(a),
        Hit::PvCopy => {
            if let Some(RowRef::Clip(id)) = a.manager.current() {
                if copy_targets(a, &[id]) {
                    a.notify("복사했습니다", "클립보드에 넣었습니다.");
                }
            }
        }
        Hit::PvSave => preview_save(a),
    }
    unsafe { InvalidateRect(a.manager.hwnd, null(), 0) };
}

fn hit_at(m: &Manager, pt: POINT) -> Option<Hit> {
    m.hits.iter().rev().find(|(r, _)| unsafe { PtInRect(r, pt) } != 0).map(|(_, h)| h.clone())
}

fn key_down(vk: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(vk as i32) < 0 }
}

/// 목록/창의 단축키. 처리했으면 true.
fn handle_key(a: &mut App, vk: VIRTUAL_KEY) -> bool {
    let ctrl = key_down(VK_CONTROL);
    match vk {
        VK_RETURN => do_paste(a),
        VK_DELETE => do_delete(a),
        VK_SPACE => {
            if let Some(RowRef::Clip(id)) = a.manager.current() {
                toggle_check(a, id);
            }
        }
        VK_ESCAPE => {
            if !a.manager.checks.is_empty() {
                a.manager.checks.clear();
                refresh(a);
            } else if !a.manager.query.is_empty() {
                unsafe { SetWindowTextW(a.manager.search, wide("").as_ptr()) };
            } else {
                hide(a);
            }
        }
        _ if ctrl && vk == b'Z' as u16 => do_undo(a),
        _ if ctrl && vk == b'P' as u16 => toggle_pin_current(a),
        _ if ctrl && vk == b'F' as u16 => unsafe {
            SetFocus(a.manager.search);
            SendMessageW(a.manager.search, EM_SETSEL, 0, -1);
        },
        _ if ctrl && vk == b'C' as u16 => do_copy(a),
        _ if ctrl && vk == b'D' as u16 => do_favorite(a),
        _ if ctrl && vk == b'T' as u16 => tag_menu(a),
        _ if ctrl && vk == b'A' as u16 => {
            a.manager.checks = a.manager.rows.iter().filter_map(|r| if let RowRef::Clip(id) = r { Some(*id) } else { None }).collect();
            refresh(a);
        }
        _ => return false,
    }
    true
}

// ── 창 프로시저 ─────────────────────────────────────────────────

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let a = app();
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut rc);
            buffered(dc, &rc, |m| paint(a, m));
            EndPaint(hwnd, &ps);
            0
        }
        WM_ERASEBKGND => 1,
        WM_SIZE => {
            layout(&mut a.manager);
            0
        }
        WM_GETMINMAXINFO => {
            let mmi = &mut *(lp as *mut MINMAXINFO);
            let d = (GetDpiForWindow(hwnd) as i32).max(96);
            mmi.ptMinTrackSize = POINT { x: 880 * d / 96, y: 560 * d / 96 };
            0
        }
        WM_DPICHANGED => {
            a.manager.dpi = ((wp & 0xFFFF) as i32).max(96);
            make_fonts(&mut a.manager);
            let r = &*(lp as *const RECT);
            SetWindowPos(hwnd, null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            clear_thumbs(&mut a.manager);
            layout(&mut a.manager);
            0
        }
        WM_MEASUREITEM => {
            let mis = &mut *(lp as *mut MEASUREITEMSTRUCT);
            mis.itemHeight = a.manager.s(31) as u32;
            1
        }
        WM_DRAWITEM => {
            let dis = *(lp as *const DRAWITEMSTRUCT);
            buffered(dis.hDC, &dis.rcItem, |m| {
                let mut d = dis;
                d.hDC = m;
                draw_row(a, &d);
            });
            1
        }
        WM_CTLCOLOREDIT => {
            let dc = wp as HDC;
            SetTextColor(dc, TEXT);
            SetBkColor(dc, PANEL);
            a.manager.panel_brush as LRESULT
        }
        WM_CTLCOLORLISTBOX => a.manager.bg_brush as LRESULT,
        WM_COMMAND => {
            let id = (wp & 0xFFFF) as i32;
            let code = ((wp >> 16) & 0xFFFF) as u32;
            match (id, code) {
                (ID_LIST, LBN_SELCHANGE) => {
                    InvalidateRect(hwnd, null(), 0);
                }
                (ID_LIST, LBN_DBLCLK) => do_paste(a),
                (ID_SEARCH, EN_CHANGE) => {
                    let n = GetWindowTextLengthW(a.manager.search).max(0) as usize;
                    let mut buf = vec![0u16; n + 1];
                    GetWindowTextW(a.manager.search, buf.as_mut_ptr(), buf.len() as i32);
                    a.manager.query = util::from_wide(&buf);
                    refresh(a);
                }
                (ID_SEARCH, EN_SETFOCUS) | (ID_SEARCH, EN_KILLFOCUS) => {
                    InvalidateRect(hwnd, null(), 0);
                }
                _ => {}
            }
            0
        }
        WM_LBUTTONDOWN => {
            let pt = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
            if let Some(h) = hit_at(&a.manager, pt) {
                on_hit(a, h);
            }
            0
        }
        WM_SETCURSOR => {
            if (lp & 0xFFFF) as u32 == HTCLIENT && wp as HWND == hwnd {
                let mut pt = POINT { x: 0, y: 0 };
                GetCursorPos(&mut pt);
                ScreenToClient(hwnd, &mut pt);
                if hit_at(&a.manager, pt).is_some() {
                    SetCursor(LoadCursorW(null_mut(), IDC_HAND));
                    return 1;
                }
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_ACTIVATE => {
            if (wp & 0xFFFF) as u32 != WA_INACTIVE {
                SetFocus(a.manager.list);
            }
            0
        }
        WM_CLOSE => {
            hide(a);
            0
        }
        WM_MOUSEMOVE => {
            let pt = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
            let hot = hit_at(&a.manager, pt);
            util::track_leave(hwnd);
            if hot != a.manager.hot {
                a.manager.hot = hot;
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        util::WM_MOUSELEAVE => {
            if a.manager.hot.take().is_some() {
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_TIMER if wp == TIMER_STATUS => {
            KillTimer(hwnd, TIMER_STATUS);
            a.manager.status = None;
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_TIMER if wp == TIMER_SHOT => {
            KillTimer(hwnd, TIMER_SHOT);
            take_shot(hwnd, &SHOT_PATH.lock().map(|p| p.clone()).unwrap_or_default());
            // 빠른 팝업도 찍기(CLIPSTASH_POPUP_SHOT 이 있을 때)
            match std::env::var("CLIPSTASH_POPUP_SHOT") {
                Ok(_) => {
                    let a = app();
                    ShowWindow(hwnd, SW_HIDE);
                    super::popup::show(a, null_mut(), false);
                    SetTimer(hwnd, TIMER_SHOT_POPUP, 1500, None);
                }
                Err(_) => PostQuitMessage(0),
            }
            0
        }
        WM_TIMER if wp == TIMER_SHOT_POPUP => {
            KillTimer(hwnd, TIMER_SHOT_POPUP);
            let a = app();
            if let Ok(path) = std::env::var("CLIPSTASH_POPUP_SHOT") {
                take_shot(a.popup.hwnd, &path);
            }
            if std::env::var("CLIPSTASH_SETTINGS_SHOT").is_err() {
                PostQuitMessage(0);
                return 0;
            }
            // 이미지까지 모두 지웠다가 되돌리면 그대로여야 합니다.
            let ids: Vec<u64> = a.history.items.iter().map(|i| i.id).collect();
            let before = a.history.items.clone();
            let removed = a.delete_clips(&ids);
            let undone = a.undo_delete();
            let images_ok = a.history.items.iter().all(|i| match &i.content {
                ClipContent::Image { file, .. } => storage::image_path(&a.data_dir, file).exists(),
                _ => true,
            });
            log_check("지우고 되돌리기", removed == ids.len() && undone == removed && a.history.items == before && images_ok);
            super::settings::open(a);
            super::settings::press_test_keys();
            SetTimer(hwnd, TIMER_SHOT_SETTINGS, 1500, None);
            0
        }
        WM_TIMER if wp == TIMER_SHOT_SETTINGS => {
            KillTimer(hwnd, TIMER_SHOT_SETTINGS);
            log_check("키를 눌러 단축키 지정", super::settings::test_keys_ok());
            if let Ok(path) = std::env::var("CLIPSTASH_SETTINGS_SHOT") {
                take_shot(super::settings::dialog_hwnd(), &path);
            }
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn clear_thumbs(m: &mut Manager) {
    for (_, (b, _, _)) in m.thumbs.drain() {
        unsafe { DeleteObject(b as HGDIOBJ) };
    }
}

unsafe extern "system" fn list_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_KEYDOWN => {
            if wp as VIRTUAL_KEY == VK_APPS {
                more_menu(app(), true);
                return 0;
            }
            if handle_key(app(), wp as VIRTUAL_KEY) {
                return 0;
            }
        }
        WM_MOUSEMOVE => util::update_hot_row(hwnd, &mut app().manager.hot_row, Some(lp)),
        util::WM_MOUSELEAVE => util::update_hot_row(hwnd, &mut app().manager.hot_row, None),
        // 오른쪽 클릭: 그 줄을 고르고 메뉴
        WM_RBUTTONUP => {
            let r = SendMessageW(hwnd, LB_ITEMFROMPOINT, 0, lp);
            if (r >> 16) & 0xFFFF == 0 {
                let a = app();
                SendMessageW(hwnd, LB_SETCURSEL, (r & 0xFFFF) as usize, 0);
                InvalidateRect(a.manager.hwnd, null(), 0);
                UpdateWindow(a.manager.hwnd);
                more_menu(a, true);
            }
            return 0;
        }
        WM_CHAR => return 0,
        WM_GETDLGCODE => return DLGC_WANTALLKEYS as LRESULT,
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let a = app();
            let r = SendMessageW(hwnd, LB_ITEMFROMPOINT, 0, lp);
            if (r >> 16) & 0xFFFF == 0 {
                let idx = (r & 0xFFFF) as usize;
                let x = (lp & 0xFFFF) as i16 as i32;
                let mut rc: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &mut rc);
                if let Some(RowRef::Clip(id)) = a.manager.rows.get(idx).copied() {
                    let dpi = a.manager.dpi;
                    let s = move |v: i32| v * dpi / 96;
                    if x < s(34) {
                        SendMessageW(hwnd, LB_SETCURSEL, idx, 0);
                        toggle_check(a, id);
                        return 0;
                    }
                    if x > rc.right - s(38) {
                        SendMessageW(hwnd, LB_SETCURSEL, idx, 0);
                        a.history.toggle_favorite(id);
                        a.mark_dirty();
                        refresh(a);
                        return 0;
                    }
                }
            }
        }
        WM_ERASEBKGND => {
            let dc = wp as HDC;
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut rc);
            let n = SendMessageW(hwnd, LB_GETCOUNT, 0, 0);
            if n > 0 {
                let mut last: RECT = std::mem::zeroed();
                if SendMessageW(hwnd, LB_GETITEMRECT, (n - 1) as usize, &mut last as *mut RECT as LPARAM) != LB_ERR as isize {
                    rc.top = rc.top.max(last.bottom);
                }
            }
            if rc.bottom > rc.top {
                fill(dc, &rc, BG);
            }
            return 1;
        }
        _ => {}
    }
    let old: WNDPROC = std::mem::transmute(LIST_PROC.load(Ordering::Relaxed));
    CallWindowProcW(old, hwnd, msg, wp, lp)
}

unsafe extern "system" fn search_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_KEYDOWN => {
            let a = app();
            match wp as VIRTUAL_KEY {
                // 검색하고 바로 Enter = 맨 위(고른) 항목 붙여넣기
                VK_RETURN => {
                    if !a.manager.rows.is_empty() {
                        do_paste(a);
                    }
                    return 0;
                }
                VK_DOWN => {
                    SetFocus(a.manager.list);
                    return 0;
                }
                VK_ESCAPE => {
                    if a.manager.query.is_empty() {
                        SetFocus(a.manager.list);
                    } else {
                        SetWindowTextW(hwnd, wide("").as_ptr());
                    }
                    return 0;
                }
                _ => {}
            }
        }
        WM_CHAR if wp == 0x0D || wp == 0x1B => return 0,
        _ => {}
    }
    let old: WNDPROC = std::mem::transmute(SEARCH_PROC.load(Ordering::Relaxed));
    CallWindowProcW(old, hwnd, msg, wp, lp)
}

// ── 글 입력 상자(새 태그 이름) ──────────────────────────────────

static PROMPT_DONE: AtomicBool = AtomicBool::new(false);
static PROMPT_OK: AtomicBool = AtomicBool::new(false);
static PROMPT_EDIT: AtomicIsize = AtomicIsize::new(0);

/// 작은 입력 창을 띄우고 입력한 글을 돌려줍니다(취소하면 None).
fn prompt(owner: HWND, title: &str, label: &str) -> Option<String> {
    unsafe {
        let a = app();
        let dpi = (GetDpiForWindow(owner) as i32).max(96);
        let s = |v: i32| v * dpi / 96;
        let style = WS_POPUP | WS_CAPTION | WS_SYSMENU;
        let mut r = RECT { left: 0, top: 0, right: s(360), bottom: s(130) };
        AdjustWindowRectEx(&mut r, style, 0, WS_EX_DLGMODALFRAME);
        let mut orc: RECT = std::mem::zeroed();
        GetWindowRect(owner, &mut orc);
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let x = orc.left + (orc.right - orc.left - w) / 2;
        let y = orc.top + (orc.bottom - orc.top - h) / 2;
        let cls = wide(PROMPT_CLASS);
        let t = wide(title);
        let hwnd = CreateWindowExW(WS_EX_DLGMODALFRAME, cls.as_ptr(), t.as_ptr(), style, x, y, w, h, owner, null_mut(), a.hinst, null());
        if hwnd.is_null() {
            return None;
        }
        let font = a.manager.font;
        let mk = |class: &str, text: &str, st: u32, x: i32, y: i32, w: i32, h: i32, id: i32| {
            let c = wide(class);
            let t = wide(text);
            let ctl = CreateWindowExW(0, c.as_ptr(), t.as_ptr(), WS_CHILD | WS_VISIBLE | st, x, y, w, h, hwnd, id as isize as HMENU, null_mut(), null());
            SendMessageW(ctl, WM_SETFONT, font as usize, 0);
            ctl
        };
        mk("STATIC", label, 0, s(14), s(12), s(332), s(22), 0);
        let edit = mk("EDIT", "", WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL as u32, s(14), s(38), s(332), s(26), 100);
        mk("BUTTON", "확인", WS_TABSTOP | BS_DEFPUSHBUTTON as u32, s(164), s(84), s(88), s(30), IDOK);
        mk("BUTTON", "취소", WS_TABSTOP | BS_PUSHBUTTON as u32, s(258), s(84), s(88), s(30), IDCANCEL);
        PROMPT_EDIT.store(edit as isize, Ordering::Relaxed);
        PROMPT_DONE.store(false, Ordering::Relaxed);
        PROMPT_OK.store(false, Ordering::Relaxed);
        EnableWindow(owner, 0);
        ShowWindow(hwnd, SW_SHOW);
        SetFocus(edit);
        let mut result = None;
        let mut msg: MSG = std::mem::zeroed();
        while !PROMPT_DONE.load(Ordering::Relaxed) && GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if IsDialogMessageW(hwnd, &msg) != 0 {
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if PROMPT_OK.load(Ordering::Relaxed) {
            let n = GetWindowTextLengthW(edit).max(0) as usize;
            let mut buf = vec![0u16; n + 1];
            GetWindowTextW(edit, buf.as_mut_ptr(), buf.len() as i32);
            result = Some(util::from_wide(&buf));
        }
        EnableWindow(owner, 1);
        DestroyWindow(hwnd);
        SetForegroundWindow(owner);
        if msg.message == WM_QUIT {
            PostQuitMessage(msg.wParam as i32);
        }
        result
    }
}

unsafe extern "system" fn prompt_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            match (wp & 0xFFFF) as i32 {
                IDOK => {
                    PROMPT_OK.store(true, Ordering::Relaxed);
                    PROMPT_DONE.store(true, Ordering::Relaxed);
                }
                IDCANCEL => PROMPT_DONE.store(true, Ordering::Relaxed),
                _ => {}
            }
            0
        }
        WM_CLOSE => {
            PROMPT_DONE.store(true, Ordering::Relaxed);
            0
        }
        WM_CTLCOLORSTATIC => {
            let dc = wp as HDC;
            SetBkColor(dc, GetSysColor(COLOR_WINDOW));
            GetSysColorBrush(COLOR_WINDOW) as LRESULT
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

// ── CI 화면 확인용: 예시 기록을 넣고 매니저 창을 그림 파일로 저장 ─────────────

const TIMER_SHOT: usize = 0x5B01;
const TIMER_SHOT_POPUP: usize = 0x5B02;
const TIMER_SHOT_SETTINGS: usize = 0x5B03;
static SHOT_PATH: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// 환경 변수 CLIPSTASH_MANAGER_SHOT=결과.bmp 이면 예시 기록으로 창을 띄우고 찍은 뒤 끝냅니다.
pub fn screenshot_test(a: &mut App) -> bool {
    let Ok(path) = std::env::var("CLIPSTASH_MANAGER_SHOT") else { return false };
    if let Ok(mut p) = SHOT_PATH.lock() {
        *p = path;
    }
    // 악보처럼 보이는 예시 이미지
    let (w, h) = (388u32, 599u32);
    let mut px = vec![255u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            let staff = (y % 110) > 50 && (y % 110) < 90 && (y % 8) == 0;
            let note = (y % 110) > 55 && (y % 110) < 85 && (x % 47) < 6 && ((y + x) % 9) < 5;
            let words = (y % 110) > 92 && (y % 110) < 104 && (x % 13) < 9 && x > 20 && x < 370;
            if staff || note || words {
                px[i] = 30;
                px[i + 1] = 30;
                px[i + 2] = 30;
            }
        }
    }
    let samples: Vec<(ClipContent, &str)> = vec![
        (ClipContent::text("fn main() {\n    println!(\"안녕\");\n}"), "Code.exe"),
        (ClipContent::text("<div class=\"card\">회의 자료</div>"), "chrome.exe"),
        (ClipContent::text("http://192.168.0.25:26000/"), "Antigravity.exe"),
        (ClipContent::Files { paths: vec!["C:\\Users\\pc\\Downloads\\LinkIPFinder-v9.1-win64.zip".into()] }, "explorer.exe"),
        (ClipContent::Files { paths: vec!["C:\\Users\\pc\\Downloads\\BaseHymnV1.0".into()] }, "explorer.exe"),
        (ClipContent::text("오늘 회의는 3시에 2층 회의실에서 합니다."), "KakaoTalk.exe"),
        (ClipContent::Files { paths: vec!["C:\\Users\\pc\\Downloads\\찬송가.html".into()] }, "RustJump.exe"),
    ];
    for (i, (c, app)) in samples.into_iter().enumerate() {
        let h = format!("sample-{}", i);
        a.add_entry(c, h, Some(app.into()), None);
    }
    if let Some(dib) = bmp::bgra_to_dib24(w, h, &px) {
        if let Some((content, hsh)) = a.store_image(&dib) {
            a.add_entry(content, hsh, Some("SnippingTool.exe".into()), Some(&dib));
        }
    }
    let ids: Vec<u64> = a.history.items.iter().map(|i| i.id).collect();
    if ids.len() >= 4 {
        a.history.toggle_favorite(ids[1]);
        for (id, t) in [(ids[0], "교회"), (ids[2], "서버"), (ids[3], "네트워크"), (ids[2], "업무"), (ids[4], "업무")] {
            a.history.toggle_tag(id, t);
        }
    }
    open(a);
    if let Some(first) = ids.first() {
        a.manager.checks.push(*first);
    }
    unsafe {
        SetWindowPos(a.manager.hwnd, HWND_TOP, 20, 20, a.manager.s(1140), a.manager.s(760), 0);
        InvalidateRect(a.manager.hwnd, null(), 1);
        SetTimer(a.manager.hwnd, TIMER_SHOT, 2000, None);
    }
    true
}

/// 화면 점검 중 확인한 것을 CLIPSTASH_CHECK_LOG 파일에 한 줄씩 남깁니다(CI 가 "실패" 를 찾음).
fn log_check(name: &str, ok: bool) {
    use std::io::Write;
    let Ok(path) = std::env::var("CLIPSTASH_CHECK_LOG") else { return };
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{}: {}", name, if ok { "OK" } else { "실패" });
    }
}

unsafe fn take_shot(hwnd: HWND, path: &str) {
    let mut wr: RECT = std::mem::zeroed();
    GetWindowRect(hwnd, &mut wr);
    let (w, h) = (wr.right - wr.left, wr.bottom - wr.top);
    let screen = GetDC(null_mut());
    let mem = CreateCompatibleDC(screen);
    let bmp_h = CreateCompatibleBitmap(screen, w, h);
    let old = SelectObject(mem, bmp_h as HGDIOBJ);
    // 화면보다 커도 창 전체를 그려 받기(PW_RENDERFULLCONTENT)
    windows_sys::Win32::Storage::Xps::PrintWindow(hwnd, mem, 2);
    SelectObject(mem, old);
    let mut bi: BITMAPINFO = std::mem::zeroed();
    bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bi.bmiHeader.biWidth = w;
    bi.bmiHeader.biHeight = -h;
    bi.bmiHeader.biPlanes = 1;
    bi.bmiHeader.biBitCount = 32;
    let mut px = vec![0u8; (w * h * 4) as usize];
    GetDIBits(mem, bmp_h, 0, h as u32, px.as_mut_ptr() as *mut _, &mut bi, DIB_RGB_COLORS);
    DeleteObject(bmp_h as HGDIOBJ);
    DeleteDC(mem);
    ReleaseDC(null_mut(), screen);
    if let Some(file) = bmp::bgra_to_dib24(w as u32, h as u32, &px).and_then(|d| bmp::dib_to_bmp(&d)) {
        let _ = std::fs::write(path, file);
    }
}
