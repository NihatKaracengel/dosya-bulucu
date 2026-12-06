use serde::{Deserialize, Serialize};

pub const PIPE_NAME: &str = r"\\.\pipe\dosya-bulucu-v1";
pub const PROTO_VERSION: u32 = 1;

/// Everything'deki gibi dosya türü filtreleme seçenekleri.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    All,
    Audio,
    Compressed,
    Document,
    Executable,
    Folder,
    Image,
    Video,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct QueryRequest {
    pub query: String,
    pub limit: Option<u64>,
    pub offset: u64,
    pub want_size: bool,
    pub want_mtime: bool,
    pub exclude_system: bool,
    pub popular_only: bool,
    pub kind: FileKind, // ← EKLENDİ
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct Entry {
    pub path: String,
    pub name: String,
    pub is_dir: bool,
    pub size: Option<u64>,
    /// Windows FILETIME: 100 ns ticks, 1601-01-01 UTC.
    pub mtime_ft: Option<i64>,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct VolumeStatus {
    pub root: String,
    pub entries: u64,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct DaemonStatus {
    pub volumes: Vec<VolumeStatus>,
    pub entries: u64,
    pub trigrams: u64,
    pub metadata_pending: bool,
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "type")]
pub enum Request {
    Hello { proto: u32 },
    Query(QueryRequest),
    Status,
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "type")]
pub enum Response {
    Hello { proto: u32, server: String, entries: u64 },
    Results { total: u64, items: Vec<Entry>, more: bool, metadata_pending: bool },
    Status { entries: u64, trigrams: u64, metadata_pending: bool },
    Error { message: String },
}