//! dosya-bulucu-cli: Komut satırı arayüzü.

use std::io::Write;
use std::process::ExitCode;

use dosya_bulucu::pipe;
use dosya_bulucu::proto::{FileKind, QueryRequest, Request, Response, PIPE_NAME};

/// es.exe ile aynı olan çıkış kodları.
const OK: u8 = 0;
const BAD_PARAM: u8 = 4;
const UNKNOWN_SWITCH: u8 = 6;
const PROTOCOL: u8 = 7;
const NOT_RUNNING: u8 = 8;

#[derive(Default)]
struct Cli {
    help: bool,
    version: bool,
    status: bool,
    json: bool,
    limit: Option<u64>,
    offset: u64,
    query: String,
    error: Option<String>,
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cli = parse_args(&args);

    if let Some(msg) = cli.error {
        eprintln!("dosya-bulucu-cli: {msg}");
        eprintln!("Kullanım için --help yazın");
        return ExitCode::from(UNKNOWN_SWITCH);
    }
    if cli.help {
        print_help();
        return ExitCode::SUCCESS;
    }
    if cli.version {
        println!("dosya-bulucu-cli {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }

    #[cfg(not(windows))]
    {
        eprintln!("Hata: Bu istemci yalnızca Windows'ta çalışır (servise bağlanır).");
        return ExitCode::from(NOT_RUNNING);
    }

    #[cfg(windows)]
    {
        run(cli)
    }
}

#[cfg(windows)]
fn run(cli: Cli) -> ExitCode {
    let mut pipe = match pipe::connect(PIPE_NAME) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("Hata: Servise bağlanılamadı: {e}");
            eprintln!("Not: dosya-bulucu-servis arka planda çalışıyor mu?");
            return ExitCode::from(NOT_RUNNING);
        }
    };

    let req = if cli.status {
        Request::Status
    } else {
        Request::Query(QueryRequest {
            query: cli.query.clone(),
            limit: cli.limit,
            offset: cli.offset,
            want_size: true,
            want_mtime: true,
            exclude_system: true,          // CLI varsayılan olarak sistem dosyalarını gizler
            popular_only: false,           // CLI'de kullanıcı ne ararsa onu görsün
            kind: FileKind::All,           // Tüm türler
        })
    };
    
    let req_bytes = serde_json::to_vec(&req).unwrap();
    if let Err(e) = pipe::write_frame(&mut pipe, &req_bytes) {
        eprintln!("Hata: Sunucuya yazılamadı: {e}");
        return ExitCode::from(PROTOCOL);
    }
    
    let resp_bytes = match pipe::read_frame(&mut pipe) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("Hata: Sunucudan okunamadı: {e}");
            return ExitCode::from(PROTOCOL);
        }
    };
    
    let resp: Response = match serde_json::from_slice(&resp_bytes) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("Hata: Geçersiz yanıt formatı: {e}");
            return ExitCode::from(PROTOCOL);
        }
    };

    let mut out = std::io::stdout().lock();
    match resp {
        Response::Hello { server, entries, .. } => {
            println!("{server} ({entries} girdi)");
            ExitCode::from(OK)
        }
        Response::Status { entries, trigrams, .. } => {
            println!("Servis Durumu: {entries} girdi, {trigrams} trigram");
            ExitCode::from(OK)
        }
        Response::Results { items, total, .. } => {
            if cli.json {
                let _ = writeln!(out, "{}", serde_json::to_string_pretty(&items).unwrap());
            } else {
                for e in items {
                    if writeln!(out, "{}", e.path).is_err() { break; }
                }
            }
            eprintln!("Toplam: {total} sonuç");
            ExitCode::from(OK)
        }
        Response::Error { message } => {
            eprintln!("Sunucu Hatası: {message}");
            ExitCode::from(BAD_PARAM)
        }
    }
}

fn parse_args(args: &[String]) -> Cli {
    let mut c = Cli::default();
    let mut parts = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help"    => { c.help = true; i += 1; }
            "-v" | "--version" => { c.version = true; i += 1; }
            "--status"         => { c.status = true; i += 1; }
            "--json"           => { c.json = true; i += 1; }
            "-n" | "--limit"   => {
                if let Some(v) = args.get(i + 1) {
                    match v.parse() { 
                        Ok(n) => c.limit = Some(n),
                        Err(_) => { c.error = Some(format!("-n geçersiz sayı: {v}")); return c; } 
                    }
                    i += 2;
                } else {
                    c.error = Some("-n bir sayı bekliyor".into());
                    return c;
                }
            }
            "--offset" => {
                if let Some(v) = args.get(i + 1) {
                    match v.parse() { 
                        Ok(n) => c.offset = n,
                        Err(_) => { c.error = Some(format!("--offset geçersiz sayı: {v}")); return c; } 
                    }
                    i += 2;
                } else {
                    c.error = Some("--offset bir sayı bekliyor".into());
                    return c;
                }
            }
            s if s.starts_with('-') && s.len() > 1 => {
                c.error = Some(format!("Bilinmeyen parametre: {s}"));
                return c;
            }
            s => { parts.push(s.to_string()); i += 1; }
        }
    }
    c.query = parts.join(" ");
    c
}

fn print_help() {
    println!(r#"Dosya Bulucu CLI - Hızlı dosya arama aracı

KULLANIM:
    dosya-bulucu-cli [SEÇENEKLER] [SORGU]

SORGU SÖZDİZİMİ:
    rapor.pdf               her yerde ara
    ext:pdf size:>1mb       tür + boyut
    report !draft           report içeren ama draft içermeyen
    dm:lastmonth            son 30 gün içinde değişenler

SEÇENEKLER:
    -n, --limit N           en fazla N sonuç getir
    --offset N              ilk N sonucu atla
    --json                  JSON formatında çıktı ver
    --status                Servis ve indeks durumunu göster
    -h, --help              Bu yardım menüsünü göster
    -v, --version           Sürüm bilgisini göster

ÇIKIŞ KODLARI:
    0 başarılı · 4 geçersiz parametre · 6 bilinmeyen parametre
    7 protokol hatası · 8 servis çalışmıyor
"#);
}