//! Persistence for elecpriceresidualloaddata.py and elecpriceresidualloadengine.py.
//! Files contain little-endian arrays and a digest over the identity and payload.
//! Only complete files of the expected kind and version may enter the model.
use crate::{Error, Result, cal::Day, core::*, frame::Frame};
use eos_gbm::{
    HistGradientBoostingRegressor as Model,
    binning::BinMapper,
    predictor::{Node, TreePredictor},
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

pub(crate) const MAX_ROWS: usize = 120_000;
const FEATURES: usize = WEATHER_WIDTH + 6;

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::os(e.to_string())
    }
}

/// Why a file cannot be read, with the class of Python.
fn unreadable(e: std::io::Error) -> Error {
    let class = match e.kind() {
        ErrorKind::NotFound => "FileNotFoundError",
        ErrorKind::PermissionDenied => "PermissionError",
        _ => "OSError",
    };
    Error::new(class, e.to_string())
}

/// A regular file of at most `max` bytes.
pub(crate) fn read(path: &Path, max: usize) -> Result<Vec<u8>> {
    let too_long = || Error::value(format!("the file is longer than {max} bytes"));
    let meta = fs::symlink_metadata(path).map_err(unreadable)?;
    if !meta.is_file() {
        return Err(Error::value("not a regular file"));
    }
    if meta.len() > max as u64 {
        return Err(too_long());
    }
    let mut buf = Vec::new();
    File::open(path)
        .and_then(|file| file.take(max as u64 + 1).read_to_end(&mut buf))
        .map_err(unreadable)?;
    if buf.len() > max {
        return Err(too_long());
    }
    Ok(buf)
}

/// The checksum fits, but not the content: only a fault of this port writes that.
fn incomplete() -> Error {
    Error::value("the content of the file is incomplete")
}

pub(crate) fn atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?
    }
    let tmp = path.with_extension(format!(
        "{}.{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut f = File::create_new(&tmp)?;
    let result = f
        .write_all(bytes)
        .and_then(|()| f.sync_all())
        .and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    Ok(result?)
}

fn digest(name: &str, data: &[u8]) -> [u8; 32] {
    Sha256::new()
        .chain_update(b"EOS-RL1\0")
        .chain_update(name)
        .chain_update([0])
        .chain_update(data)
        .finalize()
        .into()
}

/// The model's own cache files below the provider folder.
#[derive(Clone, Debug)]
pub struct DataCache {
    /// Directory shared with the calibration policy and daily revisions.
    pub folder: std::path::PathBuf,
}

#[derive(Default)]
struct Encoder(Vec<u8>);
impl Encoder {
    fn int(&mut self, v: i64) {
        self.0.extend(v.to_le_bytes());
    }
    fn float(&mut self, v: f64) {
        self.0.extend(v.to_le_bytes());
    }
    fn array(&mut self, v: &[f64]) {
        for &x in v {
            self.float(x)
        }
    }
}
struct Reader<'a>(&'a [u8]);
impl Reader<'_> {
    fn int(&mut self) -> Option<i64> {
        let (bytes, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(i64::from_le_bytes(*bytes))
    }
    fn float(&mut self) -> Option<f64> {
        Some(f64::from_bits(self.int()? as u64))
    }
    fn size(&mut self, max: usize) -> Option<usize> {
        usize::try_from(self.int()?).ok().filter(|&n| n <= max)
    }
    fn array(&mut self, n: usize) -> Option<Vec<f64>> {
        if self.0.len() / 8 < n {
            return None;
        }
        (0..n).map(|_| self.float()).collect()
    }
    fn boolean(&mut self) -> Option<bool> {
        Some(self.size(1)? == 1)
    }
}

