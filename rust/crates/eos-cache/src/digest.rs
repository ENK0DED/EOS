//! The digests of `core/cache.py`: `hashlib.sha256(...).hexdigest()` of the file keys,
//! and `_get_func_code_hash`, the MD5 of what decides a function's result besides its
//! arguments.
//!
//! Rust has no bytecode: `_get_func_code_hash` is ported over an explicit description of
//! what Python feeds the digest ([`FuncDescription`], [`Code`], [`CodeValue`]). A Rust
//! caller of `cache_in_file` passes the hash of its own code (any text that changes when
//! the function's behaviour changes); a description recorded from Python gives the
//! hash of the Python function (`core/cache/digest/func_code_hash`).

use sha2::{Digest, Sha256};

use eos_coremodel::error::{PyError, PyResult};
use eos_time::pystr;

/// `hashlib.sha256(data).hexdigest()`.
#[must_use]
pub fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `hashlib.md5()` (RFC 1321), fed in parts.
#[derive(Debug, Clone)]
pub struct Md5 {
    state: [u32; 4],
    buffer: Vec<u8>,
    length: u64,
}

const S: [u32; 64] = [
    7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9,
    14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15,
    21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
];

const K: [u32; 64] = [
    0xd76a_a478,
    0xe8c7_b756,
    0x2420_70db,
    0xc1bd_ceee,
    0xf57c_0faf,
    0x4787_c62a,
    0xa830_4613,
    0xfd46_9501,
    0x6980_98d8,
    0x8b44_f7af,
    0xffff_5bb1,
    0x895c_d7be,
    0x6b90_1122,
    0xfd98_7193,
    0xa679_438e,
    0x49b4_0821,
    0xf61e_2562,
    0xc040_b340,
    0x265e_5a51,
    0xe9b6_c7aa,
    0xd62f_105d,
    0x0244_1453,
    0xd8a1_e681,
    0xe7d3_fbc8,
    0x21e1_cde6,
    0xc337_07d6,
    0xf4d5_0d87,
    0x455a_14ed,
    0xa9e3_e905,
    0xfcef_a3f8,
    0x676f_02d9,
    0x8d2a_4c8a,
    0xfffa_3942,
    0x8771_f681,
    0x6d9d_6122,
    0xfde5_380c,
    0xa4be_ea44,
    0x4bde_cfa9,
    0xf6bb_4b60,
    0xbebf_bc70,
    0x289b_7ec6,
    0xeaa1_27fa,
    0xd4ef_3085,
    0x0488_1d05,
    0xd9d4_d039,
    0xe6db_99e5,
    0x1fa2_7cf8,
    0xc4ac_5665,
    0xf429_2244,
    0x432a_ff97,
    0xab94_23a7,
    0xfc93_a039,
    0x655b_59c3,
    0x8f0c_cc92,
    0xffef_f47d,
    0x8584_5dd1,
    0x6fa8_7e4f,
    0xfe2c_e6e0,
    0xa301_4314,
    0x4e08_11a1,
    0xf753_7e82,
    0xbd3a_f235,
    0x2ad7_d2bb,
    0xeb86_d391,
];

impl Default for Md5 {
    fn default() -> Self {
        Self::new()
    }
}

impl Md5 {
    /// An empty digest.
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476],
            buffer: Vec::with_capacity(64),
            length: 0,
        }
    }

    fn block(&mut self, block: &[u8]) {
        let mut m = [0u32; 16];
        for (i, word) in m.iter_mut().enumerate() {
            *word = u32::from_le_bytes([
                block[4 * i],
                block[4 * i + 1],
                block[4 * i + 2],
                block[4 * i + 3],
            ]);
        }
        let [mut a, mut b, mut c, mut d] = self.state;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let rotated = a
                .wrapping_add(f)
                .wrapping_add(K[i])
                .wrapping_add(m[g])
                .rotate_left(S[i]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(rotated);
        }
        for (state, value) in self.state.iter_mut().zip([a, b, c, d]) {
            *state = state.wrapping_add(value);
        }
    }

    /// `digest.update(data)`.
    pub fn update(&mut self, data: &[u8]) {
        self.length = self.length.wrapping_add(data.len() as u64);
        self.buffer.extend_from_slice(data);
        let full = self.buffer.len() / 64 * 64;
        if full > 0 {
            let blocks: Vec<u8> = self.buffer.drain(..full).collect();
            for block in blocks.as_chunks::<64>().0 {
                self.block(block);
            }
        }
    }

    /// `digest.hexdigest()`.
    #[must_use]
    pub fn hexdigest(&self) -> String {
        let mut done = self.clone();
        let bits = self.length.wrapping_mul(8);
        let mut tail = vec![0x80u8];
        while (done.buffer.len() + tail.len()) % 64 != 56 {
            tail.push(0);
        }
        tail.extend_from_slice(&bits.to_le_bytes());
        let length = done.length;
        done.update(&tail);
        done.length = length;
        done.state
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}

