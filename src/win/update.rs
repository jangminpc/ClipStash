//! 자동 업데이트(Windows 쪽): GitHub 릴리스 확인 → 새 exe 받기 → 바꿔 끼우고 다시 시작.
//!
//! 순서
//! 1. 시작 10초 뒤(그 뒤 하루 한 번) 백그라운드에서 최신 릴리스를 확인합니다.
//! 2. 새 버전이면 exe 옆에 `clipstash.exe.new` 로 받아 둡니다(크기와 MZ 머리 확인).
//! 3. "지금 다시 시작할까요?" → 예: 바로 바꿔 끼우고 다시 실행.
//!    아니요: 다음에 실행할 때 저절로 바꿔 끼웁니다.
//!
//! 실행 중인 exe 파일은 지울 수는 없지만 이름은 바꿀 수 있습니다.
//! 그래서 지금 exe 를 `.old` 로 옮기고 새 파일을 원래 이름으로 옮긴 뒤 새로 실행합니다.

use std::path::{Path, PathBuf};

use clipstash::update::{self as up, Release};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::{net, util, worker, App};

pub const TIMER_UPDATE: usize = 3;
/// 시작하고 이만큼 지나서 첫 확인(시작을 느리게 하지 않도록)
pub const FIRST_DELAY_MS: u32 = 10_000;
/// 그 뒤로는 1시간마다 "하루가 지났는지"만 봅니다.
pub const TICK_MS: u32 = 60 * 60 * 1000;

pub enum Outcome {
    UpToDate,
    /// 새 버전을 받아 두었음
    Ready(Release),
}

fn exe_path() -> Option<PathBuf> {
    std::env::current_exe().ok()
}

fn with_suffix(p: &Path, suffix: &str) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

fn pending_paths(exe: &Path) -> (PathBuf, PathBuf) {
    (with_suffix(exe, ".new"), with_suffix(exe, ".new.version"))
}

fn last_check_file(data_dir: &Path) -> PathBuf {
    data_dir.join("update-checked")
}

/// 최신 릴리스를 확인하고, 새 버전이면 exe 옆에 받아 둡니다. (작업 스레드에서 실행)
pub fn check_and_download() -> Result<Outcome, String> {
    let headers = vec![
        "Accept: application/vnd.github+json".to_string(),
        "X-GitHub-Api-Version: 2022-11-28".to_string(),
        format!("User-Agent: ClipStash/{}", up::CURRENT),
    ];
    let (status, body) = net::get(up::API_HOST, &up::latest_path(), &headers, 20_000, 1 << 20)?;
    match status {
        200 => {}
        404 => return Err("아직 올라온 릴리스가 없습니다".into()),
        403 | 429 => return Err("GitHub 요청 한도에 걸렸습니다. 잠시 뒤 다시 시도하세요".into()),
        s => return Err(format!("업데이트 서버 응답 오류 (HTTP {})", s)),
    }
    let rel = up::parse_latest(&String::from_utf8_lossy(&body))?;
    if !up::is_newer(&rel.version, up::CURRENT) {
        return Ok(Outcome::UpToDate);
    }
    let exe = exe_path().ok_or("실행 파일 위치를 알 수 없습니다")?;
    let (new_path, ver_path) = pending_paths(&exe);
    // 이미 같은 버전을 받아 두었으면 다시 받지 않습니다.
    if std::fs::read_to_string(&ver_path).map(|v| v.trim() == rel.version).unwrap_or(false) {
        if let Ok(d) = std::fs::read(&new_path) {
            if up::looks_like_exe(&d, rel.size) {
                return Ok(Outcome::Ready(rel));
            }
        }
    }
    let (host, path) = up::split_url(&rel.url).ok_or("다운로드 주소가 이상합니다")?;
    let (status, data) = net::get(&host, &path, &[format!("User-Agent: ClipStash/{}", up::CURRENT)], 120_000, 64 << 20)?;
    if status != 200 {
        return Err(format!("새 버전을 받지 못했습니다 (HTTP {})", status));
    }
    if !up::looks_like_exe(&data, rel.size) {
        return Err("받은 파일이 실행 파일이 아니거나 크기가 다릅니다".into());
    }
    std::fs::write(&new_path, &data).map_err(|e| format!("exe 폴더에 쓸 수 없습니다: {}", e))?;
    std::fs::write(&ver_path, &rel.version).map_err(|e| e.to_string())?;
    Ok(Outcome::Ready(rel))
}

/// CI 점검용(`--update-test`): 릴리스 정보를 읽고 실행 파일을 메모리로만 받아 봅니다.
pub fn probe() -> Result<String, String> {
    let headers = vec!["Accept: application/vnd.github+json".to_string(), format!("User-Agent: ClipStash/{}", up::CURRENT)];
    let (status, body) = net::get(up::API_HOST, &up::latest_path(), &headers, 20_000, 1 << 20)?;
    if status == 404 {
        return Ok("NO_RELEASE".into());
    }
    if status != 200 {
        return Err(format!("HTTP {}", status));
    }
    let rel = up::parse_latest(&String::from_utf8_lossy(&body))?;
    let (host, path) = up::split_url(&rel.url).ok_or("주소 오류")?;
    let (st, data) = net::get(&host, &path, &[format!("User-Agent: ClipStash/{}", up::CURRENT)], 120_000, 64 << 20)?;
    Ok(format!(
        "latest={} current={} newer={} download_http={} bytes={} exe_ok={}",
        rel.version,
        up::CURRENT,
        up::is_newer(&rel.version, up::CURRENT),
        st,
        data.len(),
        up::looks_like_exe(&data, rel.size)
    ))
}

