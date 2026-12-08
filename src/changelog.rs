pub const KEYWORDS: [&str; 6] = ["Added", "Changed", "Deprecated", "Removed", "Fixed", "Security"];

/// Index into [`KEYWORDS`] used when a feature entry has no keyword.
pub const FEATURE_KEYWORD: usize = 0;

/// Index into [`KEYWORDS`] used when a hotfix entry has no keyword.
pub const HOTFIX_KEYWORD: usize = 4;

pub const DEFAULT_HEADER: &str = "# Change Log
All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](http://keepachangelog.com/)
and this project adheres to [Semantic Versioning](http://semver.org/).";

/// Lines as awk reads them: a trailing newline does not produce an empty record.
fn records(content: &str) -> Vec<&str> {
    if content.is_empty() {
        return Vec::new();
    }

    let content = content.strip_suffix('\n').unwrap_or(content);

    content.split('\n').collect()
}

fn join(lines: Vec<String>) -> String {
    let mut out = String::new();

    for l in lines {
        out.push_str(&l);
        out.push('\n');
    }

    out
}

/// awk processes escape sequences in `-v name=value` assignments, so omgf does
/// too for messages and URLs.
pub fn awk_unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();

    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }

        match chars.next() {
            None => out.push('\\'),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('a') => out.push('\x07'),
            Some('b') => out.push('\x08'),
            Some('f') => out.push('\x0c'),
            Some('v') => out.push('\x0b'),

            Some(d @ '0'..='7') => {
                let mut v = d.to_digit(8).unwrap_or(0);

                for _ in 0..2 {
                    match chars.peek() {
                        Some(n @ '0'..='7') => {
                            v = v * 8 + n.to_digit(8).unwrap_or(0);
                            chars.next();
                        }

                        _ => break,
                    }
                }

                out.push(char::from_u32(v).unwrap_or('?'));
            }

            Some(other) => out.push(other),
        }
    }

    out
}

fn is_unreleased_heading(line: &str) -> bool {
    line.starts_with("## Unreleased") || line.starts_with("## [Unreleased")
}

/// Turns the `Unreleased` section into a release: its heading is replaced by
/// `header` (inserted before the first release when there is none), `[Unreleased]`
/// link references are dropped and `compare_url` is put before the first link.
pub fn update_header(content: &str, header: &str, compare_url: &str) -> String {
    let header = awk_unescape(header);
    let compare_url = awk_unescape(compare_url);

    let mut out = Vec::new();
    let mut write_msg = true;
    let mut write_url = true;

    for line in records(content) {
        if line.starts_with("[Unreleased]") {
            continue;
        }

        if write_msg && line.starts_with("## ") {
            out.push(header.clone());
            write_msg = false;

            if is_unreleased_heading(line) {
                continue;
            }

            out.push(String::new());
        }

        if write_url && line.starts_with('[') {
            out.push(compare_url.clone());
            write_url = false;
        }

        out.push(line.to_owned());
    }

    if write_msg {
        out.push(header);
    }

    if write_url {
        if out.last().is_some_and(|line| !line.is_empty()) {
            out.push(String::new());
        }

        out.push(compare_url);
    }

    join(out)
}

fn is_link_definition(line: &str) -> bool {
    line.starts_with('[') && line.contains("]: ")
}

/// Index of the first link definition in the block of link definitions (and
/// blank lines) that ends the file, or the length when there is none.
fn trailing_links_start(lines: &[String]) -> usize {
    let mut start = lines.len();

    for (i, line) in lines.iter().enumerate().rev() {
        if is_link_definition(line) {
            start = i;
        } else if !line.is_empty() {
            break;
        }
    }

    start
}