/// A value `_update_value_digest` takes, as far as the digest sees it.
#[derive(Debug, Clone, PartialEq)]
pub enum CodeValue {
    /// A code object (a nested function's code among the constants).
    Code(Code),
    /// A function: its `__module__`, `__qualname__` and code.
    Function {
        /// `__module__`.
        module: String,
        /// `__qualname__`.
        qualname: String,
        /// `__code__`.
        code: Code,
    },
    /// A `set` or `frozenset`: the `repr` of each item.
    Set(Vec<String>),
    /// A `tuple`.
    Tuple(Vec<CodeValue>),
    /// A `dict`: the `repr` of each key and its value.
    Dict(Vec<(String, CodeValue)>),
    /// Any other value: its `repr`.
    Repr(String),
}

/// What `_update_code_digest` reads of a code object.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Code {
    /// `co_code`: the bytecode.
    pub co_code: Vec<u8>,
    /// `co_names`.
    pub co_names: Vec<String>,
    /// `co_consts`.
    pub co_consts: Vec<CodeValue>,
}

/// What `_get_func_code_hash` reads of a function (after `inspect.unwrap`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FuncDescription {
    /// `__module__`.
    pub module: String,
    /// `__qualname__`.
    pub qualname: String,
    /// `__defaults__`: `None` or a tuple.
    pub defaults: Option<Vec<CodeValue>>,
    /// `__kwdefaults__`: `None` or a dict.
    pub kwdefaults: Option<Vec<(String, CodeValue)>>,
    /// `__closure__`: the cells, `None` for a cell that is not assigned yet.
    pub closure: Vec<Option<CodeValue>>,
    /// `__code__`.
    pub code: Code,
}

/// `repr()` of a tuple of str (`co_names`).
fn names_repr(names: &[String]) -> String {
    let items: Vec<String> = names.iter().map(|n| pystr::repr(n)).collect();
    match items.len() {
        1 => format!("({},)", items[0]),
        _ => format!("({})", items.join(", ")),
    }
}

/// `sys.getrecursionlimit()`: the most Python frames a thread may have active.
pub const RECURSION_LIMIT: usize = 1000;

