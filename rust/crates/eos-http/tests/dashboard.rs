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
    for path in ["/assets/other.js", "/assets/../index.html", "/v1/config"] {
        assert_eq!(get(&app, "GET", path).await.status, 404);
    }
    assert_eq!(get(&app, "POST", "/").await.status, 405);
}
