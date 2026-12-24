#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Dosya Bulucu: Everything benzeri, tek başına çalışan masaüstü uygulaması.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, RwLock};

use eframe::egui;
use egui_extras::{Column, TableBuilder};

use dosya_bulucu::index::{katla, Index};
use dosya_bulucu::proto::{Entry, FileKind, QueryRequest};

fn log_path() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    let mut p = std::path::PathBuf::from(base);
    p.push("dosya-bulucu");
    std::fs::create_dir_all(&p).ok()?;
    p.push("startup.log");
    Some(p)
}

fn log(msg: &str) {
    if let Some(p) = log_path() {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
            let _ = writeln!(f, "{}", msg);
        }
    }
}

#[cfg(windows)]
fn show_message(title: &str, text: &str) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
    let t: Vec<u16> = std::ffi::OsStr::new(title).encode_wide().chain(Some(0)).collect();
    let m: Vec<u16> = std::ffi::OsStr::new(text).encode_wide().chain(Some(0)).collect();
    unsafe {
        MessageBoxW(std::ptr::null_mut(), m.as_ptr(), t.as_ptr(), MB_OK | MB_ICONERROR);
    }
}

// ─────────────────────────────────────────────────────────────────────────
// Önbellek dosyası yolu
// ─────────────────────────────────────────────────────────────────────────

fn index_cache_path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    let mut p = PathBuf::from(base);
    p.push("dosya-bulucu");
    std::fs::create_dir_all(&p).ok()?;
    p.push("index.cache");
    Some(p)
}

// ─────────────────────────────────────────────────────────────────────────
// Yönetici İzni Kontrolü (UAC)
// ─────────────────────────────────────────────────────────────────────────

