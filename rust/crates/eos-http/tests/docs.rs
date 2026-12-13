//! The recorded bytes of the documentation routes are those of the case `a/docs`.

mod common;

#[test]
fn documentation_bytes_are_the_recorded_ones() {
    let case = common::json(&common::parity_rest().join("golden/a/docs.json"));
    let wanted = [
        ("/openapi.json", eos_http::docs::OPENAPI_JSON),
        ("/docs", eos_http::docs::DOCS_HTML),
        ("/redoc", eos_http::docs::REDOC_HTML),
        (
            "/docs/oauth2-redirect",
            eos_http::docs::OAUTH2_REDIRECT_HTML,
        ),
    ];
    for (target, bytes) in wanted {
        let exchange = case["exchanges"]
            .as_array()
            .and_then(|exchanges| {
                exchanges.iter().find(|exchange| {
                    exchange["request"]["method"] == "GET"
                        && exchange["request"]["target"] == target
                })
            })
            .unwrap_or_else(|| panic!("no GET {target} in a/docs"));
        assert_eq!(
            common::case_body(&exchange["response"]["body"]),
            bytes,
            "body of {target}"
        );
    }
}
