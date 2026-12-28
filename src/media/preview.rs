//! Direct HTTP previews never share cookies or follow a redirect. Resolve public
//! destinations once, then pin the connection to the addresses we checked.
use reqwest::{blocking::Client, redirect};
use serde::Deserialize;
use std::{
    io::Read,
    net::{IpAddr, ToSocketAddrs},
    process::Stdio,
    time::Duration,
};
use url::Url;
use wait_timeout::ChildExt;

const UNAVAILABLE: &str = "Preview unavailable";
const LINEAR: &str = "Set KEYCAP_LINEAR_API_KEY to preview Linear issues";
const TIMEOUT: Duration = Duration::from_secs(8);
const GH_ACCESS: &str = "Check network and gh repository access";
const MAX_RESPONSE: u64 = 512 * 1024;

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub enum Preview {
    Page(Url),
    GitHub(Url),
    Linear { workspace: String, issue: String },
}

impl Preview {
    pub fn from_url(mut url: Url) -> Option<Self> {
        let domain = url.domain()?;
        if url.scheme() != "https"
            || url.port().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
            || domain.ends_with('.')
            || !domain.contains('.')
        {
            return None;
        }
        url.set_fragment(None);
        let mut path = url.path_segments()?;
        let name = |s: &str| {
            !s.is_empty()
                && s != "."
                && s != ".."
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
        };
        match (
            url.domain()?,
            path.next(),
            path.next(),
            path.next(),
            path.next(),
        ) {
            ("github.com", Some(owner), Some(repo), Some("issues" | "pull"), Some(n))
                if name(owner) && name(repo) && !n.starts_with('+') && n.parse::<u64>().is_ok() =>
            {
                let api = format!("https://api.github.com/repos/{owner}/{repo}/issues/{n}");
                Some(Self::GitHub(Url::parse(&api).ok()?))
            }
            ("linear.app", Some(workspace), Some("issue"), Some(issue), _)
                if name(workspace) && name(issue) =>
            {
                Some(Self::Linear {
                    workspace: workspace.into(),
                    issue: issue.into(),
                })
            }
            _ => Some(Self::Page(url)),
        }
    }

    pub fn host(&self) -> &str {
        match self {
            Self::Page(url) => url.domain().expect("page preview has a domain"),
            Self::GitHub(_) => "api.github.com",
            Self::Linear { .. } => "api.linear.app",
        }
    }

    pub fn github_reference(api: &Url) -> (&str, &str) {
        api.path()
            .trim_start_matches("/repos/")
            .rsplit_once("/issues/")
            .expect("canonical GitHub issue endpoint")
    }

    pub fn preview_label(&self) -> String {
        match self {
            Self::GitHub(api) => {
                let (repo, number) = Self::github_reference(api);
                format!("GitHub · {repo}#{number}")
            }
            Self::Linear { issue, .. } => format!("Linear · {issue}"),
            Self::Page(url) => format!("{}{}", self.host(), url.path().trim_end_matches('/')),
        }
    }