impl DataCache {
    /// Open a cache, creating the directory on the first write.
    pub fn new(folder: impl Into<std::path::PathBuf>) -> Self {
        Self {
            folder: folder.into(),
        }
    }
    fn save(&self, name: &str, mut bytes: Vec<u8>) -> Result<()> {
        bytes.extend(digest(name, &bytes));
        atomic(&self.folder.join(name), &bytes)
    }
    fn load(&self, name: &str, max: usize) -> Result<Vec<u8>> {
        let mut bytes = read(&self.folder.join(name), max + 32)?;
        let end = bytes.len().checked_sub(32);
        let Some(n) = end.filter(|&n| bytes[n..] == digest(name, &bytes[..n])) else {
            return Err(Error::value(
                "the checksum differs: the file is damaged or of another version",
            ));
        };
        bytes.truncate(n);
        Ok(bytes)
    }
    pub(crate) fn save_frame(&self, name: &str, frame: &Frame) -> Result<()> {
        if frame.len() > MAX_ROWS || frame.columns.iter().any(|c| c.len() != frame.len()) {
            return Err(Error::value("invalid cache frame"));
        }
        let mut out = Encoder::default();
        out.int(frame.len() as i64);
        for &t in &frame.index {
            out.int(t)
        }
        for col in &frame.columns {
            out.array(col)
        }
        self.save(name, out.0)
    }
    fn frame(&self, name: &str, width: usize) -> Option<Frame> {
        let bytes = self.load(name, 8 + 8 * (width + 1) * MAX_ROWS).ok()?;
        let mut r = Reader(&bytes);
        let n = r.size(MAX_ROWS)?;
        if r.0.len() != 8 * n * (width + 1) {
            return None;
        }
        let index: Vec<_> = (0..n).map(|_| r.int()).collect::<Option<_>>()?;
        if !crate::frame::is_strictly_increasing(&index)
            || index.iter().any(|&t| !crate::data::valid_time(t))
        {
            return None;
        }
        let columns = (0..width).map(|_| r.array(n)).collect::<Option<_>>()?;
        Some(Frame::new(index, columns))
    }
    /// Read all five hourly SMARD columns.
    pub fn load_smard(&self) -> Option<Frame> {
        self.frame("smard.rl", 5)
    }
    /// A partial collection of weather leads cannot be used.
    pub fn load_weather(&self) -> Option<Weather> {
        WEATHER_LEADS
            .into_iter()
            .map(|k| Some((k, self.frame(&format!("weather{k}.rl"), WEATHER_WIDTH)?)))
            .collect()
    }
    /// Store the fitted trees, preserving non-finite split thresholds.
    pub fn save_month(&self, stage: &StageA, month: Day) -> Result<()> {
        let mut b = Encoder::default();
        for lead in WEATHER_LEADS {
            for target in 0..4 {
                let Some(entry) = stage.models.get(&(month, lead, target)) else {
                    return Err(Error::value("incomplete model"));
                };
                b.int(i64::from(entry.is_some()));
                if let Some(model) = entry {
                    b.float(model.baseline_prediction);
                    for bins in &model.bin_mapper.bin_thresholds {
                        b.int(bins.len() as i64);
                        b.array(bins)
                    }
                    for tree in &model.predictors {
                        b.int(tree.nodes.len() as i64);
                        for n in &tree.nodes {
                            b.float(n.value);
                            b.int(n.count.into());
                            b.int(n.feature_idx as i64);
                            b.float(n.num_threshold);
                            b.int(n.missing_go_to_left.into());
                            b.int(n.left.into());
                            b.int(n.right.into());
                            b.float(n.gain);
                            b.int(n.depth.into());
                            b.int(n.is_leaf.into());
                            b.int(n.bin_threshold.into());
                        }
                    }
                }
            }
        }
        self.save(&format!("stage_a_{}.rl", month.year_month()), b.0)
    }
    /// Import only after validating every predictor. Strictly forward child
    /// references guarantee termination in eos-gbm's prediction loop.
    pub fn load_month(&self, stage: &mut StageA, month: Day) -> bool {
        self.read_month(stage, month).is_ok()
    }
    /// [`DataCache::load_month`] with the reason for a failure.
    pub(crate) fn read_month(&self, stage: &mut StageA, month: Day) -> Result<()> {
        if stage.has_month(month) {
            return Ok(());
        }
        let bytes = self.load(&format!("stage_a_{}.rl", month.year_month()), 32 << 20)?;
        let mut r = Reader(&bytes);
        let mut models = std::collections::BTreeMap::new();
        for lead in WEATHER_LEADS {
            for target in 0..4 {
                let model = match r.boolean() {
                    Some(false) => None,
                    Some(true) => Some(decode_model(&mut r).ok_or_else(incomplete)?),
                    None => return Err(incomplete()),
                };
                models.insert((month, lead, target), model);
            }
        }
        if !r.0.is_empty() {
            return Err(incomplete());
        }
        stage.import_month(models);
        Ok(())
    }
    /// Save complete historical issues, in issue order.
    pub fn save_records(&self, records: &[(String, ErrorRecord)]) -> Result<()> {
        let mut b = Encoder::default();
        b.int(records.len() as i64);
        for (day, rec) in records {
            b.int(Day::parse(day)?.epoch_days());
            for (_, v) in &rec.n {
                b.array(&v.e_r);
                b.array(&v.e_p)
            }
        }
        self.save(&format!("records_{BASIS_VERSION}.rl"), b.0)
    }
    /// Hour and occurrence keys are implied by the market days.
    ///
    /// # Errors
    ///
    /// Why the file cannot be read.
    pub fn load_records(&self) -> Result<Vec<(String, ErrorRecord)>> {
        let buf = self.load(&format!("records_{BASIS_VERSION}.rl"), 1 << 20)?;
        decode_records(&buf).ok_or_else(incomplete)
    }
    /// Whether there is no such file. One that cannot be read is not missing.
    pub(crate) fn missing(&self, name: &str) -> bool {
        std::fs::symlink_metadata(self.folder.join(name))
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    }
    pub(crate) fn archive(&self) -> Result<Vec<u8>> {
        self.load(&format!("calibration_{BASIS_VERSION}.rl"), 8 << 20)
    }
    pub(crate) fn save_archive(&self, buf: Vec<u8>) -> Result<()> {
        self.save(&format!("calibration_{BASIS_VERSION}.rl"), buf)
    }
}

