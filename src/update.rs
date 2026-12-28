//! 자동 업데이트: GitHub 릴리스 정보 읽기와 버전 비교(운영체제와 무관한 부분).
//!
//! 새 버전은 GitHub 저장소의 "Releases" 에 올립니다. 태그는 `v0.2.0` 처럼 쓰고,
//! 실행 파일은 `clipstash.exe` 라는 이름의 첨부 파일로 올립니다.

use serde::Deserialize;

/// 릴리스를 올리는 저장소(공개 저장소라 로그인 없이 읽을 수 있습니다).
pub const REPO: &str = "jangminpc/ClipStash";
pub const API_HOST: &str = "api.github.com";
/// 릴리스에 첨부하는 실행 파일 이름
pub const ASSET_NAME: &str = "clipstash.exe";
/// 지금 프로그램 버전(Cargo.toml)
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

pub fn latest_path() -> String {
    format!("/repos/{}/releases/latest", REPO)
}

/// "v1.2.3", "1.2", "1.2.3-beta" → (1, 2, 3)
pub fn parse_version(s: &str) -> Option<(u32, u32, u32)> {
    let s = s.trim().trim_start_matches(['v', 'V']);
    let core = s.split(['-', '+', ' ']).next()?;
    let mut it = core.split('.');
    let major = it.next()?.parse().ok()?;
    let minor = it.next().map(|v| v.parse().ok()).unwrap_or(Some(0))?;
    let patch = it.next().map(|v| v.parse().ok()).unwrap_or(Some(0))?;
    if it.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// `remote` 가 `current` 보다 새 버전이면 true. 읽을 수 없는 버전이면 false.
pub fn is_newer(remote: &str, current: &str) -> bool {
    match (parse_version(remote), parse_version(current)) {
        (Some(r), Some(c)) => r > c,
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    /// 버전("0.2.0", 앞의 v 는 뺌)
    pub version: String,
    /// 실행 파일을 받을 주소(https)
    pub url: String,
    /// 실행 파일 크기(바이트)
    pub size: u64,
    /// 릴리스 설명(바뀐 점)
    pub notes: String,
}

#[derive(Deserialize)]
struct ApiAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<ApiAsset>,
}

/// GitHub `releases/latest` 응답에서 실행 파일 정보를 꺼냅니다.
pub fn parse_latest(json: &str) -> Result<Release, String> {
    let r: ApiRelease = serde_json::from_str(json).map_err(|e| format!("릴리스 정보를 읽지 못함: {}", e))?;
    if r.draft || r.prerelease {
        return Err("정식 릴리스가 아닙니다".into());
    }
    let version = parse_version(&r.tag_name)
        .map(|(a, b, c)| format!("{}.{}.{}", a, b, c))
        .ok_or_else(|| format!("버전 형식이 아닙니다: {}", r.tag_name))?;
    let asset = r
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(ASSET_NAME))
        .ok_or_else(|| format!("릴리스 {} 에 {} 파일이 없습니다", r.tag_name, ASSET_NAME))?;
    if !asset.browser_download_url.starts_with("https://") {
        return Err("다운로드 주소가 https 가 아닙니다".into());
    }
    Ok(Release { version, url: asset.browser_download_url.clone(), size: asset.size, notes: r.body.unwrap_or_default().trim().to_string() })
}

/// "https://host/path?x" → ("host", "/path?x")
pub fn split_url(url: &str) -> Option<(String, String)> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if host.is_empty() || host.contains(['@', ':']) {
        return None;
    }
    Some((host.to_string(), path.to_string()))
}

/// 받은 파일이 Windows 실행 파일처럼 보이는지(크기와 MZ 머리)
pub fn looks_like_exe(data: &[u8], expected_size: u64) -> bool {
    data.len() > 64 * 1024 && data.starts_with(b"MZ") && (expected_size == 0 || data.len() as u64 == expected_size)
}

/// 하루에 한 번만 자동으로 확인합니다.
pub const CHECK_INTERVAL_SECS: i64 = 24 * 60 * 60;

pub fn due(last_check: i64, now: i64) -> bool {
    last_check <= 0 || now - last_check >= CHECK_INTERVAL_SECS || now < last_check
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(parse_version("v0.2.0"), Some((0, 2, 0)));
        assert_eq!(parse_version("1.10"), Some((1, 10, 0)));
        assert_eq!(parse_version("2"), Some((2, 0, 0)));
        assert_eq!(parse_version("v1.2.3-beta"), Some((1, 2, 3)));
        assert_eq!(parse_version("abc"), None);
        assert_eq!(parse_version("1.2.3.4"), None);
        assert!(is_newer("v0.2.0", "0.1.0"));
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(!is_newer("v0.1.0", "0.1.0"));
        assert!(!is_newer("v0.0.9", "0.1.0"));
        assert!(!is_newer("nightly", "0.1.0"));
    }

    #[test]
    fn parses_github_release() {
        let json = r#"{"tag_name":"v0.2.0","draft":false,"prerelease":false,"body":"디자인 정리\r\n",
            "assets":[{"name":"ClipStash.zip","browser_download_url":"https://github.com/a/b/x.zip","size":10},
                      {"name":"clipstash.exe","browser_download_url":"https://github.com/jangminpc/ClipStash/releases/download/v0.2.0/clipstash.exe","size":1234567}]}"#;
        let r = parse_latest(json).unwrap();
        assert_eq!(r.version, "0.2.0");
        assert_eq!(r.size, 1234567);
        assert!(r.url.ends_with("/clipstash.exe"));
        assert_eq!(r.notes, "디자인 정리");

        let no_asset = r#"{"tag_name":"v0.3.0","assets":[]}"#;
        assert!(parse_latest(no_asset).unwrap_err().contains("clipstash.exe"));
        let pre = r#"{"tag_name":"v0.3.0","prerelease":true,"assets":[]}"#;
        assert!(parse_latest(pre).is_err());
        let http = r#"{"tag_name":"v0.3.0","assets":[{"name":"clipstash.exe","browser_download_url":"http://x/y","size":1}]}"#;
        assert!(parse_latest(http).is_err());
    }

    #[test]
    fn urls_and_files() {
        assert_eq!(
            split_url("https://github.com/a/b/releases/download/v1/clipstash.exe"),
            Some(("github.com".into(), "/a/b/releases/download/v1/clipstash.exe".into()))
        );
        assert_eq!(split_url("https://example.com"), Some(("example.com".into(), "/".into())));
        assert_eq!(split_url("http://example.com/x"), None);
        assert_eq!(split_url("https://user@evil.com/x"), None);
        let mut exe = vec![0u8; 100 * 1024];
        exe[0] = b'M';
        exe[1] = b'Z';
        assert!(looks_like_exe(&exe, exe.len() as u64));
        assert!(looks_like_exe(&exe, 0));
        assert!(!looks_like_exe(&exe, 5));
        assert!(!looks_like_exe(b"<html>", 0));
        assert!(due(0, 100));
        assert!(!due(1000, 1000 + 3600));
        assert!(due(1000, 1000 + CHECK_INTERVAL_SECS));
    }
}
