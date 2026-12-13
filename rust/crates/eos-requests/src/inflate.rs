//! `zlib.decompressobj` of CPython 3.13 on zlib 1.3.1, as urllib3's content decoders use
//! it: [`Decompress::decompress`] with a `max_length`, [`Decompress::flush`], `eof`,
//! `unconsumed_tail` and `unused_data`.
//!
//! The decoder is a port of the state machine of zlib's `inflate.c` without its fast
//! path (`inflate_fast` decodes the same symbols and finds the same errors, only
//! quicker): it reads its bits as zlib does, stops where zlib stops when the output is
//! full, and finds each error at the bit zlib finds it, with zlib's text
//! (`strm->msg`). That matters to urllib3, whose deflate decoder decides on its
//! fallback by whether the first call fails, and whose gzip decoder keeps the output of
//! the calls before an error in a later member. CPython's `Modules/zlibmodule.c` is
//! ported for the calls: an error raises `zlib.error` (`Error -3 while decompressing
//! data: <msg>`) and loses the output of that call; `flush()` ignores errors.

/// The container of the compressed data: `wbits` of `zlib.decompressobj`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrap {
    /// `wbits=15` (`zlib.MAX_WBITS`): a zlib stream (RFC 1950).
    Zlib,
    /// `wbits=31` (`16 + zlib.MAX_WBITS`): a gzip member (RFC 1952).
    Gzip,
    /// `wbits=-15`: raw deflate (RFC 1951).
    Raw,
}

/// `zlib.error`: its text is `str(error)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZlibError(pub String);

impl ZlibError {
    /// `repr(error)`: `error('...')`.
    pub fn repr(&self) -> String {
        format!("error({})", eos_time::pystr::repr(&self.0))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Head,
    Flags,
    Time,
    Os,
    ExLen,
    Extra,
    Name,
    Comment,
    HCrc,
    DictId,
    Dict,
    Type,
    Stored,
    Copy,
    Table,
    LenLens,
    CodeLens,
    Len,
    LenExt,
    Dist,
    DistExt,
    Match,
    Lit,
    Check,
    Length,
    Done,
    Bad,
}

/// What a run of the state machine ended with (zlib's return codes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    /// `Z_OK` or `Z_BUF_ERROR`: out of input or out of output space.
    Ok,
    /// `Z_STREAM_END`.
    StreamEnd,
    /// `Z_NEED_DICT`.
    NeedDict,
    /// `Z_DATA_ERROR`, with `strm->msg`.
    DataError,
}

const WINDOW: usize = 32768;
const ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];
const LENGTH_BASE: [u32; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u32; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u32; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u32; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

/// The kind of a code of `inftrees.c`: which incomplete sets are allowed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TableKind {
    Codes,
    Lens,
    Dists,
}

/// A canonical Huffman code, decoded a bit at a time.
#[derive(Clone, Debug, Default)]
struct Huffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
    max: u32,
    /// No symbol has a length: zlib's table of one invalid code of one bit (for the
    /// code-length code, that entry reads as length 0).
    empty: bool,
    codes: bool,
}

enum Decoded {
    Symbol { symbol: u16, len: u32 },
    Invalid,
    Need,
}

impl Huffman {
    /// `inflate_table`: `None` for an over-subscribed set, and for an incomplete one
    /// unless it is a single code of one bit of the literal/length or distance code.
    fn build(lengths: &[u16], kind: TableKind) -> Option<Huffman> {
        let mut counts = [0u16; 16];
        for &len in lengths {
            counts[usize::from(len)] += 1;
        }
        let max = (1..16).rev().find(|&len| counts[len] != 0).unwrap_or(0);
        if max == 0 {
            return Some(Huffman {
                empty: true,
                codes: kind == TableKind::Codes,
                ..Huffman::default()
            });
        }
        let mut left: i32 = 1;
        for &count in &counts[1..16] {
            left <<= 1;
            left -= i32::from(count);
            if left < 0 {
                return None;
            }
        }
        if left > 0 && (kind == TableKind::Codes || max != 1) {
            return None;
        }
        let mut offsets = [0usize; 16];
        for len in 1..15 {
            offsets[len + 1] = offsets[len] + usize::from(counts[len]);
        }
        let mut symbols = vec![0u16; lengths.len()];
        for (symbol, &len) in lengths.iter().enumerate() {
            if len != 0 {
                let len = usize::from(len);
                if let (Some(slot), Ok(symbol)) =
                    (symbols.get_mut(offsets[len]), u16::try_from(symbol))
                {
                    *slot = symbol;
                }
                offsets[len] += 1;
            }
        }
        Some(Huffman {
            counts,
            symbols,
            max: u32::try_from(max).unwrap_or(15),
            empty: false,
            codes: kind == TableKind::Codes,
        })
    }

