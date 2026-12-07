use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};

use crate::tooling::{reply, Rule};
use hudsucker::{
    hyper::{
        http::{header, HeaderMap, HeaderName, HeaderValue},
        Method, Response, StatusCode, Uri,
    },
    Body,
};
use percent_encoding::percent_decode_str;
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

const FILE_LIMIT: usize = 8 * 1024 * 1024;
const MESSAGE_LIMIT: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MatchStyle {
    Exact,
    #[default]
    Wildcard,
    Regex,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    #[default]
    File,
    Directory,
    Response,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LocalMapping {
    pub name: String,
    pub folder: String,
    pub method: String,
    pub match_style: MatchStyle,
    pub include_subpaths: bool,
    pub source: Source,
    pub message: String,
    pub file_http: bool,
    pub directory_prefix: String,
}

enum Subject {
    Url,
    Path,
    HostPath,
}

pub struct Matcher {
    pattern: Regex,
    subject: Subject,
    method: Option<Method>,
    ignore_query: bool,
    directory_prefix: Option<String>,
    use_capture: bool,
}

impl Matcher {
    pub fn compile(rule: &Rule) -> Result<Option<Self>, String> {
        let Some(settings) = &rule.local_mapping else {
            return Ok(None);
        };
        let pattern = rule.pattern.trim();
        if pattern.is_empty() || pattern.len() > 2048 {
            return Err("请输入匹配网址，最长 2048 字节。".into());
        }
        let method = if settings.method.is_empty() {
            None
        } else {
            Some(Method::from_bytes(settings.method.as_bytes()).map_err(|_| "HTTP 方法无效。")?)
        };
        let subject = if settings.match_style == MatchStyle::Regex || pattern.contains("://") {
            Subject::Url
        } else if pattern.starts_with('/') {
            Subject::Path
        } else {
            Subject::HostPath
        };
        let authority_path = pattern.split_once("://").map_or(pattern, |(_, path)| path);
        let whole_directory = settings.source == Source::Directory
            && settings.match_style != MatchStyle::Regex
            && !matches!(subject, Subject::Path)
            && !authority_path.trim_end_matches('/').contains('/');
        let ignore_query = settings.include_subpaths || whole_directory;
        let mut base = pattern;
        if ignore_query && settings.match_style == MatchStyle::Exact {
            base = base.split('?').next().unwrap_or(base);
        }
        if ignore_query && settings.match_style != MatchStyle::Regex {
            base = base.trim_end_matches('/');
            if base.is_empty() {
                base = "/";
            }
        }
        let expression = match settings.match_style {
            MatchStyle::Exact => regex::escape(base),
            MatchStyle::Wildcard => wildcard(base),
            MatchStyle::Regex => base.to_owned(),
        };
        let suffix = if ignore_query && base == "/" {
            ".*"
        } else if ignore_query {
            "(?:/.*)?"
        } else {
            ""
        };
        let expression = RegexBuilder::new(&format!(r"\A(?:{expression}){suffix}\z"))
            .size_limit(512 * 1024)
            .nest_limit(64)
            .build()
            .map_err(|_| "匹配规则无效，请检查正则表达式。")?;
        let explicit = settings.directory_prefix.trim();
        if settings.source == Source::Directory
            && !explicit.is_empty()
            && (!explicit.starts_with('/') || explicit.contains(['?', '#', '\\']))
        {
            return Err("目录映射的 URL 前缀须以 / 开头，且不含查询参数。".into());
        }
        let use_capture = settings.source == Source::Directory
            && explicit.is_empty()
            && settings.match_style == MatchStyle::Regex
            && expression.captures_len() > 1;
        let directory_prefix = if settings.source != Source::Directory {
            None
        } else if !explicit.is_empty() {
            Some(explicit.trim_end_matches('/').to_owned())
        } else if settings.match_style == MatchStyle::Regex {
            None
        } else {
            Some(inferred_prefix(pattern, settings))
        };
        Ok(Some(Self {
            pattern: expression,
            subject,
            method,
            ignore_query,
            directory_prefix,
            use_capture,
        }))
    }

    pub fn matched(&self, method: &Method, uri: &Uri) -> Option<String> {
        if self
            .method
            .as_ref()
            .is_some_and(|expected| expected != method)
        {
            return None;
        }
        let path = if self.ignore_query {
            uri.path()
        } else {
            uri.path_and_query().map_or("/", |part| part.as_str())
        };
        let candidate = match self.subject {
            Subject::Url => format!("{}://{}{path}", uri.scheme_str()?, uri.authority()?),
            Subject::Path => path.to_owned(),
            Subject::HostPath => format!("{}{path}", uri.authority()?),
        };
        let hit = self.pattern.captures(&candidate).or_else(|| {
            (matches!(self.subject, Subject::HostPath | Subject::Url) && path == "/")
                .then(|| self.pattern.captures(candidate.trim_end_matches('/')))
                .flatten()
        })?;
        if self.use_capture {
            return hit.get(1).map(|part| part.as_str().to_owned());
        }
        let relative = match self.directory_prefix.as_deref() {
            Some(prefix) => {
                let suffix = uri.path().strip_prefix(prefix)?;
                if !suffix.is_empty() && !suffix.starts_with('/') {
                    return None;
                }
                suffix
            }
            None => uri.path(),
        };
        Some(relative.to_owned())
    }
}

fn wildcard(pattern: &str) -> String {
    let mut result = String::new();
    let mut input = pattern.chars().peekable();
    while let Some(character) = input.next() {
        match character {
            '*' => result.push_str(".*"),
            '?' => result.push('.'),
            '\\' if input
                .peek()
                .is_some_and(|next| matches!(next, '*' | '?' | '\\')) =>
            {
                result.push_str(&regex::escape(&input.next().unwrap().to_string()))
            }
            literal => result.push_str(&regex::escape(&literal.to_string())),
        }
    }
    result
}

fn inferred_prefix(pattern: &str, settings: &LocalMapping) -> String {
    let path = pattern
        .split_once("://")
        .map_or(pattern, |(_, suffix)| suffix);
    let path = path.find('/').map_or("", |index| &path[index..]);
    let literal = path.split(['*', '?']).next().unwrap_or("");
    if settings.include_subpaths && (literal == path || settings.match_style == MatchStyle::Exact) {
        return literal.trim_end_matches('/').to_owned();
    }
    literal
        .rsplit_once('/')
        .map_or("", |(parent, _)| parent)
        .to_owned()
}

pub fn validate_source(rule: &Rule) -> Result<(), String> {
    if let Some(settings) = &rule.local_mapping {
        if settings.name.len() > 256 || settings.folder.len() > 256 {
            return Err("规则名称或文件夹名称过长。".into());
        }
        if settings.message.len() > MESSAGE_LIMIT {
            return Err("内联 HTTP 响应超过 256 KB，请改用本地文件。".into());
        }
        if settings.source == Source::Response {
            let response = parse_message(settings.message.as_bytes())?;
            if response
                .headers()
                .get_all(header::CONTENT_ENCODING)
                .iter()
                .any(|value| !value.as_bytes().eq_ignore_ascii_case(b"identity"))
            {
                return Err("内联 HTTP 正文使用明文，请移除 Content-Encoding。".into());
            }
            return Ok(());
        }
    }
    if rule.target.trim().is_empty()
        || (!rule.content_type.is_empty() && rule.content_type.parse::<HeaderValue>().is_err())
    {
        return Err("请选择本地文件或目录，并填写有效的 Content-Type。".into());
    }
    Ok(())
}

pub async fn respond(rule: Rule, relative: String) -> Option<Response<Body>> {
    match tokio::task::spawn_blocking(move || response(&rule, &relative)).await {
        Ok(Ok(response)) => response,
        Ok(Err(error)) => Some(reply(StatusCode::BAD_GATEWAY, error)),
        Err(_) => Some(reply(StatusCode::BAD_GATEWAY, "无法读取本地映射。")),
    }
}

fn response(rule: &Rule, relative: &str) -> Result<Option<Response<Body>>, String> {
    let settings = rule.local_mapping.as_ref();
    let source = settings.map_or(Source::File, |config| config.source);
    if source == Source::Response {
        return parse_message(settings.unwrap().message.as_bytes()).map(Some);
    }
    let target = Path::new(&rule.target);
    let path = if source == Source::Directory {
        let Some(path) = directory_file(target, relative)? else {
            return Ok(None);
        };
        path
    } else {
        target.to_owned()
    };
    let bytes = read_file(&path)?;
    if source == Source::File && settings.is_some_and(|config| config.file_http) {
        return parse_message(&bytes).map(Some);
    }
    let content_type = if rule.content_type.is_empty() {
        mime_for_path(&path)
    } else {
        &rule.content_type
    };
    Response::builder()
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(bytes))
        .map(Some)
        .map_err(|_| "本地映射的响应类型无效。".into())
}

