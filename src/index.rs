use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::sync::atomic::AtomicBool;
use std::sync::RwLock;

use crate::mft::RawEntry;
use crate::proto::{Entry, FileKind, QueryRequest};
use crate::query::{contains_ascii_ic, ext_of, parse, Term};
use crate::trigram::TrigramIndex;

const POPULAR_EXTS: &[&str] = &[
    "doc", "docx", "xls", "xlsx", "ppt", "pptx", "pdf", "txt", "rtf", "odt", "ods", "odp", "csv", "md",
    "jpg", "jpeg", "png", "gif", "bmp", "webp", "svg", "ico", "tiff", "heic",
    "mp4", "mkv", "avi", "mov", "wmv", "flv", "webm", "m4v",
    "mp3", "wav", "flac", "aac", "ogg", "m4a", "wma",
    "exe", "bat", "cmd", "msi", "lnk", "ps1",
    "zip", "rar", "7z", "tar", "gz", "iso", "apk", "epub", "mobi",
    "py", "js", "html", "css", "json", "xml", "c", "cpp", "h", "hpp", "java", "cs", "go", "sh", "sql", "db", "sqlite",
];

/// Aramada karşılaştırma için metni sadeleştirir: küçük harfe çevirir,
/// I, ı, İ, i harflerini aynı sayar.
pub fn katla(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\u{307}' => {} // ayrık nokta işareti
            'I' | 'ı' | 'İ' => out.push('i'),
            _ if ch.is_ascii() => out.push(ch.to_ascii_lowercase()),
            _ => out.extend(ch.to_lowercase()),
        }
    }
    out
}

#[derive(Serialize, Deserialize)]
pub struct IndexEntry {
    pub frn: u64,
    pub parent_frn: u64,
    pub attribs: u32,
    pub volume_idx: u8,
    pub name_off: u32,
    pub name_len: u32,
}

#[derive(Serialize, Deserialize)]
struct IndexSnapshot {
    format_version: u32,
    entries: Vec<IndexEntry>,
    names: String,
    paths: Vec<String>,
    volumes: Vec<String>,
    by_name: Vec<u32>,
    by_name_pos: Vec<(u32, u32)>,
}

const SNAPSHOT_VERSION: u32 = 1;

pub struct Index {
    pub entries: Vec<IndexEntry>,
    pub names: String,
    pub paths: Vec<String>,
    pub volumes: Vec<String>,
    pub trigram: TrigramIndex,
    pub by_name: Vec<u32>,
    pub by_name_pos: FxHashMap<u32, u32>,
    pub by_size: RwLock<Option<Vec<u32>>>,
    pub metadata_pending: AtomicBool,
}

impl Index {
    pub fn build(volumes: Vec<String>, raw: Vec<(u8, RawEntry)>) -> Self {
        let mut names = String::with_capacity(raw.len() * 24);
        let mut entries: Vec<IndexEntry> = Vec::with_capacity(raw.len());
        let mut by_frn: FxHashMap<u64, u32> = FxHashMap::default();

        for (vol_idx, r) in &raw {
            if by_frn.contains_key(&r.frn) {
                continue;
            }
            let id = entries.len() as u32;
            by_frn.insert(r.frn, id);

            let name_off = names.len() as u32;
            names.push_str(&r.name);
            entries.push(IndexEntry {
                frn: r.frn,
                parent_frn: r.parent_frn,
                attribs: r.attribs,
                volume_idx: *vol_idx,
                name_off,
                name_len: r.name.len() as u32,
            });
        }

        use rayon::prelude::*;

        let paths: Vec<String> = (0..entries.len())
            .into_par_iter()
            .map_init(
                || {
                    (
                        String::with_capacity(256),
                        Vec::<(u32, u32)>::with_capacity(32),
                    )
                },
                |state, id| {
                    let (buf, parts) = state;
                    buf.clear();
                    parts.clear();
                    let mut cur = id;
                    let mut visited = 0usize;
                    loop {
                        let e = &entries[cur];
                        parts.push((e.name_off, e.name_len));
                        if e.parent_frn == e.frn {
                            break;
                        }
                        let Some(&pid) = by_frn.get(&e.parent_frn) else {
                            break;
                        };
                        if pid as usize == cur || visited > 256 {
                            break;
                        }
                        cur = pid as usize;
                        visited += 1;
                    }

                    let vol = &volumes[entries[id].volume_idx as usize];
                    buf.push_str(vol);
                    if !buf.ends_with('\\') {
                        buf.push('\\');
                    }
                    let len = parts.len();
                    for (i, &(off, plen)) in parts.iter().rev().enumerate() {
                        buf.push_str(&names[off as usize..(off + plen) as usize]);
                        if i + 1 < len {
                            buf.push('\\');
                        }
                    }
                    buf.clone()
                },
            )
            .collect();

        let trigram = TrigramIndex::empty(entries.len() as u32);

        let mut by_name: Vec<u32> = (0..entries.len() as u32).collect();
        by_name.par_sort_unstable_by(|&a, &b| {
            let ea = &entries[a as usize];
            let eb = &entries[b as usize];
            let na = &names[ea.name_off as usize..(ea.name_off + ea.name_len) as usize];
            let nb = &names[eb.name_off as usize..(eb.name_off + eb.name_len) as usize];
            na.cmp(nb)
        });

        let by_name_pos: FxHashMap<u32, u32> = by_name
            .iter()
            .enumerate()
            .map(|(i, &id)| (id, i as u32))
            .collect();

        Index {
            entries,
            names,
            paths,
            volumes,
            trigram,
            by_name,
            by_name_pos,
            by_size: RwLock::new(None),
            metadata_pending: AtomicBool::new(true),
        }
    }

