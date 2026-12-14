//! Shared HTTP policy for bulk measurement and prediction operations.
use crate::{
    app::{HandlerResult, Reply},
    problem::{EosProblem, Raised},
    request::Request,
    response::Response,
};

/// Prepare a receipt or a bounded response before mutating a sequence.
///
/// # Errors
/// Projection, size and encoding errors must abort the deletion.
pub fn deletion<T>(
    request: &Request,
    title: &str,
    project: impl FnOnce(usize) -> Result<Option<T>, Raised>,
    encode: impl FnOnce(T) -> HandlerResult,
) -> HandlerResult {
    if request.header("prefer").as_deref() == Some("return=minimal") {
        return Ok(Reply::Response(Response::json_bytes(
            200,
            br#"{"deleted":true}"#.to_vec(),
            &[("preference-applied", "return=minimal")],
        )));
    }
    const MAX_VALUES: usize = 500_000;
    let limit = request
        .range_response_limit
        .unwrap_or(MAX_VALUES)
        .min(MAX_VALUES);
    let remaining = project(limit)?.ok_or_else(|| {
        EosProblem::new(
            413,
            title,
            &format!("More than {limit} values would remain. Retry with Prefer: return=minimal."),
        )
    })?;
    encode(remaining)
}

/// Check a dashboard import against the destination selected on the worker.
///
/// # Errors
/// Returns 422 if the requested column cannot be written.
pub fn check_column(
    request: &Request,
    title: &str,
    writable: impl FnOnce(&str) -> bool,
) -> Result<(), Raised> {
    if let Some(column) = request.header("x-wattwerk-column")
        && !writable(&column)
    {
        return Err(EosProblem::new(
            422,
            title,
            "Column is not writable for this destination. Check the key and selected provider.",
        )
        .into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn oversized_projection_is_rejected_and_minimal_skips_it() {
        let mut request = Request::default();
        assert!(
            deletion(
                &request,
                "delete",
                |limit| {
                    assert_eq!(limit, 500_000);
                    Ok(None::<()>)
                },
                |_| panic!("cannot encode overflow")
            )
            .is_err()
        );
        request
            .headers
            .push((b"prefer".to_vec(), b"return=minimal".to_vec()));
        assert!(
            deletion::<()>(
                &request,
                "delete",
                |_| panic!("unexpected projection"),
                |_| panic!("unexpected encoding")
            )
            .is_ok()
        );
    }
}
