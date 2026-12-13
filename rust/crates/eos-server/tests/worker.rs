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
            "fastapi_config_get" => (),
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
    for entry in std::fs::read_dir(web.join("assets")).unwrap() {
        let entry = entry.unwrap();
        files.push((
            format!("/assets/{}", entry.file_name().to_str().unwrap()),
            entry.path(),
        ));
    }
    for (path, file) in files {
        let mut connection = TcpStream::connect(address).await.unwrap();
        let request =
            format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
        connection.write_all(request.as_bytes()).await.unwrap();
        let mut response = Vec::new();
        connection.read_to_end(&mut response).await.unwrap();
        assert!(response.starts_with(b"HTTP/1.1 200 OK"));
        let start = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        assert_eq!(&response[start..], std::fs::read(file).unwrap());
    }
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
}