    pub fn save_to_file(&self, path: &std::path::Path) -> std::io::Result<()> {
        let snap = IndexSnapshot {
            format_version: SNAPSHOT_VERSION,
            entries: self
                .entries
                .iter()
                .map(|e| IndexEntry {
                    frn: e.frn,
                    parent_frn: e.parent_frn,
                    attribs: e.attribs,
                    volume_idx: e.volume_idx,
                    name_off: e.name_off,
                    name_len: e.name_len,
                })
                .collect(),
            names: self.names.clone(),
            paths: self.paths.clone(),
            volumes: self.volumes.clone(),
            by_name: self.by_name.clone(),
            by_name_pos: self.by_name_pos.iter().map(|(&k, &v)| (k, v)).collect(),
        };

        let data = bincode::serialize(&snap)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;

        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, &data)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn load_from_file(path: &std::path::Path) -> std::io::Result<Self> {
        let data = std::fs::read(path)?;
        let snap: IndexSnapshot = bincode::deserialize(&data)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        if snap.format_version != SNAPSHOT_VERSION {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "önbellek sürümü uyuşmuyor",
            ));
        }
        let by_name_pos: FxHashMap<u32, u32> = snap.by_name_pos.into_iter().collect();
        let total = snap.entries.len() as u32;
        Ok(Index {
            entries: snap.entries,
            names: snap.names,
            paths: snap.paths,
            volumes: snap.volumes,
            trigram: TrigramIndex::empty(total),
            by_name: snap.by_name,
            by_name_pos,
            by_size: RwLock::new(None),
            metadata_pending: AtomicBool::new(true),
        })
    }

    pub fn trigram_count(&self) -> usize {
        self.trigram.len()
    }

    fn entry(&self, id: u32) -> Entry {
        let e = &self.entries[id as usize];
        let name = self.names[e.name_off as usize..(e.name_off + e.name_len) as usize].to_string();
        let path = self.paths[id as usize].clone();
        let is_dir = e.attribs & 0x10 != 0;
        Entry {
            name,
            path,
            is_dir,
            size: None,
            mtime_ft: None,
        }
    }

    pub fn query(&self, req: &QueryRequest) -> (Vec<u32>, bool) {
        let term = parse(&katla(&req.query));
        let mut needles: Vec<&str> = Vec::new();
        term.needles(&mut needles);

        let exclude_system = req.exclude_system;
        let popular_only = req.popular_only;
        let kind = req.kind;
        let need_meta = has_meta_terms(&term);

        use rayon::prelude::*;

        let check = |id: u32| -> bool {
            let e = &self.entries[id as usize];
            let is_dir = e.attribs & 0x10 != 0;
            let path = self.paths[id as usize].as_str();
            let name = &self.names[e.name_off as usize..(e.name_off + e.name_len) as usize];

            if exclude_system {
                if e.attribs & (0x2 | 0x4) != 0 {
                    return false;
                }
                if is_system_path(path) {
                    return false;
                }
            }

            if popular_only && !is_dir && kind == FileKind::All && !is_popular_ext(path) {
                return false;
            }

            if !matches_kind(path, is_dir, &kind) {
                return false;
            }

            // meta::read gerçek yolu kullanır, eşleştirme sadeleştirilmiş metni
            let (sz, mt) = match need_meta.then(|| crate::meta::read(path)).flatten() {
                Some((s, t)) => (Some(s), Some(t)),
                None => (None, None),
            };
            term.matches_raw(&katla(path), &katla(name), is_dir, sz, mt)
        };

        let matched: Vec<u32> = if let Some(bm) = self.trigram.lookup(&needles) {
            bm.iter().par_bridge().filter(|&id| check(id)).collect()
        } else {
            (0..self.entries.len() as u32)
                .into_par_iter()
                .filter(|&id| check(id))
                .collect()
        };

        (matched, need_meta)
    }

    pub fn collect(&self, ids: &[u32], want_meta: bool) -> Vec<Entry> {
        ids.iter()
            .map(|&id| {
                let mut e = self.entry(id);
                if want_meta {
                    if let Some((sz, mt)) = crate::meta::read(&e.path) {
                        e.size = Some(sz);
                        e.mtime_ft = Some(mt);
                    }
                }
                e
            })
            .collect()
    }

    pub fn ensure_by_size(&self) {
        let mut guard = self.by_size.write().unwrap();
        if guard.is_some() {
            return;
        }
        let mut pairs: Vec<(u64, u32)> = (0..self.entries.len() as u32)
            .filter_map(|id| {
                let e = self.entry(id);
                if e.is_dir {
                    return None;
                }
                crate::meta::read(&e.path).map(|(s, _)| (s, id))
            })
            .collect();
        pairs.sort_unstable_by_key(|&(s, _)| s);
        *guard = Some(pairs.into_iter().map(|(_, id)| id).collect());
    }
}

