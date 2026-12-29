//! Public, embedded site. No URL is resolved against the host filesystem.
use crate::{admin, auth, config, public, releases, store::*};
use axum::{
    Extension,
    extract::{ConnectInfo, State},
};
use axum::{
    Router,
    extract::Request,
    http::{HeaderValue, header},
    middleware::{self, Next},
    response::Response,
    routing::{get, put},
};
use axum_server::{
    accept::Accept,
    tls_rustls::{RustlsAcceptor, RustlsConfig},
};
use std::{io, net::SocketAddr, time::Duration};
use std::{
    net::TcpListener,
    sync::{Arc, Mutex},
};
use tower_layer::Layer;

// Keep a shutdown handle to the underlying socket, including for direct TLS.
// A body that Hyper stops polling cannot enforce its own deadline.
#[derive(Clone)]
pub struct Disconnect(Arc<std::net::TcpStream>);

impl Disconnect {
    pub fn close(&self) {
        let _ = self.0.shutdown(std::net::Shutdown::Both);
    }
}

#[derive(Clone)]
struct DownloadAcceptor;
impl<S> Accept<tokio::net::TcpStream, S> for DownloadAcceptor {
    type Stream = tokio::net::TcpStream;
    type Service = <Extension<Disconnect> as Layer<S>>::Service;
    type Future = std::future::Ready<io::Result<(Self::Stream, Self::Service)>>;

    fn accept(&self, stream: Self::Stream, service: S) -> Self::Future {
        std::future::ready((|| {
            let socket = stream.into_std()?;
            let close = Disconnect(Arc::new(socket.try_clone()?));
            Ok((
                Self::Stream::from_std(socket)?,
                Extension(close).layer(service),
            ))
        })())
    }
}

fn asset(mime: &'static str, body: &'static str) -> axum::routing::MethodRouter<Site> {
    get(move || async move { ([(header::CONTENT_TYPE, mime)], body) })
}

async fn remote(
    State(s): State<Site>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    mut req: Request,
    next: Next,
) -> Result<Response> {
    // Only credentials require a secure transport. IP attribution must never
    // grant or deny access, including for clients that connect directly.
    let path = req.uri().path();
    let protected = path == "/admin" || path.starts_with("/admin/") || path.starts_with("/api/");
    let peer = peer.ip().to_canonical();
    if protected
        && s.server.tls_cert.is_none()
        && !s
            .server
            .trusted_proxy
            .map_or_else(|| peer.is_loopback(), |proxy| peer == proxy.to_canonical())
    {
        return Err(DENIED);
    }
    let ip = s
        .proxy
        .read()
        .map(|policy| policy.resolve(peer, req.headers()))
        .unwrap_or_else(|_| crate::proxy::IpStatus::unavailable(peer));
    req.extensions_mut().insert(ip);
    Ok(next.run(req).await)
}

fn router(s: Site) -> Router {
    let management = admin::routes()
        .merge(releases::routes())
        .layer(Extension(auth::Mode::Admin))
        .layer(middleware::from_fn_with_state(s.clone(), auth::protect));
    Router::new()
        .route("/healthz", get(|| async { "ok\n" }))
        .route(
            "/admin",
            get(|| async { axum::response::Redirect::permanent("/admin/") }),
        )
        .route(
            "/admin/",
            get(|| async { axum::response::Html(include_str!("../web/admin/index.html")) }),
        )
        .route(
            "/assets/charts.js",
            asset(
                "text/javascript; charset=utf-8",
                include_str!("../web/admin/charts.js"),
            ),
        )
        .route(
            "/assets/admin.js",
            asset(
                "text/javascript; charset=utf-8",
                include_str!("../web/admin/admin.js"),
            ),
        )
        .route(
            "/assets/admin.css",
            asset(
                "text/css; charset=utf-8",
                include_str!("../web/admin/admin.css"),
            ),
        )
        .nest("/admin/api", management)
        .nest(
            "/api/v1",
            releases::routes()
                .route(
                    "/versions/{version}/channel",
                    put(crate::versions::classify),
                )
                .layer(Extension(auth::Mode::Api)),
        )
        .fallback(public::browse)
        .route(
            "/assets/download.css",
            asset(
                "text/css; charset=utf-8",
                include_str!("../web/public/download.css"),
            ),
        )
        .route(
            "/assets/download-i18n.js",
            asset(
                "text/javascript; charset=utf-8",
                include_str!("../web/public/download-i18n.js"),
            ),
        )
        .route(
            "/assets/dn7.svg",
            asset("image/svg+xml", include_str!("../web/public/dn7.svg")),
        )
        .route(
            "/assets/directory.svg",
            asset("image/svg+xml", include_str!("../web/public/directory.svg")),
        )
        .layer(middleware::from_fn_with_state(s.clone(), remote))
        // Public, credential-free reads. Keep them outside the transport gate
        // used by authenticated endpoints, including on plain HTTP mirrors.
        .route(
            "/api/v1/projects/{project}/resolve",
            get(crate::resolve::answer),
        )
        .route(
            "/api/v1/projects/{project}/resolve.sig",
            get(crate::resolve::answer),
        )
        .layer(middleware::from_fn(response_headers))
        .with_state(s)
}

