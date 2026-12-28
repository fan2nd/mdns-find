mod owner;
mod routes;
pub(crate) use routes::Routes;

use axum::{
    Router,
    body::Body,
    extract::{Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Version, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use hyper::{client::conn::http1, upgrade};
use hyper_util::rt::TokioIo;
use owner::{Listener, Sockets};
use routes::Destination;
pub(crate) use routes::start;
use std::time::Duration;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
};

pub(crate) fn http(home: Router, routes: Routes) -> Router {
    home.fallback(|| async { StatusCode::NOT_FOUND })
        .layer(middleware::from_fn_with_state(routes, dispatch))
}

fn host(request: &Request) -> Option<String> {
    if request.uri().authority().is_some()
        || request.uri().scheme().is_some()
        || request.method() == Method::CONNECT
        || request.uri().path().starts_with("//")
        || request.headers().get_all(header::HOST).iter().count() != 1
        || request.headers().get_all(header::ORIGIN).iter().count() > 1
    {
        return None;
    }
    let value = request.headers().get(header::HOST)?.to_str().ok()?;
    let name = value.strip_suffix(":80").unwrap_or(value);
    if let Some(ip) = name.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return Some(ip.parse::<std::net::Ipv6Addr>().ok()?.to_string());
    }
    let name = name.strip_suffix('.').unwrap_or(name);
    routes::domain(name).then(|| name.to_ascii_lowercase())
}

async fn dispatch(State(routes): State<Routes>, req: Request, next: Next) -> Response {
    let Some(name) = host(&req) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let destination = routes.borrow().destination(&name);
    match destination {
        Destination::Home => next.run(req).await,
        Destination::Unknown => (StatusCode::MISDIRECTED_REQUEST, "域名未绑定").into_response(),
        Destination::Offline => unavailable(),
        Destination::Proxy(target) => match forward(req, &routes, &name, target).await {
            Ok(response) => response,
            Err(StatusCode::SERVICE_UNAVAILABLE) => unavailable(),
            Err(StatusCode::BAD_REQUEST) => StatusCode::BAD_REQUEST.into_response(),
            Err(_) => (StatusCode::BAD_GATEWAY, "后端连接失败").into_response(),
        },
    }
}
fn unavailable() -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        "服务离线、域名冲突或目标未通过校验",
    )
        .into_response()
}

// Connection tokens may nominate additional hop-by-hop headers. Never let a
// client use this mechanism to remove Origin, Host, or application credentials.
fn clean(headers: &mut HeaderMap, request: bool) -> Result<bool, ()> {
    let mut nominated = Vec::new();
    for value in headers.get_all(header::CONNECTION) {
        for token in value.to_str().map_err(|_| ())?.split(',') {
            let name = HeaderName::from_bytes(token.trim().as_bytes()).map_err(|_| ())?;
            if matches!(
                name.as_str(),
                "host"
                    | "origin"
                    | "authorization"
                    | "cookie"
                    | "content-length"
                    | "transfer-encoding"
                    | "sec-websocket-key"
                    | "sec-websocket-accept"
            ) {
                return Err(());
            }
            nominated.push(name);
        }
    }
    let websocket = headers.contains_key(header::UPGRADE);
    if websocket
        && (!nominated.contains(&header::UPGRADE)
            || headers.get_all(header::UPGRADE).iter().count() != 1
            || !headers[header::UPGRADE]
                .as_bytes()
                .eq_ignore_ascii_case(b"websocket"))
    {
        return Err(());
    }
    for name in nominated {
        headers.remove(name);
    }
    for name in [
        "connection",
        "proxy-connection",
        "keep-alive",
        "te",
        "trailer",
        "transfer-encoding",
        "upgrade",
        "proxy-authorization",
        "proxy-authenticate",
    ] {
        headers.remove(name);
    }
    if request {
        let forged: Vec<_> = headers
            .keys()
            .filter(|name| {
                let key = name.as_str();
                key.starts_with("x-forwarded-")
                    || matches!(
                        key,
                        "forwarded"
                            | "x-forwarded"
                            | "x-real-ip"
                            | "x-client-ip"
                            | "true-client-ip"
                            | "cf-connecting-ip"
                            | "x-original-url"
                            | "x-rewrite-url"
                    )
            })
            .cloned()
            .collect();
        for name in forged {
            headers.remove(name);
        }
    }
    if websocket {
        headers.insert(header::CONNECTION, HeaderValue::from_static("Upgrade"));
        headers.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    }
    Ok(websocket)
}

async fn verified_connect(target: Listener) -> Result<TcpStream, StatusCode> {
    use StatusCode as S;
    let address = target.address;
    // A DHCP/interface change may race the discovery notification.
    if !if_addrs::get_if_addrs().is_ok_and(|interfaces| {
        interfaces
            .iter()
            .any(|i| i.is_oper_up() && i.ip() == address.ip())
    }) {
        return Err(S::SERVICE_UNAVAILABLE);
    }
    let socket = tokio::time::timeout(Duration::from_secs(5), TcpStream::connect(address))
        .await
        .map_err(|_| S::BAD_GATEWAY)?
        .map_err(|_| S::BAD_GATEWAY)?;
    let client = socket.local_addr().map_err(|_| S::BAD_GATEWAY)?;
    // The acceptor may not yet have dequeued this TCP connection. Wait for
    // ownership evidence on the SAME socket. No HTTP bytes have been sent.
    for delay in [0, 10, 40, 100] {
        if delay > 0 {
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }
        let verified = tokio::task::spawn_blocking(move || {
            Sockets::read(Some(address.port())).is_some_and(|s| s.accepted(target, client))
        })
        .await
        .unwrap_or(false);
        if verified {
            socket.set_nodelay(true).map_err(|_| S::BAD_GATEWAY)?;
            return Ok(socket);
        }
    }
    Err(S::SERVICE_UNAVAILABLE)
}

