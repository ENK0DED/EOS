//! The content decoders of urllib3 2.8.0 (`urllib3/response.py`): `DeflateDecoder`,
//! `GzipDecoder` and `MultiDecoder`, and the choice of `_get_decoder`.
//!
//! The reference has neither brotli nor zstandard: `br` and `zstd` are no content
//! encodings of urllib3 there, so a body labelled with them alone stays as it is, and in
//! a list of encodings (`gzip, br`) urllib3 gives each name other than `gzip` and
//! `x-gzip` a `DeflateDecoder`.

use crate::inflate::{Decompress, Wrap, ZlibError};

/// `max_length` of urllib3's decoders: below 0 no limit, 0 keeps the data for later.
pub type MaxLength = i64;

/// The encodings `HTTPResponse._init_decoder` decodes (`CONTENT_DECODERS`).
pub const CONTENT_DECODERS: [&str; 3] = ["gzip", "x-gzip", "deflate"];

/// `MultiDecoder.max_decode_links`.
const MAX_DECODE_LINKS: usize = 5;

/// `DeflateDecoder`: zlib first, raw deflate when the first call fails.
#[derive(Clone, Debug)]
pub struct DeflateDecoder {
    first_try: bool,
    first_try_data: Vec<u8>,
    unfed_data: Vec<u8>,
    obj: Decompress,
}

impl DeflateDecoder {
    fn new() -> Self {
        DeflateDecoder {
            first_try: true,
            first_try_data: Vec::new(),
            unfed_data: Vec::new(),
            obj: Decompress::new(Wrap::Zlib),
        }
    }

    fn decompress(&mut self, data: &[u8], max_length: MaxLength) -> Result<Vec<u8>, ZlibError> {
        let mut joined = std::mem::take(&mut self.unfed_data);
        joined.extend_from_slice(data);
        if self.obj.eof() {
            return Ok(Vec::new());
        }
        if joined.is_empty() && self.obj.unconsumed_tail().is_empty() {
            return Ok(joined);
        }
        let limit = match max_length {
            n if n < 0 => 0,
            0 => {
                self.unfed_data = joined;
                return Ok(Vec::new());
            }
            n => usize::try_from(n).unwrap_or(usize::MAX),
        };
        if !self.first_try {
            let mut input = self.obj.unconsumed_tail().to_vec();
            input.extend_from_slice(&joined);
            return self.obj.decompress(&input, limit);
        }
        self.first_try_data.extend_from_slice(&joined);
        match self.obj.decompress(&joined, limit) {
            Ok(decompressed) => {
                if !decompressed.is_empty() {
                    self.first_try = false;
                    self.first_try_data.clear();
                }
                Ok(decompressed)
            }
            Err(_) => {
                self.first_try = false;
                self.obj = Decompress::new(Wrap::Raw);
                let retry = std::mem::take(&mut self.first_try_data);
                self.decompress(&retry, max_length)
            }
        }
    }

    fn has_unconsumed_tail(&self) -> bool {
        !self.unfed_data.is_empty()
            || (!self.obj.unconsumed_tail().is_empty() && !self.first_try && !self.obj.eof())
    }

