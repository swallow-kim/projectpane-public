pub const CHANGELOG: &str = include_str!("../../../CHANGELOG.md");

/// The date in the first heading that is exactly `## <version> — YYYY-MM-DD`.
pub fn release_date<'a>(changelog: &'a str, version: &str) -> Option<&'a str> {
    changelog.lines().find_map(|line| {
        let date = line
            .strip_prefix("## ")?
            .strip_prefix(version)?
            .strip_prefix(" \u{2014} ")?;
        is_plain_date(date).then_some(date)
    })
}

fn is_plain_date(text: &str) -> bool {
    text.len() == 10
        && text.bytes().enumerate().all(|(index, byte)| match index {
            4 | 7 => byte == b'-',
            _ => byte.is_ascii_digit(),
        })
}

/// The native window title: the open project's name, then the app's. Version and
/// date are shown inside the window (see `release_info`), not in the title bar.
pub fn window_title(project: Option<&str>) -> String {
    let name: String = project
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(256)
        .collect();
    match name.trim() {
        "" => "ProjectPane".into(),
        name => format!("{name} - ProjectPane"),
    }
}

#[derive(Clone, Debug, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseInfo {
    pub version: &'static str,
    pub release_date: Option<&'static str>,
}

pub fn release_info() -> ReleaseInfo {
    ReleaseInfo {
        version: env!("CARGO_PKG_VERSION"),
        release_date: release_date(CHANGELOG, env!("CARGO_PKG_VERSION")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_date_from_the_heading_of_that_version() {
        let log = "# Changelog\r\n\r\n## 1.6.1 — 2026-12-20\r\n- a\r\n\r\n## 1.6.0 — 2026-12-07\r\n- b\r\n## 1.2.1\r\n";
        assert_eq!(release_date(log, "1.6.1"), Some("2026-12-20"));
        assert_eq!(release_date(log, "1.6.0"), Some("2026-12-07"));
        assert_eq!(release_date(log, "1.2.1"), None);
        assert_eq!(release_date(log, "1.6"), None);
        assert_eq!(release_date(log, "9.9.9"), None);
    }

    #[test]
    fn ignores_headings_that_are_not_a_plain_date() {
        assert_eq!(release_date("## 1.6.0 — soon\n", "1.6.0"), None);
        assert_eq!(release_date("## 1.6.0 - 2026-12-07\n", "1.6.0"), None);
        assert_eq!(
            release_date("## 1.6.0 — 2026-12-07 (hotfix)\n", "1.6.0"),
            None
        );
        assert_eq!(release_date("### 1.6.0 — 2026-12-07\n", "1.6.0"), None);
    }

    #[test]
    fn the_title_names_the_project_and_never_the_version() {
        assert_eq!(window_title(None), "ProjectPane");
        assert_eq!(window_title(Some("  ")), "ProjectPane");
        assert_eq!(
            window_title(Some("웹사이트 개편")),
            "웹사이트 개편 - ProjectPane"
        );
        assert_eq!(window_title(Some("a\u{7}b\nc")), "abc - ProjectPane");
        assert!(!window_title(Some("x")).contains(env!("CARGO_PKG_VERSION")));
    }

    #[test]
    fn the_shipped_changelog_dates_the_current_version() {
        assert!(
            release_date(CHANGELOG, env!("CARGO_PKG_VERSION")).is_some(),
            "CHANGELOG.md has no heading for {}: add `## {} — <YYYY-MM-DD>` with the release date",
            env!("CARGO_PKG_VERSION"),
            env!("CARGO_PKG_VERSION")
        );
        let info = release_info();
        assert_eq!(info.version, env!("CARGO_PKG_VERSION"));
        assert!(info.release_date.is_some());
    }
}
