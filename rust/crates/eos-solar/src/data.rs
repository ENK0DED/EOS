//! Offline inputs to pvlib/location.py, clearsky.py and prediction/pvforecastpvlib.py.

use eos_data::{DataError, Result};
use eos_pvlib::location::grid_cell;
use eos_pvlocal::pvlib::Databases;
use eos_weather::weatherabc::SkyData;
use miniz_oxide::inflate::decompress_to_vec_zlib_with_limit;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Check the packaged tables and a sky tile without warming the global
/// model cache or permanently caching an early startup failure.
#[must_use]
pub fn assets_ready() -> bool {
    directory().is_ok_and(|dir| {
        [
            "cec_modules.csv",
            "pvlib_modules.csv",
            "emhass_modules.csv",
            "cec_inverters.csv",
            "pvlib_inverters.csv",
            "emhass_inverters.csv",
            "sky-0-0.z",
        ]
        .iter()
        .all(|name| {
            File::open(dir.join(name))
                .and_then(|file| file.metadata())
                .is_ok_and(|m| m.is_file() && m.len() > 0)
        })
    })
}

fn directory() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("EOS_SOLAR_DATA") {
        return Ok(path.into());
    }
    let exe = std::env::current_exe().map_err(|e| DataError::runtime(e.to_string()))?;
    Ok(exe.with_file_name("solar"))
}

fn read(directory: &Path, name: &str, limit: usize) -> Result<Vec<u8>> {
    let path = directory.join(name);
    let error = |e| DataError::runtime(format!("Cannot read solar data {}: {e}", path.display()));
    if !path.metadata().map_err(error)?.is_file() {
        return Err(DataError::value(format!(
            "Expected a solar data file: {name}"
        )));
    }
    let mut bytes = Vec::new();
    File::open(&path)
        .map_err(error)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(error)?;
    if bytes.len() > limit {
        return Err(DataError::value(format!(
            "Oversized solar data file: {name}"
        )));
    }
    Ok(bytes)
}

// SAM parsing and merging assume the six trusted distribution inputs. In particular
// arbitrary CSV text can request a table with far more cells than input bytes.
fn load(directory: &Path) -> Result<Databases> {
    let csv = |name, expected: &str| {
        let bytes = read(directory, name, 7_000_000)?;
        if format!("{:x}", Sha256::digest(&bytes)) != expected {
            return Err(DataError::value(format!("Unexpected CEC source: {name}")));
        }
        String::from_utf8(bytes).map_err(|e| DataError::value(e.to_string()))
    };
    Databases::from_csv(
        [
            &csv(
                "cec_modules.csv",
                "434e10950ca1e163d6ffc954bc610e5ab61d537f878525abb7d01d5780db1430",
            )?,
            &csv(
                "pvlib_modules.csv",
                "a7c3b1ad3dabb5425368615c16322f2e35185fc416380b471c4e48dd545b1920",
            )?,
            &csv(
                "emhass_modules.csv",
                "7f7cf2954ae48fa0a4c3accba46ac47f281eef7a18490942e6b323c727be35d7",
            )?,
        ],
        [
            &csv(
                "cec_inverters.csv",
                "88d0482e6e37906a4521c8f1f5124d5a314e661ca0083e5a3403c72ca5598f18",
            )?,
            &csv(
                "pvlib_inverters.csv",
                "c192252f0d61204df58fb0df95514a2aa529d88b45a236db7f16737661d616d8",
            )?,
            &csv(
                "emhass_inverters.csv",
                "02878e9b24466997da466459feaf2a14540cf1fee23ec962603f9c6a1f2b75b6",
            )?,
        ],
    )
}

/// Current SAM, missing pvlib products and EMHASS additions, shared by all
/// consumers. Packaged inputs are immutable for the lifetime of the process.
pub fn databases() -> Result<&'static Databases> {
    static TABLES: OnceLock<Result<Databases>> = OnceLock::new();
    TABLES
        .get_or_init(|| load(&directory()?))
        .as_ref()
        .map_err(Clone::clone)
}

/// Module names in the order of the REST endpoint in server/eos.py.
pub fn modules() -> Result<&'static [String]> {
    Ok(databases()?.modules.names())
}

/// Inverter names in the order of the REST endpoint in server/eos.py.
pub fn inverters() -> Result<&'static [String]> {
    Ok(databases()?.inverters.names())
}

const ROWS: usize = 135;
const COLS: usize = 270;
const CELLS: usize = ROWS * COLS;
const SIZE: usize = CELLS * 13;