    fn decode(&self, hold: u64, bits: u32) -> Decoded {
        if self.empty {
            if bits < 1 {
                return Decoded::Need;
            }
            return if self.codes {
                Decoded::Symbol { symbol: 0, len: 1 }
            } else {
                Decoded::Invalid
            };
        }
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: i32 = 0;
        for len in 1..=15u32 {
            if len > bits {
                return Decoded::Need;
            }
            code |= i32::from(((hold >> (len - 1)) & 1) == 1);
            let count = i32::from(self.counts[len as usize]);
            if code - first < count {
                let at = usize::try_from(index + code - first).unwrap_or(0);
                return match self.symbols.get(at) {
                    Some(&symbol) => Decoded::Symbol { symbol, len },
                    None => Decoded::Invalid,
                };
            }
            index += count;
            first += count;
            first <<= 1;
            code <<= 1;
            if len >= self.max {
                return Decoded::Invalid;
            }
        }
        Decoded::Invalid
    }

    fn fixed_lengths() -> Huffman {
        let mut lengths = [0u16; 288];
        for (symbol, len) in lengths.iter_mut().enumerate() {
            *len = match symbol {
                0..=143 => 8,
                144..=255 => 9,
                256..=279 => 7,
                _ => 8,
            };
        }
        Huffman::build(&lengths, TableKind::Lens).unwrap_or_default()
    }

    fn fixed_distances() -> Huffman {
        Huffman::build(&[5u16; 32], TableKind::Dists).unwrap_or_default()
    }
}

fn crc32_table() -> &'static [u32; 256] {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = [0u32; 256];
        for (n, slot) in table.iter_mut().enumerate() {
            let mut c = n as u32;
            for _ in 0..8 {
                c = if c & 1 == 1 {
                    0xedb8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
            *slot = c;
        }
        table
    })
}

/// `crc32(crc, bytes)` of zlib.
fn crc32(crc: u32, bytes: &[u8]) -> u32 {
    let table = crc32_table();
    let mut c = !crc;
    for &b in bytes {
        c = table[((c ^ u32::from(b)) & 0xff) as usize] ^ (c >> 8);
    }
    !c
}

/// `zlib.crc32(bytes)`.
#[must_use]
pub fn crc32_of(bytes: &[u8]) -> u32 {
    crc32(0, bytes)
}

