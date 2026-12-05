//! Dosya Bulucu: Everything benzeri masaüstü arayüz.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use eframe::egui;
use egui_extras::{Column, TableBuilder};

use dosya_bulucu::proto::{Entry, QueryRequest, Request, Response, PIPE_NAME};

// ─────────────────────────────────────────────────────────────────────────
// Uygulama durumu
// ─────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortColumn {
    Name,
    Size,
    Date,
}

enum Msg {
    Results { total: u64, items: Vec<Entry>, more: bool },
    Status { entries: u64, trigrams: u64 },
    Error(String),
}

struct DosyaBulucuApp {
    query: String,
    results: Vec<Entry>,
    total: u64,
    more: bool,
    status: Option<(u64, u64)>,
    error: Option<String>,
    last_query: String,
    last_edit: Instant,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    in_flight: bool,
    limit: u64,
    about_open: bool,
    selected: Option<usize>,
    show_system: bool,
    show_all_exts: bool,
    sort_col: SortColumn,
    sort_asc: bool,
}

impl DosyaBulucuApp {
    fn new() -> Self {
        let (tx, rx) = channel();
        let app = Self {
            query: String::new(),
            results: Vec::new(),
            total: 0,
            more: false,
            status: None,
            error: None,
            last_query: String::new(),
            last_edit: Instant::now(),
            tx,
            rx,
            in_flight: false,
            limit: 500,
            about_open: false,
            selected: None,
            show_system: false,
            show_all_exts: false,
            sort_col: SortColumn::Name,
            sort_asc: true,
        };
        app.refresh_status();
        app
    }

    fn refresh_status(&self) {
        let tx = self.tx.clone();
        std::thread::spawn(move || match request(&Request::Status) {
            Ok(Response::Status { entries, trigrams, .. }) => {
                let _ = tx.send(Msg::Status { entries, trigrams });
            }
            Ok(_) => {}
            Err(e) => { let _ = tx.send(Msg::Error(e)); }
        });
    }

    fn search(&mut self, q: String) {
        if self.in_flight { return; }
        self.in_flight = true;
        let tx = self.tx.clone();
        let limit = self.limit;
        let exclude_system = !self.show_system;
        let popular_only = !self.show_all_exts;
        std::thread::spawn(move || {
            let req = Request::Query(QueryRequest {
                query: q,
                limit: Some(limit),
                offset: 0,
                want_size: true,
                want_mtime: true,
                exclude_system,
                popular_only,
            });
            match request(&req) {
                Ok(Response::Results { total, items, more, .. }) => {
                    let _ = tx.send(Msg::Results { total, items, more });
                }
                Ok(Response::Error { message }) => { let _ = tx.send(Msg::Error(message)); }
                Ok(_) => { let _ = tx.send(Msg::Error("beklenmeyen yanıt".into())); }
                Err(e) => { let _ = tx.send(Msg::Error(e)); }
            }
        });
    }

    fn drain(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Results { total, mut items, more } => {
                    // YENİ: Yol kısaltma ve tekilleştirme (Development 1)
                    if !self.last_query.contains(':') && !self.last_query.contains('|') && !self.last_query.contains('!') {
                        for item in &mut items {
                            let trimmed = trim_path_to_query(&item.path, &self.last_query);
                            if trimmed != item.path {
                                item.path = trimmed;
                                item.is_dir = true; // Kısaltılan yol her zaman klasördür
                            }
                        }
                        items.sort_by(|a, b| a.path.cmp(&b.path));
                        items.dedup_by(|a, b| a.path == b.path);
                    }

                    self.results = items;
                    self.total = total;
                    self.more = more;
                    self.error = None;
                    self.in_flight = false;
                    self.selected = None;
                    self.apply_sort();
                }
                Msg::Status { entries, trigrams } => { self.status = Some((entries, trigrams)); }
                Msg::Error(e) => {
                    self.error = Some(e);
                    self.in_flight = false;
                }
            }
        }
    }

    fn apply_sort(&mut self) {
        let col = self.sort_col;
        let asc = self.sort_asc;
        self.results.sort_by(|a, b| {
            let ord = match col {
                SortColumn::Name => a.path.to_lowercase().cmp(&b.path.to_lowercase()),
                SortColumn::Size => a.size.unwrap_or(0).cmp(&b.size.unwrap_or(0)),
                SortColumn::Date => a.mtime_ft.unwrap_or(0).cmp(&b.mtime_ft.unwrap_or(0)),
            };
            if asc { ord } else { ord.reverse() }
        });
    }

    fn set_sort(&mut self, col: SortColumn) {
        if self.sort_col == col {
            self.sort_asc = !self.sort_asc;
        } else {
            self.sort_col = col;
            self.sort_asc = col == SortColumn::Name;
        }
        self.apply_sort();
    }
}

