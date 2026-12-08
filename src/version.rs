use std::{cmp::Ordering, fmt};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct RepoVersion {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl RepoVersion {
    pub const fn new(major: u64, minor: u64, patch: u64) -> Self {
        Self { major, minor, patch }
    }
}

impl fmt::Display for RepoVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionFileError {
    Empty,
    InvalidFormat,
}

/// Trailing newlines are ignored (as shell `$(cat VERSION)` does), the rest must
/// match `^[0-9]+\.[0-9]+\.[0-9]+$`.
pub fn parse_version_file(content: &str) -> Result<RepoVersion, VersionFileError> {
    let content = content.trim_end_matches('\n');

    if content.is_empty() {
        return Err(VersionFileError::Empty);
    }

    let parts: Vec<&str> = content.split('.').collect();
    let valid = parts.len() == 3
        && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));

    if !valid {
        return Err(VersionFileError::InvalidFormat);
    }

    let num = |p: &str| p.parse::<u64>().map_err(|_| VersionFileError::InvalidFormat);

    Ok(RepoVersion::new(num(parts[0])?, num(parts[1])?, num(parts[2])?))
}

/// Character order of Debian's version comparison (used by `sort -V`).
fn order(c: Option<u8>) -> i32 {
    match c {
        None => 0,
        Some(c) if c.is_ascii_digit() => 0,
        Some(c) if c.is_ascii_alphabetic() => i32::from(c),
        Some(b'~') => -1,
        Some(c) => i32::from(c) + 256,
    }
}

/// Debian `verrevcmp`, the core of GNU `filevercmp`.
fn verrevcmp(a: &[u8], b: &[u8]) -> Ordering {
    let (mut i, mut j) = (0, 0);

    while i < a.len() || j < b.len() {
        let mut first_diff = 0;

        while (i < a.len() && !a[i].is_ascii_digit()) || (j < b.len() && !b[j].is_ascii_digit()) {
            let ac = order(a.get(i).copied());
            let bc = order(b.get(j).copied());

            if ac != bc {
                return ac.cmp(&bc);
            }

            i += 1;
            j += 1;
        }

        while i < a.len() && a[i] == b'0' {
            i += 1;
        }

        while j < b.len() && b[j] == b'0' {
            j += 1;
        }

        while i < a.len() && a[i].is_ascii_digit() && j < b.len() && b[j].is_ascii_digit() {
            if first_diff == 0 {
                first_diff = i32::from(a[i]) - i32::from(b[j]);
            }

            i += 1;
            j += 1;
        }

        if i < a.len() && a[i].is_ascii_digit() {
            return Ordering::Greater;
        }

        if j < b.len() && b[j].is_ascii_digit() {
            return Ordering::Less;
        }

        if first_diff != 0 {
            return first_diff.cmp(&0);
        }
    }

    Ordering::Equal
}

/// GNU `sort -V` order, without `filevercmp`'s file suffix handling, which never
/// applies to version tags.
pub fn version_cmp(a: &str, b: &str) -> Ordering {
    if a == b {
        return Ordering::Equal;
    }

    match verrevcmp(a.as_bytes(), b.as_bytes()) {
        Ordering::Equal => a.cmp(b),
        o => o,
    }
}

/// Shell `| sort -V | tail -n1`.
pub fn version_max<'a, I>(items: I) -> Option<&'a str>
where
    I: IntoIterator<Item = &'a str>,
{
    items.into_iter().filter(|s| !s.is_empty()).max_by(|a, b| version_cmp(a, b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_version_file() {
        assert_eq!(parse_version_file("1.2.3\n"), Ok(RepoVersion::new(1, 2, 3)));
        assert_eq!(parse_version_file("1.2.3"), Ok(RepoVersion::new(1, 2, 3)));
        assert_eq!(parse_version_file("\n"), Err(VersionFileError::Empty));
        assert_eq!(parse_version_file("1.2"), Err(VersionFileError::InvalidFormat));
        assert_eq!(parse_version_file("1.2.3 \n"), Err(VersionFileError::InvalidFormat));
        assert_eq!(parse_version_file("1.2.3\n4\n"), Err(VersionFileError::InvalidFormat));
    }

    #[test]
    fn sorts_like_sort_v() {
        let mut v = vec!["v1.10.0", "v1.2.0", "v1.9.3", "v0.1.0", "v1.2.10", "v1.2.9"];
        v.sort_by(|a, b| version_cmp(a, b));

        assert_eq!(v, ["v0.1.0", "v1.2.0", "v1.2.9", "v1.2.10", "v1.9.3", "v1.10.0"]);
    }

    #[test]
    fn max_tag() {
        assert_eq!(version_max(["v1.2.0", "v1.10.0", "v1.9.0"]), Some("v1.10.0"));
        assert_eq!(version_max(Vec::<&str>::new()), None);
    }
}
