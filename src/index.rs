use rustc_hash::FxHashMap;
use std::sync::atomic::AtomicBool;
use std::sync::RwLock;

use crate::mft::RawEntry;
use crate::proto::{Entry, FileKind, QueryRequest};
use crate::query::{parse, Term};
use crate::trigram::TrigramIndex;

// Popüler uzantılar listesi (Tür seçilmediğinde kullanılır)
const POPULAR_EXTS: &[&str] = &[
    // Belgeler
    "doc", "docx", "xls", "xlsx", "ppt", "pptx", "pdf", "txt", "rtf", "odt", "ods", "odp", "csv", "md",
    // Resimler
    "jpg", "jpeg", "png", "gif", "bmp", "webp", "svg", "ico", "tiff", "heic",
    // Videolar
    "mp4", "mkv", "avi", "mov", "wmv", "flv", "webm", "m4v",
    // Sesler
    "mp3", "wav", "flac", "aac", "ogg", "m4a", "wma",
    // Çalıştırılabilirler
    "exe", "bat", "cmd", "msi", "lnk", "ps1",
    // Arşivler ve Diğer
    "zip", "rar", "7z", "tar", "gz", "iso", "apk", "epub", "mobi",
    // Kod
    "py", "js", "html", "css", "json", "xml", "c", "cpp", "h", "hpp", "java", "cs", "go", "sh", "sql", "db", "sqlite"
];

pub struct IndexEntry {
    pub frn: u64,
    pub parent_frn: u64,
    pub attribs: u32,
    pub volume_idx: u8,
    pub name_off: u32,
    pub name_len: u32,
    pub path_off: u32,
    pub path_len: u32,
}

pub struct Index {
    pub entries: Vec<IndexEntry>,
    pub names: String,
    pub paths: String,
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
        let mut paths = String::with_capacity(raw.len() * 96);
        let mut entries: Vec<IndexEntry> = Vec::with_capacity(raw.len());
        let mut by_frn: FxHashMap<u64, u32> = FxHashMap::default();