// ─────────────────────────────────────────────────────────────────────────
// Yardımcı Fonksiyonlar
// ─────────────────────────────────────────────────────────────────────────

/// Path içindeki sorgu kelimesini bulana kadar olan kısmı döndürür.
/// Örn: "C:\...\Bilirkisi_Programlari\.venv\abc" + "programlar" -> "C:\...\Bilirkisi_Programlari"
fn trim_path_to_query(path: &str, query: &str) -> String {
    let q_lower = query.to_lowercase();
    let parts: Vec<&str> = path.split('\\').collect();
    let mut result = Vec::new();
    for part in parts {
        result.push(part);
        if part.to_lowercase().contains(&q_lower) {
            break;
        }
    }
    result.join("\\")
}

fn open_path(path: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        let to_wide = |s: &str| -> Vec<u16> {
            OsStr::new(s).encode_wide().chain(Some(0)).collect()
        };
        let op = to_wide("open");
        let file = to_wide(path);
        let ret = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(), op.as_ptr(), file.as_ptr(),
                std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL,
            )
        };
        if (ret as usize) > 32 { Ok(()) } else {
            Err(format!("Açılamadı (kod {}): {}", ret as isize, path))
        }
    }
    #[cfg(not(windows))]
    { let _ = path; Err("Yalnızca Windows".into()) }
}

