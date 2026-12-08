#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    GitHub,
    Bitbucket,
    GitLab,
}

impl Provider {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_lowercase().as_str() {
            "github" => Some(Provider::GitHub),
            "bitbucket" => Some(Provider::Bitbucket),
            "gitlab" => Some(Provider::GitLab),
            _ => None,
        }
    }
}

/// Self-hosted instance, matched when its `uri` is a substring of the remote URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instance {
    pub uri: String,
    pub provider: String,
}

/// `git@github.com:a/b.git` -> `github.com/a/b`. The user part is removed only
/// when the URL contains `:`, same as in omgf.
pub fn trim_url(url: &str) -> String {
    let mut url = url;

    for scheme in ["https://", "http://", "git+ssh://", "ssh://"] {
        url = url.strip_prefix(scheme).unwrap_or(url);
    }

    let mut url = url.to_owned();

    if url.contains(':') {
        if let Some((_, rest)) = url.split_once('@') {
            url = rest.to_owned();
        }

        url = url.replacen(':', "/", 1);
    }

    url.strip_suffix(".git").map(str::to_owned).unwrap_or(url)
}

fn contains_nc(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

pub fn provider(url: &str, instances: &[Instance]) -> Option<Provider> {
    if contains_nc(url, "github.com") {
        return Some(Provider::GitHub);
    }

    if contains_nc(url, "bitbucket.org") {
        return Some(Provider::Bitbucket);
    }

    if contains_nc(url, "gitlab.com") {
        return Some(Provider::GitLab);
    }

    instances
        .iter()
        .find(|i| contains_nc(url, &i.uri))
        .and_then(|i| Provider::from_name(&i.provider))
}

/// Whether the service is known, including instances configured as having
/// none.
pub fn is_known(url: &str, instances: &[Instance]) -> bool {
    provider(url, instances).is_some() || instances.iter().any(|i| contains_nc(url, &i.uri))
}

/// `github.com/a/b` -> `github.com`
pub fn host(url: &str) -> &str {
    match url.split_once('/') {
        Some((host, _)) => host,
        None => url,
    }
}

/// Shell `cut -d/ -f<from>-<to>`: a line without the delimiter is returned whole.
fn cut_fields(s: &str, from: usize, to: Option<usize>) -> String {
    if !s.contains('/') {
        return s.to_owned();
    }

    let fields: Vec<&str> = s.split('/').collect();
    let end = to.unwrap_or(fields.len()).min(fields.len());

    if from > end {
        return String::new();
    }

    fields[from - 1..end].join("/")
}

/// Empty for unknown providers.
pub fn compare_url(url: &str, instances: &[Instance], from: &str, to: &str) -> String {
    match provider(url, instances) {
        Some(Provider::GitHub) => format!("https://{url}/compare/{from}...{to}"),
        Some(Provider::Bitbucket) => format!("https://{url}/compare/{to}..{from}"),
        Some(Provider::GitLab) => format!("https://{url}/-/compare/{from}...{to}"),
        None => String::new(),
    }
}

/// Pull request URL for merging `branch` into `to`.
pub fn request_url(
    url: &str,
    upstream_url: &str,
    instances: &[Instance],
    to: &str,
    branch: &str,
) -> Option<String> {
    let same = url == upstream_url;

    Some(match provider(url, instances)? {
        Provider::GitHub if same => format!("https://{url}/compare/{to}...{branch}?expand=1"),

        Provider::GitHub => format!(
            "https://{upstream_url}/compare/{to}...{}%3A{branch}?expand=1",
            cut_fields(url, 2, Some(2))
        ),

        Provider::Bitbucket if same => {
            format!("https://{url}/compare/{branch}..{}%3A{to}", cut_fields(url, 2, Some(3)))
        }

        Provider::Bitbucket => format!(
            "https://{url}/compare/{branch}..{}%3A{to}",
            cut_fields(upstream_url, 2, Some(3))
        ),

        Provider::GitLab if same => format!("https://{url}/-/compare/{to}...{branch}?expand=1"),

        Provider::GitLab => format!(
            "https://{upstream_url}/-/compare/{to}...{}%3A{branch}?expand=1",
            cut_fields(url, 2, Some(2))
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_urls() {
        assert_eq!(trim_url("git@github.com:user/repo.git"), "github.com/user/repo");
        assert_eq!(trim_url("https://gitlab.com/user/repo.git"), "gitlab.com/user/repo");
        assert_eq!(trim_url("ssh://git@bitbucket.org/u/r"), "git@bitbucket.org/u/r");
        assert_eq!(trim_url("ssh://git@bitbucket.org:u/r"), "bitbucket.org/u/r");
        assert_eq!(trim_url("https://host:8080/u/r"), "host/8080/u/r");
    }

    #[test]
    fn detects_providers() {
        let inst = vec![Instance { uri: "git.example.local".into(), provider: "gitlab".into() }];

        assert_eq!(provider("GitHub.com/a/b", &[]), Some(Provider::GitHub));
        assert_eq!(provider("git.example.local/a/b", &inst), Some(Provider::GitLab));
        assert_eq!(provider("other/a/b", &inst), None);
    }

    #[test]
    fn builds_urls() {
        assert_eq!(
            compare_url("github.com/u/r", &[], "v1.0.0", "v1.1.0"),
            "https://github.com/u/r/compare/v1.0.0...v1.1.0"
        );

        assert_eq!(
            request_url("github.com/me/r", "github.com/up/r", &[], "dev", "feature-x").unwrap(),
            "https://github.com/up/r/compare/dev...me%3Afeature-x?expand=1"
        );

        assert_eq!(
            request_url("bitbucket.org/u/r", "bitbucket.org/u/r", &[], "dev", "f").unwrap(),
            "https://bitbucket.org/u/r/compare/f..u/r%3Adev"
        );

        assert!(request_url("x/y", "x/y", &[], "dev", "f").is_none());
    }
}