/// Adds ` - message` under `### <keyword>` of the `Unreleased` section. Missing
/// section or keyword heading is created, keeping the order of [`KEYWORDS`].
///
/// Unlike omgf, sections added before the first release go above the link
/// definitions, and the link definitions are kept apart by a blank line (without
/// it Markdown renders them as part of the last list item).
pub fn write_line(content: &str, keyword: usize, message: &str, compare_url: &str) -> String {
    let message = awk_unescape(message);
    let compare_url = awk_unescape(compare_url);

    let kw_heading = format!("### {}", KEYWORDS[keyword]);
    let msg_line = format!(" - {message}");

    let next_headings: Vec<String> =
        KEYWORDS[keyword + 1..].iter().map(|k| format!("### {k}")).collect();

    let is_next = |line: &str| {
        line.starts_with("## ") || next_headings.iter().any(|h| line.starts_with(h.as_str()))
    };

    let mut out = Vec::new();
    let mut write_msg = true;
    let mut unreleased = false;
    let mut write_url = true;

    for line in records(content) {
        if is_unreleased_heading(line) {
            unreleased = true;
        }

        if write_msg && !unreleased && line.starts_with("## ") && !is_unreleased_heading(line) {
            out.push("## [Unreleased]".to_owned());
            out.push(kw_heading.clone());
            out.push(msg_line.clone());
            out.push(String::new());
            write_msg = false;
        }

        if write_msg && is_next(line) && !is_unreleased_heading(line) {
            out.push(kw_heading.clone());
            out.push(msg_line.clone());
            out.push(String::new());
            write_msg = false;
        }

        if line.starts_with("[Unreleased]") {
            write_url = false;
        }

        if write_url && line.starts_with('[') {
            out.push(compare_url.clone());
            write_url = false;
        }

        out.push(line.to_owned());

        if write_msg && line == kw_heading {
            out.push(msg_line.clone());
            write_msg = false;
        }
    }

    if write_msg {
        let mut section = vec![String::new()];

        if !unreleased {
            section.push("## [Unreleased]".to_owned());
        }

        section.push(kw_heading);
        section.push(msg_line);

        let at = trailing_links_start(&out);

        // the section takes over the blank line before the links, which is
        // added back below
        let at = if at > 0 && out[at - 1].is_empty() { at - 1 } else { at };

        out.splice(at..at, section);
    }

    if write_url {
        out.push(compare_url);
    }

    let at = trailing_links_start(&out);

    if at > 0 && at < out.len() && !out[at - 1].is_empty() {
        out.insert(at, String::new());
    }

    join(out)
}

