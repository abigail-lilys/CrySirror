// Copyright (c) 2026 CrySirror contributors. MPL-2.0.
//! Explicit host-authorized HTTP operations, separate from asset path reads.
use crate::{Result, state::ClientId};
use alloc::{string::String, vec::Vec};
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Delete,
    Head,
    /// An HTTP extension verb. The transport validates it again before sending.
    Extension(String),
}

impl core::str::FromStr for HttpMethod {
    type Err = crate::Error;

    fn from_str(method: &str) -> Result<Self> {
        // RFC 9110 method = token. Do not accept separators, control bytes or
        // non-ASCII input, or copy a bad request line into the diagnostic.
        if method.is_empty() || !method.bytes().all(|c| {
            c.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&c)
        }) {
            return Err(crate::Error::Unsupported("invalid HTTP method token"));
        }
        Ok(match method {
            "GET" => Self::Get,
            "POST" => Self::Post,
            "PUT" => Self::Put,
            "DELETE" => Self::Delete,
            "HEAD" => Self::Head,
            other => Self::Extension(other.into()),
        })
    }
}
/// Request admission is limited to an exact origin granted by the host owner.
/// Bodies and URL query strings must not be copied to diagnostics.
#[derive(Clone)]
pub struct HttpRequest {
    pub url: String,
    pub method: HttpMethod,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Maximum response body bytes (host limit also applies).
    pub response_limit: u32,
    /// Total operation deadline including redirects, in milliseconds.
    pub timeout_ms: u32,
}
#[derive(Clone)]
pub struct HttpResponse {
    pub status: u16,
    /// Final response header fields in arrival order; names are lower-case.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}
impl core::fmt::Debug for HttpResponse {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("HttpResponse")
            .field("status", &self.status)
            .field("header_count", &self.headers.len())
            .field("body_bytes", &self.body.len())
            .finish()
    }
}
#[derive(Clone, Debug)]
pub enum HttpRequestState {
    Pending,
    Ready(HttpResponse),
    Failed(String),
}
/// Dropping a job cancels delivery; the transport checks cancellation at each
/// bounded I/O boundary. Deadline bounds a currently blocked system operation.
pub trait HttpRequestJob: Send {
    fn client(&self) -> ClientId;
    fn poll(&mut self) -> Result<HttpRequestState>;
}

/// Host-issued permission to listen on designated IPv4 loopback ports only.
/// Port zero means a fresh OS-assigned port. No outbound grant is implied.
pub trait LoopbackHttpGrant: Send + Sync {
    fn listen(&self, port:u16, timeout_secs:u32) -> crate::Result<alloc::boxed::Box<dyn LoopbackHttpServer>>;
}

/// A nonblocking listener. Poll on the owner step and respond to the returned
/// request before polling again. Dropping the listener closes all connections.
pub trait LoopbackHttpServer: Send {
    fn port(&self)->u16;
    fn poll(&mut self)->crate::Result<Option<LocalHttpRequest>>;
    fn respond(&mut self,response:LocalHttpResponse)->crate::Result<()>;
}
pub struct LocalHttpRequest {
    pub method:String,
    pub uri:String,
    pub path:Vec<u8>,
    pub host:String,
    pub client:String,
    pub headers:Vec<(String,Vec<u8>)>,
    pub form:Vec<(Vec<u8>,Vec<u8>)>,
}
pub struct LocalHttpResponse {
    pub status:u16,
    pub content_type:String,
    pub redirect:String,
    pub body:Vec<u8>,
}
