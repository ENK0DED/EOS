//! Exercise dispatch to a thread-confined service through the production router.

use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::Mutex;

use eos_http::app::{App, HandlerResult, Reply};
use eos_http::eosredirect::{ServerSettings, SettingsSource};
use eos_http::eosroutes::RouteRow;
use eos_http::log::MemoryLog;
use eos_http::problem::HttpException;
use eos_http::request::Request;
use eos_http::response::Response;
use eos_http::wire::{self, ServerConfig};
use eos_server::worker::{Service, Worker};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

struct Store(Arc<Mutex<Vec<u8>>>);

impl Service for Store {
    fn health(&self) -> eos_server::worker::Probe {
        let data = self.0.clone();
        Arc::new(move || {
            Ok(Reply::Response(Response::new(
                200,
                data.lock().unwrap().clone(),
                None,
                &[],
            )))
        })
    }

    fn handle(&mut self, row: &'static RouteRow, request: Request) -> HandlerResult {
        match row.2 {
            "fastapi_config_put" => *self.0.lock().unwrap() = request.body,
            "fastapi_config_get" | "fastapi_prediction_series_get" => (),
            _ => return Err(HttpException::new(409, "unexpected operation").into()),
        }
        Ok(Reply::Response(Response::new(
            200,
            self.0.lock().unwrap().clone(),
            Some("application/json"),
            &[],
        )))
    }
}

