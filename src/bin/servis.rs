use std::io;
use std::sync::Arc;
use std::time::Instant;

use dosya_bulucu::index::{self, Index};
use dosya_bulucu::mft;
use dosya_bulucu::pipe;
use dosya_bulucu::proto::{Request, Response, PIPE_NAME, PROTO_VERSION};

#[cfg(windows)]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> io::Result<()> {
    let volumes = parse_volumes();
    eprintln!("servis: {} hacim taranıyor", volumes.len());

    let t0 = Instant::now();
    let mut raw: Vec<(u8, mft::RawEntry)> = Vec::new();
    for (i, v) in volumes.iter().enumerate() {
        match mft::enumerate_volume(v) {
            Ok(entries) => {
                eprintln!("servis: {v}: {} girdi", entries.len());
                raw.extend(entries.into_iter().map(|e| (i as u8, e)));
            }
            Err(e) => eprintln!("servis: {v}: {e} (yönetici hakları gerekli)"),
        }
    }
    eprintln!("servis: USN {} ms", t0.elapsed().as_millis());

    let t1 = Instant::now();
    let idx = Arc::new(Index::build(volumes, raw));
    eprintln!("servis: trigram indeksi {} ms, {} girdi, {} trigram",
          t1.elapsed().as_millis(), idx.entries.len(), idx.trigram_count());

    // Bağlantı döngüsü.
    loop {
        let mut pipe = match pipe::listen_once(PIPE_NAME) {
            Ok(p) => p,
            Err(e) => { eprintln!("servis: listen: {e}"); continue; }
        };
        let idx = idx.clone();
        std::thread::spawn(move || {
            if let Err(e) = serve(&mut pipe, &idx) { eprintln!("servis: bağlantı: {e}"); }
        });
    }
}

fn parse_volumes() -> Vec<String> {
    let mut v = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--root" => if let Some(r) = args.next() { v.push(r.trim_end_matches('\\').to_string()); },
            "-h" | "--help" => { println!("usage: servis [--root C:]..."); std::process::exit(0); }
            _ => {}
        }
    }
    if v.is_empty() { v = mft::fixed_drive_roots(); }
    v
}

fn serve(pipe: &mut std::fs::File, idx: &Index) -> io::Result<()> {
    loop {
        let bytes = match pipe::read_frame(pipe) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(e) => return Err(e),
        };
        let req: Request = match serde_json::from_slice(&bytes) {
            Ok(r) => r,
            Err(e) => {
                let r = Response::Error { message: format!("geçersiz istek: {e}") };
                pipe::write_frame(pipe, &serde_json::to_vec(&r).unwrap())?;
                continue;
            }
        };
        let resp = handle(req, idx);
        pipe::write_frame(pipe, &serde_json::to_vec(&resp).unwrap())?;
    }
}

fn handle(req: Request, idx: &Index) -> Response {
    match req {
        Request::Hello { proto } => {
            if proto != PROTO_VERSION {
                return Response::Error { message: format!("protokol uyuşmazlığı: {proto} vs {PROTO_VERSION}") };
            }
            Response::Hello {
                proto: PROTO_VERSION,
                server: format!("servis {}", env!("CARGO_PKG_VERSION")),
                entries: idx.entries.len() as u64,
            }
        }
        Request::Status => Response::Status {
            entries: idx.entries.len() as u64,
            trigrams: idx.trigram_count() as u64,
            metadata_pending: idx.metadata_pending.load(std::sync::atomic::Ordering::Relaxed),
        },
        Request::Query(req) => {
            let (mut ids, want_meta) = idx.query(&req);
            // `size:`/`dm:` varsa `by_size`'ı kur (ilk sorguda bir kez).
            if want_meta { idx.ensure_by_size(); }
            // Varsayılan sıralama: ada göre (by_name'den pozisyon).
            // Basitlik için `ids` zaten ada göre sıralı gelir (trigram'dan
            // değilse `by_name` sırasına göre yeniden sırala).
            sort_ids(&mut ids, idx);
            let (page, total, more) = index::paginate(&ids, req.offset, req.limit);
            let items = idx.collect(page, req.want_size || req.want_mtime || want_meta);
            Response::Results { total, items, more,
                                 metadata_pending: idx.metadata_pending.load(std::sync::atomic::Ordering::Relaxed) }
        }
    }
}

fn sort_ids(ids: &mut [u32], idx: &Index) {
    ids.sort_unstable_by_key(|id| {
        idx.by_name_pos.get(id).copied().unwrap_or(u32::MAX)
    });
}