    fn flush(&mut self) -> Vec<u8> {
        self.obj.flush()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GzipState {
    FirstMember,
    OtherMembers,
    SwallowData,
}

/// `GzipDecoder`: gzip members one after the other; data after a broken later member is
/// ignored.
#[derive(Clone, Debug)]
pub struct GzipDecoder {
    obj: Decompress,
    state: GzipState,
    unconsumed_tail: Vec<u8>,
}

impl GzipDecoder {
    fn new() -> Self {
        GzipDecoder {
            obj: Decompress::new(Wrap::Gzip),
            state: GzipState::FirstMember,
            unconsumed_tail: Vec::new(),
        }
    }

    fn decompress(&mut self, data: &[u8], max_length: MaxLength) -> Result<Vec<u8>, ZlibError> {
        let mut ret = Vec::new();
        if self.state == GzipState::SwallowData {
            return Ok(ret);
        }
        if max_length == 0 {
            self.unconsumed_tail.extend_from_slice(data);
            return Ok(ret);
        }
        let mut input = self.unconsumed_tail.clone();
        input.extend_from_slice(data);
        if input.is_empty() && self.obj.eof() {
            return Ok(ret);
        }
        loop {
            let room = max_length.saturating_sub(i64::try_from(ret.len()).unwrap_or(i64::MAX));
            let limit = usize::try_from(room.max(0)).unwrap_or(usize::MAX);
            match self.obj.decompress(&input, limit) {
                Ok(out) => ret.extend_from_slice(&out),
                Err(error) => {
                    let previous = self.state;
                    self.state = GzipState::SwallowData;
                    self.unconsumed_tail.clear();
                    if previous == GzipState::OtherMembers {
                        return Ok(ret);
                    }
                    return Err(error);
                }
            }
            input = if self.obj.unconsumed_tail().is_empty() {
                self.obj.unused_data().to_vec()
            } else {
                self.obj.unconsumed_tail().to_vec()
            };
            self.unconsumed_tail = input.clone();
            if max_length > 0 && i64::try_from(ret.len()).unwrap_or(i64::MAX) >= max_length {
                break;
            }
            if input.is_empty() {
                return Ok(ret);
            }
            if !self.obj.eof() {
                // Not reached: input is left only at the output limit or after the end
                // of a member. urllib3 would call again with the same input.
                return Ok(ret);
            }
            self.state = GzipState::OtherMembers;
            self.obj = Decompress::new(Wrap::Gzip);
        }
        Ok(ret)
    }

    fn has_unconsumed_tail(&self) -> bool {
        !self.unconsumed_tail.is_empty()
    }

    fn flush(&mut self) -> Vec<u8> {
        self.obj.flush()
    }
}

/// A decoder of urllib3: `_get_decoder(mode)`.
#[derive(Clone, Debug)]
pub enum ContentDecoder {
    /// `DeflateDecoder`.
    Deflate(DeflateDecoder),
    /// `GzipDecoder`.
    Gzip(GzipDecoder),
    /// `MultiDecoder`: the decoders of a list of encodings, applied last first.
    Multi(Vec<ContentDecoder>),
}

impl ContentDecoder {
    /// `_get_decoder(mode)`.
    ///
    /// # Errors
    ///
    /// The text of urllib3's `DecodeError` for more than five encodings.
    pub fn for_mode(mode: &str) -> Result<ContentDecoder, String> {
        if mode.contains(',') {
            let encodings: Vec<&str> = mode.split(',').map(eos_time::pystr::strip).collect();
            if encodings.len() > MAX_DECODE_LINKS {
                return Err(format!(
                    "Too many content encodings in the chain: {} > {MAX_DECODE_LINKS}",
                    encodings.len()
                ));
            }
            return Ok(ContentDecoder::Multi(
                encodings.into_iter().map(ContentDecoder::single).collect(),
            ));
        }
        Ok(ContentDecoder::single(mode))
    }

    fn single(mode: &str) -> ContentDecoder {
        if mode == "gzip" || mode == "x-gzip" {
            ContentDecoder::Gzip(GzipDecoder::new())
        } else {
            ContentDecoder::Deflate(DeflateDecoder::new())
        }
    }

    /// `decompress(data, max_length)`.
    ///
    /// # Errors
    ///
    /// The `zlib.error` of a broken stream.
    pub fn decompress(&mut self, data: &[u8], max_length: MaxLength) -> Result<Vec<u8>, ZlibError> {
        match self {
            ContentDecoder::Deflate(d) => d.decompress(data, max_length),
            ContentDecoder::Gzip(d) => d.decompress(data, max_length),
            ContentDecoder::Multi(decoders) => {
                if max_length <= 0 {
                    let mut data = data.to_vec();
                    for d in decoders.iter_mut().rev() {
                        data = d.decompress(&data, -1)?;
                    }
                    return Ok(data);
                }
                let mut ret: Vec<u8> = Vec::new();
                let mut data = data.to_vec();
                loop {
                    let mut any_data = false;
                    for d in decoders.iter_mut().rev() {
                        let room =
                            max_length.saturating_sub(i64::try_from(ret.len()).unwrap_or(i64::MAX));
                        data = d.decompress(&data, room)?;
                        if !data.is_empty() {
                            any_data = true;
                        }
                    }
                    ret.extend_from_slice(&data);
                    if !any_data || i64::try_from(ret.len()).unwrap_or(i64::MAX) >= max_length {
                        return Ok(ret);
                    }
                    data = Vec::new();
                }
            }
        }
    }

    /// `has_unconsumed_tail`.
    pub fn has_unconsumed_tail(&self) -> bool {
        match self {
            ContentDecoder::Deflate(d) => d.has_unconsumed_tail(),
            ContentDecoder::Gzip(d) => d.has_unconsumed_tail(),
            ContentDecoder::Multi(decoders) => decoders.iter().any(Self::has_unconsumed_tail),
        }
    }

    /// `flush()`: of the first decoder for a `MultiDecoder`.
    pub fn flush(&mut self) -> Vec<u8> {
        match self {
            ContentDecoder::Deflate(d) => d.flush(),
            ContentDecoder::Gzip(d) => d.flush(),
            ContentDecoder::Multi(decoders) => decoders
                .first_mut()
                .map(ContentDecoder::flush)
                .unwrap_or_default(),
        }
    }
}
