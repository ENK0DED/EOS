//! Routing as Starlette 1.7 and FastAPI 0.162 do it for this application.
//!
//! A route path is compiled as `starlette.routing.compile_path` does: literal text and
//! parameters `{name}` (convertor `str`, pattern `[^/]+`) and `{name:path}` (pattern `.*`),
//! anchored `^...$`. The patterns are matched with the semantics of Python's `re` on the
//! decoded path: `.` does not match a newline, `[^/]` does, and `$` also matches before
//! a newline at the very end, so that `/v1/health%0A` is the health route and
//! `/a%0Ab` matches no catch-all route. Greedy parameters backtrack as `re` does.
//!
//! The router tries the routes in the order they were added (FastAPI's included routers
//! are flattened in place, which gives the same first full and first partial match): the
//! first full match (path and method) handles the request; else the first partial match
//! (path only) answers 405; else, for a path other than `/`, the path with a trailing
//! slash added or removed is tried (`redirect_slashes`) and a match of any kind
//! redirects with 307; else 404.

use crate::pyurl;
use crate::request::Request;

/// A convertor of a path parameter (`starlette.convertors`). The application uses `str`
/// and `path`; the others are refused when the route is added.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Convertor {
    /// `[^/]+`.
    Str,
    /// `.*`.
    Path,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Literal(Vec<char>),
    Param(String, Convertor),
}

/// A compiled route path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathPattern {
    parts: Vec<Part>,
}

/// An error in a route path: what `compile_path` raises.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteError(pub String);

impl std::fmt::Display for RouteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RouteError {}

/// `PARAM_REGEX = re.compile("{([a-zA-Z_][a-zA-Z0-9_]*)(:[a-zA-Z_][a-zA-Z0-9_]*)?}")`
/// at `text[at..]`: the name, the convertor and the end.
fn param_at(text: &[char], at: usize) -> Option<(String, Option<String>, usize)> {
    let is_start = |c: char| c.is_ascii_alphabetic() || c == '_';
    let is_rest = |c: char| c.is_ascii_alphanumeric() || c == '_';
    if text.get(at) != Some(&'{') {
        return None;
    }
    let mut index = at + 1;
    if !text.get(index).is_some_and(|&c| is_start(c)) {
        return None;
    }
    while text.get(index).is_some_and(|&c| is_rest(c)) {
        index += 1;
    }
    let name: String = text[at + 1..index].iter().collect();
    let mut convertor = None;
    if text.get(index) == Some(&':') {
        let start = index + 1;
        if !text.get(start).is_some_and(|&c| is_start(c)) {
            return None;
        }
        index = start;
        while text.get(index).is_some_and(|&c| is_rest(c)) {
            index += 1;
        }
        convertor = Some(text[start..index].iter().collect());
    }
    if text.get(index) != Some(&'}') {
        return None;
    }
    Some((name, convertor, index + 1))
}

impl PathPattern {
    /// `compile_path(path)`.
    ///
    /// # Errors
    ///
    /// A convertor the port does not offer (`int`, `float`, `uuid` are not used by the
    /// application) or one Starlette does not know, and a parameter name used twice.
    pub fn compile(path: &str) -> Result<Self, RouteError> {
        let text: Vec<char> = path.chars().collect();
        let mut parts = Vec::new();
        let mut literal = Vec::new();
        let mut names: Vec<String> = Vec::new();
        let mut index = 0;
        while index < text.len() {
            if let Some((name, convertor, end)) = param_at(&text, index) {
                let convertor = match convertor.as_deref() {
                    None | Some("str") => Convertor::Str,
                    Some("path") => Convertor::Path,
                    Some(other) => {
                        return Err(RouteError(format!("Unknown path convertor '{other}'")));
                    }
                };
                if names.contains(&name) {
                    return Err(RouteError(format!(
                        "Duplicated param name {name} at path {path}"
                    )));
                }
                if !literal.is_empty() {
                    parts.push(Part::Literal(std::mem::take(&mut literal)));
                }
                names.push(name.clone());
                parts.push(Part::Param(name, convertor));
                index = end;
            } else {
                literal.push(text[index]);
                index += 1;
            }
        }
        if !literal.is_empty() {
            parts.push(Part::Literal(literal));
        }
        Ok(Self { parts })
    }

    /// `path_regex.match(path)`: the parameters in the order of the path.
    pub fn matches(&self, path: &str) -> Option<Vec<(String, String)>> {
        let text: Vec<char> = path.chars().collect();
        let mut captures = Vec::new();
        if self.match_from(0, &text, 0, &mut captures) {
            Some(
                captures
                    .into_iter()
                    .map(|(name, start, end)| (name, text[start..end].iter().collect()))
                    .collect(),
            )
        } else {
            None
        }
    }

    /// `$` at `at`: the end, or a newline that is the last character.
    fn at_end(text: &[char], at: usize) -> bool {
        at == text.len() || (at + 1 == text.len() && text[at] == '\n')
    }