#[cfg(windows)]
fn ensure_elevated() {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{IsUserAnAdmin, ShellExecuteW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    unsafe {
        if IsUserAnAdmin() == 0 {
            let args = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
            let args_w: Vec<u16> = OsStr::new(&args).encode_wide().chain(Some(0)).collect();
            let exe = match std::env::current_exe() {
                Ok(p) => p,
                Err(_) => return,
            };
            let exe_w: Vec<u16> = exe.as_os_str().encode_wide().chain(Some(0)).collect();
            let verb_w: Vec<u16> = OsStr::new("runas")
                .encode_wide()
                .chain(Some(0))
                .collect();

                        let ret = ShellExecuteW(
                std::ptr::null_mut(),
                verb_w.as_ptr(),
                exe_w.as_ptr(),
                args_w.as_ptr(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            );
            if (ret as usize) > 32 {
                std::process::exit(0);
            } else {
                let msg = format!("runas basarisiz: ShellExecuteW donusu = {}", ret as usize);
                log(&msg);
                #[cfg(windows)]
                show_message("Dosya Bulucu", "Yonetici olarak yeniden baslatilamadi. Program normal yetkilerle acilacak; MFT taramasi basarisiz olabilir.");
                // exit etme, normal devam et
            }
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────
// Uygulama Durumu
// ─────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortColumn {
    Name,
    Path,
    Size,
    Date,
}

enum Msg {
    Results {
        query: String,
        total: u64,
        items: Vec<Entry>,
        more: bool,
    },
    Error(String),
}

struct DosyaBulApp {
    query: String,
    results: Vec<Entry>,
    total: u64,
    more: bool,
    status: Option<(u64, u64)>,
    error: Option<String>,
    last_query: String,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    limit: u64,
    about_open: bool,
    selected: HashSet<usize>,
    last_clicked: Option<usize>,
    delete_confirm: bool,
    show_system: bool,
    show_all_exts: bool,
    file_kind: FileKind,
    sort_col: SortColumn,
    sort_asc: bool,
    index_data: Arc<RwLock<Option<Index>>>,
    status_loaded: bool,
    index_gen: Arc<AtomicU64>,
    last_index_gen: u64,
}

impl DosyaBulApp {
    fn new(index_data: Arc<RwLock<Option<Index>>>, index_gen: Arc<AtomicU64>) -> Self {
        let (tx, rx) = channel();
        Self {
            query: String::new(),
            results: Vec::new(),
            total: 0,
            more: false,
            status: None,
            error: None,
            last_query: String::new(),
            tx,
            rx,
            limit: 500,
            about_open: false,
            selected: HashSet::new(),
            last_clicked: None,
            delete_confirm: false,
            show_system: false,
            show_all_exts: false,
            file_kind: FileKind::All,
            sort_col: SortColumn::Name,
            sort_asc: true,
            index_data,
            status_loaded: false,
            index_gen,
            last_index_gen: 0,
        }
    }

    fn search(&mut self, q: String) {
        let tx = self.tx.clone();
        let limit = self.limit;
        let exclude_system = !self.show_system;
        let popular_only = !self.show_all_exts;
        let kind = self.file_kind;
        let idx_arc = self.index_data.clone();

        std::thread::spawn(move || {
            let guard = idx_arc.read().unwrap();
            if let Some(idx) = guard.as_ref() {
                let req = QueryRequest {
                    query: q.clone(),
                    limit: Some(limit),
                    offset: 0,
                    want_size: true,
                    want_mtime: true,
                    exclude_system,
                    popular_only,
                    kind,
                };
                let (mut ids, want_meta) = idx.query(&req);
                let total = ids.len() as u64;

                if let Some(l) = req.limit {
                    ids.truncate(l as usize);
                }

                let items = idx.collect(&ids, want_meta || req.want_size || req.want_mtime);
                let _ = tx.send(Msg::Results {
                    query: q,
                    total,
                    items,
                    more: total > limit,
                });
            } else {
                let _ = tx.send(Msg::Error(
                    "İndeks henüz yükleniyor, lütfen bekleyin...".into(),
                ));
            }
        });
    }

    fn drain(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Results {
                    query,
                    total,
                    items,
                    more,
                } => {
                    if query == self.last_query {
                        self.results = items;
                        self.total = total;
                        self.more = more;
                        self.error = None;
                        self.selected.clear();
                        self.last_clicked = None;
                        self.apply_sort();
                    }
                }
                Msg::Error(e) => {
                    self.error = Some(e);
                }
            }
        }
    }

    fn apply_sort(&mut self) {
        let col = self.sort_col;
        let asc = self.sort_asc;
        self.results.sort_by(|a, b| {
            let ord = match col {
                SortColumn::Name => katla(&a.name).cmp(&katla(&b.name)),
                SortColumn::Path => {
                    let pa = std::path::Path::new(&a.path)
                        .parent()
                        .unwrap_or(std::path::Path::new(""));
                    let pb = std::path::Path::new(&b.path)
                        .parent()
                        .unwrap_or(std::path::Path::new(""));
                    pa.cmp(pb)
                }
                SortColumn::Size => a.size.unwrap_or(0).cmp(&b.size.unwrap_or(0)),
                SortColumn::Date => a.mtime_ft.unwrap_or(0).cmp(&b.mtime_ft.unwrap_or(0)),
            };
            if asc {
                ord
            } else {
                ord.reverse()
            }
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

fn open_path(path: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let to_wide =
            |s: &str| -> Vec<u16> { OsStr::new(s).encode_wide().chain(Some(0)).collect() };
        let op = to_wide("open");
        let file = to_wide(path);
        let ret = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if (ret as usize) > 32 {
            Ok(())
        } else {
            Err(format!("Açılamadı: {}", path))
        }
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err("Yalnızca Windows".into())
    }
}

fn show_in_explorer(path: &str) -> Result<(), String> {
    let p = std::path::Path::new(path);
    let target = if p.is_dir() {
        p
    } else {
        p.parent().unwrap_or(p)
    };
    if let Some(s) = target.to_str() {
        open_path(s)
    } else {
        Err("Geçersiz dosya yolu".into())
    }
}

fn format_size(size: u64) -> String {
    const UNITS: &[&str] = &["B", "KB", "MB", "GB", "TB"];
    let mut s = size as f64;
    let mut unit = 0;
    while s >= 1024.0 && unit < UNITS.len() - 1 {
        s /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", size, UNITS[unit])
    } else {
        format!("{:.1} {}", s, UNITS[unit])
    }
}

fn format_date(ft: i64) -> String {
    let unix = ft / 10_000_000 - 11_644_473_600;
    if let Ok(ts) = jiff::Timestamp::from_second(unix) {
        ts.to_zoned(jiff::tz::TimeZone::system())
            .strftime("%Y-%m-%d %H:%M")
            .to_string()
    } else {
        "—".into()
    }
}

const ABOUT_TEXT: &str = "\
Dosya Bulucu v1.0.0

Windows NTFS dosya sisteminizde anlık, hızlı ve akıllı arama \
yapmanızı sağlayan açık kaynaklı bir masaüstü uygulamasıdır.

ÖZELLİKLER:
• Everything uyumlu arama sözdizimi
• Gelişmiş önizleme paneli (Resim, Video, Ses, Klasör)
• Çoklu seçim ve akıllı sıralama
• Akıllı tür filtreleme (Sadece Ses, Resim, Belge vb.)

Lisans: Apache 2.0
Telif: © 2026 Nihat Karacengel — https://github.com/NihatKaracengel/dosya-bulucu
";

impl eframe::App for DosyaBulApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        FRAMES.fetch_add(1, Ordering::SeqCst);
        self.drain();

        // İndeks güncellendi mi? (cache yüklendi ya da arka plan taraması bitti)
        let cur_gen = self.index_gen.load(Ordering::SeqCst);
        if cur_gen != self.last_index_gen {
            self.last_index_gen = cur_gen;
            if self.status_loaded {
                // İndeks değişti, yeniden ara
                self.last_query = self.query.clone();
                self.search(self.query.clone());
            }
        }

        // İlk yükleme
        if !self.status_loaded {
            let mut counts = None;
            if let Ok(guard) = self.index_data.read() {
                if let Some(idx) = guard.as_ref() {
                    counts = Some((idx.entries.len() as u64, idx.trigram_count() as u64));
                }
            }

            if let Some((e, t)) = counts {
                self.status = Some((e, t));
                self.status_loaded = true;
                self.last_query = "".into();
                self.search(self.query.clone());
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
            }
        }

        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            egui::menu::bar(ui, |ui| {
                ui.menu_button("Ayarlar", |ui| {
                    if ui
                        .checkbox(&mut self.show_system, "Sistem dosyalarını göster")
                        .changed()
                    {
                        self.last_query = self.query.clone();
                        self.search(self.query.clone());
                    }
                    if ui
                        .checkbox(&mut self.show_all_exts, "Tüm uzantıları göster")
                        .changed()
                    {
                        self.last_query = self.query.clone();
                        self.search(self.query.clone());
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
                    Some((e, _t)) => {
                        ui.label(format!("{e} girdi · hazır"));
                    }
                    None => {
                        ui.label(
                            egui::RichText::new("İndeks taranıyor, lütfen bekleyin...")
                                .color(egui::Color32::YELLOW),
                        );
                    }
                }
            });
        });

        egui::TopBottomPanel::bottom("bottom").show(ctx, |ui| {
            ui.horizontal(|ui| {
                if let Some(e) = &self.error {
                    ui.colored_label(egui::Color32::RED, e);
                } else {
                    ui.label(format!(
                        "Ekranda: {} · Toplam: {} sonuç",
                        self.results.len(),
                        self.total
                    ));
                }
                if !self.selected.is_empty() {
                    ui.separator();
                    if ui
                        .button(format!("🗑️ Seçilenleri Sil ({})", self.selected.len()))
                        .clicked()
                    {
                        self.delete_confirm = true;
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label("limit:");
                    ui.add(egui::DragValue::new(&mut self.limit).range(1..=100_000).speed(10));
                });
            });
        });

        egui::SidePanel::right("preview_panel")
            .resizable(true)
            .default_width(320.0)
            .min_width(200.0)
            .show(ctx, |ui| {
                ui.heading("Önizleme");
                ui.separator();
                if self.selected.is_empty() {
                    ui.label("Önizlemek için sonuçlardan birine tıklayın.");
                } else {
                    let idx = *self.selected.iter().next().unwrap();
                    if let Some(entry) = self.results.get(idx) {
                        let path = entry.path.clone();
                        let is_dir = entry.is_dir;
                        ui.horizontal(|ui| {
                            if ui.button("🚀 Aç").clicked() {
                                let _ = open_path(&path);
                            }
                            if ui.button("📂 Klasörü Aç").clicked() {
                                let _ = show_in_explorer(&path);
                            }
                        });
                        ui.add_space(4.0);
                        ui.label(egui::RichText::new(&path).monospace().weak());
                        ui.separator();
                        if is_dir {
                            ui.label(egui::RichText::new("Klasör İçeriği:").strong());
                            egui::ScrollArea::vertical()
                                .auto_shrink([false; 2])
                                .show(ui, |ui| {
                                    if let Ok(read_dir) = std::fs::read_dir(&path) {
                                        let mut count = 0;
                                        for e in read_dir.flatten() {
                                            if let Ok(file_type) = e.file_type() {
                                                let icon = if file_type.is_dir() {
                                                    "📁"
                                                } else {
                                                    "📄"
                                                };
                                                let name =
                                                    e.file_name().to_string_lossy().into_owned();
                                                let lbl = ui.add(
                                                    egui::Label::new(format!("{} {}", icon, name))
                                                        .sense(egui::Sense::click()),
                                                );
                                                if lbl.clicked() {
                                                    let _ = open_path(
                                                        e.path().to_str().unwrap_or(""),
                                                    );
                                                }
                                                count += 1;
                                            }
                                        }
                                        if count == 0 {
                                            ui.label("Klasör boş.");
                                        }
                                    } else {
                                        ui.label(
                                            egui::RichText::new("İçerik okunamadı.")
                                                .color(egui::Color32::RED),
                                        );
                                    }
                                });
                        } else {
                            let ext = std::path::Path::new(&path)
                                .extension()
                                .and_then(|s| s.to_str())
                                .unwrap_or("")
                                .to_lowercase();
                            if ["jpg", "jpeg", "png", "gif", "bmp", "webp"].contains(&ext.as_str()) {
                                let uri = format!("file://{}", path.replace('\\', "/"));
                                let img = egui::Image::new(uri).max_width(ui.available_width());
                                if ui.add(img).clicked() {
                                    let _ = open_path(&path);
                                }
                            } else if [
                                "mp4", "mkv", "avi", "mov", "wmv", "webm", "mp3", "wav", "flac",
                                "m4a", "ogg", "aac",
                            ]
                            .contains(&ext.as_str())
                            {
                                ui.label(egui::RichText::new("🎬 Medya Dosyası").strong());
                                ui.add_space(4.0);
                                if ui.button("▶ Oynat").clicked() {
                                    let _ = open_path(&path);
                                }
                            } else {
                                ui.label("Görsel önizleme yok.");
                            }
                        }
                    }
                }
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal(|ui| {
                let response = ui.add_sized(
                    [ui.available_width() - 120.0, 34.0],
                    egui::TextEdit::singleline(&mut self.query)
                        .hint_text("ara…")
                        .font(egui::TextStyle::Monospace),
                );
                if response.changed() {
                    self.last_query = self.query.clone();
                    self.search(self.query.clone());
                }

                let kind_text = match self.file_kind {
                    FileKind::All => "Her şey",
                    FileKind::Audio => "Ses",
                    FileKind::Compressed => "Sıkıştırılmış",
                    FileKind::Document => "Belge",
                    FileKind::Executable => "Çalıştırılabilir",
                    FileKind::Folder => "Klasör",
                    FileKind::Image => "Resim",
                    FileKind::Video => "Videolar",
                };
                egui::ComboBox::from_id_salt("kind_combo")
                    .selected_text(kind_text)
                    .width(100.0)
                    .show_ui(ui, |ui| {
                        let mut changed = false;
                        if ui
                            .selectable_value(&mut self.file_kind, FileKind::All, "Her şey")
                            .changed()
                        {
                            changed = true;
                        }
                        if ui
                            .selectable_value(&mut self.file_kind, FileKind::Audio, "Ses")
                            .changed()
                        {
                            changed = true;
                        }
                        if ui
                            .selectable_value(
                                &mut self.file_kind,
                                FileKind::Compressed,
                                "Sıkıştırılmış",
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        if ui
                            .selectable_value(&mut self.file_kind, FileKind::Document, "Belge")
                            .changed()
                        {
                            changed = true;
                        }
                        if ui
                            .selectable_value(
                                &mut self.file_kind,
                                FileKind::Executable,
                                "Çalıştırılabilir",
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        if ui
                            .selectable_value(&mut self.file_kind, FileKind::Folder, "Klasör")
                            .changed()
                        {
                            changed = true;
                        }
                        if ui
                            .selectable_value(&mut self.file_kind, FileKind::Image, "Resim")
                            .changed()
                        {
                            changed = true;
                        }
                        if ui
                            .selectable_value(&mut self.file_kind, FileKind::Video, "Videolar")
                            .changed()
                        {
                            changed = true;
                        }
                        if changed {
                            self.last_query = self.query.clone();
                            self.search(self.query.clone());
                        }
                    });
            });

            ui.separator();

            let mut pending_open: Option<usize> = None;
            let mut next_sort: Option<SortColumn> = None;

            let arrow_asc = if self.sort_asc { " ▲" } else { " ▼" };
            let name_lbl = format!(
                "Adı{}",
                if self.sort_col == SortColumn::Name {
                    arrow_asc
                } else {
                    ""
                }
            );
            let path_lbl = format!(
                "Yol{}",
                if self.sort_col == SortColumn::Path {
                    arrow_asc
                } else {
                    ""
                }
            );
            let size_lbl = format!(
                "Boyut{}",
                if self.sort_col == SortColumn::Size {
                    arrow_asc
                } else {
                    ""
                }
            );
            let date_lbl = format!(
                "Değiştirme Tarihi{}",
                if self.sort_col == SortColumn::Date {
                    arrow_asc
                } else {
                    ""
                }
            );

            TableBuilder::new(ui)
                .striped(true)
                .column(Column::initial(250.0).at_least(150.0).resizable(true))
                .column(Column::remainder().at_least(200.0).resizable(true))
                .column(Column::initial(80.0).at_least(60.0).resizable(true))
                .column(Column::initial(140.0).at_least(100.0).resizable(true))
                .header(22.0, |mut header| {
                    header.col(|ui| {
                        if ui.button(name_lbl).clicked() {
                            next_sort = Some(SortColumn::Name);
                        }
                    });
                    header.col(|ui| {
                        if ui.button(path_lbl).clicked() {
                            next_sort = Some(SortColumn::Path);
                        }
                    });
                    header.col(|ui| {
                        if ui.button(size_lbl).clicked() {
                            next_sort = Some(SortColumn::Size);
                        }
                    });
                    header.col(|ui| {
                        if ui.button(date_lbl).clicked() {
                            next_sort = Some(SortColumn::Date);
                        }
                    });
                })
                .body(|body| {
                    body.rows(24.0, self.results.len(), |mut row| {
                        let i = row.index();
                        let e = &self.results[i];
                        let selected = self.selected.contains(&i);
                        let checkmark = if selected { "☑ " } else { "  " };
                        let icon = if e.is_dir { "📁" } else { "📄" };

                        let path_obj = std::path::Path::new(&e.path);
                        let parent = path_obj
                            .parent()
                            .map(|p| p.to_string_lossy().into_owned())
                            .unwrap_or_default();

                        row.col(|ui| {
                            let mut job = egui::text::LayoutJob::default();
                            let mut default_fmt = egui::TextFormat {
                                font_id: ui.style().text_styles[&egui::TextStyle::Body].clone(),
                                ..Default::default()
                            };
                            if selected {
                                default_fmt.background = ui.visuals().selection.bg_fill;
                            }

                            let prefix = format!("{}{} ", checkmark, icon);
                            job.append(&prefix, 0.0, default_fmt.clone());

                            let name = &e.name;
                            let lower_query = katla(&self.last_query);

                            let mut lower_name = String::with_capacity(name.len());
                            let mut spans: Vec<(usize, usize)> = Vec::new();
                            for (orig_start, c) in name.char_indices() {
                                spans.push((lower_name.len(), orig_start));
                                for lc in katla(c.encode_utf8(&mut [0; 4])).chars() {
                                    lower_name.push(lc);
                                }
                            }
                            spans.push((lower_name.len(), name.len()));

                            if !lower_query.is_empty()
                                && !lower_query.contains(':')
                                && lower_name.contains(&lower_query)
                            {
                                let mut start = 0usize;
                                let mut orig_cursor = 0usize;
                                while let Some(pos) = lower_name[start..].find(&lower_query) {
                                    let match_start = start + pos;
                                    let match_end = match_start + lower_query.len();

                                    let orig_start = spans
                                        .iter()
                                        .rev()
                                        .find(|&&(l, _)| l <= match_start)
                                        .map(|&(_, o)| o)
                                        .unwrap_or(0)
                                        .max(orig_cursor);

                                    let orig_end = spans
                                        .iter()
                                        .find(|&&(l, _)| l >= match_end)
                                        .map(|&(_, o)| o)
                                        .unwrap_or(name.len())
                                        .max(orig_start);

                                    if orig_start > orig_cursor {
                                        job.append(
                                            &name[orig_cursor..orig_start],
                                            0.0,
                                            default_fmt.clone(),
                                        );
                                    }
                                    let mut fmt_bold = default_fmt.clone();
                                    fmt_bold.color = egui::Color32::LIGHT_BLUE;
                                    fmt_bold.italics = true;
                                    if orig_end > orig_start {
                                        job.append(&name[orig_start..orig_end], 0.0, fmt_bold);
                                    }
                                    orig_cursor = orig_end;
                                    start = match_end;
                                }
                                if orig_cursor < name.len() {
                                    job.append(&name[orig_cursor..], 0.0, default_fmt.clone());
                                }
                            } else {
                                job.append(name, 0.0, default_fmt.clone());
                            }

                            let resp = ui
                                .add(egui::Label::new(job).sense(egui::Sense::click()))
                                .on_hover_text(&e.path);
                            let entry_path = e.path.clone();

                            resp.context_menu(|ui| {
                                if ui.button("Aç").clicked() {
                                    let _ = open_path(&entry_path);
                                    ui.close_menu();
                                }
                                if ui.button("Klasörde Aç").clicked() {
                                    let _ = show_in_explorer(&entry_path);
                                    ui.close_menu();
                                }
                                if ui.button("Yolu kopyala").clicked() {
                                    ui.output_mut(|o| o.copied_text = entry_path.clone());
                                    ui.close_menu();
                                }
                                ui.separator();
                                if ui.button("🗑️ Sil").clicked() {
                                    if !self.selected.contains(&i) {
                                        self.selected.clear();
                                        self.selected.insert(i);
                                    }
                                    self.delete_confirm = true;
                                    ui.close_menu();
                                }
                            });

                            if resp.clicked() {
                                if ui.input(|i| i.modifiers.ctrl) {
                                    if self.selected.contains(&i) {
                                        self.selected.remove(&i);
                                    } else {
                                        self.selected.insert(i);
                                    }
                                } else if ui.input(|i| i.modifiers.shift) {
                                    if let Some(last) = self.last_clicked {
                                        let (start, end) =
                                            if last < i { (last, i) } else { (i, last) };
                                        for idx in start..=end {
                                            self.selected.insert(idx);
                                        }
                                    }
                                } else {
                                    self.selected.clear();
                                    self.selected.insert(i);
                                }
                                self.last_clicked = Some(i);
                            }
                            if resp.double_clicked() {
                                pending_open = Some(i);
                            }
                        });

                        row.col(|ui| {
                            let mut rt = egui::RichText::new(&parent);
                            if selected {
                                rt = rt.background_color(ui.visuals().selection.bg_fill);
                            }
                            ui.add(egui::Label::new(rt));
                        });
                        row.col(|ui| {
                            ui.label(e.size.map(format_size).unwrap_or_else(|| "—".into()));
                        });
                        row.col(|ui| {
                            ui.label(e.mtime_ft.map(format_date).unwrap_or_else(|| "—".into()));
                        });
                    });
                });

            if let Some(col) = next_sort {
                self.set_sort(col);
            }
            if let Some(i) = pending_open {
                if let Some(e) = self.results.get(i) {
                    self.selected.clear();
                    self.selected.insert(i);
                    let _ = open_path(&e.path);
                }
            }
        });

        if self.delete_confirm {
            let mut close = false;
            egui::Window::new("Silme Onayı")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label(format!(
                        "Seçilen {} öğeyi silmek istediğinize emin misiniz?",
                        self.selected.len()
                    ));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Evet, Sil").clicked() {
                            let mut sorted_indices: Vec<usize> =
                                self.selected.iter().cloned().collect();
                            sorted_indices.sort_unstable_by(|a, b| b.cmp(a));
                            for &idx in &sorted_indices {
                                if let Some(entry) = self.results.get(idx) {
                                    let path = entry.path.clone();
                                    let p = std::path::Path::new(&path);
                                    let _ = if p.is_dir() {
                                        std::fs::remove_dir_all(p)
                                    } else {
                                        std::fs::remove_file(p)
                                    };
                                }
                            }
                            for idx in sorted_indices {
                                if idx < self.results.len() {
                                    self.results.remove(idx);
                                }
                            }
                            self.selected.clear();
                            close = true;
                        }
                        if ui.button("İptal").clicked() {
                            close = true;
                        }
                    });
                });
            if close {
                self.delete_confirm = false;
            }
        }

        if self.about_open {
            let mut open = true;
            egui::Window::new("Hakkında")
                .open(&mut open)
                .resizable(false)
                .collapsible(false)
                .default_width(420.0)
                .show(ctx, |ui| {
                    ui.add_space(4.0);
                    for line in ABOUT_TEXT.lines() {
                        if line.is_empty() {
                            ui.add_space(6.0);
                        } else if line.ends_with(':') || line == "Dosya Bulucu v1.0.0" {
                            ui.label(egui::RichText::new(line).strong());
                        } else {
                            ui.label(line);
                        }
                    }
                });
            if !open || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.about_open = false;
            }
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────
// Giriş Noktası
// ─────────────────────────────────────────────────────────────────────────

// Grafik modu: 0 = DirectX 12, 1 = OpenGL (glow), 2 = wgpu + OpenGL
const LAST_RENDER_MODE: u8 = 2;
static FRAMES: AtomicU64 = AtomicU64::new(0);

fn render_mode() -> u8 {
    std::env::args()
        .find_map(|a| a.strip_prefix("--render=").and_then(|v| v.parse().ok()))
        .unwrap_or(0)
        .min(LAST_RENDER_MODE)
}

/// Açılış başarısızsa programı sıradaki grafik moduyla yeniden başlatır.
fn try_next_renderer() -> bool {
    let mode = render_mode();
    if FRAMES.load(Ordering::SeqCst) >= 2 || mode >= LAST_RENDER_MODE {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    log(&format!("mod {} acilamadi, mod {} deneniyor", mode, mode + 1));
    std::process::Command::new(exe)
        .arg(format!("--render={}", mode + 1))
        .spawn()
        .is_ok()
}

fn main() -> eframe::Result<()> {
    std::panic::set_hook(Box::new(|info| {
        let msg = format!("PANIC: {}", info);
        log(&msg);
        if try_next_renderer() {
            return;
        }
        #[cfg(windows)]
        show_message("Dosya Bulucu - Panik", &msg);
    }));
    log("=== main basladi ===");
    #[cfg(windows)]
    {
        log("ensure_elevated cagriliyor");
        ensure_elevated();
        log("ensure_elevated tamam");
    }

    let index_data = Arc::new(RwLock::new(None));
    let index_gen = Arc::new(AtomicU64::new(0));

    let cache_path = index_cache_path();

    // 1) Önbellekten yüklemeyi dene (varsa anında hazır olur)
    if let Some(ref p) = cache_path {
        match Index::load_from_file(p) {
            Ok(idx) => {
                eprintln!(
                    "[cache] yüklendi: {} girdi ({} KB)",
                    idx.entries.len(),
                    std::fs::metadata(p).map(|m| m.len() / 1024).unwrap_or(0)
                );
                *index_data.write().unwrap() = Some(idx);
                index_gen.fetch_add(1, Ordering::SeqCst);
            }
            Err(e) => {
                eprintln!("[cache] yüklenemedi (ilk çalıştırma olabilir): {}", e);
            }
        }
    }

    // 2) Arka planda taze MFT taraması + önbellek kaydı
    {
        let idx_clone = index_data.clone();
        let gen_clone = index_gen.clone();
        let cache_clone = cache_path.clone();

        std::thread::spawn(move || {
            let volumes = dosya_bulucu::mft::fixed_drive_roots();
            let mut raw = Vec::new();
            for (i, v) in volumes.iter().enumerate() {
                if let Ok(entries) = dosya_bulucu::mft::enumerate_volume(v) {
                    raw.extend(entries.into_iter().map(|e| (i as u8, e)));
                }
            }
            let index = Index::build(volumes, raw);
            let count = index.entries.len();

            if let Some(ref p) = cache_clone {
                match index.save_to_file(p) {
                    Ok(()) => eprintln!("[cache] kaydedildi: {} girdi", count),
                    Err(e) => eprintln!("[cache] kaydedilemedi: {}", e),
                }
            }

            *idx_clone.write().unwrap() = Some(index);
            gen_clone.fetch_add(1, Ordering::SeqCst);
        });
    }



    let mode = render_mode();
    log(&format!("grafik modu: {}", mode));

    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1100.0, 700.0])
            .with_min_inner_size([800.0, 500.0])
            .with_title("Dosya Bulucu"),
        renderer: if mode == 1 {
            eframe::Renderer::Glow
        } else {
            eframe::Renderer::Wgpu
        },
        ..Default::default()
    };
    options.wgpu_options.supported_backends = if mode == 2 {
        eframe::wgpu::Backends::GL
    } else {
        eframe::wgpu::Backends::DX12
    };
    // Dosya arama aracı için dahili ekran kartı yeterli
    options.wgpu_options.power_preference = eframe::wgpu::PowerPreference::LowPower;

    let result = eframe::run_native(
        "Dosya Bulucu",
        options,
        Box::new(move |cc| {
            egui_extras::install_image_loaders(&cc.egui_ctx);
            Ok(Box::new(DosyaBulApp::new(index_data, index_gen)))
        }),
    );

    if let Err(e) = &result {
        let msg = format!("run_native HATASI: {:?}", e);
        log(&msg);
        if try_next_renderer() {
            return Ok(());
        }
        #[cfg(windows)]
        show_message("Dosya Bulucu - Başlatma Hatası", &msg);
    } else {
        log("run_native normal kapandi");
    }
    result
}