fn show_in_explorer(path: &str) -> Result<(), String> {
    std::process::Command::new("explorer.exe")
        .arg(format!("/select,{}", path))
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn format_size(size: u64) -> String {
    const UNITS: &[&str] = &["B", "KB", "MB", "GB", "TB"];
    let mut s = size as f64;
    let mut unit = 0;
    while s >= 1024.0 && unit < UNITS.len() - 1 {
        s /= 1024.0;
        unit += 1;
    }
    if unit == 0 { format!("{} {}", size, UNITS[unit]) }
    else { format!("{:.1} {}", s, UNITS[unit]) }
}

fn format_date(ft: i64) -> String {
    let unix = ft / 10_000_000 - 11_644_473_600;
    if let Ok(ts) = jiff::Timestamp::from_second(unix) {
        ts.to_zoned(jiff::tz::TimeZone::system())
            .strftime("%Y-%m-%d %H:%M").to_string()
    } else { "—".into() }
}

// ─────────────────────────────────────────────────────────────────────────
// Hakkında Metni (Development 4)
// ─────────────────────────────────────────────────────────────────────────

const ABOUT_TEXT: &str = "\
Dosya Bulucu v1.0.0

Windows NTFS dosya sisteminizde anlık, hızlı ve akıllı arama \
yapmanızı sağlayan açık kaynaklı bir masaüstü uygulamasıdır. \
Voidtools Everything uygulamasından ilham alınarak geliştirilmiştir.

NASIL ÇALIŞIR?
Arka planda çalışan 'servis' servisi, sabit disklerinizdeki tüm dosya \
adlarını saniyeler içinde tarar ve Trigram tabanlı ters indeks \
sayesinde seçici sorguları milisaniyeler içinde yanıtlar.

ÖZELLİKLER:
• Everything uyumlu arama sözdizimi (ext:pdf, size:>1mb, dm:lastweek)
• Anlık ve akıllı sonuçlar (sistem dosyaları ve ilgisiz uzantılar gizli)
• Sağ panelde resim ve klasör içeriği önizlemesi
• Gelişmiş sıralama (Ad, Boyut, Tarih)
• Çift tıkla aç · sağ tık menüsü · Enter ile aç

TEŞEKKÜRLER:
Rust programlama dili, egui arayüz kütüphanesi ve açık kaynak \
topluluğuna teşekkürler.

Geliştirici: Nihat
Lisans: MIT
";

// ─────────────────────────────────────────────────────────────────────────
// egui::App
// ─────────────────────────────────────────────────────────────────────────

impl eframe::App for DosyaBulucuApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain();

        // Üst panel
        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            egui::menu::bar(ui, |ui| {
                ui.menu_button("Ayarlar", |ui| {
                    if ui.checkbox(&mut self.show_system, "Sistem dosyalarını göster").changed() {
                        self.last_edit = Instant::now() - Duration::from_millis(200);
                    }
                    if ui.checkbox(&mut self.show_all_exts, "Tüm uzantıları göster").changed() {
                        self.last_edit = Instant::now() - Duration::from_millis(200);
                    }
                });
                ui.menu_button("Yardım", |ui| {
                    if ui.button("Hakkında").clicked() {
                        self.about_open = true;
                        ui.close_menu();
                    }
                });
            });
            ui.horizontal(|ui| {
                ui.heading("Dosya Bulucu");
                ui.separator();
                match self.status {
                    Some((e, t)) => { ui.label(format!("{e} girdi · {t} trigram")); }
                    None => { ui.label("bağlanıyor…"); }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("⟳ Yenile").clicked() { self.refresh_status(); }
                });
            });
        });

        // Alt panel (Development 3)
        egui::TopBottomPanel::bottom("bottom").show(ctx, |ui| {
            ui.horizontal(|ui| {
                if let Some(e) = &self.error {
                    ui.colored_label(egui::Color32::RED, e);
                } else if self.in_flight {
                    ui.label("⏳ aranıyor…");
                } else {
                    ui.label(format!("Ekranda: {} · Toplam: {} sonuç", self.results.len(), self.total));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label("limit:");
                    ui.add(egui::DragValue::new(&mut self.limit).range(1..=100_000).speed(10));
                });
            });
        });

        // Sağ Panel - Önizleme (Development 2)
        egui::SidePanel::right("preview_panel")
            .resizable(true)
            .default_width(320.0)
            .min_width(200.0)
            .show(ctx, |ui| {
                ui.heading("Önizleme");
                ui.separator();

                if let Some(idx) = self.selected {
                    if let Some(entry) = self.results.get(idx) {
                        let path = entry.path.clone();
                        let is_dir = entry.is_dir;

                        if ui.button("🚀 Dosyayı / Klasörü Aç").clicked() {
                            let _ = open_path(&path);
                        }
                        ui.add_space(4.0);
                        ui.label(egui::RichText::new(&path).monospace().weak());
                        ui.separator();

                        if is_dir {
                            // Development 2: Klasör içeriğini listele
                            ui.label(egui::RichText::new("Klasör İçeriği:").strong());
                            egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
                                if let Ok(read_dir) = std::fs::read_dir(&path) {
                                    let mut count = 0;
                                    for e in read_dir.flatten() {
                                        if let Ok(file_type) = e.file_type() {
                                            let icon = if file_type.is_dir() { "📁" } else { "📄" };
                                            let name = e.file_name().to_string_lossy().into_owned();
                                            ui.label(format!("{} {}", icon, name));
                                            count += 1;
                                        }
                                    }
                                    if count == 0 { ui.label("Klasör boş."); }
                                } else {
                                    ui.label(egui::RichText::new("İçerik okunamadı (Erişim engellendi).").color(egui::Color32::RED));
                                }
                            });
                        } else {
                            // Dosya önizleme (Resim ise göster)
                            let ext = std::path::Path::new(&path).extension()
                                .and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
                            
                            if ["jpg", "jpeg", "png", "gif", "bmp", "webp"].contains(&ext.as_str()) {
                                let uri = format!("file://{}", path.replace('\\', "/"));
                                let img = egui::Image::new(uri).max_width(ui.available_width());
                                if ui.add(img).clicked() {
                                    let _ = open_path(&path);
                                }
                            } else {
                                ui.label("Bu dosya türü için görsel önizleme desteklenmiyor.");
                                ui.label("Açmak için yukarıdaki butona tıklayın.");
                            }
                        }
                    }
                } else {
                    ui.label("Önizlemek için sonuçlardan birine tıklayın.");
                }
            });

        // Orta panel (Sonuç listesi)
        egui::CentralPanel::default().show(ctx, |ui| {
            let response = ui.add_sized(
                [ui.available_width(), 34.0],
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text("ara…  örn: ext:pdf size:>1mb, kernel32.dll, rapor !taslak")
                    .font(egui::TextStyle::Monospace),
            );

            if response.changed() { self.last_edit = Instant::now(); }

            if self.query != self.last_query && !self.in_flight
                && self.last_edit.elapsed() > Duration::from_millis(150)
            {
                self.last_query = self.query.clone();
                self.search(self.query.clone());
            }
            if self.in_flight || self.query != self.last_query {
                ctx.request_repaint_after(Duration::from_millis(50));
            }

            ui.separator();

            if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                if let Some(i) = self.selected {
                    if let Some(e) = self.results.get(i) {
                        if let Err(err) = open_path(&e.path) { self.error = Some(err); }
                    }
                }
            }

            let mut pending_open: Option<usize> = None;
            let mut pending_error: Option<String> = None;
            let mut next_sort: Option<SortColumn> = None;

            let arrow_asc = if self.sort_asc { " ▲" } else { " ▼" };
            let name_lbl = format!("Dosya Adı{}", if self.sort_col == SortColumn::Name { arrow_asc } else { "" });
            let size_lbl = format!("Boyut{}", if self.sort_col == SortColumn::Size { arrow_asc } else { "" });
            let date_lbl = format!("Son Değiştirilme{}", if self.sort_col == SortColumn::Date { arrow_asc } else { "" });

            TableBuilder::new(ui)
                .striped(true)
                .column(Column::initial(400.0).at_least(150.0).resizable(true))
                .column(Column::initial(100.0).at_least(60.0).resizable(true))
                .column(Column::initial(150.0).at_least(100.0).resizable(true))
                .header(22.0, |mut header| {
                    header.col(|ui| {
                        if ui.button(name_lbl).clicked() { next_sort = Some(SortColumn::Name); }
                    });
                    header.col(|ui| {
                        if ui.button(size_lbl).clicked() { next_sort = Some(SortColumn::Size); }
                    });
                    header.col(|ui| {
                        if ui.button(date_lbl).clicked() { next_sort = Some(SortColumn::Date); }
                    });
                })
                .body(|body| {
                    body.rows(24.0, self.results.len(), |mut row| {
                        let i = row.index();
                        let e = &self.results[i];
                        let icon = if e.is_dir { "📁" } else { "📄" };
                        let selected = self.selected == Some(i);

                        row.col(|ui| {
                            let mut rt = egui::RichText::new(format!("{} {}", icon, e.path));
                            if selected { rt = rt.background_color(ui.visuals().selection.bg_fill); }
                            let resp = ui.add(egui::Label::new(rt).sense(egui::Sense::click())).on_hover_text(&e.path);

                            let entry_path = e.path.clone();
                            let is_dir = e.is_dir;

                            resp.context_menu(|ui| {
                                if ui.button("Aç").clicked() {
                                    if let Err(err) = open_path(&entry_path) { pending_error = Some(err); }
                                    ui.close_menu();
                                }
                                if ui.button("Klasörde Aç").clicked() {
                                    let path = if is_dir { entry_path.clone() } else {
                                        std::path::Path::new(&entry_path).parent().and_then(|p| p.to_str()).unwrap_or(&entry_path).to_string()
                                    };
                                    if let Err(err) = show_in_explorer(&path) { pending_error = Some(err); }
                                    ui.close_menu();
                                }
                                if ui.button("Yolu kopyala").clicked() {
                                    ui.output_mut(|o| o.copied_text = entry_path.clone());
                                    ui.close_menu();
                                }
                            });

                            if resp.clicked() { self.selected = Some(i); }
                            if resp.double_clicked() { pending_open = Some(i); }
                        });

                        row.col(|ui| { ui.label(e.size.map(format_size).unwrap_or_else(|| "—".into())); });
                        row.col(|ui| { ui.label(e.mtime_ft.map(format_date).unwrap_or_else(|| "—".into())); });
                    });
                });

            if let Some(col) = next_sort { self.set_sort(col); }
            if let Some(i) = pending_open {
                if let Some(e) = self.results.get(i) {
                    self.selected = Some(i);
                    if let Err(err) = open_path(&e.path) { self.error = Some(err); }
                }
            }
            if let Some(err) = pending_error { self.error = Some(err); }
        });

        if self.about_open {
            let mut open = true;
            egui::Window::new("Hakkında")
                .open(&mut open).resizable(false).collapsible(false).default_width(420.0)
                .show(ctx, |ui| {
                    ui.add_space(4.0);
                    for line in ABOUT_TEXT.lines() {
                        if line.is_empty() { ui.add_space(6.0); }
                        else if line.ends_with(':') || line == "Dosya Bulucu v1.0.0" { ui.label(egui::RichText::new(line).strong()); }
                        else { ui.label(line); }
                    }
                });
            if !open || ctx.input(|i| i.key_pressed(egui::Key::Escape)) { self.about_open = false; }
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────
// Giriş noktası
// ─────────────────────────────────────────────────────────────────────────

fn request(req: &Request) -> Result<Response, String> {
    #[cfg(not(windows))]
    { let _ = req; Err("Yalnızca Windows".into()) }
    #[cfg(windows)]
    {
        let mut pipe = dosya_bulucu::pipe::connect(PIPE_NAME).map_err(|e| format!("bağlanma: {e}"))?;
        let bytes = serde_json::to_vec(req).map_err(|e| e.to_string())?;
        dosya_bulucu::pipe::write_frame(&mut pipe, &bytes).map_err(|e| format!("yazma: {e}"))?;
        let resp = dosya_bulucu::pipe::read_frame(&mut pipe).map_err(|e| format!("okuma: {e}"))?;
        serde_json::from_slice(&resp).map_err(|e| format!("ayrıştırma: {e}"))
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1100.0, 700.0]) // Sağ panel için biraz daha genişlettik
            .with_min_inner_size([700.0, 400.0])
            .with_title("Dosya Bulucu"),
        ..Default::default()
    };
    eframe::run_native("Dosya Bulucu", options, Box::new(|cc| {
        // Resim yükleyicileri başlat (Development 1)
        egui_extras::install_image_loaders(&cc.egui_ctx);
        Ok(Box::new(DosyaBulucuApp::new()))
    }))
}