fn decode_records(bytes: &[u8]) -> Option<Vec<(String, ErrorRecord)>> {
    let mut r = Reader(bytes);
    let mut records = Vec::new();
    for _ in 0..r.size(366)? {
        let day = Day::from_epoch_days(r.size(80_000)? as i64);
        let mut n = vec![];
        for lead in TARGET_DAYS {
            let hours = target_hours_of(day, lead);
            let (hour, occ) = hour_keys(&hours).into_iter().unzip();
            n.push((
                lead.to_string(),
                RecordDay {
                    hour,
                    occ,
                    e_r: r.array(hours.len())?,
                    e_p: r.array(hours.len())?,
                },
            ));
        }
        records.push((day.iso(), ErrorRecord { day: day.iso(), n }));
    }
    r.0.is_empty().then_some(records)
}

fn decode_model(r: &mut Reader<'_>) -> Option<Model> {
    let baseline_prediction = r.float()?;
    let mut bin_thresholds = vec![];
    let mut n_bins_non_missing = vec![];
    for _ in 0..FEATURES {
        let n = r.size(254)?;
        bin_thresholds.push(r.array(n)?);
        n_bins_non_missing.push(n as u32 + 1);
    }
    let mut predictors = vec![];
    for _ in 0..gbm_params().max_iter {
        let count = r.size(61)?;
        if count == 0 {
            return None;
        }
        let mut nodes = vec![];
        for i in 0..count {
            let node = Node {
                value: r.float()?,
                count: r.int()?.try_into().ok()?,
                feature_idx: r.size(FEATURES - 1)?,
                num_threshold: r.float()?,
                missing_go_to_left: r.boolean()?,
                left: r.size(count - 1)? as u32,
                right: r.size(count - 1)? as u32,
                gain: r.float()?,
                depth: r.size(60)? as u32,
                is_leaf: r.boolean()?,
                bin_threshold: r.int()?.try_into().ok()?,
            };
            if !node.is_leaf && (node.left as usize <= i || node.right as usize <= i) {
                return None;
            }
            nodes.push(node);
        }
        predictors.push(TreePredictor { nodes });
    }
    Some(Model {
        baseline_prediction,
        bin_mapper: BinMapper {
            bin_thresholds,
            n_bins_non_missing,
        },
        predictors,
    })
}
