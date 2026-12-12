//! `fnmatch.fnmatch(name, pattern)` of CPython 3.13 on POSIX.
//!
//! `os.path.normcase` does nothing on POSIX, so this is `fnmatchcase`: the pattern is
//! translated to a regular expression (`fnmatch._translate` and `_join_translated_parts`)
//! that must match the whole name (`(?s:...)\Z`). The translation is ported step by step
//! into a list of tokens: a star, any character, a literal, a character class (members
//! and ranges by code point, maybe negated) or a class that matches nothing (`(?!)`).
//! Python joins the parts between stars into atomic groups `(?>.*?fixed)`; each part
//! matches single characters, so taking the first place where a part matches is what the
//! atomic group takes, and the classic matcher below (back to the last star only) finds
//! the same matches.

/// One token of a translated pattern.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Token {
    /// `*`, consecutive stars compressed into one.
    Star,
    /// `?`: any character (`.` under `(?s:`).
    Any,
    /// A character matched as itself (`re.escape(c)`).
    Literal(u32),
    /// `[...]`.
    Class {
        negated: bool,
        members: Vec<(u32, u32)>,
    },
    /// `(?!)`: an empty class that never matches.
    Never,
}

/// `fnmatch._translate(pat)` as tokens.
fn translate(pat: &[u32]) -> Vec<Token> {
    let (bang, close, dash) = (u32::from('!'), u32::from(']'), u32::from('-'));
    let mut res: Vec<Token> = Vec::new();
    let n = pat.len();
    let mut i = 0;
    while i < n {
        let c = pat[i];
        i += 1;
        if c == u32::from('*') {
            if res.last() != Some(&Token::Star) {
                res.push(Token::Star);
            }
        } else if c == u32::from('?') {
            res.push(Token::Any);
        } else if c == u32::from('[') {
            let mut j = i;
            if j < n && pat[j] == bang {
                j += 1;
            }
            if j < n && pat[j] == close {
                j += 1;
            }
            while j < n && pat[j] != close {
                j += 1;
            }
            if j >= n {
                res.push(Token::Literal(u32::from('[')));
                continue;
            }
            let chunks: Vec<Vec<u32>> = if !pat[i..j].contains(&dash) {
                vec![pat[i..j].to_vec()]
            } else {
                let mut chunks: Vec<Vec<u32>> = Vec::new();
                let mut start = i;
                let mut k = if pat[i] == bang { i + 2 } else { i + 1 };
                while let Some(found) = pat[k.min(j)..j].iter().position(|&x| x == dash) {
                    let at = k.min(j) + found;
                    chunks.push(pat[start..at].to_vec());
                    start = at + 1;
                    k = at + 3;
                }
                let chunk = pat[start..j].to_vec();
                if chunk.is_empty() {
                    if let Some(last) = chunks.last_mut() {
                        last.push(dash);
                    }
                } else {
                    chunks.push(chunk);
                }
                // Remove empty ranges -- invalid in RE.
                let mut k = chunks.len().saturating_sub(1);
                while k > 0 {
                    let (lo, hi) = (chunks[k - 1].last().copied(), chunks[k].first().copied());
                    if let (Some(lo), Some(hi)) = (lo, hi)
                        && lo > hi
                    {
                        let tail = chunks[k][1..].to_vec();
                        let head = &mut chunks[k - 1];
                        head.pop();
                        head.extend(tail);
                        chunks.remove(k);
                    }
                    k -= 1;
                }
                chunks
            };
            i = j + 1;
            let stuff_len: usize = chunks.iter().map(Vec::len).sum::<usize>() + chunks.len() - 1;
            if stuff_len == 0 {
                res.push(Token::Never);
                continue;
            }
            if stuff_len == 1 && chunks[0] == [bang] {
                res.push(Token::Any);
                continue;
            }
            // A leading `!` negates; a leading `^` or `[` is escaped and a member. Every
            // other character of a chunk is a member (backslashes, hyphens and the set
            // operators are escaped), and the hyphen between two chunks makes a range of
            // the last character of one and the first of the next.
            let negated = chunks[0].first() == Some(&bang);
            let mut members: Vec<(u32, u32)> = Vec::new();
            for (index, chunk) in chunks.iter().enumerate() {
                let mut chars = chunk.as_slice();
                if index == 0 && negated {
                    chars = &chars[1..];
                }
                if index > 0 {
                    let hi = chars[0];
                    chars = &chars[1..];
                    // Every chunk before has a last character (see `_translate`).
                    let lo = members.pop().map_or(hi, |(lo, _)| lo);
                    members.push((lo, hi));
                }
                members.extend(chars.iter().map(|&c| (c, c)));
            }
            res.push(Token::Class { negated, members });
        } else {
            res.push(Token::Literal(c));
        }
    }
    res
}

fn matches_one(token: &Token, c: u32) -> bool {
    match token {
        Token::Any => true,
        Token::Literal(l) => *l == c,
        Token::Class { negated, members } => {
            members.iter().any(|&(lo, hi)| lo <= c && c <= hi) != *negated
        }
        Token::Never | Token::Star => false,
    }
}

/// `fnmatch.fnmatch(name, pattern)` on POSIX, both as code points.
pub fn fnmatch(name: &[u32], pattern: &[u32]) -> bool {
    let tokens = translate(pattern);
    let (mut t, mut s) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    while s < name.len() {
        if t < tokens.len() && tokens[t] == Token::Star {
            star = Some((t, s));
            t += 1;
        } else if t < tokens.len() && matches_one(&tokens[t], name[s]) {
            t += 1;
            s += 1;
        } else if let Some((star_t, star_s)) = star {
            t = star_t + 1;
            s = star_s + 1;
            star = Some((star_t, star_s + 1));
        } else {
            return false;
        }
    }
    tokens[t..].iter().all(|token| *token == Token::Star)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pytext::points;

    #[test]
    fn translations_like_python() {
        // fnmatch.fnmatch("-", p) of CPython 3.13 for the patterns probed with translate().
        for (pattern, dash) in [
            ("[c-b-a]", true),
            ("[z-a]", false),
            ("[!]", false),
            ("[]", false),
            ("[!a-]", false),
            ("[a-]", true),
            ("[--a]", true),
            ("[\\]", false),
            ("[^x]", false),
            ("[[]", false),
        ] {
            assert_eq!(fnmatch(&points("-"), &points(pattern)), dash, "{pattern}");
        }
        assert!(fnmatch(&points("x__pycache__"), &points("*__pycache__")));
        assert!(!fnmatch(&points("__pycache__x"), &points("*__pycache__")));
    }
}