    fn match_from(
        &self,
        part: usize,
        text: &[char],
        at: usize,
        captures: &mut Vec<(String, usize, usize)>,
    ) -> bool {
        let Some(current) = self.parts.get(part) else {
            return Self::at_end(text, at);
        };
        match current {
            Part::Literal(literal) => {
                text.len() >= at + literal.len()
                    && text[at..at + literal.len()] == literal[..]
                    && self.match_from(part + 1, text, at + literal.len(), captures)
            }
            Part::Param(name, convertor) => {
                let allowed = |c: char| match convertor {
                    Convertor::Str => c != '/',
                    Convertor::Path => c != '\n',
                };
                let longest = text[at..].iter().take_while(|&&c| allowed(c)).count();
                let shortest = usize::from(*convertor == Convertor::Str);
                // Greedy: the longest run first, then shorter ones, as `re` backtracks.
                let mut length = longest;
                loop {
                    if length < shortest {
                        return false;
                    }
                    captures.push((name.clone(), at, at + length));
                    if self.match_from(part + 1, text, at + length, captures) {
                        return true;
                    }
                    captures.pop();
                    if length == 0 {
                        return false;
                    }
                    length -= 1;
                }
            }
        }
    }
}

/// The kind of a route, which decides `HEAD` and the methods named in `allow`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteKind {
    /// A FastAPI `APIRoute`: only its declared methods (no `HEAD` for `GET`).
    Api,
    /// A Starlette `Route` (the documentation routes): `GET` adds `HEAD`.
    Starlette,
}

/// What a route answers for a path and method.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Match {
    /// Neither path nor method.
    None,
    /// The path, not the method.
    Partial,
    /// Path and method.
    Full,
}

/// The routing part of a route.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteShape {
    /// The path as declared (`/v1/config/{path:path}`).
    pub path: String,
    /// The methods in the order Python iterates the set `route.methods`
    /// (`PYTHONHASHSEED=0`): the order of `allow`.
    pub methods: Vec<String>,
    /// The kind.
    pub kind: RouteKind,
    /// The compiled path.
    pub pattern: PathPattern,
}

impl RouteShape {
    /// A route shape. `methods` are given in the order of the Python set; for a Starlette
    /// route with `GET`, `HEAD` must be among them (as Starlette adds it).
    ///
    /// # Errors
    ///
    /// See [`PathPattern::compile`]; a Starlette route with `GET` but no `HEAD`.
    pub fn new(path: &str, methods: &[&str], kind: RouteKind) -> Result<Self, RouteError> {
        let methods: Vec<String> = methods
            .iter()
            .map(|method| method.to_ascii_uppercase())
            .collect();
        if kind == RouteKind::Starlette
            && methods.iter().any(|method| method == "GET")
            && !methods.iter().any(|method| method == "HEAD")
        {
            return Err(RouteError(format!(
                "the Starlette route {path} serves GET, so HEAD belongs to its methods"
            )));
        }
        Ok(Self {
            path: path.to_owned(),
            methods,
            kind,
            pattern: PathPattern::compile(path)?,
        })
    }

    /// `route.matches(scope)` for an HTTP request.
    pub fn matches(&self, path: &str, method: &str) -> (Match, Vec<(String, String)>) {
        match self.pattern.matches(path) {
            None => (Match::None, Vec::new()),
            Some(params) => {
                if self.methods.iter().any(|known| known == method) {
                    (Match::Full, params)
                } else {
                    (Match::Partial, params)
                }
            }
        }
    }

    /// The value of `allow` in the 405 of this route: `", ".join(self.methods)`.
    pub fn allow(&self) -> String {
        self.methods.join(", ")
    }
}

/// The outcome of routing one request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Routed {
    /// The route at this index takes the request, with its path parameters.
    Route(usize, Vec<(String, String)>),
    /// 405 of the route at this index (its first partial match).
    MethodNotAllowed(usize),
    /// 307 to this URL (`redirect_slashes`).
    Redirect(String),
    /// 404 (`Router.not_found`).
    NotFound,
}

/// `APIRouter.app` for an HTTP request over routes in their order.
pub fn route(routes: &[&RouteShape], request: &Request, redirect_slashes: bool) -> Routed {
    let mut partial = None;
    for (index, shape) in routes.iter().enumerate() {
        match shape.matches(&request.path, &request.method) {
            (Match::Full, params) => return Routed::Route(index, params),
            (Match::Partial, _) if partial.is_none() => partial = Some(index),
            _ => {}
        }
    }
    if let Some(index) = partial {
        return Routed::MethodNotAllowed(index);
    }
    if redirect_slashes && request.path != "/" {
        let mut redirected = request.clone();
        if request.path.ends_with('/') {
            redirected.path = request.path.trim_end_matches('/').to_owned();
        } else {
            redirected.path.push('/');
        }
        if routes
            .iter()
            .any(|shape| shape.matches(&redirected.path, &redirected.method).0 != Match::None)
        {
            return Routed::Redirect(redirected.url());
        }
    }
    Routed::NotFound
}

/// `quote` of a redirect target: what `RedirectResponse` writes for a URL (re-exported
/// for the handlers of `eos.py`).
pub fn quote_location(url: &str) -> String {
    pyurl::quote(url, ":/%#?=@[]!$&'()*+,;")
}
