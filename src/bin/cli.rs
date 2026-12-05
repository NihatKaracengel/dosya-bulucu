use std::io::Write;
use std::process::ExitCode;
use dosya_bulucu::pipe;
use dosya_bulucu::proto::{QueryRequest, Request, Response, PIPE_NAME};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("dosya_bulucu — indeksli hızlı arama. Kullanım: dosya_bulucu [SEÇ] SORGU\n\
                  \n  -n N, --limit N, --offset N, --json, --status");
        return ExitCode::SUCCESS;
    }

    #[cfg(not(windows))]
    { eprintln!("dosya_bulucu: yalnızca Windows"); return ExitCode::from(8); }

    #[cfg(windows)]
    run(args)
}

#[cfg(windows)]
fn run(args: Vec<String>) -> ExitCode {
    let mut query = String::new();
    let mut limit: Option<u64> = None;
    let mut offset: u64 = 0;
    let mut json = false;
    let mut status = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-n" | "--limit" => { limit = args.get(i+1).and_then(|v| v.parse().ok()); i += 2; }
            "--offset" => { offset = args.get(i+1).and_then(|v| v.parse().ok()).unwrap_or(0); i += 2; }
            "--json" => { json = true; i += 1; }
            "--status" => { status = true; i += 1; }
            s => { if !query.is_empty() { query.push(' '); } query.push_str(s); i += 1; }
        }
    }

    let mut pipe = match pipe::connect(PIPE_NAME) {
        Ok(p) => p,
        Err(e) => { eprintln!("dosya_bulucu: servis'e bağlanılamadı: {e}"); return ExitCode::from(8); }
    };
    let req = if status { Request::Status }
              else { Request::Query(QueryRequest {
                  query, limit, offset, want_size: false, want_mtime: false, exclude_system: true, popular_only: false,
              }) };
    if pipe::write_frame(&mut pipe, &serde_json::to_vec(&req).unwrap()).is_err() {
        return ExitCode::from(7);
    }
    let resp: Response = match pipe::read_frame(&mut pipe)
        .ok().and_then(|b| serde_json::from_slice(&b).ok())
    {
        Some(r) => r,
        None => return ExitCode::from(7),
    };
    let mut out = std::io::stdout().lock();
    match resp {
        Response::Hello { server, entries, .. } => { println!("{server} ({entries} girdi)"); }
        Response::Status { entries, trigrams, metadata_pending } => {
            println!("servis: {entries} girdi, {trigrams} trigram{}",
                     if metadata_pending { " (metadata beklemede)" } else { "" });
        }
        Response::Results { items, total, metadata_pending, .. } => {
            if metadata_pending { eprintln!("dosya_bulucu: uyarı: bazı boyutlar henüz okunmadı"); }
            if json {
                let _ = writeln!(out, "{}", serde_json::to_string_pretty(&items).unwrap());
            } else {
                for e in &items { let _ = writeln!(out, "{}", e.path); }
            }
            eprintln!("dosya_bulucu: {total} sonuç");
        }
        Response::Error { message } => { eprintln!("dosya_bulucu: {message}"); return ExitCode::from(4); }
    }
    ExitCode::SUCCESS
}