pub fn has_heading(content: &str) -> bool {
    content.lines().any(|l| l.starts_with("# "))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Entry {
    /// Index into [`KEYWORDS`] and the message.
    Line(usize, String),

    InvalidKeyword(String),
}

/// Parses `Keyword: Message` or `Message`. The keyword may be any
/// case-insensitive prefix (`fix: ...` means `Fixed`).
pub fn parse_entry(input: &str, default: usize) -> Entry {
    let (keyword, rest) = match input.split_once(':') {
        Some((k, r)) => (k.trim(), Some(r)),
        None => ("", None),
    };

    // an empty keyword (`: text`) keeps the whole input as the message, as in omgf
    if keyword.is_empty() {
        return Entry::Line(default, input.trim().to_owned());
    }

    let lower = keyword.to_lowercase();

    match KEYWORDS.iter().position(|k| k.to_lowercase().starts_with(&lower)) {
        Some(i) => Entry::Line(i, rest.unwrap_or("").trim().to_owned()),
        None => Entry::InvalidKeyword(keyword.to_owned()),
    }
}

/// `Added (default), Changed, ...`
pub fn keywords_hint(default: usize) -> String {
    KEYWORDS
        .iter()
        .enumerate()
        .map(|(i, k)| if i == default { format!("{k} (default)") } else { (*k).to_owned() })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "# Change Log\nIntro\n\n## [1.0.0] - 2020-01-01\n### Added\n - First\n\n[1.0.0]: v0.0.0..v1.0.0\n";

    #[test]
    fn write_line_creates_unreleased() {
        let out = write_line(BASE, 0, "New", "[Unreleased]: master..dev");

        assert_eq!(
            out,
            "# Change Log\nIntro\n\n## [Unreleased]\n### Added\n - New\n\n## [1.0.0] - 2020-01-01\n### Added\n - First\n\n[Unreleased]: master..dev\n[1.0.0]: v0.0.0..v1.0.0\n"
        );
    }

    #[test]
    fn write_line_appends_to_existing_keyword() {
        let first = write_line(BASE, 0, "New", "[Unreleased]: master..dev");
        let out = write_line(&first, 0, "Other", "[Unreleased]: master..dev");

        assert!(out.contains("### Added\n - Other\n - New\n\n## [1.0.0]"), "{out}");
        assert_eq!(out.matches("[Unreleased]: master..dev").count(), 1);
    }

    #[test]
    fn write_line_inserts_keyword_in_order() {
        let first = write_line(BASE, 4, "Bug", "[Unreleased]: master..dev");
        let out = write_line(&first, 1, "Change", "[Unreleased]: master..dev");

        assert!(
            out.contains("## [Unreleased]\n### Changed\n - Change\n\n### Fixed\n - Bug\n"),
            "{out}"
        );
    }

    #[test]
    fn write_line_into_empty_changelog() {
        let out = write_line("# Change Log\n", 0, "X", "[Unreleased]: a..b");

        assert_eq!(out, "# Change Log\n\n## [Unreleased]\n### Added\n - X\n\n[Unreleased]: a..b\n");
    }

    #[test]
    fn write_line_keeps_links_last_before_first_release() {
        let first = write_line("# Change Log\n", 0, "X", "[Unreleased]: a..b");
        let out = write_line(&first, 4, "Y", "[Unreleased]: a..b");

        assert_eq!(
            out,
            "# Change Log\n\n## [Unreleased]\n### Added\n - X\n\n### Fixed\n - Y\n\n[Unreleased]: a..b\n"
        );
    }

    #[test]
    fn update_header_replaces_unreleased() {
        let first = write_line(BASE, 0, "New", "[Unreleased]: master..dev");
        let out = update_header(&first, "## [1.1.0] - 2021-01-01", "[1.1.0]: v1.0.0..v1.1.0");

        assert_eq!(
            out,
            "# Change Log\nIntro\n\n## [1.1.0] - 2021-01-01\n### Added\n - New\n\n## [1.0.0] - 2020-01-01\n### Added\n - First\n\n[1.1.0]: v1.0.0..v1.1.0\n[1.0.0]: v0.0.0..v1.0.0\n"
        );
    }

    #[test]
    fn update_header_without_sections() {
        let out = update_header("# Change Log\n", "## [0.1.0] - d", "[0.1.0]: a..b");

        assert_eq!(out, "# Change Log\n## [0.1.0] - d\n\n[0.1.0]: a..b\n");
    }

    #[test]
    fn update_header_first_release_keeps_one_blank_line() {
        let first = write_line("# Change Log\n", 0, "X", "[Unreleased]: a..b");
        let out = update_header(&first, "## [0.1.0] - d", "[0.1.0]: c..d");

        assert_eq!(out, "# Change Log\n\n## [0.1.0] - d\n### Added\n - X\n\n[0.1.0]: c..d\n");
    }

    #[test]
    fn parses_entries() {
        assert_eq!(parse_entry("Just text", 0), Entry::Line(0, "Just text".into()));
        assert_eq!(parse_entry("fix: thing: x", 0), Entry::Line(4, "thing: x".into()));
        assert_eq!(parse_entry(" CH : y ", 4), Entry::Line(1, "y".into()));
        assert_eq!(parse_entry("Bug x: y", 0), Entry::InvalidKeyword("Bug x".into()));
        assert_eq!(parse_entry(": y", 4), Entry::Line(4, ": y".into()));
    }

    #[test]
    fn hint() {
        assert_eq!(
            keywords_hint(4),
            "Added, Changed, Deprecated, Removed, Fixed (default), Security"
        );
    }

    #[test]
    fn unescape() {
        assert_eq!(awk_unescape(r"a\tb\\c\101"), "a\tb\\cA");
    }
}