/// `adler32(adler, bytes)` of zlib.
fn adler32(adler: u32, bytes: &[u8]) -> u32 {
    let mut a = adler & 0xffff;
    let mut b = adler >> 16;
    for &byte in bytes {
        a = (a + u32::from(byte)) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

/// The state of zlib's `inflate` (`struct inflate_state`).
#[derive(Clone, Debug)]
struct Inflate {
    /// Bit 0: zlib header allowed, bit 1: gzip header allowed, bit 2: check values.
    wrap: u8,
    mode: Mode,
    last: bool,
    hold: u64,
    bits: u32,
    /// The gzip header flags, `0` for a zlib header, `-1` before a header.
    flags: i32,
    check: u32,
    total: u64,
    length: usize,
    offset: usize,
    extra: u32,
    nlen: usize,
    ndist: usize,
    ncode: usize,
    have: usize,
    lens: [u16; 320],
    lencode: Huffman,
    distcode: Huffman,
    /// The last output of earlier calls, at most 32 KiB: what a distance reaches back.
    window: Vec<u8>,
    msg: Option<&'static str>,
}

/// Where one run reads from and writes to: the input of the call, the output of the
/// call, and its limit.
struct Io<'a> {
    input: &'a [u8],
    pos: usize,
    out: Vec<u8>,
    limit: usize,
}

impl Inflate {
    fn new(wrap: Wrap) -> Self {
        Inflate {
            wrap: match wrap {
                Wrap::Zlib => 1 | 4,
                Wrap::Gzip => 2 | 4,
                Wrap::Raw => 0,
            },
            mode: Mode::Head,
            last: false,
            hold: 0,
            bits: 0,
            flags: -1,
            check: 0,
            total: 0,
            length: 0,
            offset: 0,
            extra: 0,
            nlen: 0,
            ndist: 0,
            ncode: 0,
            have: 0,
            lens: [0; 320],
            lencode: Huffman::default(),
            distcode: Huffman::default(),
            window: Vec::new(),
            msg: None,
        }
    }

    /// `NEEDBITS(n)`: pull whole bytes until `n` bits are held.
    fn need(&mut self, io: &mut Io<'_>, n: u32) -> bool {
        while self.bits < n {
            let Some(&byte) = io.input.get(io.pos) else {
                return false;
            };
            io.pos += 1;
            self.hold |= u64::from(byte) << self.bits;
            self.bits += 8;
        }
        true
    }

    /// `PULLBYTE()`.
    fn pull(&mut self, io: &mut Io<'_>) -> bool {
        let Some(&byte) = io.input.get(io.pos) else {
            return false;
        };
        io.pos += 1;
        self.hold |= u64::from(byte) << self.bits;
        self.bits += 8;
        true
    }

    fn peek(&self, n: u32) -> u32 {
        (self.hold & ((1u64 << n) - 1)) as u32
    }

    fn drop_bits(&mut self, n: u32) {
        self.hold >>= n;
        self.bits -= n;
    }

    fn init_bits(&mut self) {
        self.hold = 0;
        self.bits = 0;
    }

    fn byte_bits(&mut self) {
        let n = self.bits & 7;
        self.drop_bits(n);
    }

    fn header_crc(&mut self, n: usize) {
        if self.flags & 0x0200 != 0 && self.wrap & 4 != 0 {
            let bytes = self.hold.to_le_bytes();
            self.check = crc32(self.check, &bytes[..n]);
        }
    }

    fn bad(&mut self, msg: &'static str) {
        self.msg = Some(msg);
        self.mode = Mode::Bad;
    }

    /// Append output, keeping the check value and the total.
    fn emit(&mut self, io: &mut Io<'_>, bytes: &[u8]) {
        if self.wrap & 4 != 0 {
            self.check = if self.flags > 0 {
                crc32(self.check, bytes)
            } else {
                adler32(self.check, bytes)
            };
        }
        self.total += bytes.len() as u64;
        io.out.extend_from_slice(bytes);
    }

    fn back(&self, io: &Io<'_>, distance: usize) -> Option<u8> {
        if distance <= io.out.len() {
            io.out.get(io.out.len() - distance).copied()
        } else {
            let from_window = distance - io.out.len();
            self.window
                .len()
                .checked_sub(from_window)
                .and_then(|at| self.window.get(at).copied())
        }
    }

    fn huffman(&mut self, io: &mut Io<'_>, dist: bool) -> Option<Decoded> {
        loop {
            let code = if dist { &self.distcode } else { &self.lencode };
            match code.decode(self.hold, self.bits) {
                Decoded::Need => {
                    if !self.pull(io) {
                        return None;
                    }
                }
                found => return Some(found),
            }
        }
    }

    /// One call of `inflate(strm, Z_SYNC_FLUSH)` with all the output space of `io`.
    fn run(&mut self, io: &mut Io<'_>) -> Status {
        loop {
            match self.mode {
                Mode::Head => {
                    if self.wrap == 0 {
                        self.mode = Mode::Type;
                        continue;
                    }
                    if !self.need(io, 16) {
                        return Status::Ok;
                    }
                    if self.wrap & 2 != 0 && self.hold == 0x8b1f {
                        self.check = crc32(0, &[0x1f, 0x8b]);
                        self.init_bits();
                        self.mode = Mode::Flags;
                        continue;
                    }
                    let header = (self.peek(8) << 8) + ((self.hold >> 8) as u32);
                    if self.wrap & 1 == 0 || !header.is_multiple_of(31) {
                        self.bad("incorrect header check");
                        continue;
                    }
                    if self.peek(4) != 8 {
                        self.bad("unknown compression method");
                        continue;
                    }
                    self.drop_bits(4);
                    let len = self.peek(4) + 8;
                    if len > 15 {
                        self.bad("invalid window size");
                        continue;
                    }
                    self.flags = 0;
                    self.check = 1;
                    self.mode = if self.hold & 0x200 != 0 {
                        Mode::DictId
                    } else {
                        Mode::Type
                    };
                    self.init_bits();
                }
                Mode::Flags => {
                    if !self.need(io, 16) {
                        return Status::Ok;
                    }
                    self.flags = self.hold as i32;
                    if self.flags & 0xff != 8 {
                        self.bad("unknown compression method");
                        continue;
                    }
                    if self.flags & 0xe000 != 0 {
                        self.bad("unknown header flags set");
                        continue;
                    }
                    self.header_crc(2);
                    self.init_bits();
                    self.mode = Mode::Time;
                }
                Mode::Time => {
                    if !self.need(io, 32) {
                        return Status::Ok;
                    }
                    self.header_crc(4);
                    self.init_bits();
                    self.mode = Mode::Os;
                }
                Mode::Os => {
                    if !self.need(io, 16) {
                        return Status::Ok;
                    }
                    self.header_crc(2);
                    self.init_bits();
                    self.mode = Mode::ExLen;
                }
                Mode::ExLen => {
                    if self.flags & 0x0400 != 0 {
                        if !self.need(io, 16) {
                            return Status::Ok;
                        }
                        self.length = self.hold as usize;
                        self.header_crc(2);
                        self.init_bits();
                    }
                    self.mode = Mode::Extra;
                }
                Mode::Extra => {
                    if self.flags & 0x0400 != 0 {
                        let have = io.input.len() - io.pos;
                        let copy = self.length.min(have);
                        if copy > 0 {
                            if self.flags & 0x0200 != 0 && self.wrap & 4 != 0 {
                                self.check = crc32(self.check, &io.input[io.pos..io.pos + copy]);
                            }
                            io.pos += copy;
                            self.length -= copy;
                        }
                        if self.length > 0 {
                            return Status::Ok;
                        }
                    }
                    self.length = 0;
                    self.mode = Mode::Name;
                }
                Mode::Name | Mode::Comment => {
                    let flag = if self.mode == Mode::Name {
                        0x0800
                    } else {
                        0x1000
                    };
                    if self.flags & flag != 0 {
                        if io.pos >= io.input.len() {
                            return Status::Ok;
                        }
                        let rest = &io.input[io.pos..];
                        let (copy, ended) = match rest.iter().position(|&b| b == 0) {
                            Some(at) => (at + 1, true),
                            None => (rest.len(), false),
                        };
                        if self.flags & 0x0200 != 0 && self.wrap & 4 != 0 {
                            self.check = crc32(self.check, &rest[..copy]);
                        }
                        io.pos += copy;
                        if !ended {
                            return Status::Ok;
                        }
                    }
                    self.length = 0;
                    self.mode = if self.mode == Mode::Name {
                        Mode::Comment
                    } else {
                        Mode::HCrc
                    };
                }
                Mode::HCrc => {
                    if self.flags & 0x0200 != 0 {
                        if !self.need(io, 16) {
                            return Status::Ok;
                        }
                        if self.wrap & 4 != 0 && self.hold != u64::from(self.check & 0xffff) {
                            self.bad("header crc mismatch");
                            continue;
                        }
                        self.init_bits();
                    }
                    self.check = 0;
                    self.mode = Mode::Type;
                }
                Mode::DictId => {
                    if !self.need(io, 32) {
                        return Status::Ok;
                    }
                    self.init_bits();
                    self.mode = Mode::Dict;
                }
                Mode::Dict => return Status::NeedDict,
                Mode::Type => {
                    if self.last {
                        self.byte_bits();
                        self.mode = Mode::Check;
                        continue;
                    }
                    if !self.need(io, 3) {
                        return Status::Ok;
                    }
                    self.last = self.peek(1) == 1;
                    self.drop_bits(1);
                    match self.peek(2) {
                        0 => self.mode = Mode::Stored,
                        1 => {
                            self.lencode = Huffman::fixed_lengths();
                            self.distcode = Huffman::fixed_distances();
                            self.mode = Mode::Len;
                        }
                        2 => self.mode = Mode::Table,
                        _ => self.bad("invalid block type"),
                    }
                    self.drop_bits(2);
                }
                Mode::Stored => {
                    self.byte_bits();
                    if !self.need(io, 32) {
                        return Status::Ok;
                    }
                    if self.hold & 0xffff != ((self.hold >> 16) ^ 0xffff) {
                        self.bad("invalid stored block lengths");
                        continue;
                    }
                    self.length = (self.hold & 0xffff) as usize;
                    self.init_bits();
                    self.mode = Mode::Copy;
                }
                Mode::Copy => {
                    if self.length > 0 {
                        let have = io.input.len() - io.pos;
                        let left = io.limit.saturating_sub(io.out.len());
                        let copy = self.length.min(have).min(left);
                        if copy == 0 {
                            return Status::Ok;
                        }
                        let input = io.input;
                        let start = io.pos;
                        io.pos += copy;
                        self.emit(io, &input[start..start + copy]);
                        self.length -= copy;
                        continue;
                    }
                    self.mode = Mode::Type;
                }
                Mode::Table => {
                    if !self.need(io, 14) {
                        return Status::Ok;
                    }
                    self.nlen = self.peek(5) as usize + 257;
                    self.drop_bits(5);
                    self.ndist = self.peek(5) as usize + 1;
                    self.drop_bits(5);
                    self.ncode = self.peek(4) as usize + 4;
                    self.drop_bits(4);
                    if self.nlen > 286 || self.ndist > 30 {
                        self.bad("too many length or distance symbols");
                        continue;
                    }
                    self.have = 0;
                    self.mode = Mode::LenLens;
                }
                Mode::LenLens => {
                    while self.have < self.ncode {
                        if !self.need(io, 3) {
                            return Status::Ok;
                        }
                        self.lens[ORDER[self.have]] = self.peek(3) as u16;
                        self.have += 1;
                        self.drop_bits(3);
                    }
                    while self.have < 19 {
                        self.lens[ORDER[self.have]] = 0;
                        self.have += 1;
                    }
                    match Huffman::build(&self.lens[..19], TableKind::Codes) {
                        Some(code) => self.lencode = code,
                        None => {
                            self.bad("invalid code lengths set");
                            continue;
                        }
                    }
                    self.have = 0;
                    self.mode = Mode::CodeLens;
                }
                Mode::CodeLens => {
                    let total = self.nlen + self.ndist;
                    let mut failed = false;
                    while self.have < total {
                        let (symbol, len) = loop {
                            match self.lencode.decode(self.hold, self.bits) {
                                Decoded::Need => {
                                    if !self.pull(io) {
                                        return Status::Ok;
                                    }
                                }
                                Decoded::Symbol { symbol, len } => break (symbol, len),
                                // A complete code-length code has no invalid code.
                                Decoded::Invalid => break (0, 1),
                            }
                        };
                        if symbol < 16 {
                            self.drop_bits(len);
                            self.lens[self.have] = symbol;
                            self.have += 1;
                            continue;
                        }
                        let (extra, base, repeat_last) = match symbol {
                            16 => (2, 3, true),
                            17 => (3, 3, false),
                            _ => (7, 11, false),
                        };
                        if !self.need(io, len + extra) {
                            return Status::Ok;
                        }
                        self.drop_bits(len);
                        let value = if repeat_last {
                            if self.have == 0 {
                                self.bad("invalid bit length repeat");
                                failed = true;
                                break;
                            }
                            self.lens[self.have - 1]
                        } else {
                            0
                        };
                        let copy = base + self.peek(extra) as usize;
                        self.drop_bits(extra);
                        if self.have + copy > total {
                            self.bad("invalid bit length repeat");
                            failed = true;
                            break;
                        }
                        for _ in 0..copy {
                            self.lens[self.have] = value;
                            self.have += 1;
                        }
                    }
                    if failed {
                        continue;
                    }
                    if self.lens[256] == 0 {
                        self.bad("invalid code -- missing end-of-block");
                        continue;
                    }
                    match Huffman::build(&self.lens[..self.nlen], TableKind::Lens) {
                        Some(code) => self.lencode = code,
                        None => {
                            self.bad("invalid literal/lengths set");
                            continue;
                        }
                    }
                    match Huffman::build(&self.lens[self.nlen..total], TableKind::Dists) {
                        Some(code) => self.distcode = code,
                        None => {
                            self.bad("invalid distances set");
                            continue;
                        }
                    }
                    self.mode = Mode::Len;
                }
                Mode::Len => {
                    let Some(found) = self.huffman(io, false) else {
                        return Status::Ok;
                    };
                    match found {
                        Decoded::Symbol { symbol, len } => {
                            self.drop_bits(len);
                            match symbol {
                                0..=255 => {
                                    self.length = usize::from(symbol);
                                    self.mode = Mode::Lit;
                                }
                                256 => self.mode = Mode::Type,
                                257..=285 => {
                                    let at = usize::from(symbol - 257);
                                    self.length = LENGTH_BASE[at] as usize;
                                    self.extra = LENGTH_EXTRA[at];
                                    self.mode = Mode::LenExt;
                                }
                                _ => self.bad("invalid literal/length code"),
                            }
                        }
                        Decoded::Invalid => {
                            // zlib drops the bits of the invalid entry; the stream is
                            // broken from here on either way.
                            self.bad("invalid literal/length code");
                        }
                        Decoded::Need => return Status::Ok,
                    }
                }
                Mode::LenExt => {
                    if self.extra > 0 {
                        if !self.need(io, self.extra) {
                            return Status::Ok;
                        }
                        self.length += self.peek(self.extra) as usize;
                        self.drop_bits(self.extra);
                    }
                    self.mode = Mode::Dist;
                }
                Mode::Dist => {
                    let Some(found) = self.huffman(io, true) else {
                        return Status::Ok;
                    };
                    match found {
                        Decoded::Symbol { symbol, len } if symbol < 30 => {
                            self.drop_bits(len);
                            let at = usize::from(symbol);
                            self.offset = DIST_BASE[at] as usize;
                            self.extra = DIST_EXTRA[at];
                            self.mode = Mode::DistExt;
                        }
                        Decoded::Need => return Status::Ok,
                        _ => self.bad("invalid distance code"),
                    }
                }
                Mode::DistExt => {
                    if self.extra > 0 {
                        if !self.need(io, self.extra) {
                            return Status::Ok;
                        }
                        self.offset += self.peek(self.extra) as usize;
                        self.drop_bits(self.extra);
                    }
                    self.mode = Mode::Match;
                }
                Mode::Match => {
                    let left = io.limit.saturating_sub(io.out.len());
                    if left == 0 {
                        return Status::Ok;
                    }
                    if self.offset as u64 > self.total {
                        self.bad("invalid distance too far back");
                        continue;
                    }
                    let copy = self.length.min(left);
                    for _ in 0..copy {
                        let Some(byte) = self.back(io, self.offset) else {
                            self.bad("invalid distance too far back");
                            break;
                        };
                        self.emit(io, &[byte]);
                    }
                    if self.mode == Mode::Bad {
                        continue;
                    }
                    self.length -= copy;
                    if self.length == 0 {
                        self.mode = Mode::Len;
                    }
                }
                Mode::Lit => {
                    if io.out.len() >= io.limit {
                        return Status::Ok;
                    }
                    let byte = self.length as u8;
                    self.emit(io, &[byte]);
                    self.mode = Mode::Len;
                }
                Mode::Check => {
                    if self.wrap != 0 {
                        if !self.need(io, 32) {
                            return Status::Ok;
                        }
                        let stored = if self.flags > 0 {
                            self.hold as u32
                        } else {
                            (self.hold as u32).swap_bytes()
                        };
                        if self.wrap & 4 != 0 && stored != self.check {
                            self.bad("incorrect data check");
                            continue;
                        }
                        self.init_bits();
                    }
                    self.mode = Mode::Length;
                }
                Mode::Length => {
                    if self.wrap != 0 && self.flags > 0 {
                        if !self.need(io, 32) {
                            return Status::Ok;
                        }
                        if self.wrap & 4 != 0 && self.hold != (self.total & 0xffff_ffff) {
                            self.bad("incorrect length check");
                            continue;
                        }
                        self.init_bits();
                    }
                    self.mode = Mode::Done;
                }
                Mode::Done => return Status::StreamEnd,
                Mode::Bad => return Status::DataError,
            }
        }
    }

    fn keep_window(&mut self, out: &[u8]) {
        self.window.extend_from_slice(out);
        if self.window.len() > WINDOW {
            let excess = self.window.len() - WINDOW;
            self.window.drain(..excess);
        }
    }
}

/// `zlib.decompressobj(wbits)`.
#[derive(Clone, Debug)]
pub struct Decompress {
    state: Inflate,
    eof: bool,
    unconsumed_tail: Vec<u8>,
    unused_data: Vec<u8>,
}

impl Decompress {
    /// `zlib.decompressobj(15)`, `(31)` or `(-15)`.
    pub fn new(wrap: Wrap) -> Self {
        Decompress {
            state: Inflate::new(wrap),
            eof: false,
            unconsumed_tail: Vec::new(),
            unused_data: Vec::new(),
        }
    }

    /// `eof`.
    pub fn eof(&self) -> bool {
        self.eof
    }

    /// `unconsumed_tail`.
    pub fn unconsumed_tail(&self) -> &[u8] {
        &self.unconsumed_tail
    }

    /// `unused_data`.
    pub fn unused_data(&self) -> &[u8] {
        &self.unused_data
    }

    fn run(&mut self, data: &[u8], limit: usize) -> (Status, Vec<u8>) {
        let mut io = Io {
            input: data,
            pos: 0,
            out: Vec::new(),
            limit,
        };
        let status = self.state.run(&mut io);
        self.state.keep_window(&io.out);
        // save_unconsumed_input
        let mut pos = io.pos;
        if status == Status::StreamEnd && pos < data.len() {
            self.unused_data.extend_from_slice(&data[pos..]);
            pos = data.len();
        }
        if pos < data.len() || !self.unconsumed_tail.is_empty() {
            self.unconsumed_tail = data[pos..].to_vec();
        }
        if status == Status::StreamEnd {
            self.eof = true;
        }
        (status, io.out)
    }

    /// `decompress(data, max_length)`: `max_length` 0 is no limit.
    ///
    /// # Errors
    ///
    /// `zlib.error` of a broken stream; the output of the call is lost.
    pub fn decompress(&mut self, data: &[u8], max_length: usize) -> Result<Vec<u8>, ZlibError> {
        let limit = if max_length == 0 {
            usize::MAX
        } else {
            max_length
        };
        let (status, out) = self.run(data, limit);
        match status {
            Status::Ok | Status::StreamEnd => Ok(out),
            Status::NeedDict => Err(ZlibError("Error 2 while decompressing data".to_owned())),
            Status::DataError => Err(ZlibError(match self.state.msg {
                Some(msg) => format!("Error -3 while decompressing data: {msg}"),
                None => "Error -3 while decompressing data: invalid input data".to_owned(),
            })),
        }
    }

    /// `flush()`: the rest of `unconsumed_tail`, without a limit; errors are ignored.
    pub fn flush(&mut self) -> Vec<u8> {
        let tail = std::mem::take(&mut self.unconsumed_tail);
        // `flush` keeps the old tail object for `save_unconsumed_input`.
        self.unconsumed_tail = tail.clone();
        let (_, out) = self.run(&tail, usize::MAX);
        out
    }
}
