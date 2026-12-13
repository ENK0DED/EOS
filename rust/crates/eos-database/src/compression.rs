//! `DatabaseBackendABC.serialize_data` and `deserialize_data`
//! (`akkudoktoreos/core/databaseabc.py`): `gzip.compress` and `gzip.decompress` of
//! CPython 3.13 on zlib 1.3.1, the zlib CPython links (`zlib.ZLIB_RUNTIME_VERSION`).
//!
//! `gzip.compress` writes the time of the call into bytes 4 to 8 of the header
//! (`int(time.time())`, little-endian): the port takes that time as an argument. Every
//! other byte is that of the reference for the same data and level.

#![allow(unsafe_code)]

use std::ffi::{CStr, c_int, c_void};

use libz_sys as z;

use crate::error::{DbError, DbResult};

/// `zlib.MAX_WBITS`.
const MAX_WBITS: c_int = 15;
/// `DEF_MEM_LEVEL` of CPython's `zlibmodule.c`.
const DEF_MEM_LEVEL: c_int = 8;
/// The largest chunk zlib takes in one call (`UINT_MAX`).
const CHUNK: usize = u32::MAX as usize;
/// The first output buffer of CPython's `zlib` functions (`DEF_BUF_SIZE`).
const DEF_BUF_SIZE: usize = 16 * 1024;

unsafe extern "C" {
    fn calloc(count: usize, size: usize) -> *mut c_void;
    fn free(pointer: *mut c_void);
}

/// zlib's allocation (`zcalloc`).
///
/// # Safety
///
/// Called by zlib with its own arguments.
unsafe extern "C" fn zalloc(_opaque: z::voidpf, items: z::uInt, size: z::uInt) -> z::voidpf {
    // SAFETY: `calloc` of the C library takes any counts and returns null on failure.
    unsafe { calloc(items as usize, size as usize) }
}

/// zlib's release (`zcfree`).
///
/// # Safety
///
/// Called by zlib with a pointer `zalloc` returned.
unsafe extern "C" fn zfree(_opaque: z::voidpf, address: z::voidpf) {
    // SAFETY: `address` came from `calloc`.
    unsafe { free(address) }
}

/// A `z_stream` that does not move while zlib holds a pointer to it.
fn new_stream() -> Box<z::z_stream> {
    Box::new(z::z_stream {
        next_in: std::ptr::null_mut(),
        avail_in: 0,
        total_in: 0,
        next_out: std::ptr::null_mut(),
        avail_out: 0,
        total_out: 0,
        msg: std::ptr::null_mut(),
        state: std::ptr::null_mut(),
        zalloc,
        zfree,
        opaque: std::ptr::null_mut(),
        data_type: 0,
        adler: 0,
        reserved: 0,
    })
}

/// `zlib_error`: `Error <code> <what>: <message>` with zlib's message or the text
/// CPython has for the code.
fn zlib_error(stream: &z::z_stream, code: c_int, what: &str) -> DbError {
    let message = if stream.msg.is_null() {
        match code {
            z::Z_BUF_ERROR => Some("incomplete or truncated stream".to_owned()),
            z::Z_STREAM_ERROR => Some("inconsistent stream state".to_owned()),
            z::Z_DATA_ERROR => Some("invalid input data".to_owned()),
            _ => None,
        }
    } else {
        // SAFETY: zlib's messages are static NUL-terminated texts.
        let text = unsafe { CStr::from_ptr(stream.msg) };
        Some(text.to_string_lossy().chars().take(200).collect())
    };
    let message = if code == z::Z_VERSION_ERROR {
        Some("library version mismatch".to_owned())
    } else {
        message
    };
    match message {
        Some(message) => DbError::new("error", format!("Error {code} {what}: {message}")),
        None => DbError::new("error", format!("Error {code} {what}")),
    }
}

/// The version of the zlib this crate is built with (`zlibVersion()`).
pub fn zlib_version() -> String {
    // SAFETY: `zlibVersion` returns a static NUL-terminated text.
    unsafe { CStr::from_ptr(z::zlibVersion()) }
        .to_string_lossy()
        .into_owned()
}

