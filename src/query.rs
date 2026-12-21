use crate::proto::Entry;

#[derive(Clone, Copy, Debug)]
pub enum Cmp {
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
}

#[derive(Clone, Debug)]
pub enum Term {
    True,
    Substring(String),
    Not(Box<Term>),
    And(Vec<Term>),
    Or(Vec<Term>),
    Ext(Vec<String>),
    Size { op: Cmp, bytes: u64 },
    ModifiedAfter(i64),
    InFolder(String),
}

/// ASCII büyük/küçük harf duyarsız, tahsissiz (allocation-free) alt-dize araması.
#[inline]
pub fn contains_ascii_ic(haystack: &str, needle: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() {
        return true;
    }
    if n.len() > h.len() {
        return false;
    }
    let first_lo = n[0].to_ascii_lowercase();
    let first_hi = first_lo.to_ascii_uppercase();
    let mut pos = 0;
    let end = h.len() - n.len();
    while pos <= end {
        match memchr::memchr2(first_lo, first_hi, &h[pos..=end]) {
            Some(rel) => {
                let idx = pos + rel;
                if h[idx..idx + n.len()]
                    .iter()
                    .zip(n)
                    .all(|(a, b)| a.eq_ignore_ascii_case(b))
                {
                    return true;
                }
                pos = idx + 1;
            }
            None => return false,
        }
    }
    false
}

/// Dosya adından uzantıyı tahsissiz çıkarır.
#[inline]
pub fn ext_of(path: &str) -> Option<&str> {
    let b = path.as_bytes();
    let slash = b
        .iter()
        .rposition(|&c| c == b'\\' || c == b'/')
        .map(|i| i as isize)
        .unwrap_or(-1);
    let dot = b.iter().rposition(|&c| c == b'.')? as isize;
    if dot <= slash {
        return None;
    }
    let ext = &path[(dot as usize + 1)..];
    if ext.is_empty() {
        None
    } else {
        Some(ext)
    }
}

pub fn parse(q: &str) -> Term {
    let tokens = tokenize(q);
    if tokens.is_empty() {
        return Term::True;
    }
    Term::And(tokens.iter().map(|t| parse_token(t)).collect())
}

fn tokenize(q: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut q_state = false;
    for c in q.chars() {
        match c {
            '"' => {
                q_state = !q_state;
                cur.push(c);
            }
            c if c.is_whitespace() && !q_state => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn parse_token(tok: &str) -> Term {
    if let Some(rest) = tok.strip_prefix('!') {
        return Term::Not(Box::new(parse_token(rest)));
    }
    if let Some(rest) = tok.strip_prefix("ext:") {
        return Term::Ext(rest.split(';').map(|s| s.to_lowercase()).collect());
    }
    if let Some(rest) = tok.strip_prefix("size:") {
        if let Some((op, bytes)) = parse_size(rest) {
            return Term::Size { op, bytes };
        }
    }
    if let Some(rest) = tok.strip_prefix("dm:") {
        if let Some(t) = parse_date(rest) {
            return Term::ModifiedAfter(t);
        }
    }
    if let Some(rest) = tok.strip_prefix("folder:") {
        return Term::InFolder(rest.trim_matches('"').to_string());
    }
    if tok.contains('|') {
        return Term::Or(tok.split('|').map(parse_token).collect());
    }
    Term::Substring(tok.trim_matches('"').to_string())
}

fn parse_size(s: &str) -> Option<(Cmp, u64)> {
    let (op, rest) = if let Some(r) = s.strip_prefix(">=") {
        (Cmp::Ge, r)
    } else if let Some(r) = s.strip_prefix("<=") {
        (Cmp::Le, r)
    } else if let Some(r) = s.strip_prefix('>') {
        (Cmp::Gt, r)
    } else if let Some(r) = s.strip_prefix('<') {
        (Cmp::Lt, r)
    } else if let Some(r) = s.strip_prefix('=') {
        (Cmp::Eq, r)
    } else {
        (Cmp::Eq, s)
    };
    let r = rest.trim().to_lowercase();
    let (num, mult) = if let Some(n) = r.strip_suffix("kb") {
        (n, 1024u64)
    } else if let Some(n) = r.strip_suffix("mb") {
        (n, 1024 * 1024)
    } else if let Some(n) = r.strip_suffix("gb") {
        (n, 1024 * 1024 * 1024)
    } else if let Some(n) = r.strip_suffix('k') {
        (n, 1024)
    } else if let Some(n) = r.strip_suffix('m') {
        (n, 1024 * 1024)
    } else if let Some(n) = r.strip_suffix('g') {
        (n, 1024 * 1024 * 1024)
    } else {
        (r.as_str(), 1)
    };
    Some((
        op,
        num.trim().parse::<u64>().ok()?.saturating_mul(mult),
    ))
}

fn parse_date(s: &str) -> Option<i64> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs() as i64;
    const DAY: i64 = 86_400;
    Some(match s {
        "today" => now - now % DAY,
        "yesterday" => now - DAY,
        "lastweek" => now - 7 * DAY,
        "lastmonth" => now - 30 * DAY,
        "lastyear" => now - 365 * DAY,
        _ => return None,
    })
}

impl Term {
    pub fn needles<'a>(&'a self, out: &mut Vec<&'a str>) {
        match self {
            Term::Substring(s) if s.len() >= 3 => out.push(s),
            Term::And(ts) => {
                for t in ts {
                    t.needles(out);
                }
            }
            _ => {}
        }
    }

    pub fn matches_raw(
        &self,
        path: &str,
        name: &str,
        is_dir: bool,
        size: Option<u64>,
        mtime_ft: Option<i64>,
    ) -> bool {
        match self {
            Term::True => true,
            Term::Substring(s) => {
                if s.is_empty() {
                    return true;
                }
                contains_ascii_ic(name, s)
            }
            Term::Not(t) => !t.matches_raw(path, name, is_dir, size, mtime_ft),
            Term::And(ts) => ts
                .iter()
                .all(|t| t.matches_raw(path, name, is_dir, size, mtime_ft)),
            Term::Or(ts) => ts
                .iter()
                .any(|t| t.matches_raw(path, name, is_dir, size, mtime_ft)),
            Term::Ext(exts) => {
                let Some(ext) = ext_of(name) else {
                    return false;
                };
                exts.iter().any(|x| ext.eq_ignore_ascii_case(x))
            }
            Term::Size { op, bytes } => {
                let Some(sz) = size else {
                    return false;
                };
                match op {
                    Cmp::Lt => sz < *bytes,
                    Cmp::Le => sz <= *bytes,
                    Cmp::Gt => sz > *bytes,
                    Cmp::Ge => sz >= *bytes,
                    Cmp::Eq => sz == *bytes,
                }
            }
            Term::ModifiedAfter(t) => {
                let Some(ft) = mtime_ft else {
                    return false;
                };
                let unix = ft / 10_000_000 - 11_644_473_600;
                unix > *t
            }
            Term::InFolder(p) => {
                let pb = p.as_bytes();
                let path_b = path.as_bytes();
                if pb.len() > path_b.len() {
                    return false;
                }
                path_b[..pb.len()]
                    .iter()
                    .zip(pb)
                    .all(|(a, b)| a.eq_ignore_ascii_case(b))
            }
        }
    }

    pub fn matches(&self, e: &Entry) -> bool {
        self.matches_raw(&e.path, &e.name, e.is_dir, e.size, e.mtime_ft)
    }
}