    pub fn allow_label(&self) -> &'static str {
        match self {
            Self::GitHub(_) => "Enable GitHub",
            Self::Linear { .. } => "Enable Linear",
            Self::Page(_) => "Always allow",
        }
    }

    pub fn allow_hint_for(&self, chat: &str, settings: &crate::settings::Settings) -> String {
        match self {
            Self::GitHub(_)
                if settings.channels.get(chat).and_then(|c| c.github) == Some(false) =>
            {
                "Enable GitHub previews in this conversation".into()
            }
            Self::Linear { .. }
                if settings.channels.get(chat).and_then(|c| c.linear) == Some(false) =>
            {
                "Enable Linear previews in this conversation".into()
            }
            Self::GitHub(_) => {
                "Automatically preview GitHub issues and pull requests in all chats".into()
            }
            Self::Linear { .. } => "Automatically preview Linear issues in all chats".into(),
            Self::Page(_) => format!(
                "Automatically preview links from {} in all chats",
                self.host()
            ),
        }
    }

    pub fn allow_for(&self, chat: &str, settings: &mut crate::settings::Settings) {
        match self {
            Self::GitHub(_) => {
                if settings.channels.get(chat).and_then(|c| c.github) == Some(false) {
                    let next = if settings.github { None } else { Some(true) };
                    settings.update_channel(chat, |c| c.github = next);
                } else {
                    settings.github = true;
                }
            }
            Self::Linear { .. } => {
                if settings.channels.get(chat).and_then(|c| c.linear) == Some(false) {
                    let next = if settings.linear { None } else { Some(true) };
                    settings.update_channel(chat, |c| c.linear = next);
                } else {
                    settings.linear = true;
                }
            }
            Self::Page(_) => settings.hosts.push(self.host().to_owned()),
        }
    }

    pub fn is_github(&self) -> bool {
        matches!(self, Self::GitHub(_))
    }

    pub fn fetch(&self, github_cli: bool) -> Result<String, &'static str> {
        if let Self::GitHub(api) = self
            && github_cli
        {
            return self.title(&github_via_cli(api)?).ok_or(UNAVAILABLE);
        }
        let host = self.host();
        let client = http_client(matches!(self, Self::Page(_)).then_some(host))?;
        let req = match self {
            Self::Page(url) => client.get(url.clone()),
            Self::GitHub(url) => {
                let req = client
                    .get(url.clone())
                    .header("Accept", "application/vnd.github+json");
                if let Some(token) = env_token("KEYCAP_GITHUB_TOKEN") {
                    req.bearer_auth(token)
                } else {
                    req
                }
            }
            Self::Linear { issue, .. } => {
                let key = env_token("KEYCAP_LINEAR_API_KEY").ok_or(LINEAR)?;
                client.post("https://api.linear.app/graphql")
                    .header("Authorization",key)
                    .json(&serde_json::json!({
                        "query":"query Card($id: String!) { issue(id: $id) { identifier title url state { name } } }",
                        "variables":{"id":issue}
                    }))
            }
        };
        let res = req.send().map_err(|e| {
            if e.is_timeout() {
                "Preview timed out"
            } else {
                "Could not reach preview service"
            }
        })?;
        if !res.status().is_success() {
            return Err(if self.is_github() {
                github_error(
                    res.status().as_u16(),
                    res.headers()
                        .get("x-ratelimit-remaining")
                        .is_some_and(|v| v == "0"),
                )
            } else {
                UNAVAILABLE
            });
        }
        let mut bytes = Vec::new();
        res.take(MAX_RESPONSE)
            .read_to_end(&mut bytes)
            .map_err(|_| UNAVAILABLE)?;
        self.title(&bytes).ok_or(UNAVAILABLE)
    }

    fn title(&self, bytes: &[u8]) -> Option<String> {
        let title = match self {
            Self::Page(_) => {
                let html = String::from_utf8_lossy(bytes);
                let lower = html.to_ascii_lowercase();
                let i = lower.find("<title")?;
                let from = i + lower[i..].find('>')? + 1;
                let end = from + lower[from..].find("</title>")?;
                html[from..end]
                    .replace("&quot;", "\"")
                    .replace("&#39;", "'")
                    .replace("&lt;", "<")
                    .replace("&gt;", ">")
                    .replace("&amp;", "&")
            }
            Self::GitHub(_) => {
                #[derive(Deserialize)]
                struct PullRequest {
                    merged_at: Option<serde::de::IgnoredAny>,
                }
                #[derive(Deserialize)]
                struct Issue {
                    title: String,
                    state: String,
                    number: u64,
                    #[serde(default)]
                    draft: bool,
                    pull_request: Option<PullRequest>,
                }
                let issue: Issue = serde_json::from_slice(bytes).ok()?;
                let kind = if issue.pull_request.is_some() {
                    "PR"
                } else {
                    "Issue"
                };
                let state = if issue
                    .pull_request
                    .as_ref()
                    .is_some_and(|pr| pr.merged_at.is_some())
                {
                    "merged"
                } else if issue.draft && issue.state == "open" {
                    "draft"
                } else {
                    issue.state.as_str()
                };
                format!("{kind} #{} · {state} · {}", issue.number, issue.title)
            }
            Self::Linear { workspace, .. } => {
                let data: serde_json::Value = serde_json::from_slice(bytes).ok()?;
                let issue = &data["data"]["issue"];
                let href = Url::parse(issue["url"].as_str()?).ok()?;
                if href.path_segments()?.next()? != workspace {
                    return None;
                }
                format!(
                    "{} · {} · {}",
                    issue["identifier"].as_str()?,
                    issue["state"]["name"].as_str()?,
                    issue["title"].as_str()?
                )
            }
        };
        let text = title
            .split_whitespace()
            .take(90)
            .collect::<Vec<_>>()
            .join(" ");
        (!text.is_empty()).then(|| text.chars().take(240).collect())
    }
}