/// `zlib.compress(data, level=level, wbits=wbits)`.
fn zlib_compress(data: &[u8], level: c_int, wbits: c_int) -> DbResult<Vec<u8>> {
    let mut stream = new_stream();
    // SAFETY: the stream is boxed, so it stays where zlib saw it; the version and size
    // are those of the headers libz-sys was built against.
    let code = unsafe {
        z::deflateInit2_(
            &raw mut *stream,
            level,
            z::Z_DEFLATED,
            wbits,
            DEF_MEM_LEVEL,
            z::Z_DEFAULT_STRATEGY,
            z::zlibVersion(),
            std::mem::size_of::<z::z_stream>() as c_int,
        )
    };
    match code {
        z::Z_OK => {}
        z::Z_MEM_ERROR => {
            return Err(DbError::new(
                "MemoryError",
                "Out of memory while compressing data",
            ));
        }
        z::Z_STREAM_ERROR => return Err(DbError::new("error", "Bad compression level")),
        other => {
            let error = zlib_error(&stream, other, "while compressing data");
            // SAFETY: the stream was initialized as far as zlib got.
            unsafe { z::deflateEnd(&raw mut *stream) };
            return Err(error);
        }
    }
    let mut out: Vec<u8> = Vec::with_capacity(DEF_BUF_SIZE);
    let mut rest = data;
    let result = loop {
        let chunk = rest.len().min(CHUNK);
        let (input, after) = rest.split_at(chunk);
        rest = after;
        let flush = if rest.is_empty() {
            z::Z_FINISH
        } else {
            z::Z_NO_FLUSH
        };
        stream.next_in = input.as_ptr().cast_mut();
        stream.avail_in = chunk as z::uInt;
        let mut code;
        loop {
            if out.len() == out.capacity() {
                out.reserve(out.capacity().max(DEF_BUF_SIZE));
            }
            let room = (out.capacity() - out.len()).min(CHUNK);
            // SAFETY: `room` bytes after the length are allocated; zlib writes at most
            // `avail_out` bytes there and the length grows by what it wrote.
            unsafe {
                stream.next_out = out.as_mut_ptr().add(out.len());
                stream.avail_out = room as z::uInt;
                code = z::deflate(&raw mut *stream, flush);
                let written = room - stream.avail_out as usize;
                out.set_len(out.len() + written);
            }
            if code == z::Z_STREAM_ERROR {
                break;
            }
            if stream.avail_out != 0 {
                break;
            }
        }
        if code == z::Z_STREAM_ERROR {
            break Err(zlib_error(&stream, code, "while compressing data"));
        }
        if flush == z::Z_FINISH {
            break if code == z::Z_STREAM_END {
                Ok(())
            } else {
                Err(zlib_error(&stream, code, "while finishing compression"))
            };
        }
    };
    // SAFETY: the stream was initialized.
    unsafe { z::deflateEnd(&raw mut *stream) };
    result.map(|()| out)
}

/// `gzip.compress(data, compresslevel=level, mtime=mtime)` (`mtime` is `time.time()`
/// of the reference).
///
/// # Errors
///
/// `zlib.error: Bad compression level` for a level zlib refuses, the `ValueError` and
/// `OverflowError` of `int(mtime)` for NaN and infinities, and `struct.error` for a time
/// before 1970 or after 2106.
pub fn gzip_compress(data: &[u8], level: i64, mtime: f64) -> DbResult<Vec<u8>> {
    let level = c_int::try_from(level).map_err(|_| {
        DbError::new(
            "OverflowError",
            if level < 0 {
                "signed integer is less than minimum"
            } else {
                "signed integer is greater than maximum"
            },
        )
    })?;
    let gzip_data = zlib_compress(data, level, 16 + MAX_WBITS)?;
    if mtime.is_nan() {
        return Err(DbError::value("cannot convert float NaN to integer"));
    }
    if mtime.is_infinite() {
        return Err(DbError::new(
            "OverflowError",
            "cannot convert float infinity to integer",
        ));
    }
    let seconds = mtime.trunc();
    if !(0.0..=4_294_967_295.0).contains(&seconds) {
        return Err(DbError::new(
            "error",
            "'L' format requires 0 <= number <= 4294967295",
        ));
    }
    let seconds = seconds as u32;
    let mut out = Vec::with_capacity(gzip_data.len());
    out.extend_from_slice(&gzip_data[..4]);
    out.extend_from_slice(&seconds.to_le_bytes());
    out.push(gzip_data[8]);
    out.push(255);
    out.extend_from_slice(&gzip_data[10..]);
    Ok(out)
}

