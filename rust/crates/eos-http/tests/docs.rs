//! The native document extends the reference. The documentation UI stays byte-exact.

mod common;

#[test]
fn documentation_pages_are_the_recorded_ones() {
    let case = common::json(&common::parity_rest().join("golden/a/docs.json"));
    let wanted = [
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

#[test]
fn native_document_includes_supported_storage_and_models() {
    let doc: serde_json::Value = serde_json::from_slice(eos_http::docs::OPENAPI_JSON).unwrap();
    let schemas = &doc["components"]["schemas"];
    for mode in ["Input", "Output"] {
        let options = &schemas[format!("DatabaseCommonSettings-{mode}")]["properties"]["provider"];
        assert_eq!(
            options["anyOf"][0]["enum"],
            serde_json::json!(["SQLite", "NoDB"])
        );
    }
    for path in ["/v1/models", "/v1/homeassistant/home"] {
        assert!(doc["paths"][path]["get"].is_object(), "{path}");
    }
    assert!(doc["paths"]["/v1/models/{id}/{action}"]["post"].is_object());
}
