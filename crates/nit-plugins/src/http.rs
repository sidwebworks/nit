//! One HTTP request for a plugin: a URL, method, headers and body, with a time limit and a cap
//! on the answer. Network failures come back as a result, not a crash.

use std::sync::LazyLock;
use std::time::Duration;

use reqwest::header::{HeaderName, HeaderValue};
use reqwest::Method;

/// The most of an answer's body kept.
const MAX_BODY: usize = 4 << 20;
/// The longest a request may take unless it asks for less.
pub(crate) const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_TIMEOUT: Duration = Duration::from_secs(30);

static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .user_agent("nit")
        .build()
        .unwrap_or_default()
});

/// One request to send.
pub(crate) struct Request {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
    pub timeout: Duration,
}

/// What came back, or why it didn't.
pub(crate) struct Response {
    pub ok: bool,
    pub status: Option<u16>,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub error: Option<String>,
}

impl Response {
    fn failed(error: impl Into<String>) -> Self {
        Self {
            ok: false,
            status: None,
            headers: vec![],
            body: String::new(),
            error: Some(error.into()),
        }
    }
}

/// Sends `request` and reads its answer.
pub(crate) async fn send(request: Request) -> Response {
    let lower = request.url.to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://"))
        || request.url.chars().any(char::is_whitespace)
    {
        return Response::failed(format!(
            "ctx:http opens http and https addresses only, not \"{}\"",
            request.url
        ));
    }
    let Ok(method) = Method::from_bytes(request.method.trim().to_ascii_uppercase().as_bytes())
    else {
        return Response::failed(format!("invalid HTTP method \"{}\"", request.method));
    };
    let mut builder = CLIENT
        .request(method, &request.url)
        .timeout(request.timeout.min(MAX_TIMEOUT));
    for (name, value) in &request.headers {
        let Ok(name) = HeaderName::from_bytes(name.as_bytes()) else {
            return Response::failed(format!("invalid header name \"{name}\""));
        };
        let Ok(value) = HeaderValue::from_str(value) else {
            return Response::failed(format!("invalid value for header \"{name}\""));
        };
        builder = builder.header(name, value);
    }
    if let Some(body) = request.body {
        builder = builder.body(body);
    }
    let response = match builder.send().await {
        Ok(response) => response,
        Err(e) => return Response::failed(e.to_string()),
    };
    let status = response.status().as_u16();
    let mut headers = vec![];
    for (name, value) in response.headers() {
        if let Ok(value) = value.to_str() {
            headers.push((name.as_str().to_ascii_lowercase(), value.to_string()));
        }
    }
    if response
        .content_length()
        .is_some_and(|len| usize::try_from(len).is_ok_and(|len| len > MAX_BODY))
    {
        return Response {
            ok: false,
            status: Some(status),
            headers,
            body: String::new(),
            error: Some(format!("the answer is larger than {MAX_BODY} bytes")),
        };
    }
    let bytes = match response.bytes().await {
        Ok(bytes) => bytes,
        Err(e) => return Response::failed(e.to_string()),
    };
    let (bytes, truncated) = if bytes.len() > MAX_BODY {
        (&bytes[..MAX_BODY], true)
    } else {
        (&bytes[..], false)
    };
    let mut body = String::from_utf8_lossy(bytes).into_owned();
    if truncated {
        body.push_str("\n[truncated]");
    }
    Response {
        ok: (200..300).contains(&status),
        status: Some(status),
        headers,
        body,
        error: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// One HTTP answer on a local port, read from a background thread.
    fn serve_once(answer: &'static str) -> std::net::SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0_u8; 2048];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(answer.as_bytes());
            }
        });
        addr
    }

    fn request(url: String) -> Request {
        Request {
            method: "GET".into(),
            url,
            headers: vec![],
            body: None,
            timeout: Duration::from_secs(2),
        }
    }

    #[tokio::test]
    async fn sends_a_request_and_reads_status_headers_and_body() {
        let addr = serve_once(
            "HTTP/1.1 201 Created\r\nContent-Type: text/plain\r\nContent-Length: 2\r\n\r\nok",
        );
        let out = send(request(format!("http://{addr}/hello"))).await;
        assert!(out.ok);
        assert_eq!(out.status, Some(201));
        assert_eq!(out.body, "ok");
        assert!(out
            .headers
            .iter()
            .any(|(name, value)| name == "content-type" && value == "text/plain"));
        assert_eq!(out.error, None);
    }

    #[tokio::test]
    async fn other_schemes_are_refused_before_any_network_use() {
        let out = send(request("file:///etc/passwd".into())).await;
        assert!(!out.ok);
        assert!(out.error.unwrap().contains("http and https addresses only"));
        let out = send(request("https://example.invalid/a b".into())).await;
        assert!(!out.ok);
    }
}