/// `repr(b)` of a `bytes` object.
pub fn bytes_repr(data: &[u8]) -> String {
    let quote = if data.contains(&b'\'') && !data.contains(&b'"') {
        '"'
    } else {
        '\''
    };
    let mut text = String::from("b");
    text.push(quote);
    for &byte in data {
        match byte {
            b'\\' => text.push_str("\\\\"),
            b'\t' => text.push_str("\\t"),
            b'\n' => text.push_str("\\n"),
            b'\r' => text.push_str("\\r"),
            _ if char::from(byte) == quote => {
                text.push('\\');
                text.push(quote);
            }
            0x20..=0x7e => text.push(char::from(byte)),
            _ => text.push_str(&format!("\\x{byte:02x}")),
        }
    }
    text.push(quote);
    text
}

fn bad_gzip(message: impl Into<String>) -> DbError {
    DbError::new("BadGzipFile", message)
}

fn ended() -> DbError {
    DbError::new(
        "EOFError",
        "Compressed file ended before the end-of-stream marker was reached",
    )
}

/// `_read_gzip_header` over `data[position..]`: the position after the header, `None`
/// at the end of the data.
fn read_gzip_header(data: &[u8], mut position: usize) -> DbResult<Option<usize>> {
    let magic = &data[position..data.len().min(position + 2)];
    if magic.is_empty() {
        return Ok(None);
    }
    if magic != b"\x1f\x8b" {
        return Err(bad_gzip(format!(
            "Not a gzipped file ({})",
            bytes_repr(magic)
        )));
    }
    position += magic.len();
    let read_exact = |position: &mut usize, count: usize| -> DbResult<usize> {
        if data.len() - *position < count {
            return Err(ended());
        }
        let start = *position;
        *position += count;
        Ok(start)
    };
    let start = read_exact(&mut position, 8)?;
    let (method, flag) = (data[start], data[start + 1]);
    if method != 8 {
        return Err(bad_gzip("Unknown compression method"));
    }
    if flag & 4 != 0 {
        let start = read_exact(&mut position, 2)?;
        let extra = usize::from(u16::from_le_bytes([data[start], data[start + 1]]));
        read_exact(&mut position, extra)?;
    }
    for field in [8, 16] {
        if flag & field != 0 {
            while position < data.len() {
                position += 1;
                if data[position - 1] == 0 {
                    break;
                }
            }
        }
    }
    if flag & 2 != 0 {
        read_exact(&mut position, 2)?;
    }
    Ok(Some(position))
}

/// `zlib.decompressobj(wbits=-15).decompress(data)`: the output, whether the stream
/// ended (`eof`) and where the unused data starts.
fn raw_inflate(data: &[u8], limit: usize) -> DbResult<(Vec<u8>, bool, usize)> {
    let mut stream = new_stream();
    // SAFETY: as in `zlib_compress`.
    let code = unsafe {
        z::inflateInit2_(
            &raw mut *stream,
            -MAX_WBITS,
            z::zlibVersion(),
            std::mem::size_of::<z::z_stream>() as c_int,
        )
    };
    match code {
        z::Z_OK => {}
        z::Z_MEM_ERROR => {
            return Err(DbError::new(
                "MemoryError",
                "Can't allocate memory for decompression object",
            ));
        }
        other => {
            let error = zlib_error(&stream, other, "while creating decompression object");
            // SAFETY: the stream was initialized as far as zlib got.
            unsafe { z::inflateEnd(&raw mut *stream) };
            return Err(error);
        }
    }
    let mut out: Vec<u8> = Vec::with_capacity(DEF_BUF_SIZE);
    let mut consumed = 0;
    let mut code;
    loop {
        let chunk = (data.len() - consumed).min(CHUNK);
        stream.next_in = data[consumed..].as_ptr().cast_mut();
        stream.avail_in = chunk as z::uInt;
        loop {
            if out.len() == out.capacity() {
                out.reserve(out.capacity().max(DEF_BUF_SIZE));
            }
            let room = (out.capacity() - out.len()).min(CHUNK);
            // SAFETY: as in `zlib_compress`; zlib reads at most `avail_in` bytes.
            unsafe {
                stream.next_out = out.as_mut_ptr().add(out.len());
                stream.avail_out = room as z::uInt;
                code = z::inflate(&raw mut *stream, z::Z_SYNC_FLUSH);
                let written = room - stream.avail_out as usize;
                out.set_len(out.len() + written);
            }
            if out.len() > limit {
                break;
            }
            if !matches!(code, z::Z_OK | z::Z_BUF_ERROR | z::Z_STREAM_END) {
                break;
            }
            if stream.avail_out != 0 {
                break;
            }
        }
        consumed += chunk - stream.avail_in as usize;
        let left = data.len() - consumed;
        if out.len() > limit
            || !matches!(code, z::Z_OK | z::Z_BUF_ERROR)
            || left == 0
            || stream.avail_in != 0
        {
            break;
        }
    }
    let result = if out.len() > limit {
        Err(DbError::value("Decompressed record exceeds the size limit"))
    } else if code == z::Z_STREAM_END {
        Ok((out, true, consumed))
    } else if code == z::Z_OK || code == z::Z_BUF_ERROR {
        Ok((out, false, consumed))
    } else {
        Err(zlib_error(&stream, code, "while decompressing data"))
    };
    // SAFETY: the stream was initialized.
    unsafe { z::inflateEnd(&raw mut *stream) };
    result
}