fn tile(bytes: &[u8]) -> Result<Vec<u8>> {
    decompress_to_vec_zlib_with_limit(bytes, SIZE)
        .ok()
        .filter(|data| data.len() == SIZE)
        .ok_or_else(|| DataError::value("Invalid solar grid tile"))
}

/// Raw altitude and twelve monthly Linke bytes at the pvlib grid cell.
pub fn sky(latitude: f64, longitude: f64) -> Result<SkyData> {
    let (row, col) = grid_cell(latitude, longitude).map_err(|e| DataError::value(e.to_string()))?;
    let name = format!("sky-{}-{}.z", row / ROWS, col / COLS);
    let data = tile(&read(&directory()?, &name, SIZE + 1024)?)?;
    let offset = (row % ROWS) * COLS + col % COLS;
    Ok(SkyData {
        altitude: data[offset],
        turbidity: std::array::from_fn(|m| data[(m + 1) * CELLS + offset]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_coordinates_and_corrupt_tiles() {
        assert!(sky(f64::NAN, 1.0).is_err());
        assert!(sky(-91.0, 0.0).is_err());
        assert!(sky(0.0, 181.0).is_err());
        assert!(tile(b"corrupt").is_err());
        assert!(tile(&miniz_oxide::deflate::compress_to_vec_zlib(b"short", 1)).is_err());
    }

    #[cfg(feature = "packaged-data")]
    #[test]
    fn every_tile_matches_the_pinned_grids_in_layer_order() -> Result<()> {
        let dir = directory()?;
        let mut digest = Sha256::new();
        for row in 0..16 {
            for col in 0..16 {
                let name = format!("sky-{row}-{col}.z");
                digest.update(tile(&read(&dir, &name, SIZE + 1024)?)?);
            }
        }
        assert_eq!(
            format!("{:x}", digest.finalize()),
            "f06976eb5f3606d0fed369b4a5d2dc4cbc5b86896bab3d79f8d86aec6bd4946c"
        );
        Ok(())
    }

    #[cfg(feature = "packaged-data")]
    #[test]
    fn pinned_hdf_cells_include_grid_edges_and_missing_altitude() {
        for (lat, lon, alt, months) in [
            (
                90.,
                -180.,
                255,
                [38, 38, 38, 40, 41, 41, 42, 42, 40, 39, 38, 38],
            ),
            (
                -90.,
                180.,
                255,
                [27, 34, 27, 27, 27, 27, 27, 27, 27, 27, 27, 34],
            ),
            (
                52.52,
                13.405,
                18,
                [54, 54, 81, 74, 77, 76, 79, 75, 80, 72, 58, 53],
            ),
            (
                0.,
                0.,
                255,
                [72, 78, 80, 78, 72, 73, 67, 67, 77, 77, 76, 75],
            ),
            (
                -33.9,
                151.2,
                16,
                [63, 57, 56, 53, 52, 49, 50, 53, 54, 57, 54, 57],
            ),
            (
                27.99,
                86.92,
                226,
                [35, 40, 46, 49, 56, 60, 67, 74, 58, 52, 40, 40],
            ),
        ] {
            let cell = sky(lat, lon).unwrap();
            assert_eq!((cell.altitude, cell.turbidity), (alt, months));
        }
    }

    #[cfg(feature = "packaged-data")]
    #[test]
    fn both_rest_lists_match_every_python_column_in_order() {
        let hash = |names: &[String]| format!("{:x}", Sha256::digest(names.join("\n")));
        assert_eq!(modules().unwrap().len(), 40553);
        assert_eq!(inverters().unwrap().len(), 5614);
        assert_eq!(
            hash(modules().unwrap()),
            "a80449e457f2993c7e39a57a152c8546e4dfbd4fb689e3a57592103514cedd17"
        );
        assert_eq!(
            hash(inverters().unwrap()),
            "572ac988a488bcf1348ed2ada7795c6880197705b5fead2fff0f0ea4c2c612f4"
        );
        let tables = databases().unwrap();
        assert_eq!(
            tables
                .modules
                .get("Huasun_HS_182_B108_DSN440")
                .unwrap()
                .unwrap()
                .number("STC"),
            440.
        );
        assert_eq!(
            tables
                .inverters
                .get("Fox_ESS__KH_KA10")
                .unwrap()
                .unwrap()
                .number("Paco"),
            10500.
        );
    }
}