fn directory_file(root: &Path, relative: &str) -> Result<Option<PathBuf>, String> {
    let root = root.canonicalize().map_err(|_| "无法读取映射目录。")?;
    if !root.is_dir() {
        return Err("映射目录不可用。".into());
    }
    let mut path = root.clone();
    for segment in relative
        .trim_start_matches('/')
        .split('/')
        .filter(|segment| !segment.is_empty())
    {
        let segment = percent_decode_str(segment)
            .decode_utf8()
            .map_err(|_| "目录请求包含无效路径。")?;
        if segment == "." || segment == ".." || segment.contains(['/', '\\', ':', '\0']) {
            return Err("目录请求包含不允许的路径。".into());
        }
        path.push(segment.as_ref());
    }
    if relative.is_empty() || relative.ends_with('/') {
        path.push("index.html");
    }
    match path.canonicalize() {
        Ok(path) if !path.starts_with(&root) => Err("映射文件位于所选目录之外。".into()),
        Ok(path) => Ok(path.is_file().then_some(path)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("无法读取目录映射：{error}")),
    }
}

fn read_file(path: &Path) -> Result<Vec<u8>, String> {
    if !path.is_file() {
        return Err("映射文件不可用。".into());
    }
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(FILE_LIMIT as u64 + 1).read_to_end(&mut bytes))
        .map_err(|error| format!("无法读取映射文件：{error}"))?;
    if bytes.len() > FILE_LIMIT {
        return Err("映射文件超过 8 MB。".into());
    }
    Ok(bytes)
}