async fn application(web: Option<&Path>) -> App {
    let owner = Worker::start(|| Ok(Store(Arc::default()))).await.unwrap();
    let settings: SettingsSource =
        Arc::new(|| ServerSettings::defaults(Arc::new(|| "127.0.0.1".into())));
    owner
        .app(Arc::new(MemoryLog::default()), &settings, web)
        .unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn initialization_errors_propagate() {
    let result = Worker::<Store>::start(|| Err(io::Error::other("no data directory"))).await;
    assert_eq!(result.err().unwrap().to_string(), "no data directory");
}

#[tokio::test(flavor = "current_thread")]
async fn mutations_and_reads_share_one_owner() {
    let app = application(None).await;
    let request = Request {
        path: "/v1/config".into(),
        method: "GET".into(),
        ..Request::default()
    };
    let update = Request {
        method: "PUT".into(),
        body: br#"{"value":42}"#.to_vec(),
        ..request.clone()
    };
    let response = app.handle(update).await;
    assert_eq!(response.status, 200);
    assert_eq!(app.handle(request).await.body, br#"{"value":42}"#);
    let response = app
        .handle(Request {
            method: "GET".into(),
            path: "/v1/health".into(),
            ..Request::default()
        })
        .await;
    assert_eq!(response.status, 200);
    assert_eq!(response.body, br#"{"value":42}"#);
}

#[tokio::test(flavor = "current_thread")]
async fn large_data_reads_negotiate_zstd_without_changing_the_stored_json() {
    let app = application(None).await;
    let request = Request {
        method: "GET".into(),
        path: "/v1/prediction/series".into(),
        headers: vec![
            (b"accept-encoding".to_vec(), b"br, gzip".to_vec()),
            (b"accept-encoding".to_vec(), b"Zstd".to_vec()),
        ],
        ..Request::default()
    };
    let config = Request {
        path: "/v1/config".into(),
        ..request.clone()
    };
    for data in [
        b"[]".to_vec(),
        format!("[{}0]", "42,".repeat(2000)).into_bytes(),
    ] {
        let update = app
            .handle(Request {
                method: "PUT".into(),
                body: data.clone(),
                ..config.clone()
            })
            .await;
        assert_eq!(update.body, data);
        assert_eq!(app.handle(config.clone()).await.body, data);
        let refused = app
            .handle(Request {
                headers: vec![(b"accept-encoding".to_vec(), b"br, *;q=0".to_vec())],
                ..request.clone()
            })
            .await;
        assert_eq!(refused.status, 406);
        assert_eq!(refused.header("vary").unwrap(), b"Accept-Encoding");
        let reply = app.handle(request.clone()).await;
        assert_eq!(reply.status, 200);
        if data == b"[]" {
            assert_eq!(reply.body, data);
            assert!(reply.header("content-encoding").is_none());
            continue;
        }
        assert_eq!(reply.header("content-encoding").unwrap(), b"zstd");
        assert_eq!(reply.header("vary").unwrap(), b"Accept-Encoding");
        assert_eq!(
            reply.header("content-length").unwrap(),
            reply.body.len().to_string().as_bytes()
        );
        assert!(reply.body.len() < data.len());
        assert_eq!(
            zstd::bulk::decompress(&reply.body, data.len()).unwrap(),
            data
        );
        for value in ["", "br, gzip", "zstd;q=0, *", "identity;q=1,zstd;q=0.5"] {
            let original = app
                .handle(Request {
                    headers: vec![(b"accept-encoding".to_vec(), value.as_bytes().to_vec())],
                    ..request.clone()
                })
                .await;
            assert_eq!(original.body, data);
            assert_eq!(original.header("vary").unwrap(), b"Accept-Encoding");
            assert!(original.header("content-encoding").is_none());
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn static_routes_stay_available_during_a_blocking_operation() {
    let owner = Worker::start(|| Ok(Store(Arc::default()))).await.unwrap();
    let settings: SettingsSource =
        Arc::new(|| ServerSettings::defaults(Arc::new(|| "127.0.0.1".into())));
    let app = owner
        .app(Arc::new(MemoryLog::default()), &settings, None)
        .unwrap();
    let (release, wait) = oneshot::channel();
    let (entered, started) = oneshot::channel();
    let job = tokio::spawn(async move {
        owner
            .call(move |_| {
                entered.send(()).unwrap();
                wait.blocking_recv().unwrap();
            })
            .await
            .unwrap()
    });
    started.await.unwrap();
    let response = app
        .handle(Request {
            path: "/docs".into(),
            method: "GET".into(),
            ..Request::default()
        })
        .await;
    assert_eq!(response.status, 200);
    let app = Arc::new(app);
    let request = Request {
        path: "/v1/config".into(),
        method: "GET".into(),
        ..Request::default()
    };
    // Poll once to enqueue the write, then simulate a disconnected caller.
    {
        let mut write = std::pin::pin!(app.handle(Request {
            method: "PUT".into(),
            body: b"42".to_vec(),
            ..request.clone()
        }));
        std::future::poll_fn(|cx| {
            assert!(write.as_mut().poll(cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
    }
    let mut reads = Vec::new();
    for _ in 0..12 {
        let app = Arc::clone(&app);
        let read = request.clone();
        reads.push(tokio::spawn(async move { app.handle(read).await }));
    }
    tokio::task::yield_now().await;
    let health = app.handle(Request {
        path: "/v1/health".into(),
        ..request
    });
    let response = tokio::time::timeout(std::time::Duration::from_millis(100), health)
        .await
        .unwrap();
    assert_eq!(response.status, 200);
    release.send(()).unwrap();
    job.await.unwrap();
    for read in reads {
        let response = read.await.unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.body, b"42");
    }
}

/// Run explicitly after the web build. Normal Rust tests require no JS toolchain.
#[tokio::test(flavor = "current_thread")]
#[ignore = "requires a production build in web/dist"]
async fn serve_production_bundle_on_loopback() {
    let web = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../web/dist");
    let app = Arc::new(application(Some(&web)).await);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (stop, stopped) = oneshot::channel();
    let server = tokio::spawn(wire::serve(
        app,
        listener,
        ServerConfig::default(),
        async move {
            stopped.await.unwrap();
        },
    ));
    let mut files = vec![("/".to_owned(), web.join("index.html"))];
    let mut connection = TcpStream::connect(address).await.unwrap();
    connection
        .write_all(b"HEAD / HTTP/1.1\r\nHost: localhost\r\nAccept-Encoding: br\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut head = String::new();
    connection.read_to_string(&mut head).await.unwrap();
    let length = web.join("index.html.br").metadata().unwrap().len();
    assert!(head.starts_with("HTTP/1.1 200 OK"));
    assert!(head.contains("content-encoding: br\r\n"));
    assert!(head.contains(&format!("content-length: {length}\r\n")));
    assert!(head.ends_with("\r\n\r\n"));
    for entry in std::fs::read_dir(web.join("assets")).unwrap() {
        let entry = entry.unwrap();
        if matches!(
            entry.path().extension().and_then(|s| s.to_str()),
            Some("br" | "gz")
        ) {
            continue;
        }
        files.push((
            format!("/assets/{}", entry.file_name().to_str().unwrap()),
            entry.path(),
        ));
    }
    for (path, file) in files {
        for (accept, coding, suffix) in [
            ("", "", ""),
            ("gzip", "gzip", "gz"),
            ("gzip, br", "br", "br"),
        ] {
            let compressed = !suffix.is_empty() && !path.ends_with(".woff2");
            let expected = if compressed {
                file.with_added_extension(suffix)
            } else {
                file.clone()
            };
            let mut connection = TcpStream::connect(address).await.unwrap();
            let request = format!(
                "GET {path} HTTP/1.1\r\nHost: localhost\r\nAccept-Encoding: {accept}\r\nConnection: close\r\n\r\n"
            );
            connection.write_all(request.as_bytes()).await.unwrap();
            let mut response = Vec::new();
            connection.read_to_end(&mut response).await.unwrap();
            let start = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
            let headers = std::str::from_utf8(&response[..start]).unwrap();
            assert!(headers.starts_with("HTTP/1.1 200 OK"));
            if compressed {
                assert!(headers.contains(&format!("content-encoding: {coding}\r\n")));
            } else {
                assert!(!headers.contains("content-encoding:"));
            }
            assert!(headers.contains("vary: Accept-Encoding\r\n"));
            assert_eq!(&response[start..], std::fs::read(expected).unwrap());
        }
    }
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
}