        // 1) Adları kur ve AYNI DOSYALARI TEKİLLEŞTİR (by_frn kontrolü)
        for (vol_idx, r) in &raw {
            if by_frn.contains_key(&r.frn) {
                continue; // Aynı dosya (hard link veya USN tekrarı) ise atla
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
                path_off: 0,
                path_len: 0,
            });
        }

        // 2) Yolları hesapla (Her düğüm için köke kadar yürüyerek)
        let mut path_buf = String::with_capacity(256);
        let mut parts: Vec<(u32, u32)> = Vec::with_capacity(32);

        for id in 0..entries.len() {
            parts.clear();
            let mut cur = id;
            let mut visited = 0;

            loop {
                let e = &entries[cur];
                parts.push((e.name_off, e.name_len));

                // Kök dizine ulaştık mı? (parent_frn == frn)
                if e.parent_frn == e.frn {
                    break;
                }

                // Ebeveyni bul
                let Some(&pid) = by_frn.get(&e.parent_frn) else {
                    break;
                };
                if pid == cur as u32 || visited > 256 {
                    break;
                }
                cur = pid as usize;
                visited += 1;
            }

            path_buf.clear();
            path_buf.push_str(&volumes[entries[id].volume_idx as usize]);
            if !path_buf.ends_with('\\') {
                path_buf.push('\\');
            }

            // Parçaları tersten (kökten aşağıya) birleştir
            let len = parts.len();
            for (i, &(off, plen)) in parts.iter().rev().enumerate() {
                path_buf.push_str(&names[off as usize..(off + plen) as usize]);
                if i < len - 1 {
                    path_buf.push('\\');
                }
            }

            let path_off = paths.len() as u32;
            paths.push_str(&path_buf);
            entries[id].path_off = path_off;
            entries[id].path_len = path_buf.len() as u32;
        }

        // 3) Trigram indeksi
        let trigram = TrigramIndex::build(
            entries.iter().map(|e| {
                paths[e.path_off as usize..(e.path_off + e.path_len) as usize].to_string()
            }),
        );

        // 4) Ada göre sırala
        let mut by_name: Vec<u32> = (0..entries.len() as u32).collect();
        by_name.sort_unstable_by(|&a, &b| {
            let ea = &entries[a as usize];
            let eb = &entries[b as usize];
            names[ea.name_off as usize..(ea.name_off + ea.name_len) as usize]
                .cmp(&names[eb.name_off as usize..(eb.name_off + eb.name_len) as usize])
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

    pub fn trigram_count(&self) -> usize {
        self.trigram.len()
    }

    fn entry(&self, id: u32) -> Entry {
        let e = &self.entries[id as usize];
        let name = self.names[e.name_off as usize..(e.name_off + e.name_len) as usize].to_string();
        let path = self.paths[e.path_off as usize..(e.path_off + e.path_len) as usize].to_string();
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
        let term = parse(&req.query);
        let mut needles: Vec<&str> = Vec::new();
        term.needles(&mut needles);

        let candidate_ids: Vec<u32> = if let Some(bm) = self.trigram.lookup(&needles) {
            bm.iter().collect()
        } else {
            (0..self.entries.len() as u32).collect()
        };

        let exclude_system = req.exclude_system;
        let popular_only = req.popular_only;
        let kind = req.kind;
        let need_meta = has_meta_terms(&term);

        use rayon::prelude::*;
        let matched: Vec<u32> = candidate_ids
            .into_par_iter()
            .filter(|&id| {
                let e = &self.entries[id as usize];
                let is_dir = e.attribs & 0x10 != 0;
                let path = &self.paths[e.path_off as usize..(e.path_off + e.path_len) as usize];
                let name = &self.names[e.name_off as usize..(e.name_off + e.name_len) as usize];

                if exclude_system {
                    if e.attribs & (0x2 | 0x4) != 0 {
                        return false;
                    }
                    if is_system_path(path) {
                        return false;
                    }
                }

                // EĞER tür seçili değilse (All) popüler uzantı filtresi çalışsın.
                // Tür seçiliyse (örn: Resim) popüler uzantı filtresini es geç.
                if popular_only && !is_dir && kind == FileKind::All {
                    if !is_popular_ext(path) {
                        return false;
                    }
                }

                // Dosya türü filtresi
                if !matches_kind(path, is_dir, &kind) {
                    return false;
                }

                term.matches_raw(path, name, is_dir, None, None)
            })
            .collect();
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

fn is_system_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.contains("\\windows\\")
        || lower.contains("\\program files")
        || lower.contains("\\programdata\\")
        || lower.contains("\\appdata\\")
        || lower.contains("\\$recycle.bin")
        || lower.contains("\\system volume information")
        || lower.contains("\\winsxs\\")
        || lower.contains("\\.git\\")
        || lower.contains("\\node_modules\\")
        || lower.contains("\\.venv\\")
        || lower.contains("\\target\\")
        || lower.contains("\\__pycache__\\")
        || lower.contains("\\.idea\\")
        || lower.ends_with("\\.git")
        || lower.ends_with("\\node_modules")
        || lower.ends_with("\\.venv")
        || lower.ends_with("\\target")
        || lower.ends_with("\\__pycache__")
        || lower.ends_with("\\.idea")
}

fn is_popular_ext(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let dot = match lower.rfind('.') {
        Some(i) => i,
        None => return false,
    };
    let slash = lower.rfind(|c| c == '\\' || c == '/').unwrap_or(0);
    if dot < slash {
        return false;
    }
    let ext = &lower[dot + 1..];
    POPULAR_EXTS.contains(&ext)
}

fn matches_kind(path: &str, is_dir: bool, kind: &FileKind) -> bool {
    if *kind == FileKind::All {
        return true;
    }
    if *kind == FileKind::Folder {
        return is_dir;
    }
    if is_dir {
        return false; // Seçilen tür klasör değilse, klasörleri gizle
    }

    let lower = path.to_ascii_lowercase();
    let ext = match lower.rfind('.') {
        Some(i) if i > lower.rfind(|c| c == '\\' || c == '/').unwrap_or(0) => &lower[i + 1..],
        _ => return false,
    };

    match kind {
        FileKind::Audio => ["mp3", "wav", "flac", "aac", "ogg", "m4a", "wma"].contains(&ext),
        FileKind::Compressed => {
            ["zip", "rar", "7z", "tar", "gz", "iso", "apk", "cab", "bz2", "xz"].contains(&ext)
        }
        FileKind::Document => [
            "doc", "docx", "xls", "xlsx", "ppt", "pptx", "pdf", "txt", "rtf", "odt", "ods",
            "odp", "csv", "md", "epub",
        ]
        .contains(&ext),
        FileKind::Executable => {
            ["exe", "bat", "cmd", "msi", "lnk", "ps1", "appref-ms", "jar"].contains(&ext)
        }
        FileKind::Image => [
            "jpg", "jpeg", "png", "gif", "bmp", "webp", "svg", "ico", "tiff", "heic",
        ]
        .contains(&ext),
        FileKind::Video => [
            "mp4", "mkv", "avi", "mov", "wmv", "flv", "webm", "m4v", "mpg", "mpeg",
        ]
        .contains(&ext),
        _ => false,
    }
}