fn has_meta_terms(t: &Term) -> bool {
    match t {
        Term::Size { .. } | Term::ModifiedAfter(_) => true,
        Term::Not(x) => has_meta_terms(x),
        Term::And(ts) | Term::Or(ts) => ts.iter().any(has_meta_terms),
        _ => false,
    }
}

pub fn paginate(ids: &[u32], offset: u64, limit: Option<u64>) -> (&[u32], u64, bool) {
    let start = (offset as usize).min(ids.len());
    let end = limit
        .map(|n| (start + n as usize).min(ids.len()))
        .unwrap_or(ids.len());
    let total = ids.len() as u64;
    let more = end < ids.len();
    (&ids[start..end], total, more)
}

#[inline]
fn ends_with_ascii_ic(haystack: &str, needle: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.len() > h.len() {
        return false;
    }
    h[h.len() - n.len()..]
        .iter()
        .zip(n)
        .all(|(a, b)| a.eq_ignore_ascii_case(b))
}

fn is_system_path(path: &str) -> bool {
    contains_ascii_ic(path, "\\windows\\")
        || contains_ascii_ic(path, "\\program files")
        || contains_ascii_ic(path, "\\programdata\\")
        || contains_ascii_ic(path, "\\appdata\\")
        || contains_ascii_ic(path, "\\$recycle.bin")
        || contains_ascii_ic(path, "\\system volume information")
        || contains_ascii_ic(path, "\\winsxs\\")
        || contains_ascii_ic(path, "\\.git\\")
        || contains_ascii_ic(path, "\\node_modules\\")
        || contains_ascii_ic(path, "\\.venv\\")
        || contains_ascii_ic(path, "\\target\\")
        || contains_ascii_ic(path, "\\__pycache__\\")
        || contains_ascii_ic(path, "\\.idea\\")
        || ends_with_ascii_ic(path, "\\.git")
        || ends_with_ascii_ic(path, "\\node_modules")
        || ends_with_ascii_ic(path, "\\.venv")
        || ends_with_ascii_ic(path, "\\target")
        || ends_with_ascii_ic(path, "\\__pycache__")
        || ends_with_ascii_ic(path, "\\.idea")
}

fn is_popular_ext(path: &str) -> bool {
    let Some(ext) = ext_of(path) else {
        return false;
    };
    POPULAR_EXTS.iter().any(|&e| ext.eq_ignore_ascii_case(e))
}

fn matches_kind(path: &str, is_dir: bool, kind: &FileKind) -> bool {
    if *kind == FileKind::All {
        return true;
    }
    if *kind == FileKind::Folder {
        return is_dir;
    }
    if is_dir {
        return false;
    }
    let Some(ext) = ext_of(path) else {
        return false;
    };
    match kind {
        FileKind::Audio => ["mp3", "wav", "flac", "aac", "ogg", "m4a", "wma"]
            .iter()
            .any(|e| ext.eq_ignore_ascii_case(e)),
        FileKind::Compressed => ["zip", "rar", "7z", "tar", "gz", "iso", "apk", "cab", "bz2", "xz"]
            .iter()
            .any(|e| ext.eq_ignore_ascii_case(e)),
        FileKind::Document => [
            "doc", "docx", "xls", "xlsx", "ppt", "pptx", "pdf", "txt", "rtf", "odt", "ods",
            "odp", "csv", "md", "epub",
        ]
        .iter()
        .any(|e| ext.eq_ignore_ascii_case(e)),
        FileKind::Executable => ["exe", "bat", "cmd", "msi", "lnk", "ps1", "appref-ms", "jar"]
            .iter()
            .any(|e| ext.eq_ignore_ascii_case(e)),
        FileKind::Image => [
            "jpg", "jpeg", "png", "gif", "bmp", "webp", "svg", "ico", "tiff", "heic",
        ]
        .iter()
        .any(|e| ext.eq_ignore_ascii_case(e)),
        FileKind::Video => [
            "mp4", "mkv", "avi", "mov", "wmv", "flv", "webm", "m4v", "mpg", "mpeg",
        ]
        .iter()
        .any(|e| ext.eq_ignore_ascii_case(e)),
        _ => false,
    }
}