/// `zlib.crc32(data)`.
fn crc32(data: &[u8]) -> u32 {
    let mut crc: z::uLong = 0;
    for chunk in data.chunks(CHUNK) {
        // SAFETY: zlib reads `chunk.len()` bytes of the chunk.
        crc = unsafe { z::crc32(crc, chunk.as_ptr(), chunk.len() as z::uInt) };
    }
    crc as u32
}

/// `gzip.decompress(data)`.
///
/// # Errors
///
/// `BadGzipFile` (a subclass of `OSError`) for a member that is no gzip member or whose
/// check fails, `EOFError` for a member that ends early and `zlib.error` for a deflate
/// stream zlib refuses.
pub fn gzip_decompress(data: &[u8]) -> DbResult<Vec<u8>> {
    gzip_decompress_limited(data, usize::MAX)
}

/// Decompress a stored record with a budget shared across all gzip members.
///
/// # Errors
/// As `gzip_decompress`, plus `ValueError` if the output exceeds `limit` bytes.
pub fn gzip_decompress_limited(data: &[u8], limit: usize) -> DbResult<Vec<u8>> {
    let mut members: Vec<u8> = Vec::new();
    // Every next member starts in the unused data of the one before: a suffix of `data`.
    let mut position = 0;
    loop {
        let rest = &data[position..];
        let Some(start) = read_gzip_header(rest, 0)? else {
            return Ok(members);
        };
        let (decompressed, eof, used) = raw_inflate(&rest[start..], limit - members.len())?;
        let unused = &rest[start + used..];
        if !eof || unused.len() < 8 {
            return Err(ended());
        }
        let crc = u32::from_le_bytes([unused[0], unused[1], unused[2], unused[3]]);
        let length = u32::from_le_bytes([unused[4], unused[5], unused[6], unused[7]]);
        if crc != crc32(&decompressed) {
            return Err(bad_gzip("CRC check failed"));
        }
        if length != (decompressed.len() as u64 & 0xffff_ffff) as u32 {
            return Err(bad_gzip("Incorrect length of data produced"));
        }
        members.extend_from_slice(&decompressed);
        let after = &unused[8..];
        let skip = after.iter().take_while(|&&byte| byte == 0).count();
        position = data.len() - after.len() + skip;
    }
}

/// `serialize_data`: `gzip.compress(data, compresslevel=level)` where `level > 0`
/// (`compression`), the data itself otherwise.
///
/// # Errors
///
/// The errors of [`gzip_compress`].
pub fn serialize_data(data: &[u8], level: i64, mtime: f64) -> DbResult<Vec<u8>> {
    if level > 0 {
        return gzip_compress(data, level, mtime);
    }
    Ok(data.to_vec())
}

/// `deserialize_data`: data that starts with the gzip magic is decompressed; where
/// `gzip.decompress` raises `BadGzipFile` the data itself is returned.
///
/// # Errors
///
/// `EOFError` and `zlib.error` of [`gzip_decompress`], which the reference does not catch.
pub fn deserialize_data(data: &[u8]) -> DbResult<Vec<u8>> {
    if data.len() >= 2 && data[..2] == *b"\x1f\x8b" {
        match gzip_decompress(data) {
            Ok(raw) => return Ok(raw),
            Err(error) if error.class_name == "BadGzipFile" => {}
            Err(error) => return Err(error),
        }
    }
    Ok(data.to_vec())
}
