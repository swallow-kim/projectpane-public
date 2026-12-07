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

pub fn window_title(version: &str, date: Option<&str>) -> String {
    match date {
        Some(date) => format!("ProjectPane {version} \u{b7} {date}"),
        None => format!("ProjectPane {version}"),
    }
}

pub fn current_window_title() -> String {
    window_title(
        env!("CARGO_PKG_VERSION"),
        release_date(CHANGELOG, env!("CARGO_PKG_VERSION")),
    )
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
    fn the_title_carries_version_and_date() {
        assert_eq!(
            window_title("1.6.0", Some("2026-12-07")),
            "ProjectPane 1.6.0 · 2026-12-07"
        );
        assert_eq!(window_title("1.6.0", None), "ProjectPane 1.6.0");
    }

    #[test]
    fn the_shipped_changelog_dates_the_current_version() {
        assert!(
            release_date(CHANGELOG, env!("CARGO_PKG_VERSION")).is_some(),
            "CHANGELOG.md has no heading for {}: add `## {} — <YYYY-MM-DD>` with the release date",
            env!("CARGO_PKG_VERSION"),
            env!("CARGO_PKG_VERSION")
        );
        assert!(current_window_title().starts_with(concat!(
            "ProjectPane ",
            env!("CARGO_PKG_VERSION"),
            " · "
        )));
    }
}