fn parse_message(bytes: &[u8]) -> Result<Response<Body>, String> {
    let head = &bytes[..bytes.len().min(32 * 1024 + 4)];
    let lf = head
        .windows(2)
        .position(|window| window == b"\n\n")
        .map(|start| (start, 2));
    let crlf = head
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|start| (start, 4));
    let (start, width) = [lf, crlf]
        .into_iter()
        .flatten()
        .min()
        .filter(|(start, _)| *start <= 32 * 1024)
        .ok_or("HTTP 状态行及标头之后须留一行空白。")?;
    let head = std::str::from_utf8(&bytes[..start]).map_err(|_| "HTTP 响应标头无效。")?;
    let mut lines = head.lines();
    let mut status_line = lines.next().ok_or("缺少 HTTP 状态行。")?.split_whitespace();
    let version = status_line.next().unwrap_or_default();
    let status = status_line
        .next()
        .and_then(|value| StatusCode::from_bytes(value.as_bytes()).ok())
        .filter(|code| (200..=599).contains(&code.as_u16()))
        .filter(|_| matches!(version, "HTTP/1.0" | "HTTP/1.1" | "HTTP/2" | "HTTP/3"))
        .ok_or("请输入有效的状态行，例如 HTTP/1.1 200 OK。")?;
    let mut headers = HeaderMap::new();
    for line in lines {
        let (name, value) = line
            .split_once(':')
            .ok_or("HTTP 标头须使用「名称: 值」格式。")?;
        let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| "HTTP 标头名称无效。")?;
        let value = HeaderValue::from_str(value.trim()).map_err(|_| "HTTP 标头值无效。")?;
        headers.append(name, value);
    }
    let hop_headers = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|name| HeaderName::from_bytes(name.trim().as_bytes()).ok())
        .collect::<Vec<_>>();
    for name in hop_headers {
        headers.remove(name);
    }
    for name in [
        "connection",
        "content-length",
        "keep-alive",
        "proxy-connection",
        "proxy-authenticate",
        "proxy-authorization",
        "te",
        "trailer",
        "transfer-encoding",
        "upgrade",
    ] {
        headers.remove(name);
    }
    let body = if matches!(status.as_u16(), 204 | 205 | 304) {
        Body::empty()
    } else {
        Body::from(bytes[start + width..].to_vec())
    };
    let mut response = Response::new(body);
    *response.status_mut() = status;
    *response.headers_mut() = headers;
    Ok(response)
}

