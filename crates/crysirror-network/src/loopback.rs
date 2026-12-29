// SPDX-License-Identifier: MPL-2.0
//! Nonblocking HTTP/1.x loopback service. Each poll advances bounded socket
//! work. No keep-alive, network threads, blocking reads or ambient file access.
use crysirror_core::{
    Error, Result,
    service::{LocalHttpRequest, LocalHttpResponse, LoopbackHttpGrant, LoopbackHttpServer},
};
use percent_encoding::percent_decode;
use std::{
    collections::BTreeSet,
    io::{ErrorKind, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    time::{Duration, Instant},
};
pub struct Ports(pub BTreeSet<u16>);
const HEADER: usize = 32 << 10;
const BODY: usize = 1 << 20;
const OUTPUT: usize = 8 << 20;
fn io(e: std::io::Error) -> Error {
    Error::Io(e.to_string())
}
impl LoopbackHttpGrant for Ports {
    fn listen(&self, port: u16, timeout_secs: u32) -> Result<Box<dyn LoopbackHttpServer>> {
        if !self.0.contains(&port) {
            return Err(Error::Unsupported("loopback port not granted"));
        }
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).map_err(io)?;
        listener.set_nonblocking(true).map_err(io)?;
        Ok(Box::new(Server {
            port: listener.local_addr().map_err(io)?.port(),
            listener,
            peers: vec![],
            pending: None,
            timeout: Duration::from_secs(timeout_secs.clamp(1, 120).into()),
        }))
    }
}
struct Server {
    listener: TcpListener,
    port: u16,
    peers: Vec<Peer>,
    pending: Option<Peer>,
    timeout: Duration,
}
struct Peer {
    socket: TcpStream,
    client: String,
    deadline: Instant,
    data: Vec<u8>,
    sent: Option<usize>,
    head: bool,
}
fn unescape(data: &[u8]) -> Vec<u8> {
    let bytes: Vec<u8> = data
        .iter()
        .map(|b| if *b == b'+' { b' ' } else { *b })
        .collect();
    percent_decode(&bytes).collect()
}
fn parse(data: &[u8], port: u16, client: &str) -> Result<Option<LocalHttpRequest>> {
    let mut fields = [httparse::EMPTY_HEADER; 64];
    let mut req = httparse::Request::new(&mut fields);
    let invalid = Error::Invalid("loopback HTTP request");
    let offset = match req
        .parse(data)
        .map_err(|_| Error::Invalid("HTTP headers"))?
    {
        httparse::Status::Partial if data.len() <= HEADER => return Ok(None),
        httparse::Status::Complete(n) if n <= HEADER => n,
        _ => return Err(invalid),
    };
    let uri = req.path.unwrap_or_default();
    if !uri.starts_with('/') || uri.starts_with("//") {
        return Err(invalid);
    }
    let mut host = None;
    let mut length = None;
    let mut encoded = false;
    for h in req.headers.iter() {
        let value = std::str::from_utf8(h.value).unwrap_or("");
        match h.name.to_ascii_lowercase().as_str() {
            "host" if host.is_none() => host = Some(value),
            "origin"
                if value == format!("http://127.0.0.1:{port}")
                    || value == format!("http://localhost:{port}") =>
            {
                ()
            }
            "content-length" if length.is_none() => {
                length = Some(
                    value
                        .parse::<usize>()
                        .map_err(|_| Error::Invalid("HTTP length"))?,
                )
            }
            "host" | "origin" | "content-length" | "transfer-encoding" => return Err(invalid),
            "content-type" => {
                encoded = value
                    .split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .eq_ignore_ascii_case("application/x-www-form-urlencoded")
            }
            _ => (),
        }
    }
    let host = host.unwrap_or("");
    if host != format!("127.0.0.1:{port}")
        && host != format!("localhost:{port}")
        && !(port == 80 && matches!(host, "localhost" | "127.0.0.1"))
    {
        return Err(invalid);
    }
    let len = length.unwrap_or(0);
    if len > BODY {
        return Err(invalid);
    }
    if data.len() < offset + len {
        return Ok(None);
    }
    let (path, query) = uri.split_once('?').unwrap_or((uri, ""));
    let mut form = vec![];
    for source in [
        query.as_bytes(),
        if encoded {
            &data[offset..offset + len]
        } else {
            &[]
        },
    ] {
        for pair in source.split(|b| *b == b'&').filter(|p| !p.is_empty()) {
            if form.len() >= 256 {
                return Err(invalid);
            }
            let mut parts = pair.splitn(2, |b| *b == b'=');
            form.push((
                unescape(parts.next().unwrap()),
                unescape(parts.next().unwrap_or_default()),
            ));
        }
    }
    Ok(Some(LocalHttpRequest {
        method: req.method.unwrap_or_default().into(),
        uri: uri.into(),
        path: percent_decode(path.as_bytes()).collect(),
        host: host.into(),
        client: client.into(),
        headers: req
            .headers
            .iter()
            .map(|h| (h.name.into(), h.value.to_vec()))
            .collect(),
        form,
    }))
}
impl LoopbackHttpServer for Server {
    fn port(&self) -> u16 {
        self.port
    }
    fn poll(&mut self) -> Result<Option<LocalHttpRequest>> {
        let now = Instant::now();
        if self.pending.is_some() {
            return Err(Error::Invalid("missing HTTP response"));
        }
        if self.peers.len() < 8 {
            match self.listener.accept() {
                Ok((socket, addr)) => {
                    socket.set_nonblocking(true).map_err(io)?;
                    self.peers.push(Peer {
                        socket,
                        client: addr.to_string(),
                        deadline: now + self.timeout,
                        data: vec![],
                        sent: None,
                        head: false,
                    });
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => (),
                Err(e) => return Err(io(e)),
            }
        }
        let mut buf = [0u8; 16384];
        for i in (0..self.peers.len()).rev() {
            let peer = &mut self.peers[i];
            if now < peer.deadline {
                if let Some(start) = peer.sent {
                    let end = (start + 65536).min(peer.data.len());
                    match peer.socket.write(&peer.data[start..end]) {
                        Ok(n) if n > 0 && n + start < peer.data.len() => {
                            peer.sent = Some(n + start);
                            continue;
                        }
                        Err(e) if e.kind() == ErrorKind::WouldBlock => continue,
                        _ => (),
                    }
                } else {
                    match peer.socket.read(&mut buf) {
                        Ok(0) => (),
                        Ok(n) => {
                            peer.data.extend_from_slice(&buf[..n]);
                            match parse(&peer.data, self.port, &peer.client) {
                                Ok(Some(r)) => {
                                    peer.head = r.method == "HEAD";
                                    self.pending = Some(self.peers.swap_remove(i));
                                    return Ok(Some(r));
                                }
                                Ok(None) => continue,
                                Err(_) => (),
                            }
                        }
                        Err(e) if e.kind() == ErrorKind::WouldBlock => continue,
                        _ => (),
                    }
                }
            }
            self.peers.swap_remove(i);
        }
        Ok(None)
    }
    fn respond(&mut self, r: LocalHttpResponse) -> Result<()> {
        let mut p = self
            .pending
            .take()
            .ok_or(Error::Invalid("no pending HTTP request"))?;
        if r.body.len() > OUTPUT
            || !(200..=599).contains(&r.status)
            || [&r.content_type, &r.redirect]
                .iter()
                .any(|s| s.len() > 4096 || s.bytes().any(|b| b.is_ascii_control()))
        {
            return Err(Error::Invalid("HTTP response"));
        }
        let reason = match r.status {
            200 => "OK",
            201 => "Created",
            204 => "No Content",
            301 => "Moved Permanently",
            302 => "Found",
            307 => "Temporary Redirect",
            400 => "Bad Request",
            404 => "Not Found",
            500 => "Internal Server Error",
            _ => "",
        };
        let mut header = format!(
            "HTTP/1.1 {} {reason}\r\nConnection: close\r\nContent-Length: {}\r\n",
            r.status,
            r.body.len()
        );
        if !r.content_type.is_empty() {
            header.push_str(&format!("Content-Type: {}\r\n", r.content_type))
        }
        if !r.redirect.is_empty() {
            header.push_str(&format!("Location: {}\r\n", r.redirect))
        }
        header.push_str("\r\n");
        p.data = header.into_bytes();
        if !p.head {
            p.data.extend_from_slice(&r.body)
        }
        p.sent = Some(0);
        self.peers.insert(0, p);
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_ambiguous_or_cross_origin_requests() {
        for headers in [
            "Host: other:12",
            "Host: localhost:12\r\nOrigin: https://other",
            "Host: localhost:12\r\nContent-Length: 0\r\nContent-Length: 1",
            "Host: localhost:12\r\nTransfer-Encoding: chunked",
        ] {
            assert!(
                parse(
                    format!("GET / HTTP/1.1\r\n{headers}\r\n\r\n").as_bytes(),
                    12,
                    "x"
                )
                .is_err()
            );
        }
        assert!(Ports([0].into()).listen(8090, 10).is_err());
    }
}
