//! Responses as Starlette 1.7 builds them: `Response`, `HTMLResponse`, `PlainTextResponse`,
//! `JSONResponse` and `RedirectResponse`, with the headers each one sets and their order.

use crate::pyurl;

/// A response: status, headers in the order sent, body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    /// The status code.
    pub status: u16,
    /// The headers, names in lower case as Starlette writes them, in order.
    pub headers: Vec<(String, Vec<u8>)>,
    /// The body. uvicorn does not send it for `HEAD`.
    pub body: Vec<u8>,
    /// uvicorn closes the connection after this response: the handler raised an
    /// exception that `ServerErrorMiddleware` answered and raised again.
    pub close: bool,
}

/// `starlette.responses.Response.charset`.
const CHARSET: &str = "utf-8";

impl Response {
    /// `Response(content=body, status_code=status, headers=headers, media_type=media_type)`.
    ///
    /// `init_headers`: the given headers with lower-case names first, then
    /// `content-length` (unless given, or the status is below 200, 204 or 304), then
    /// `content-type` (unless given), with `; charset=utf-8` for a `text/` type without a
    /// charset.
    pub fn new(
        status: u16,
        body: Vec<u8>,
        media_type: Option<&str>,
        headers: &[(&str, &str)],
    ) -> Self {
        let mut raw: Vec<(String, Vec<u8>)> = headers
            .iter()
            .map(|(name, value)| (name.to_ascii_lowercase(), latin1(value)))
            .collect();
        let has_length = raw.iter().any(|(name, _)| name == "content-length");
        let has_type = raw.iter().any(|(name, _)| name == "content-type");
        if !has_length && !(status < 200 || status == 204 || status == 304) {
            raw.push((
                "content-length".to_owned(),
                body.len().to_string().into_bytes(),
            ));
        }
        if let Some(media_type) = media_type
            && !has_type
        {
            let mut content_type = media_type.to_owned();
            if content_type.starts_with("text/")
                && !eos_time::pystr::lower(&content_type).contains("charset=")
            {
                content_type.push_str("; charset=");
                content_type.push_str(CHARSET);
            }
            raw.push(("content-type".to_owned(), latin1(&content_type)));
        }
        Self {
            status,
            headers: raw,
            body,
            close: false,
        }
    }

    /// `HTMLResponse(content, status_code)`: `text/html; charset=utf-8`.
    pub fn html(status: u16, content: &str) -> Self {
        Self::new(status, content.as_bytes().to_vec(), Some("text/html"), &[])
    }

    /// `PlainTextResponse(content, status_code)`.
    pub fn plain(status: u16, content: &str) -> Self {
        Self::new(status, content.as_bytes().to_vec(), Some("text/plain"), &[])
    }

    /// A `JSONResponse` whose content is already rendered (`JSONResponse.render`).
    pub fn json_bytes(status: u16, body: Vec<u8>, headers: &[(&str, &str)]) -> Self {
        Self::new(status, body, Some("application/json"), headers)
    }

    /// `RedirectResponse(url, status_code)`: an empty body, then the header `location`
    /// with `quote(url, safe=":/%#?=@[]!$&'()*+,;")`, set after `init_headers`.
    pub fn redirect(url: &str, status: u16) -> Self {
        let mut response = Self::new(status, Vec::new(), None, &[]);
        let location = pyurl::quote(url, ":/%#?=@[]!$&'()*+,;");
        response
            .headers
            .push(("location".to_owned(), location.into_bytes()));
        response
    }

    /// The first value of a header.
    pub fn header(&self, name: &str) -> Option<&[u8]> {
        self.headers
            .iter()
            .find(|(found, _)| found == name)
            .map(|(_, value)| value.as_slice())
    }
}

/// `str.encode("latin-1")` of a header text; a character beyond latin-1 raises
/// `UnicodeEncodeError` in Starlette, which no response of this application sends. It is
/// written as `?` here.
fn latin1(text: &str) -> Vec<u8> {
    text.chars()
        .map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?'))
        .collect()
}