fn mime_for_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "json" => "application/json",
        "html" | "htm" => "text/html; charset=utf-8",
        "txt" => "text/plain; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "pdf" => "application/pdf",
        "xml" => "application/xml",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tooling::ToolKind;
    use http_body_util::BodyExt;

    fn rule(pattern: &str, settings: LocalMapping) -> Rule {
        Rule {
            kind: ToolKind::Local,
            enabled: true,
            pattern: pattern.into(),
            local_mapping: Some(settings),
            ..Rule::default()
        }
    }

    #[test]
    fn tests_methods_wildcards_and_subpath_boundaries() {
        let rule = rule(
            "https://example.test/v?/api",
            LocalMapping {
                method: "POST".into(),
                include_subpaths: true,
                ..LocalMapping::default()
            },
        );
        let matcher = Matcher::compile(&rule).unwrap().unwrap();
        let uri = "https://example.test/v2/api/users?q=yes".parse().unwrap();
        assert!(matcher.matched(&Method::POST, &uri).is_some());
        assert!(matcher.matched(&Method::GET, &uri).is_none());
        let near_miss = "https://example.test/v2/apiv2".parse().unwrap();
        assert!(matcher.matched(&Method::POST, &near_miss).is_none());
    }

    #[tokio::test]
    async fn serves_directory_files_and_falls_through_when_missing() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("data.json"), b"{\"local\":true}").unwrap();
        let mut rule = rule(
            "http://example.test/assets/(.*)",
            LocalMapping {
                match_style: MatchStyle::Regex,
                source: Source::Directory,
                ..LocalMapping::default()
            },
        );
        rule.target = root.path().to_string_lossy().into_owned();
        rule.content_type.clear();
        let matcher = Matcher::compile(&rule).unwrap().unwrap();
        let uri = "http://example.test/assets/data.json".parse().unwrap();
        assert_eq!(
            matcher.matched(&Method::GET, &uri).as_deref(),
            Some("data.json")
        );
        let response = respond(rule.clone(), "data.json".into()).await.unwrap();
        assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
        assert_eq!(
            response.into_body().collect().await.unwrap().to_bytes(),
            &b"{\"local\":true}"[..]
        );
        assert!(respond(rule.clone(), "missing".into()).await.is_none());
        assert_eq!(
            respond(rule, "%2e%2e/secret".into())
                .await
                .unwrap()
                .status(),
            StatusCode::BAD_GATEWAY
        );
    }

    #[cfg(unix)]
    #[test]
    fn refuses_a_directory_symlink_outside_the_selected_root() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::NamedTempFile::new().unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("escape.txt")).unwrap();
        assert!(directory_file(root.path(), "/escape.txt").is_err());
    }

    #[tokio::test]
    async fn response_message_keeps_duplicate_headers_and_status() {
        let response = parse_message(b"HTTP/1.1 418 Teapot\r\nSet-Cookie: a=1\r\nSet-Cookie: b=2\r\nConnection: x-hop\r\nX-Hop: dropped\r\nContent-Length: 999\r\n\r\na\n\nb").unwrap();
        assert_eq!(response.status().as_u16(), 418);
        assert_eq!(
            response
                .headers()
                .get_all(header::SET_COOKIE)
                .iter()
                .count(),
            2
        );
        assert!(!response.headers().contains_key("x-hop"));
        assert!(!response.headers().contains_key(header::CONTENT_LENGTH));
        assert_eq!(
            response.into_body().collect().await.unwrap().to_bytes(),
            &b"a\n\nb"[..]
        );
    }
}
