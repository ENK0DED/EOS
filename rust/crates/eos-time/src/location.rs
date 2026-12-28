//! `tzfpy.get_tz(lng, lat)` of tzfpy 2.2.0: `tzf_rs::DefaultFinder::get_tz_name`.
//!
//! The PyPI wheel of tzfpy 2.2.0 is built with its default feature `lite`: a global
//! `tzf_rs::DefaultFinder::new()` (tzf-rs 2.3.1, its bundled data tzf-dist 0.0.2026-f-fix1,
//! geometry-rs 0.5.1, the versions of tzfpy's `Cargo.lock`). The port uses the same
//! crates at the same versions (pinned with `=` in the workspace), so it runs the same
//! code on the same data.

use std::sync::LazyLock;

use tzf_rs::DefaultFinder;

static FINDER: LazyLock<DefaultFinder> = LazyLock::new(DefaultFinder::new);

/// `tzfpy.get_tz(lng, lat)`: the zone name at a point, `""` where there is none.
pub fn get_tz(lng: f64, lat: f64) -> String {
    FINDER.get_tz_name(lng, lat).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cities() {
        assert_eq!(get_tz(13.405, 52.52), "Europe/Berlin");
        assert_eq!(get_tz(-74.006, 40.7128), "America/New_York");
    }
}