async fn response_headers(req: Request, next: Next) -> Response {
    let mut response = next.run(req).await;
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(
        "default-src 'none'; img-src 'self' https:; connect-src 'self'; style-src 'self'; script-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'"
    ));
    response
}

pub async fn tls(c: &config::Server) -> io::Result<Option<RustlsConfig>> {
    if let (Some(cert), Some(key)) = (&c.tls_cert, &c.tls_key) {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        return Ok(Some(RustlsConfig::from_pem_file(cert, key).await?));
    }
    Ok(None)
}

pub async fn serve(
    server: config::Server,
    tls: Option<RustlsConfig>,
    direct: bool,
) -> io::Result<()> {
    let address = server.listen;
    let listener = TcpListener::bind(address)
        .map_err(|e| io::Error::new(e.kind(), format!("cannot bind {address} ({e})")))?;
    listener.set_nonblocking(true)?;
    let store = Store::open(&server.data_dir).map_err(|e| io::Error::other(e.1))?;
    let proxy = crate::proxy::Policy::load(&server)
        .map_err(|_| io::Error::other("invalid trusted proxy settings"))?;
    if direct {
        crate::initialize_if_needed(&store).map_err(|e| io::Error::other(e.1))?;
    }
    #[cfg(unix)]
    let shutdown = {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate())?;
        let mut interrupt = signal(SignalKind::interrupt())?;
        async move {
            tokio::select! {
                _ = term.recv() => (),
                _ = interrupt.recv() => (),
            }
        }
    };
    #[cfg(not(unix))]
    let shutdown = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    crate::resolve::invalidate_old_origin(
        &store,
        server.public_origin.as_deref().unwrap_or_default(),
    )
    .map_err(|e| io::Error::other(e.1))?;
    let readers = Readers::open(&store.root).map_err(|e| io::Error::other(e.1))?;
    let catalog = readers
        .run(public::Catalog::load)
        .map_err(|e| io::Error::other(e.1))?;
    let s = Site(Arc::new(Inner {
        catalog: arc_swap::ArcSwapOption::from_pointee(catalog),
        refresh: Default::default(),
        proxy: std::sync::RwLock::new(proxy),
        readers,
        store,
        server,
        traffic: Default::default(),
        passwords: tokio::sync::Semaphore::new(2),
        uploads: Default::default(),
        batches: Default::default(),
        logins: Mutex::default(),
    }));
    s.db(|db| crate::download::prune_ips(db, now()))
        .map_err(|e| io::Error::other(e.1))?;
    if crate::signing::renew(&s).is_err() {
        eprintln!("ALERT: pointer renewal failed at startup, administrator action may be required");
    }
    let app = router(s.clone()).into_make_service_with_connect_info::<SocketAddr>();
    let handle = axum_server::Handle::new();
    let stop = handle.clone();
    tokio::spawn(async move {
        shutdown.await;
        stop.graceful_shutdown(Some(Duration::from_secs(5)));
    });
    let cleaner = s.clone();
    let garbage = tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            if tokio::task::block_in_place(|| crate::quota::reclaim(&cleaner)).is_err() {
                eprintln!("artifact reclamation deferred");
            }
        }
    });
    let meter = s.clone();
    let task = tokio::spawn(async move {
        let mut last_prune = now();
        loop {
            tokio::time::sleep(Duration::from_secs(10)).await;
            if now() - last_prune >= 3600 {
                match meter.db(|db| crate::download::prune_ips(db, now())) {
                    Ok(()) => last_prune = now(),
                    Err(_) => eprintln!("cannot expire inactive IP digests"),
                }
            }
            if crate::signing::renew(&meter).is_err() {
                eprintln!("ALERT: cannot renew signed pointers");
            }
            if meter.catalog.load().is_none() && meter.refresh_catalog().is_err() {
                eprintln!("cannot refresh public catalog")
            }
            if meter.traffic.flush(&meter).is_err() {
                eprintln!("cannot persist traffic")
            }
        }
    });
    let scheme = if tls.is_some() { "https" } else { "http" };
    let address = format!("{scheme}://{}", listener.local_addr()?);
    println!("Listening on {address}");
    if direct {
        let origin = s.server.public_origin.as_deref().unwrap_or(&address);
        eprintln!("Admin console: {origin}/admin/");
    }
    let outcome = match tls {
        Some(c) => {
            axum_server::from_tcp(listener)?
                .acceptor(RustlsAcceptor::new(c).acceptor(DownloadAcceptor))
                .handle(handle)
                .serve(app)
                .await
        }
        None => {
            axum_server::from_tcp(listener)?
                .acceptor(DownloadAcceptor)
                .handle(handle)
                .serve(app)
                .await
        }
    };
    task.abort();
    garbage.abort();
    s.traffic
        .flush(&s)
        .map_err(|_| io::Error::other("cannot persist traffic"))?;
    outcome
}
