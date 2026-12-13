//! The response of a request as `requests` hands it to a caller (`requests/models.py`,
//! `Response`).

use crate::headers::Headers;
use crate::prepare::PreparedRequest;

/// `requests.Response`.
#[derive(Clone, Debug, PartialEq)]
pub struct Response {
    /// `status_code`.
    pub status_code: u16,
    /// `reason`: the reason phrase as `http.client` decodes it (ISO-8859-1), stripped.
    pub reason: String,
    /// `headers`.
    pub headers: Headers,
    /// `url`: the URL of the request that got this response.
    pub url: String,
    /// `encoding`: from the `Content-Type` header (`get_encoding_from_headers`).
    pub encoding: Option<String>,
    /// `content`.
    pub content: Vec<u8>,
    /// `history`: the redirect responses before this one.
    pub history: Vec<Response>,
    /// `request`.
    pub request: PreparedRequest,
}