enum Work<'a> {
    /// `_update_value_digest(digest, value)` as the frame at this depth.
    Value(&'a CodeValue, usize),
    /// `_update_code_digest(digest, code)` as the frame at this depth.
    Code(&'a Code, usize),
    /// The tuple of `__defaults__`, fed as `_update_value_digest` feeds a tuple.
    Defaults(&'a [CodeValue], usize),
    /// The dict of `__kwdefaults__`.
    KwDefaults(&'a [(String, CodeValue)], usize),
    Bytes(&'static [u8]),
    Key(&'a str),
}

fn recursion_error() -> PyError {
    PyError::new("RecursionError", "maximum recursion depth exceeded")
}

fn push_dict<'a>(
    stack: &mut Vec<Work<'a>>,
    digest: &mut Md5,
    entries: &'a [(String, CodeValue)],
    depth: usize,
) {
    let mut sorted: Vec<&(String, CodeValue)> = entries.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    digest.update(b"{");
    stack.push(Work::Bytes(b"}"));
    for (key, item) in sorted.into_iter().rev() {
        stack.push(Work::Value(item, depth + 1));
        stack.push(Work::Key(key));
    }
}

/// `_update_code_digest` and `_update_value_digest`, with a stack of their own; each
/// work item carries the depth of the Python frame the reference runs it in.
fn feed(digest: &mut Md5, first: Work<'_>) -> PyResult<()> {
    let mut stack = vec![first];
    while let Some(work) = stack.pop() {
        match work {
            Work::Bytes(bytes) => digest.update(bytes),
            Work::Key(key) => digest.update(key.as_bytes()),
            Work::Code(_, depth)
            | Work::Value(_, depth)
            | Work::Defaults(_, depth)
            | Work::KwDefaults(_, depth)
                if depth > RECURSION_LIMIT =>
            {
                return Err(recursion_error());
            }
            Work::Code(code, depth) => {
                digest.update(&code.co_code);
                digest.update(names_repr(&code.co_names).as_bytes());
                stack.extend(
                    code.co_consts
                        .iter()
                        .rev()
                        .map(|c| Work::Value(c, depth + 1)),
                );
            }
            Work::Defaults(items, depth) => {
                digest.update(b"(");
                stack.push(Work::Bytes(b")"));
                stack.extend(items.iter().rev().map(|item| Work::Value(item, depth + 1)));
            }
            Work::KwDefaults(entries, depth) => push_dict(&mut stack, digest, entries, depth),
            Work::Value(value, depth) => match value {
                CodeValue::Code(code) => stack.push(Work::Code(code, depth + 1)),
                CodeValue::Function {
                    module,
                    qualname,
                    code,
                } => {
                    digest.update(format!("{module}.{qualname}").as_bytes());
                    stack.push(Work::Code(code, depth + 1));
                }
                CodeValue::Set(reprs) => {
                    let mut sorted = reprs.clone();
                    sorted.sort();
                    let items: Vec<String> = sorted.iter().map(|r| pystr::repr(r)).collect();
                    digest.update(format!("[{}]", items.join(", ")).as_bytes());
                }
                CodeValue::Tuple(items) => {
                    digest.update(b"(");
                    stack.push(Work::Bytes(b")"));
                    stack.extend(items.iter().rev().map(|item| Work::Value(item, depth + 1)));
                }
                CodeValue::Dict(entries) => push_dict(&mut stack, digest, entries, depth),
                CodeValue::Repr(text) => digest.update(text.as_bytes()),
            },
        }
    }
    Ok(())
}

/// `_get_func_code_hash(func)` of the described function, called where `frames` Python
/// frames are active (the caller's own included; the reference's frames start at
/// `frames + 1`).
///
/// # Errors
///
/// `RecursionError: maximum recursion depth exceeded` where a frame of
/// `_update_value_digest` or `_update_code_digest` would be past [`RECURSION_LIMIT`]: a
/// default nested `RECURSION_LIMIT - frames - 3` tuples deep around a scalar still hashes.
pub fn func_code_hash(func: &FuncDescription, frames: usize) -> PyResult<String> {
    let top = frames.saturating_add(2);
    let mut digest = Md5::new();
    digest.update(format!("{}.{}", func.module, func.qualname).as_bytes());
    let none = CodeValue::Repr("None".to_owned());
    match &func.defaults {
        Some(items) => feed(&mut digest, Work::Defaults(items, top))?,
        None => feed(&mut digest, Work::Value(&none, top))?,
    }
    match &func.kwdefaults {
        Some(entries) => feed(&mut digest, Work::KwDefaults(entries, top))?,
        None => feed(&mut digest, Work::Value(&none, top))?,
    }
    let empty = CodeValue::Repr("'<empty cell>'".to_owned());
    for cell in &func.closure {
        feed(
            &mut digest,
            Work::Value(cell.as_ref().unwrap_or(&empty), top),
        )?;
    }
    feed(&mut digest, Work::Code(&func.code, top))?;
    Ok(digest.hexdigest())
}

impl Drop for CodeValue {
    /// Drops nested values with a stack of their own instead of a recursion.
    fn drop(&mut self) {
        let mut todo: Vec<CodeValue> = Vec::new();
        let take = |value: &mut CodeValue, todo: &mut Vec<CodeValue>| match value {
            CodeValue::Tuple(items) => todo.append(items),
            CodeValue::Dict(entries) => todo.extend(entries.drain(..).map(|(_, v)| v)),
            CodeValue::Code(code) | CodeValue::Function { code, .. } => {
                todo.append(&mut code.co_consts);
            }
            CodeValue::Set(_) | CodeValue::Repr(_) => {}
        };
        take(self, &mut todo);
        while let Some(mut value) = todo.pop() {
            take(&mut value, &mut todo);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Md5;

    /// RFC 1321, appendix A.5, and a text across two blocks.
    #[test]
    fn md5_test_suite() {
        let cases = [
            ("", "d41d8cd98f00b204e9800998ecf8427e"),
            ("a", "0cc175b9c0f1b6a831c399e269772661"),
            ("abc", "900150983cd24fb0d6963f7d28e17f72"),
            ("message digest", "f96b697d7cb7938d525a2f31aaf161d0"),
            (
                "12345678901234567890123456789012345678901234567890123456789012345678901234567890",
                "57edf4a22be3c955ac49da2e2107b67a",
            ),
        ];
        for (text, hex) in cases {
            let mut digest = Md5::new();
            digest.update(text.as_bytes());
            assert_eq!(digest.hexdigest(), hex, "{text}");
        }
        let mut parts = Md5::new();
        for chunk in
            "12345678901234567890123456789012345678901234567890123456789012345678901234567890"
                .as_bytes()
                .chunks(7)
        {
            parts.update(chunk);
        }
        assert_eq!(parts.hexdigest(), "57edf4a22be3c955ac49da2e2107b67a");
    }
}
