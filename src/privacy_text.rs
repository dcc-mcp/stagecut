//! Text heuristics shared by terminal playback and screenplay linting.
use regex_lite::Regex;
use std::sync::LazyLock;

static STYLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[[0-9;:]*m").unwrap());

static RULES: LazyLock<Vec<(&str, Regex)>> = LazyLock::new(|| {
    [
        (
            "a GitHub token",
            r"(?:gh[pousr]_|github_pat_)[a-zA-Z0-9_]{12,}",
        ),
        (
            "an API/cloud key",
            r"(?:sk-(?:proj-)?[a-zA-Z0-9_-]{16,}|(?:AKIA|ASIA)[A-Z0-9]{16})",
        ),
        (
            "an email address",
            r"[a-zA-Z0-9._%+-]+@[a-zA-Z0-9-]+(?:\.[a-zA-Z0-9-]+)*\.[a-zA-Z]{2,}",
        ),
        (
            "a local user home path",
            r#"(?:(?i:[a-z]:[\\/]users[\\/])|/(?:Users|home)/)[^/\\\s:"'<>|]+"#,
        ),
    ]
    .into_iter()
    .map(|(label, rule)| (label, Regex::new(rule).expect("valid privacy rule")))
    .collect()
});

pub(crate) fn detect_sensitive_text(text: &str) -> Option<&'static str> {
    let visible = STYLE.replace_all(text, "");
    RULES
        .iter()
        .find_map(|(label, re)| re.is_match(&visible).then_some(*label))
}

fn mark_literal(text: &str, literal: &str, flags: &mut [bool]) {
    let Some(first) = literal.chars().next() else {
        return;
    };
    let mut offset = 0;
    while let Some(relative) = text[offset..].find(literal) {
        let start = offset + relative;
        flags[start..start + literal.len()].fill(true);
        // Overlapping literals can share a prefix and suffix.
        offset = start + first.len_utf8();
    }
}

/// Return byte flags for the original stream, leaving ANSI style bytes intact.
pub(crate) fn mask(text: &str, patterns: &[String], automatic: bool) -> Vec<bool> {
    let visible = STYLE.replace_all(text, "");
    let mut flags = vec![false; visible.len()];
    if automatic {
        for (_, rule) in RULES.iter() {
            for m in rule.find_iter(&visible) {
                flags[m.range()].fill(true);
            }
        }
    }
    for pattern in patterns.iter().filter(|p| !p.is_empty()) {
        let literal = STYLE.replace_all(pattern, "");
        mark_literal(&visible, &literal, &mut flags);
        // A script can use LF in its literal even though Enter emits CRLF.
        if literal.contains('\n') {
            let lf = literal.replace("\r\n", "\n");
            let crlf = lf.replace('\n', "\r\n");
            if lf != literal {
                mark_literal(&visible, &lf, &mut flags);
            }
            if crlf != literal {
                mark_literal(&visible, &crlf, &mut flags);
            }
        }
    }
    if visible.len() == text.len() {
        return flags;
    }
    let mut raw = vec![false; text.len()];
    let (mut source, mut dest) = (0, 0);
    for style in STYLE.find_iter(text) {
        let len = style.start() - dest;
        raw[dest..style.start()].copy_from_slice(&flags[source..source + len]);
        source += len;
        dest = style.end();
    }
    raw[dest..].copy_from_slice(&flags[source..]);
    raw
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detection_and_masking_agree_on_common_identifiers() {
        for value in [
            "demo+ci@host.example.org",
            "ghp_0123456789abcdef",
            "github_pat_1234567890_demo",
            "AKIA1234567890ABCDEF",
            "sk-proj-abcdefghijklmnop",
            r"D:\users\demo",
            "/home/demo",
            "/Users/demo",
        ] {
            assert!(detect_sensitive_text(value).is_some(), "{value}");
            assert!(mask(value, &[], true).iter().all(|v| *v), "{value}");
            assert!(mask(value, &[], false).iter().all(|v| !v));
        }
        let ordinary = "echo ghp_ AKIA sk-proj- @scope/pkg user@localhost";
        assert!(detect_sensitive_text(ordinary).is_none());
        assert!(!mask(ordinary, &[], true).contains(&true));
    }
}
