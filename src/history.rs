//! 클립보드 기록 목록. 최신 항목이 맨 앞(인덱스 0)에 옵니다.

use crate::search::Query;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ClipContent {
    /// 일반 텍스트. `html` 은 서식 있는 붙여넣기를 위해 함께 저장되는 원본(있으면).
    Text {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        html: Option<String>,
    },
    /// 이미지. 데이터 폴더의 `images/` 아래에 BMP 파일로 저장됩니다.
    Image { file: String, width: u32, height: u32 },
    /// 탐색기에서 복사한 파일/폴더 목록.
    Files { paths: Vec<String> },
}

impl ClipContent {
    pub fn text(s: impl Into<String>) -> Self {
        ClipContent::Text { text: s.into(), html: None }
    }

    pub fn kind_name(&self) -> &'static str {
        match self {
            ClipContent::Text { .. } => "text",
            ClipContent::Image { .. } => "image",
            ClipContent::Files { .. } => "files",
        }
    }

    /// 텍스트로 붙여넣을 때 쓰는 문자열(파일은 경로 목록).
    pub fn as_plain_text(&self) -> Option<String> {
        match self {
            ClipContent::Text { text, .. } => Some(text.clone()),
            ClipContent::Files { paths } => Some(paths.join("\r\n")),
            ClipContent::Image { .. } => None,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ClipItem {
    pub id: u64,
    pub content: ClipContent,
    pub hash: String,
    /// 처음 복사한 시각(UNIX 초)
    pub created: i64,
    /// 마지막으로 복사/붙여넣기한 시각(UNIX 초)
    pub last_used: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_app: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub use_count: u32,
    /// 즐겨찾기(별표)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub favorite: bool,
    /// 사용자가 붙인 태그
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

/// 차례로 붙여넣을 한 조각
#[derive(Clone, Debug, PartialEq)]
pub enum PasteSegment {
    Text(String),
    Image(u64),
}

/// 매니저 창 왼쪽의 종류 분류. 한 항목은 정확히 하나의 종류에 들어갑니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Category {
    Image,
    Text,
    Files,
    Link,
    Html,
    Code,
}

impl Category {
    pub const ALL: [Category; 6] = [Category::Image, Category::Text, Category::Files, Category::Link, Category::Html, Category::Code];

    pub fn label(self) -> &'static str {
        match self {
            Category::Image => "이미지",
            Category::Text => "텍스트",
            Category::Files => "파일/폴더",
            Category::Link => "링크(URL)",
            Category::Html => "HTML",
            Category::Code => "코드",
        }
    }
}

/// 한 줄짜리 URL 인지
pub fn is_link(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() || t.contains(char::is_whitespace) {
        return false;
    }
    let l = t.to_ascii_lowercase();
    l.starts_with("http://") || l.starts_with("https://") || l.starts_with("ftp://") || l.starts_with("www.")
}

/// 프로그램 코드처럼 보이는지(대략적인 판단)
pub fn looks_like_code(text: &str) -> bool {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    if lines.is_empty() {
        return false;
    }
    const KEYWORDS: [&str; 22] = [
        "fn ", "let ", "const ", "function ", "def ", "class ", "import ", "#include", "public ", "private ", "return ",
        "var ", "if (", "for (", "while (", "=> ", "println!", "console.log", "SELECT ", "#!/", "using ", "package ",
    ];
    let mut score = 0;
    for l in &lines {
        let t = l.trim();
        if t.ends_with(';') || t.ends_with('{') || t == "}" || t.ends_with("):") || t.starts_with("//") {
            score += 2;
        }
        if KEYWORDS.iter().any(|k| t.starts_with(k) || t.contains(&format!(" {}", k))) {
            score += 2;
        }
        if l.starts_with("    ") || l.starts_with('\t') {
            score += 1;
        }
    }
    score >= 3 && score * 2 >= lines.len() * 2
}

fn looks_like_html(text: &str) -> bool {
    let t = text.trim_start().to_ascii_lowercase();
    t.starts_with("<!doctype html") || t.starts_with("<html") || (t.starts_with('<') && t.contains("</") && t.trim_end().ends_with('>'))
}

impl ClipItem {
    /// 사용자가 따로 챙겨 둔 항목(고정·즐겨찾기·태그): 개수 제한이나 "모두 지우기"로 지우지 않습니다.
    pub fn is_kept(&self) -> bool {
        self.pinned || self.favorite || !self.tags.is_empty()
    }

    pub fn category(&self) -> Category {
        match &self.content {
            ClipContent::Image { .. } => Category::Image,
            ClipContent::Files { .. } => Category::Files,
            ClipContent::Text { text, .. } if is_link(text) => Category::Link,
            ClipContent::Text { text, .. } if looks_like_html(text) => Category::Html,
            ClipContent::Text { text, .. } if looks_like_code(text) => Category::Code,
            ClipContent::Text { .. } => Category::Text,
        }
    }

    /// 목록에 보여줄 한 줄 미리보기.
    pub fn preview(&self, max_chars: usize) -> String {
        match &self.content {
            ClipContent::Text { text, .. } => one_line(text, max_chars),
            ClipContent::Image { width, height, .. } => format!("이미지 {}×{}", width, height),
            ClipContent::Files { paths } => {
                let names: Vec<&str> = paths.iter().map(|p| file_name(p)).collect();
                let label = if paths.len() == 1 {
                    "[파일]".to_string()
                } else {
                    format!("[파일 {}개]", paths.len())
                };
                one_line(&format!("{} {}", label, names.join(", ")), max_chars)
            }
        }
    }

    /// 검색 대상 문자열.
    pub fn search_text(&self) -> String {
        let mut s = match &self.content {
            ClipContent::Text { text, .. } => text.clone(),
            ClipContent::Image { width, height, .. } => format!("이미지 image {}x{}", width, height),
            ClipContent::Files { paths } => format!("파일 files {}", paths.join(" ")),
        };
        if let Some(app) = &self.source_app {
            s.push(' ');
            s.push_str(app);
        }
        for t in &self.tags {
            s.push(' ');
            s.push_str(t);
        }
        s
    }
}

fn file_name(path: &str) -> &str {
    path.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next().unwrap_or(path)
}

/// 줄바꿈/탭을 기호로 바꾸고 앞뒤 공백을 정리해 한 줄로 만듭니다.
pub fn one_line(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut count = 0;
    let mut last_space = false;
    for c in text.trim().chars() {
        let mapped = match c {
            '\r' => continue,
            '\n' => '↵',
            '\t' => ' ',
            c if c.is_control() => continue,
            c => c,
        };
        if mapped == ' ' {
            if last_space {
                continue;
            }
            last_space = true;
        } else {
            last_space = false;
        }
        if count >= max_chars {
            out.push('…');
            return out;
        }
        out.push(mapped);
        count += 1;
    }
    out
}

/// 1970-01-01 부터의 날 수 → (년, 월, 일)
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// (년, 월, 일) → 1970-01-01 부터의 날 수
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// "2026-11-27 (금) 20:54:12" (offset_secs = 현지 시간 - UTC)
pub fn format_datetime(ts: i64, offset_secs: i64) -> String {
    let t = ts + offset_secs;
    let days = t.div_euclid(86_400);
    let secs = t.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    const WD: [&str; 7] = ["목", "금", "토", "일", "월", "화", "수"]; // 1970-01-01 은 목요일
    let wd = WD[days.rem_euclid(7) as usize];
    format!("{}-{:02}-{:02} ({}) {:02}:{:02}:{:02}", y, m, d, wd, secs / 3600, secs % 3600 / 60, secs % 60)
}

/// "방금", "5분 전" 같은 상대 시간.
pub fn relative_time(now: i64, then: i64) -> String {
    let d = (now - then).max(0);
    match d {
        0..=59 => "방금".into(),
        60..=3599 => format!("{}분 전", d / 60),
        3600..=86399 => format!("{}시간 전", d / 3600),
        86400..=2_591_999 => format!("{}일 전", d / 86400),
        2_592_000..=31_535_999 => format!("{}개월 전", d / 2_592_000),
        _ => format!("{}년 전", d / 31_536_000),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    All,
    Pinned,
}

#[derive(Serialize, Deserialize, Default, Debug, Clone)]
pub struct History {
    pub items: Vec<ClipItem>,
    #[serde(default)]
    pub next_id: u64,
    /// 지운 항목의 해시(동기화 폴더의 다른 PC 기록이 다시 살려내지 않도록)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tombstones: Vec<String>,
    /// 지운 시각(해시 → UNIX 초). 지운 뒤에 다시 복사한 항목을 다른 PC 의 지움 표시가 또 지우지 않도록.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub deleted_at: BTreeMap<String, i64>,
}

/// 지운 항목 표시를 최대 몇 개까지 기억할지
pub const MAX_TOMBSTONES: usize = 5000;

#[derive(Debug, Default)]
pub struct MergeOutcome {
    /// 새로 들어와서 남은 항목 수(너무 오래되어 바로 밀려난 것은 빼고)
    pub added: usize,
    /// 다른 곳에서 지워져서 여기서도 지운 항목 + 개수 제한으로 밀려난 항목(이미지 파일 정리용)
    pub removed: Vec<ClipItem>,
    /// 기록이 실제로 달라졌는지(PC 끼리 쓸데없이 주고받지 않도록)
    pub changed: bool,
}

#[derive(Debug, Default)]
pub struct AddOutcome {
    pub id: u64,
    /// 이미 있던 항목을 맨 위로 올렸으면 true
    pub was_duplicate: bool,
    /// 개수 제한 때문에 밀려난 항목(이미지 파일 정리에 사용)
    pub evicted: Vec<ClipItem>,
}

impl History {
    pub fn new() -> Self {
        Self::default()
    }

    fn alloc_id(&mut self) -> u64 {
        // 저장 파일이 손상되어 next_id 가 작아도 겹치지 않도록 보정
        let max = self.items.iter().map(|i| i.id).max().unwrap_or(0);
        self.next_id = self.next_id.max(max) + 1;
        self.next_id
    }

    /// 새 항목 추가. 같은 내용이 이미 있으면 새로 만들지 않고 맨 위로 올립니다.
    pub fn add(
        &mut self,
        content: ClipContent,
        hash: String,
        source_app: Option<String>,
        now: i64,
        max_items: usize,
    ) -> AddOutcome {
        // 지웠던 내용을 다시 복사했으면 "지움" 표시를 없앱니다.
        self.clear_tombstone(&hash);
        if let Some(pos) = self.items.iter().position(|i| i.hash == hash) {
            let mut item = self.items.remove(pos);
            item.last_used = now;
            if source_app.is_some() {
                item.source_app = source_app;
            }
            // HTML 서식이 새로 생겼다면 갱신
            if let (ClipContent::Text { html: old, .. }, ClipContent::Text { html: new, .. }) =
                (&mut item.content, &content)
            {
                if new.is_some() {
                    *old = new.clone();
                }
            }
            let id = item.id;
            self.items.insert(0, item);
            return AddOutcome { id, was_duplicate: true, evicted: self.trim(max_items) };
        }
        let id = self.alloc_id();
        self.items.insert(
            0,
            ClipItem {
                id,
                content,
                hash,
                created: now,
                last_used: now,
                source_app,
                pinned: false,
                use_count: 0,
                favorite: false,
                tags: Vec::new(),
            },
        );
        AddOutcome { id, was_duplicate: false, evicted: self.trim(max_items) }
    }

    /// 따로 챙겨 두지 않은(`is_kept`) 항목이 `max_items` 개를 넘으면 오래된 것부터 지웁니다.
    pub fn trim(&mut self, max_items: usize) -> Vec<ClipItem> {
        let mut unpinned_seen = 0;
        let mut evicted = Vec::new();
        let mut kept = Vec::with_capacity(self.items.len());
        for item in self.items.drain(..) {
            if item.is_kept() {
                kept.push(item);
            } else if unpinned_seen < max_items {
                unpinned_seen += 1;
                kept.push(item);
            } else {
                evicted.push(item);
            }
        }
        self.items = kept;
        evicted
    }

    pub fn get(&self, id: u64) -> Option<&ClipItem> {
        self.items.iter().find(|i| i.id == id)
    }

    pub fn remove(&mut self, id: u64, now: i64) -> Option<ClipItem> {
        let pos = self.items.iter().position(|i| i.id == id)?;
        let item = self.items.remove(pos);
        self.add_tombstone(&item.hash, Some(now));
        Some(item)
    }

    /// 여러 항목을 한 번에 지웁니다. 되돌릴 수 있도록 원래 자리와 함께 돌려줍니다(자리 순).
    pub fn remove_many(&mut self, ids: &[u64], now: i64) -> Vec<(usize, ClipItem)> {
        let ids: std::collections::HashSet<u64> = ids.iter().copied().collect();
        let mut gone = Vec::new();
        let mut kept = Vec::with_capacity(self.items.len());
        for (pos, item) in self.items.drain(..).enumerate() {
            if ids.contains(&item.id) {
                gone.push((pos, item));
            } else {
                kept.push(item);
            }
        }
        self.items = kept;
        for (_, g) in &gone {
            self.add_tombstone(&g.hash, Some(now));
        }
        gone
    }

    /// `remove_many` 로 지운 항목을 제자리에 되돌립니다. 되돌린 개수를 돌려줍니다.
    /// 그사이 같은 내용을 다시 복사했으면 건너뜁니다. `touch` 를 주면 마지막 사용 시각을 바꿉니다
    /// (이미 지움 표시를 받은 다른 PC 에서도 되살아나도록).
    pub fn restore(&mut self, gone: Vec<(usize, ClipItem)>, touch: Option<i64>) -> usize {
        let mut n = 0;
        for (pos, mut item) in gone {
            self.clear_tombstone(&item.hash);
            if self.items.iter().any(|i| i.hash == item.hash) {
                continue;
            }
            if let Some(t) = touch {
                item.last_used = t;
            }
            let pos = pos.min(self.items.len());
            self.items.insert(pos, item);
            n += 1;
        }
        n
    }

    fn clear_tombstone(&mut self, hash: &str) {
        self.tombstones.retain(|t| t != hash);
        self.deleted_at.remove(hash);
    }

    fn add_tombstone(&mut self, hash: &str, at: Option<i64>) {
        if let Some(at) = at {
            let e = self.deleted_at.entry(hash.to_string()).or_insert(at);
            *e = (*e).max(at);
        }
        if !self.tombstones.iter().any(|t| t == hash) {
            self.tombstones.push(hash.to_string());
            if self.tombstones.len() > MAX_TOMBSTONES {
                let extra = self.tombstones.len() - MAX_TOMBSTONES;
                for old in self.tombstones.drain(..extra) {
                    self.deleted_at.remove(&old);
                }
            }
        }
    }

    /// 다른 PC(동기화 폴더)나 백업 파일의 기록을 합칩니다.
    /// 같은 내용(해시)은 한 번만 두고, `respect_tombstones` 이면 지운 항목은 다시 살리지 않으며
    /// 상대가 지운 항목은 여기서도 지웁니다. 새 항목은 마지막 사용 시각에 맞는 자리에 들어갑니다.
    pub fn merge(
        &mut self,
        items: &[ClipItem],
        tombstones: &[String],
        deleted_at: &BTreeMap<String, i64>,
        respect_tombstones: bool,
        max_items: usize,
    ) -> MergeOutcome {
        let mut out = MergeOutcome::default();
        if respect_tombstones {
            for t in tombstones {
                let at = deleted_at.get(t).copied();
                if let Some(pos) = self.items.iter().position(|i| &i.hash == t) {
                    if at.is_some_and(|at| self.items[pos].last_used > at) {
                        continue; // 지운 뒤에 여기서 다시 복사한 것
                    }
                    out.removed.push(self.items.remove(pos));
                }
                self.add_tombstone(t, at);
            }
        }
        let mut new_ids = Vec::new();
        for it in items {
            if self.items.iter().any(|i| i.hash == it.hash) {
                continue;
            }
            if respect_tombstones {
                if self.tombstones.contains(&it.hash) {
                    if !self.deleted_at.get(&it.hash).is_some_and(|at| it.last_used > *at) {
                        continue;
                    }
                    self.clear_tombstone(&it.hash); // 지운 뒤에 저쪽에서 다시 복사한 것
                }
            } else {
                self.clear_tombstone(&it.hash);
            }
            let mut item = it.clone();
            item.id = self.alloc_id();
            new_ids.push(item.id);
            let pos = self.items.iter().position(|i| i.last_used < item.last_used).unwrap_or(self.items.len());
            self.items.insert(pos, item);
        }
        let removed_before = out.removed.len();
        out.removed.extend(self.trim(max_items));
        out.added = new_ids.iter().filter(|id| self.get(**id).is_some()).count();
        out.changed = out.added > 0
            || removed_before > 0
            || out.removed[removed_before..].iter().any(|r| !new_ids.contains(&r.id));
        out
    }

    pub fn toggle_favorite(&mut self, id: u64) -> Option<bool> {
        let item = self.items.iter_mut().find(|i| i.id == id)?;
        item.favorite = !item.favorite;
        Some(item.favorite)
    }

    /// 태그를 붙이거나(없으면) 떼거나(있으면). 붙였으면 true.
    pub fn toggle_tag(&mut self, id: u64, tag: &str) -> Option<bool> {
        let tag = tag.trim();
        if tag.is_empty() {
            return None;
        }
        let item = self.items.iter_mut().find(|i| i.id == id)?;
        if let Some(pos) = item.tags.iter().position(|t| t == tag) {
            item.tags.remove(pos);
            Some(false)
        } else {
            item.tags.push(tag.to_string());
            Some(true)
        }
    }

    /// 쓰이고 있는 태그와 개수(이름 순)
    pub fn tag_counts(&self) -> Vec<(String, usize)> {
        let mut m: std::collections::BTreeMap<&str, usize> = Default::default();
        for i in &self.items {
            for t in &i.tags {
                *m.entry(t.as_str()).or_default() += 1;
            }
        }
        m.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
    }

    pub fn toggle_pin(&mut self, id: u64) -> Option<bool> {
        let item = self.items.iter_mut().find(|i| i.id == id)?;
        item.pinned = !item.pinned;
        Some(item.pinned)
    }

    /// 붙여넣기에 사용됨을 기록하고, 원하면 맨 위로 올립니다.
    pub fn mark_used(&mut self, id: u64, now: i64, move_to_top: bool) {
        if let Some(pos) = self.items.iter().position(|i| i.id == id) {
            let item = &mut self.items[pos];
            item.last_used = now;
            item.use_count = item.use_count.saturating_add(1);
            if move_to_top && pos != 0 {
                let item = self.items.remove(pos);
                self.items.insert(0, item);
            }
        }
    }

    /// 챙겨 둔 항목(고정·즐겨찾기·태그)만 남기고 모두 지웁니다.
    pub fn clear_unpinned(&mut self, now: i64) -> Vec<(usize, ClipItem)> {
        let ids: Vec<u64> = self.items.iter().filter(|i| !i.is_kept()).map(|i| i.id).collect();
        self.remove_many(&ids, now)
    }

    /// 여러 항목의 텍스트를 **고른(체크한) 순서대로** 이어 붙입니다. 이미지와 없는 항목은 건너뜁니다.
    /// 이미지는 건너뛰고, 파일은 경로로 넣습니다. 붙일 것이 없으면 None.
    /// 여러 항목을 체크한 순서대로 붙여넣을 조각으로 나눕니다.
    /// 이어진 글(텍스트·파일 경로)은 구분 글자로 합치고, 이미지는 한 장씩 따로 둡니다.
    /// 이미지 사이(또는 앞뒤)의 구분 글자도 글 조각으로 넣습니다.
    pub fn paste_segments(&self, ids: &[u64], separator: &str) -> Vec<PasteSegment> {
        let mut out: Vec<PasteSegment> = Vec::new();
        for (n, id) in ids.iter().enumerate() {
            let Some(item) = self.get(*id) else { continue };
            let first = n == 0 || out.is_empty();
            match item.content.as_plain_text() {
                Some(t) => match out.last_mut() {
                    Some(PasteSegment::Text(prev)) => {
                        prev.push_str(separator);
                        prev.push_str(&t);
                    }
                    _ => {
                        let mut s = String::new();
                        if !first {
                            s.push_str(separator);
                        }
                        s.push_str(&t);
                        out.push(PasteSegment::Text(s));
                    }
                },
                None => {
                    if !first && !separator.is_empty() {
                        match out.last_mut() {
                            Some(PasteSegment::Text(prev)) => prev.push_str(separator),
                            _ => out.push(PasteSegment::Text(separator.to_string())),
                        }
                    }
                    out.push(PasteSegment::Image(*id));
                }
            }
        }
        out
    }

    pub fn merge_text(&self, ids: &[u64], separator: &str) -> Option<String> {
        let parts: Vec<String> = ids
            .iter()
            .filter_map(|id| self.get(*id))
            .filter_map(|i| i.content.as_plain_text())
            .collect();
        (!parts.is_empty()).then(|| parts.join(separator))
    }

    pub fn filter(&self, query: &str, view: View) -> Vec<&ClipItem> {
        let q = Query::new(query);
        self.items
            .iter()
            .filter(|i| view == View::All || i.pinned)
            .filter(|i| q.is_empty() || q.matches(&i.search_text()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add_text(h: &mut History, s: &str, now: i64, max: usize) -> AddOutcome {
        h.add(ClipContent::text(s), crate::hash::content_hash("text", s.as_bytes()), None, now, max)
    }

    #[test]
    fn newest_first_and_dedup() {
        let mut h = History::new();
        add_text(&mut h, "a", 1, 10);
        add_text(&mut h, "b", 2, 10);
        let out = add_text(&mut h, "a", 3, 10);
        assert!(out.was_duplicate);
        assert_eq!(h.items.len(), 2);
        assert_eq!(h.items[0].content, ClipContent::text("a"));
        assert_eq!(h.items[0].created, 1);
        assert_eq!(h.items[0].last_used, 3);
    }

    #[test]
    fn trim_keeps_pinned() {
        let mut h = History::new();
        let first = add_text(&mut h, "keep me", 0, 3).id;
        h.toggle_pin(first);
        for i in 0..5 {
            add_text(&mut h, &format!("x{}", i), i, 3);
        }
        assert_eq!(h.items.len(), 4);
        assert!(h.get(first).is_some());
        let evicted = add_text(&mut h, "y", 10, 3).evicted;
        assert_eq!(evicted.len(), 1);
        assert_eq!(evicted[0].content, ClipContent::text("x2"));
    }

    #[test]
    fn favorites_and_tags_survive_trim_and_clear() {
        let mut h = History::new();
        let fav = add_text(&mut h, "fav", 0, 2).id;
        h.toggle_favorite(fav);
        let tag = add_text(&mut h, "tag", 0, 2).id;
        h.toggle_tag(tag, "업무");
        for i in 0..5 {
            add_text(&mut h, &format!("x{}", i), i, 2);
        }
        assert_eq!(h.items.len(), 4);
        h.clear_unpinned(9);
        assert_eq!(h.items.len(), 2);
        assert!(h.get(fav).is_some() && h.get(tag).is_some());
    }

    #[test]
    fn recopied_item_beats_older_deletion_from_other_pc() {
        // A 에서 지움 → B 도 지움 → A 에서 다시 복사 → B 의 지움 표시가 A 의 새 항목을 지우면 안 됨
        let (mut a, mut b) = (History::new(), History::new());
        let id = add_text(&mut a, "s", 1, 10).id;
        b.merge(&a.items, &[], &a.deleted_at, true, 10);
        a.remove(id, 5);
        b.merge(&a.items, &a.tombstones, &a.deleted_at, true, 10);
        assert!(b.items.is_empty());
        add_text(&mut a, "s", 8, 10);
        a.merge(&b.items, &b.tombstones, &b.deleted_at, true, 10);
        assert_eq!(a.items.len(), 1);
        b.merge(&a.items, &a.tombstones, &a.deleted_at, true, 10);
        assert_eq!(b.items.len(), 1);
        // 그 뒤에 다시 지우면 지워짐
        let id = b.items[0].id;
        b.remove(id, 9);
        a.merge(&b.items, &b.tombstones, &b.deleted_at, true, 10);
        assert!(a.items.is_empty());
    }

    #[test]
    fn delete_can_be_undone_in_place() {
        let mut h = History::new();
        let ids: Vec<u64> = ["a", "b", "c", "d", "e"].iter().map(|s| add_text(&mut h, s, 1, 10).id).collect();
        let before = h.items.clone();
        let gone = h.remove_many(&[ids[0], ids[2], ids[3]], 5);
        assert_eq!((gone.len(), h.items.len(), h.tombstones.len()), (3, 2, 3));
        assert_eq!(h.restore(gone, None), 3);
        assert_eq!(h.items, before);
        assert!(h.tombstones.is_empty() && h.deleted_at.is_empty());
        // 지운 뒤 다시 복사했으면 겹치지 않음
        let gone = h.remove_many(&[ids[1]], 6);
        add_text(&mut h, "b", 7, 10);
        assert_eq!(h.restore(gone, None), 0);
        assert_eq!(h.items.len(), 5);
    }

    #[test]
    fn ids_are_unique_even_if_next_id_is_stale() {
        let mut h = History::new();
        add_text(&mut h, "a", 0, 10);
        add_text(&mut h, "b", 0, 10);
        h.next_id = 0;
        let id = add_text(&mut h, "c", 0, 10).id;
        assert_eq!(id, 3);
    }

    #[test]
    fn mark_used_moves_to_top() {
        let mut h = History::new();
        let a = add_text(&mut h, "a", 0, 10).id;
        add_text(&mut h, "b", 0, 10);
        h.mark_used(a, 5, true);
        assert_eq!(h.items[0].id, a);
        assert_eq!(h.items[0].use_count, 1);
    }

    #[test]
    fn filter_by_view_and_query() {
        let mut h = History::new();
        let a = add_text(&mut h, "회의록 정리", 0, 10).id;
        add_text(&mut h, "hello", 0, 10);
        h.toggle_pin(a);
        assert_eq!(h.filter("", View::Pinned).len(), 1);
        assert_eq!(h.filter("ㅎㅇ", View::All).len(), 1);
        assert_eq!(h.filter("HEL", View::All).len(), 1);
        assert_eq!(h.filter("zzz", View::All).len(), 0);
    }

    #[test]
    fn clear_unpinned() {
        let mut h = History::new();
        let a = add_text(&mut h, "a", 0, 10).id;
        add_text(&mut h, "b", 0, 10);
        h.toggle_pin(a);
        let gone = h.clear_unpinned(100);
        assert_eq!(gone.len(), 1);
        assert_eq!(h.items.len(), 1);
    }

    #[test]
    fn merge_in_checked_order() {
        let mut h = History::new();
        let a = add_text(&mut h, "첫째", 0, 10).id;
        let b = add_text(&mut h, "둘째", 1, 10).id;
        let img = h
            .add(ClipContent::Image { file: "x.bmp".into(), width: 1, height: 1 }, "img".into(), None, 2, 10)
            .id;
        let c = add_text(&mut h, "셋째", 3, 10).id;
        // 체크한 순서대로, 이미지는 건너뜀
        assert_eq!(h.merge_text(&[c, a, img, b], "\n").as_deref(), Some("셋째\n첫째\n둘째"));
        assert_eq!(h.merge_text(&[a, c], ", ").as_deref(), Some("첫째, 셋째"));
        assert_eq!(h.merge_text(&[img], "\n"), None);
        assert_eq!(h.merge_text(&[], "\n"), None);
    }

    #[test]
    fn merge_respects_tombstones_and_order() {
        let mut a = History::new();
        add_text(&mut a, "old", 10, 100);
        add_text(&mut a, "new", 30, 100);
        let gone = add_text(&mut a, "deleted here", 20, 100).id;
        a.remove(gone, 100);

        let mut b = History::new();
        add_text(&mut b, "deleted here", 20, 100);
        add_text(&mut b, "middle", 20, 100);
        add_text(&mut b, "new", 40, 100);
        let b_old = a.items.iter().find(|i| i.content == ClipContent::text("old")).unwrap().hash.clone();

        let out = a.merge(&b.items, &[b_old], &Default::default(), true, 100);
        assert_eq!(out.added, 1, "only 'middle' is new");
        assert_eq!(out.removed.len(), 1, "'old' was deleted on the other PC");
        let texts: Vec<String> = a.items.iter().map(|i| i.content.as_plain_text().unwrap()).collect();
        assert_eq!(texts, ["new", "middle"]);
        let ids: Vec<u64> = a.items.iter().map(|i| i.id).collect();
        assert_ne!(ids[0], ids[1]);

        assert!(out.changed);
        // 다시 합쳐도 달라지는 것이 없음
        assert!(!a.merge(&b.items, &[], &Default::default(), true, 100).changed);
        // 개수 제한 때문에 바로 밀려나는 오래된 항목만 있으면 "바뀌지 않음"
        let mut c = History::new();
        add_text(&mut c, "ancient", 1, 100);
        assert!(!a.merge(&c.items, &[], &Default::default(), true, 2).changed);
        // 백업에서 가져오기는 지운 항목도 되살립니다.
        let out = a.merge(&b.items, &[], &Default::default(), false, 100);
        assert_eq!(out.added, 1);
        assert!(!a.tombstones.iter().any(|t| *t == crate::hash::content_hash("text", b"deleted here")));
    }

    #[test]
    fn relative_times() {
        assert_eq!(relative_time(100, 90), "방금");
        assert_eq!(relative_time(1000, 0), "16분 전");
        assert_eq!(relative_time(7200, 0), "2시간 전");
        assert_eq!(relative_time(86400 * 3, 0), "3일 전");
        assert_eq!(relative_time(0, 100), "방금");
    }

    #[test]
    fn previews() {
        assert_eq!(one_line("  a\r\n\tb   c ", 100), "a↵ b c");
        assert_eq!(one_line("abcdef", 3), "abc…");
        let item = ClipItem {
            id: 1,
            content: ClipContent::Files {
                paths: vec!["C:\\a\\x.txt".into(), "C:\\b\\folder\\".into()],
            },
            hash: String::new(),
            created: 0,
            last_used: 0,
            source_app: None,
            pinned: false,
            use_count: 0,
            favorite: false,
            tags: Vec::new(),
        };
        assert_eq!(item.preview(100), "[파일 2개] x.txt, folder");
    }

    #[test]
    fn categories() {
        let mut h = History::new();
        let t = |h: &mut History, s: &str| add_text(h, s, 0, 100).id;
        let link = t(&mut h, "https://example.com/a?b=1");
        let text = t(&mut h, "안녕하세요 반갑습니다");
        let code = t(&mut h, "fn main() {\n    println!(\"hi\");\n}");
        let html = t(&mut h, "<div class=\"a\">hi</div>");
        let cat = |id| h.get(id).unwrap().category();
        assert_eq!(cat(link), Category::Link);
        assert_eq!(cat(text), Category::Text);
        assert_eq!(cat(code), Category::Code);
        assert_eq!(cat(html), Category::Html);
        assert!(!is_link("see https://x.com"));
        assert!(!looks_like_code("오늘 회의는 3시입니다.\n장소: 2층"));
    }

    #[test]
    fn favorites_and_tags() {
        let mut h = History::new();
        let a = add_text(&mut h, "a", 0, 100).id;
        assert_eq!(h.toggle_favorite(a), Some(true));
        assert_eq!(h.toggle_tag(a, " 업무 "), Some(true));
        assert_eq!(h.toggle_tag(a, "서버"), Some(true));
        assert_eq!(h.tag_counts(), vec![("서버".to_string(), 1), ("업무".to_string(), 1)]);
        assert_eq!(h.toggle_tag(a, "업무"), Some(false));
        assert!(h.get(a).unwrap().search_text().contains("서버"));
        // 저장 형식: 기본값이면 쓰지 않음, 예전 파일도 읽힘
        let json = serde_json::to_string(h.get(a).unwrap()).unwrap();
        assert!(json.contains("\"favorite\":true") && json.contains("서버"));
        let old: ClipItem = serde_json::from_str(r#"{"id":1,"content":{"kind":"text","text":"x"},"hash":"","created":0,"last_used":0}"#).unwrap();
        assert!(!old.favorite && old.tags.is_empty());
    }

    #[test]
    fn datetime() {
        assert_eq!(format_datetime(0, 0), "1970-01-01 (목) 00:00:00");
        // 2026-11-27 11:54:12 UTC = 20:54:12 KST
        let ts = days_from_civil(2026, 11, 27) * 86_400 + 11 * 3600 + 54 * 60 + 12;
        assert_eq!(format_datetime(ts, 9 * 3600), "2026-11-27 (금) 20:54:12");
        assert_eq!(civil_from_days(days_from_civil(2024, 2, 29)), (2024, 2, 29));
    }

    #[test]
    fn paste_segments_with_images() {
        let mut h = History::new();
        let a = add_text(&mut h, "가", 0, 100).id;
        let img = |h: &mut History, n: u8| h.add(ClipContent::Image { file: format!("{}.bmp", n), width: 1, height: 1 }, format!("i{}", n), None, 1, 100).id;
        let i1 = img(&mut h, 1);
        let i2 = img(&mut h, 2);
        let b = add_text(&mut h, "나", 2, 100).id;
        let c = add_text(&mut h, "다", 3, 100).id;
        use PasteSegment::*;
        assert_eq!(h.paste_segments(&[i1, i2], "\n"), vec![Image(i1), Text("\n".into()), Image(i2)]);
        assert_eq!(
            h.paste_segments(&[a, i1, b, c, i2], "\n"),
            vec![Text("가\n".into()), Image(i1), Text("\n나\n다\n".into()), Image(i2)]
        );
        assert_eq!(h.paste_segments(&[i1, i2], ""), vec![Image(i1), Image(i2)]);
        assert_eq!(h.paste_segments(&[a, b], ", "), vec![Text("가, 나".into())]);
    }
}