pub(super) fn http_client(public_host: Option<&str>) -> Result<Client, &'static str> {
    let mut client = Client::builder()
        .https_only(true)
        .redirect(redirect::Policy::none())
        .no_proxy()
        .timeout(TIMEOUT)
        .user_agent("Keycap");
    if let Some(host) = public_host {
        let addrs: Vec<_> = (host, 443)
            .to_socket_addrs()
            .map_err(|_| UNAVAILABLE)?
            .filter(|addr| public(addr.ip()))
            .collect();
        if addrs.is_empty() {
            return Err("Public sites only");
        }
        client = client.resolve_to_addrs(host, &addrs);
    }
    client.build().map_err(|_| UNAVAILABLE)
}

fn github_error(status: u16, exhausted: bool) -> &'static str {
    match status {
        401 => "GitHub rejected the token",
        403 if exhausted => "GitHub rate limit reached",
        403 => "GitHub denied access or limited requests",
        404 => "Private or missing repository or item",
        429 => "GitHub rate limit reached",
        _ => "GitHub preview unavailable",
    }
}

fn env_token(name: &str) -> Option<String> {
    non_empty_token(std::env::var(name).ok())
}

fn non_empty_token(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.is_empty())
}

// The path is built from validated owner/repository/issue components above.
// Let gh own authentication. Never copy its credentials or surface its stderr.
fn github_via_cli(api: &Url) -> Result<Vec<u8>, &'static str> {
    let mut command = super::image::tool("gh");
    let mut child = command
        .args(["api", "--hostname", "github.com", "--method", "GET", api.path(),
            "--jq", "{title:(.title[:240]),state,number,pull_request:(if .pull_request then {} else null end)}"])
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .stdin(Stdio::null()).stderr(Stdio::null()).stdout(Stdio::piped())
        .spawn().map_err(|_| "Cannot start gh. Check your PATH")?;
    // The projection above keeps the reply small enough to fit in the pipe.
    match child.wait_timeout(TIMEOUT) {
        Ok(Some(status)) if status.success() => {
            let mut bytes = Vec::new();
            child
                .stdout
                .take()
                .unwrap()
                .take(MAX_RESPONSE)
                .read_to_end(&mut bytes)
                .map_err(|_| GH_ACCESS)?;
            Ok(bytes)
        }
        Ok(Some(status)) if status.code() == Some(4) => Err("Sign in with gh auth login"),
        Ok(Some(_)) => Err(GH_ACCESS),
        _ => {
            let _ = child.kill();
            let _ = child.wait();
            Err("GitHub CLI request timed out")
        }
    }
}

fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_documentation()
                && !matches!(
                    ip.octets(),
                    [0 | 224..=255, ..]
                        | [100, 64..=127, ..]
                        | [192, 0, 0, _]
                        | [192, 88, 99, _]
                        | [198, 18 | 19, ..]
                )
        }
        IpAddr::V6(ip) => {
            matches!(ip.segments()[0], 0x2000..=0x3fff)
                && !matches!(
                    ip.segments(),
                    [0x2001, 0..=0x1ff | 0xdb8, ..] | [0x2002, ..] | [0x3fff, ..]
                )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn preview(url: &str) -> Option<Preview> {
        Preview::from_url(Url::parse(url).unwrap())
    }

    #[test]
    fn preview_targets_are_explicit() {
        for url in [
            "http://example.org",
            "https://localhost/a",
            "https://localhost./a",
            "https://github.com./a/b/issues/1",
            "https://user@example.org/",
            "https://example.org:1234/",
            "https://127.0.0.1",
        ] {
            assert!(preview(url).is_none(), "{url}");
        }
        assert_eq!(non_empty_token(None), None);
        assert_eq!(non_empty_token(Some(String::new())), None);
        assert_eq!(non_empty_token(Some("tok".into())), Some("tok".into()));
        for ip in [
            "127.0.0.1",
            "10.9.0.1",
            "100.71.0.1",
            "169.254.169.254",
            "::1",
            "fd00::123",
            "::ffff:127.0.0.1",
            "2002:7f00:1::1",
        ] {
            assert!(!public(ip.parse().unwrap()));
        }
        let web = preview("https://github.com.example.org/a/b/pull/3").unwrap();
        assert!(matches!(web, Preview::Page(_)));
        assert_eq!(web.title(b"<TITLE>  A &amp; B  </TITLE>").unwrap(), "A & B");
    }

    #[test]
    fn github_previews_use_only_canonical_issue_endpoints() {
        assert_eq!(
            preview("https://github.com/acme/issues/issues/7")
                .unwrap()
                .preview_label(),
            "GitHub · acme/issues#7"
        );
        let Preview::GitHub(api) =
            preview("https://github.com/owner/repo/pull/123/files?diff=split").unwrap()
        else {
            panic!()
        };
        assert_eq!(
            api.as_str(),
            "https://api.github.com/repos/owner/repo/issues/123"
        );
        for url in [
            "https://github.com.example.com/a/b/issues/1",
            "https://github.com/a/%7Brepo%7D/issues/1",
            "https://github.com/a/b/issues/not-a-number",
            "https://github.com/a/b/issues/+1",
        ] {
            assert!(!preview(url).unwrap().is_github());
        }
        assert!(github_error(404, false).contains("Private"));
        assert!(github_error(403, true).contains("rate limit"));
        assert!(github_error(401, false).contains("token"));
    }

    #[test]
    #[ignore = "requires an explicit GitHub URL and a signed-in gh"]
    fn github_cli_preview() {
        let card = preview(&std::env::var("KEYCAP_TEST_GITHUB_URL").unwrap()).unwrap();
        assert!(card.is_github());
        assert!(card.fetch(true).unwrap().starts_with("PR #"));
    }

    #[test]
    fn parses_only_the_matching_integration() {
        let gh = preview("https://github.com/acme/t/pull/3#files").unwrap();
        assert_eq!(gh.host(), "api.github.com");
        assert_eq!(
            gh.title(br#"{"state":"open","title":"Fix","pull_request":{},"number":3}"#)
                .unwrap(),
            "PR #3 · open · Fix"
        );
        assert_eq!(
            gh.title(
                br#"{"state":"closed","title":"Ship","pull_request":{"merged_at":"2026-01-01T00:00:00Z"},"number":4}"#
            )
            .unwrap(),
            "PR #4 · merged · Ship"
        );
        assert_eq!(
            gh.title(
                br#"{"state":"open","draft":true,"title":"WIP","pull_request":{},"number":5}"#
            )
            .unwrap(),
            "PR #5 · draft · WIP"
        );
        let issue = preview("https://linear.app/demo/issue/T-7/foo").unwrap();
        let data=br#"{"data":{"issue":{"identifier":"T-7","url":"https://linear.app/demo/issue/T-7","state":{"name":"Started"},"title":"Fix"}}}"#;
        assert_eq!(issue.title(data).unwrap(), "T-7 · Started · Fix");
        assert!(
            preview("https://linear.app/other/issue/T-7")
                .unwrap()
                .title(data)
                .is_none()
        );
    }
}