/// 받아 둔 새 exe 로 바꿔 끼웁니다. 성공하면 새 exe 경로.
fn swap_in() -> Result<PathBuf, String> {
    let exe = exe_path().ok_or("실행 파일 위치를 알 수 없습니다")?;
    let (new_path, ver_path) = pending_paths(&exe);
    let old = with_suffix(&exe, ".old");
    let _ = std::fs::remove_file(&old);
    std::fs::rename(&exe, &old).map_err(|e| format!("지금 실행 파일을 옮기지 못했습니다: {}", e))?;
    if let Err(e) = std::fs::rename(&new_path, &exe) {
        let _ = std::fs::rename(&old, &exe);
        return Err(format!("새 실행 파일을 넣지 못했습니다: {}", e));
    }
    let _ = std::fs::remove_file(&ver_path);
    Ok(exe)
}

fn relaunch(exe: &Path) -> bool {
    std::process::Command::new(exe).arg("--after-update").spawn().is_ok()
}

/// 프로그램 시작 직후(중복 실행 확인을 통과한 뒤) 부릅니다.
/// 받아 둔 새 버전이 있으면 바꿔 끼우고 새로 실행한 뒤 true(이 프로세스는 끝내야 함).
pub fn apply_pending_at_start() -> bool {
    let Some(exe) = exe_path() else { return false };
    // 지난번 업데이트에서 남은 옛 파일 정리
    let _ = std::fs::remove_file(with_suffix(&exe, ".old"));
    let (new_path, ver_path) = pending_paths(&exe);
    if !new_path.exists() {
        return false;
    }
    let ver = std::fs::read_to_string(&ver_path).unwrap_or_default();
    let valid = up::is_newer(ver.trim(), up::CURRENT) && std::fs::read(&new_path).map(|d| up::looks_like_exe(&d, 0)).unwrap_or(false);
    if !valid {
        let _ = std::fs::remove_file(&new_path);
        let _ = std::fs::remove_file(&ver_path);
        return false;
    }
    match swap_in() {
        Ok(exe) => relaunch(&exe),
        Err(_) => false,
    }
}

/// `--after-update` 로 시작했으면, 옛 프로세스가 끝날 때까지(최대 10초) 기다립니다.
pub fn is_after_update() -> bool {
    std::env::args().any(|a| a == "--after-update")
}

impl App {
    /// 업데이트 확인. `manual` 이면 결과(최신 버전, 오류)도 알려 줍니다.
    pub fn check_update(&mut self, manual: bool) {
        if self.update_busy {
            if manual {
                self.balloon("업데이트 확인 중입니다", "잠시만 기다려 주세요.", false);
            }
            return;
        }
        if !manual {
            if !self.config.auto_update || std::env::var_os("CI").is_some() {
                return;
            }
            let last = std::fs::read_to_string(last_check_file(&self.data_dir)).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
            if !up::due(last, util::now_unix()) {
                return;
            }
        }
        self.update_busy = true;
        if manual {
            self.balloon("업데이트 확인 중…", &format!("지금 버전 {}", up::CURRENT), false);
        }
        worker::spawn(self.main, move || worker::Done::Update { result: check_and_download(), manual });
    }

    pub fn on_update_done(&mut self, result: Result<Outcome, String>, manual: bool) {
        self.update_busy = false;
        if result.is_ok() {
            let _ = std::fs::write(last_check_file(&self.data_dir), util::now_unix().to_string());
        }
        match result {
            Ok(Outcome::UpToDate) => {
                if manual {
                    self.balloon("최신 버전입니다", &format!("ClipStash {}", up::CURRENT), false);
                }
            }
            Ok(Outcome::Ready(rel)) => {
                if self.update_offered.as_deref() == Some(rel.version.as_str()) && !manual {
                    return;
                }
                self.update_offered = Some(rel.version.clone());
                let notes: String = rel.notes.chars().take(500).collect();
                let notes = if notes.is_empty() { String::new() } else { format!("\n\n바뀐 점:\n{}", notes) };
                let r = util::message_box(
                    self.main,
                    &format!(
                        "새 버전 {} 을 받았습니다 (지금 {}).{}\n\n지금 다시 시작해서 적용할까요?\n아니요를 누르면 다음에 실행할 때 적용됩니다.",
                        rel.version,
                        up::CURRENT,
                        notes
                    ),
                    MB_YESNO | MB_ICONINFORMATION | MB_SETFOREGROUND,
                );
                if r == IDYES {
                    self.restart_with_update();
                }
            }
            Err(e) => {
                if manual {
                    self.balloon("업데이트를 확인하지 못했습니다", &e, true);
                }
            }
        }
    }

    fn restart_with_update(&mut self) {
        self.save_now();
        match swap_in() {
            Ok(exe) => {
                if relaunch(&exe) {
                    unsafe { DestroyWindow(self.main) };
                } else {
                    self.balloon("새 버전을 실행하지 못했습니다", "ClipStash 를 직접 다시 실행해 주세요.", true);
                }
            }
            Err(e) => self.balloon("업데이트를 적용하지 못했습니다", &e, true),
        }
    }
}