async fn forward(
    mut request: Request,
    routes: &Routes,
    name: &str,
    target: Listener,
) -> Result<Response, StatusCode> {
    use StatusCode as S;
    let websocket = clean(request.headers_mut(), true).map_err(|_| S::BAD_REQUEST)?;
    if websocket
        && (request.method() != Method::GET
            || request.version() != Version::HTTP_11
            || !request.headers().contains_key(header::SEC_WEBSOCKET_KEY)
            || request
                .headers()
                .get(header::SEC_WEBSOCKET_VERSION)
                .is_none_or(|v| v != "13"))
    {
        return Err(S::BAD_REQUEST);
    }
    let client_upgrade = websocket.then(|| upgrade::on(&mut request));
    *request.version_mut() = Version::HTTP_11;
    request.extensions_mut().clear();
    let socket = verified_connect(target).await?;
    if routes.has_changed().is_err()
        || routes.borrow().destination(name) != Destination::Proxy(target)
    {
        return Err(S::SERVICE_UNAVAILABLE);
    }
    // One connection and a single send. Never replay a control request.
    let (mut sender, connection) = http1::handshake(TokioIo::new(socket))
        .await
        .map_err(|_| S::BAD_GATEWAY)?;
    tokio::spawn(connection.with_upgrades());
    let mut response = sender
        .send_request(request)
        .await
        .map_err(|_| S::BAD_GATEWAY)?;
    let upgraded = clean(response.headers_mut(), false).map_err(|_| S::BAD_GATEWAY)?;
    if response.status() == S::SWITCHING_PROTOCOLS {
        let client = client_upgrade.filter(|_| upgraded).ok_or(S::BAD_GATEWAY)?;
        let server = upgrade::on(&mut response);
        tokio::spawn(async move {
            if let Ok((downstream, upstream)) = tokio::try_join!(client, server) {
                tunnel(TokioIo::new(downstream), TokioIo::new(upstream)).await;
            }
        });
    } else if upgraded {
        return Err(S::BAD_GATEWAY);
    }
    Ok(response.map(Body::new))
}

// End both halves at the first EOF or error. No protocol-level heartbeat,
// reconnect, or wait for an indefinitely active reverse stream.
async fn tunnel(a: impl AsyncRead + AsyncWrite + Unpin, b: impl AsyncRead + AsyncWrite + Unpin) {
    let (mut ar, mut aw) = tokio::io::split(a);
    let (mut br, mut bw) = tokio::io::split(b);
    tokio::select! {
        _=tokio::io::copy(&mut ar,&mut bw)=>{},
        _=tokio::io::copy(&mut br,&mut aw)=>{},
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};

    #[test]
    fn host_is_exact_and_kept_for_upstream() {
        let mut req = Request::new(Body::empty());
        assert_eq!(host(&req), None);
        req.headers_mut()
            .insert(header::HOST, "Demo.local:80".parse().unwrap());
        assert_eq!(host(&req).as_deref(), Some("demo.local"));
        assert_eq!(req.headers()[header::HOST], "Demo.local:80");
        req.headers_mut()
            .append(header::HOST, "demo.local".parse().unwrap());
        assert_eq!(host(&req), None);
        for value in [
            "user@demo.local",
            "demo.local:23",
            "demo.local/",
            "a..local",
        ] {
            req.headers_mut()
                .insert(header::HOST, value.parse().unwrap());
            assert_eq!(host(&req), None);
        }
    }

    #[test]
    fn protect_original_headers_and_upgrade() {
        let mut h = HeaderMap::new();
        for key in [
            "forwarded",
            "x-real-ip",
            "x-forwarded-host",
            "x-forwarded-for",
            "x-forwarded-proto",
            "x-private",
        ] {
            h.insert(key, "untrusted".parse().unwrap());
        }
        h.insert("connection", "x-private, Upgrade".parse().unwrap());
        h.insert("upgrade", "websocket".parse().unwrap());
        h.insert("host", "box.local".parse().unwrap());
        h.insert("origin", "http://box.local".parse().unwrap());
        assert_eq!(clean(&mut h, true), Ok(true));
        assert_eq!(h.len(), 4);
        assert_eq!(h["origin"], "http://box.local");
        h.insert("connection", "Origin".parse().unwrap());
        assert!(clean(&mut h, true).is_err());
    }

    #[tokio::test]
    async fn binary_tunnel_shuts_both_directions_on_eof() {
        for reverse in [false, true] {
            let (mut client, a) = duplex(1024);
            let (mut server, b) = duplex(1024);
            tokio::spawn(tunnel(a, b));
            if reverse {
                std::mem::swap(&mut client, &mut server);
            }
            let mut buffer = [0; 4];
            client.write_all(&[0, 255, 129, 17]).await.unwrap();
            server.read_exact(&mut buffer).await.unwrap();
            assert_eq!(buffer, [0, 255, 129, 17]);
            server.write_all(b"pong").await.unwrap();
            client.read_exact(&mut buffer).await.unwrap();
            assert_eq!(&buffer, b"pong");
            drop(client);
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(1), server.read(&mut buffer))
                    .await
                    .unwrap()
                    .unwrap(),
                0
            );
        }
    }
}
