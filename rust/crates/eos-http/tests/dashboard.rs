//! Wattwerk's production files are served only at their exact paths.

use std::fs;
use std::path::PathBuf;

use eos_http::app::App;
use eos_http::dashboard;
use eos_http::request::Request;
use eos_http::response::Response;

struct Bundle(PathBuf);

impl Bundle {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("wattwerk-web-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let dir = Self(path);
        fs::create_dir(dir.0.join("assets")).unwrap();
        fs::write(dir.0.join("index.html"), "page").unwrap();
        dir
    }
}

impl Drop for Bundle {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

async fn get(app: &App, method: &str, path: &str) -> Response {
    app.handle(Request {
        method: method.into(),
        path: path.into(),
        ..Request::default()
    })
    .await
}

fn header(response: &Response, name: &str) -> Vec<u8> {
    response
        .headers
        .iter()
        .find(|(k, _)| k == name)
        .unwrap()
        .1
        .clone()
}

#[tokio::test(flavor = "current_thread")]
async fn files_are_snapshotted_at_startup() {
    let root = Bundle::new();
    assert!(dashboard::routes(&root.0).is_err());
    let assets = root.0.join("assets");
    fs::write(assets.join("index-ab_12.js"), "script").unwrap();
    fs::write(assets.join("app-cd.css"), "style").unwrap();
    fs::write(assets.join("font-ef.woff2"), [0, 255]).unwrap();
    // Distinct stand-ins isolate selection from the production compression round trip.
    fs::write(root.0.join("index.html.br"), "page-br").unwrap();
    fs::write(assets.join("index-ab_12.js.br"), "script-br").unwrap();
    fs::write(assets.join("index-ab_12.js.gz"), "script-gzip").unwrap();
    fs::write(assets.join("app-cd.css.gz"), "style-gzip").unwrap();
    for orphan in ["orphan.js.gz", "font-ef.woff2.br", "app-cd.css.gz.br"] {
        fs::write(assets.join(orphan), "invalid").unwrap();
        assert!(dashboard::routes(&root.0).is_err());
        fs::remove_file(assets.join(orphan)).unwrap();
    }
    fs::write(assets.join("{path}.js"), "unexpected").unwrap();
    assert!(dashboard::routes(&root.0).is_err());
    fs::remove_file(assets.join("{path}.js")).unwrap();
    let mut app = App::default();
    app.insert_front(dashboard::routes(&root.0).unwrap());
    drop(root);
    for path in ["/", "/index.html"] {
        let response = get(&app, "GET", path).await;
        assert_eq!(response.body, b"page");
        assert_eq!(header(&response, "cache-control"), b"no-cache");
        let head = get(&app, "HEAD", path).await;
        assert_eq!(head.status, 200);
        assert_eq!(head.headers, response.headers);
    }
    let script = get(&app, "GET", "/assets/index-ab_12.js").await;
    assert_eq!(script.body, b"script");
    assert_eq!(
        header(&script, "content-type"),
        b"text/javascript; charset=utf-8"
    );
    assert_eq!(
        header(&script, "cache-control"),
        b"public, max-age=31536000, immutable"
    );
    let font = get(&app, "GET", "/assets/font-ef.woff2").await;
    assert_eq!(font.body, [0, 255]);
    assert_eq!(header(&font, "content-type"), b"font/woff2");
    let css = get(&app, "GET", "/assets/app-cd.css").await;
    assert_eq!(header(&css, "content-type"), b"text/css; charset=utf-8");
    for (path, accept, coding, body) in [
        ("/", "gzip, br", "br", "page-br"),
        ("/index.html", "gzip", "", "page"),
        ("/assets/app-cd.css", "br, gzip", "gzip", "style-gzip"),
        ("/assets/index-ab_12.js", "gzip, BR", "br", "script-br"),
        (
            "/assets/index-ab_12.js",
            "br;q=0.1, gzip;q=0.8",
            "gzip",
            "script-gzip",
        ),
        ("/assets/index-ab_12.js", "br;q=0, *", "gzip", "script-gzip"),
        (
            "/assets/index-ab_12.js",
            "br;q=1.001, x-gzip;Q=0.001",
            "gzip",
            "script-gzip",
        ),
        (
            "/assets/index-ab_12.js",
            "*;q=0, identity;q=0.2",
            "",
            "script",
        ),
        ("/assets/index-ab_12.js", "br;q=0.1234", "", "script"),
        (
            "/assets/index-ab_12.js",
            "br;q=0.3, identity;q=1",
            "",
            "script",
        ),
        ("/assets/index-ab_12.js", "gzip;q=0, br;q=0", "", "script"),
        ("/assets/index-ab_12.js", "zstd", "", "script"),
        ("/assets/index-ab_12.js", "", "", "script"),
    ] {
        let request = Request {
            method: "GET".into(),
            path: path.into(),
            headers: vec![(b"accept-encoding".to_vec(), accept.as_bytes().to_vec())],
            ..Request::default()
        };
        let response = app.handle(request.clone()).await;
        assert_eq!(response.body, body.as_bytes(), "{accept}");
        assert_eq!(
            response.header("content-encoding").unwrap_or_default(),
            coding.as_bytes()
        );
        assert_eq!(header(&response, "vary"), b"Accept-Encoding");
        assert_eq!(
            header(&response, "content-length"),
            body.len().to_string().as_bytes()
        );
        let head = app
            .handle(Request {
                method: "HEAD".into(),
                ..request
            })
            .await;
        assert_eq!(response.headers, head.headers);
    }
    let refused = app
        .handle(Request {
            path: "/".into(),
            method: "GET".into(),
            headers: vec![(b"accept-encoding".to_vec(), b"br;q=0, *;q=0".to_vec())],
            ..Request::default()
        })
        .await;
    assert_eq!(refused.status, 406);
    assert_eq!(header(&refused, "vary"), b"Accept-Encoding");
    for path in [
        "/assets/other.js",
        "/assets/index-ab_12.js.br",
        "/index.html.br",
        "/assets/../index.html",
        "/v1/config",
    ] {
        assert_eq!(get(&app, "GET", path).await.status, 404);
    }
    assert_eq!(get(&app, "POST", "/").await.status, 405);
}
