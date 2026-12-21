//! Dosya Bulucu: Everything benzeri, tek başına çalışan masaüstü uygulaması.

use std::collections::HashSet;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, RwLock};

use eframe::egui;
use egui_extras::{Column, TableBuilder};

use dosya_bulucu::index::Index;
use dosya_bulucu::proto::{Entry, FileKind, QueryRequest};

use raw_window_handle::{HasWindowHandle, RawWindowHandle};

#[cfg(windows)]
struct MediaPreview {
    parent_hwnd: isize,
    child_hwnd: isize,
    handler: Option<windows::Win32::UI::Shell::IPreviewHandler>,
    current_path: Option<String>,
}

#[cfg(windows)]
impl Default for MediaPreview {
    fn default() -> Self {
        Self {
            parent_hwnd: 0,
            child_hwnd: 0,
            handler: None,
            current_path: None,
        }
    }
}

#[cfg(windows)]
impl MediaPreview {
    fn ensure_child(&mut self) {
        if self.parent_hwnd == 0 || self.child_hwnd != 0 {
            return;
        }
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
        };
        let class: Vec<u16> = "static\0".encode_utf16().collect();
        let h = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                std::ptr::null(),
                WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                0, 0, 10, 10,
                self.parent_hwnd as _,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        self.child_hwnd = h as isize;
    }

    fn show(&mut self, path: &str, x: i32, y: i32, w: i32, h: i32) -> bool {
        if self.parent_hwnd == 0 { return false; }
        self.ensure_child();
        if self.child_hwnd == 0 { return false; }

        let w = w.max(1);
        let h = h.max(1);
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::SetWindowPos(
                self.child_hwnd as _,
                std::ptr::null_mut(),
                x, y, w, h,
                windows_sys::Win32::UI::WindowsAndMessaging::SWP_NOACTIVATE
                    | windows_sys::Win32::UI::WindowsAndMessaging::SWP_NOZORDER,
            );
        }

        if self.current_path.as_deref() != Some(path) {
            self.unload_current();
            self.current_path = Some(path.to_string());

            match self.create_handler(path, w, h) {
                Some(handler) => { self.handler = Some(handler); }
                None => {
                    self.handler = None;
                    self.current_path = None;
                    self.hide_child();
                    return false;
                }
            }
        }

        if let Some(handler) = &self.handler {
            let rect = windows::Win32::Foundation::RECT { left: 0, top: 0, right: w, bottom: h };
            unsafe {
                let _ = handler.SetRect(&rect);
                windows_sys::Win32::UI::WindowsAndMessaging::ShowWindow(
                    self.child_hwnd as _,
                    windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOW,
                );
            }
            true
        } else {
            false
        }
    }

    fn create_handler(&self, path: &str, w: i32, h: i32) -> Option<windows::Win32::UI::Shell::IPreviewHandler> {
        let ext = std::path::Path::new(path)
            .extension()
            .and_then(|s| s.to_str())?
            .to_ascii_lowercase();
        let clsid_str = lookup_preview_clsid(&ext)?;

        let wide_clsid: Vec<u16> = clsid_str.encode_utf16().chain(Some(0)).collect();
        let mut clsid = windows::core::GUID::from_u128(0);
        unsafe {
            windows::Win32::System::Com::CLSIDFromString(
                windows::core::PCWSTR(wide_clsid.as_ptr()),
                &mut clsid,
            ).ok()?;
        }

        let handler: windows::Win32::UI::Shell::IPreviewHandler = unsafe {
            windows::Win32::System::Com::CoCreateInstance(
                &clsid,
                None,
                windows::Win32::System::Com::CLSCTX_INPROC_SERVER,
            ).ok()?
        };

        let wide_path: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
        let rect = windows::Win32::Foundation::RECT { left: 0, top: 0, right: w, bottom: h };

        unsafe {
            use windows::core::Interface;
            let mut initialized = false;

            if let Ok(init_file) = handler.cast::<windows::Win32::UI::Shell::IInitializeWithFile>() {
                if init_file.Initialize(
                    windows::core::PCWSTR(wide_path.as_ptr()),
                    windows::Win32::System::Com::STGM_READ.0,
                ).is_ok() {
                    initialized = true;
                }
            }

            if !initialized {
                let item_res: windows::core::Result<windows::Win32::UI::Shell::IShellItem> =
                    windows::Win32::UI::Shell::SHCreateItemFromParsingName(
                        windows::core::PCWSTR(wide_path.as_ptr()),
                        None,
                    );
                if let Ok(item) = item_res {
                    if let Ok(init_item) = handler.cast::<windows::Win32::UI::Shell::IInitializeWithItem>() {
                        if init_item.Initialize(&item, windows::Win32::System::Com::STGM_READ.0).is_ok() {
                            initialized = true;
                        }
                    }
                }
            }

            if !initialized { return None; }

            let hwnd = windows::Win32::Foundation::HWND(
                self.child_hwnd as *mut core::ffi::c_void,
            );
            let _ = handler.SetWindow(hwnd, &rect);
            let _ = handler.SetRect(&rect);
            if handler.DoPreview().is_err() { return None; }
        }

        Some(handler)
    }

    fn unload_current(&mut self) {
        if let Some(old) = self.handler.take() {
            unsafe { let _ = old.Unload(); }
        }
    }

    fn hide_child(&mut self) {
        if self.child_hwnd != 0 {
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::ShowWindow(
                    self.child_hwnd as _,
                    windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE,
                );
            }
        }
    }

    fn hide(&mut self) {
        self.unload_current();
        self.current_path = None;
        self.hide_child();
    }
}

#[cfg(windows)]
fn lookup_preview_clsid(ext: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CLASSES_ROOT, KEY_READ,
    };
    let subkey = format!(".{}\\ShellEx\\{{8895b1c6-b41f-4c1c-a562-0d564250836f}}", ext);
    let wide_sub: Vec<u16> = subkey.encode_utf16().chain(Some(0)).collect();
    let mut hkey: HKEY = Default::default();
    let res = unsafe {
        RegOpenKeyExW(
            HKEY_CLASSES_ROOT,
            wide_sub.as_ptr(),
            0,
            KEY_READ,
            &mut hkey,
        )
    };
    if res != 0 { return None; }

    let mut ty: u32 = 0;
    let mut size: u32 = 512;
    let mut buf = vec![0u16; 256];
    let res = unsafe {
        RegQueryValueExW(
            hkey,
            std::ptr::null(),
            std::ptr::null_mut(),
            &mut ty,
            buf.as_mut_ptr() as *mut u8,
            &mut size,
        )
    };
    unsafe { RegCloseKey(hkey); }
    if res != 0 { return None; }

    let len = (size as usize) / 2;
    if len == 0 { return None; }
    let s = String::from_utf16_lossy(&buf[..len.saturating_sub(1)]);
    Some(s)
}

    fn hide(&mut self) {
        if let Some(old) = self.handler.take() {
            unsafe { let _ = old.Unload(); }
        }
        self.current_path = None;
        if self.child_hwnd != 0 {
            use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
            unsafe { ShowWindow(self.child_hwnd as _, SW_HIDE); }
        }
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
            let exe = std::env::current_exe().unwrap();
            let exe_w: Vec<u16> = exe.as_os_str().encode_wide().chain(Some(0)).collect();
            let verb_w: Vec<u16> = OsStr::new("runas").encode_wide().chain(Some(0)).collect();
            
            ShellExecuteW(
                std::ptr::null_mut(),
                verb_w.as_ptr(),
                exe_w.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            );
            std::process::exit(0);
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────
// Uygulama Durumu
// ─────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortColumn { Name, Path, Size, Date }

enum Msg {
    Results { query: String, total: u64, items: Vec<Entry>, more: bool },
    Error(String),
}

struct DosyaBulApp {
    query: String,
    results: Vec<Entry>,
    total: u64,
    more: bool,
    status: Option<(u64, u64)>, // (entries, trigrams)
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
    media_preview: MediaPreview,

}

impl DosyaBulApp {
    fn new(index_data: Arc<RwLock<Option<Index>>>) -> Self {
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
            media_preview: MediaPreview::default(),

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
                
                // Arayüzde sıralama yapıldığı için burada sadece limitleme yapıyoruz
                if let Some(l) = req.limit {
                    ids.truncate(l as usize);
                }
                
                let items = idx.collect(&ids, want_meta || req.want_size || req.want_mtime);
                let _ = tx.send(Msg::Results { query: q, total, items, more: total > limit });
            } else {
                let _ = tx.send(Msg::Error("İndeks henüz yükleniyor, lütfen bekleyin...".into()));
            }
        });
    }

    fn drain(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Results { query, total, items, more } => {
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
                Msg::Error(e) => { self.error = Some(e); }
            }
        }
    }

    fn apply_sort(&mut self) {
        let col = self.sort_col;
        let asc = self.sort_asc;
        self.results.sort_by(|a, b| {
            let ord = match col {
                SortColumn::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                SortColumn::Path => {
                    let pa = std::path::Path::new(&a.path).parent().unwrap_or(std::path::Path::new(""));
                    let pb = std::path::Path::new(&b.path).parent().unwrap_or(std::path::Path::new(""));
                    pa.cmp(pb)
                },
                SortColumn::Size => a.size.unwrap_or(0).cmp(&b.size.unwrap_or(0)),
                SortColumn::Date => a.mtime_ft.unwrap_or(0).cmp(&b.mtime_ft.unwrap_or(0)),
            };
            if asc { ord } else { ord.reverse() }
        });
    }

    fn set_sort(&mut self, col: SortColumn) {
        if self.sort_col == col { self.sort_asc = !self.sort_asc; }
        else { self.sort_col = col; self.sort_asc = col == SortColumn::Name; }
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
        let to_wide = |s: &str| -> Vec<u16> { OsStr::new(s).encode_wide().chain(Some(0)).collect() };
        let op = to_wide("open");
        let file = to_wide(path);
        let ret = unsafe {
            ShellExecuteW(std::ptr::null_mut(), op.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL)
        };
        if (ret as usize) > 32 { Ok(()) } else { Err(format!("Açılamadı: {}", path)) }
    }
    #[cfg(not(windows))]
    { let _ = path; Err("Yalnızca Windows".into()) }
}

fn show_in_explorer(path: &str) -> Result<(), String> {
    let p = std::path::Path::new(path);
    let target = if p.is_dir() { p } else { p.parent().unwrap_or(p) };
    if let Some(s) = target.to_str() { open_path(s) } else { Err("Geçersiz dosya yolu".into()) }
}

fn format_size(size: u64) -> String {
    const UNITS: &[&str] = &["B", "KB", "MB", "GB", "TB"];
    let mut s = size as f64; let mut unit = 0;
    while s >= 1024.0 && unit < UNITS.len() - 1 { s /= 1024.0; unit += 1; }
    if unit == 0 { format!("{} {}", size, UNITS[unit]) } else { format!("{:.1} {}", s, UNITS[unit]) }
}

fn format_date(ft: i64) -> String {
    let unix = ft / 10_000_000 - 11_644_473_600;
    if let Ok(ts) = jiff::Timestamp::from_second(unix) {
        ts.to_zoned(jiff::tz::TimeZone::system()).strftime("%Y-%m-%d %H:%M").to_string()
    } else { "—".into() }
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

Lisans: MIT
";

impl eframe::App for DosyaBulApp {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {

        self.drain();

                if self.media_preview.parent_hwnd == 0 {
            if let Ok(handle) = frame.window_handle() {
                if let RawWindowHandle::Win32(w) = handle.as_raw() {
                    self.media_preview.parent_hwnd = w.hwnd.get();
                }
            }
        }
        if self.selected.is_empty() || self.about_open || self.delete_confirm {
            self.media_preview.hide();
        }

        // Arka planda indeks yüklenmesini bekle
        if !self.status_loaded {
            let mut counts = None;
            if let Ok(guard) = self.index_data.read() {
                if let Some(idx) = guard.as_ref() {
                    counts = Some((idx.entries.len() as u64, idx.trigram_count() as u64));
                }
            } // Kilit burada serbest bırakılıyor
            
            if let Some((e, t)) = counts {
                self.status = Some((e, t));
                self.status_loaded = true;
                self.last_query = "".into();
                self.search(self.query.clone()); // Artık self'i güvenle değiştirebiliriz
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(500));
            }
        }

        // Üst panel
        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            egui::menu::bar(ui, |ui| {
                ui.menu_button("Ayarlar", |ui| {
                    if ui.checkbox(&mut self.show_system, "Sistem dosyalarını göster").changed() {
                        self.last_query = self.query.clone();
                        self.search(self.query.clone());
                    }
                    if ui.checkbox(&mut self.show_all_exts, "Tüm uzantıları göster").changed() {
                        self.last_query = self.query.clone();
                        self.search(self.query.clone());
                    }
                });
                ui.menu_button("Yardım", |ui| {
                    if ui.button("Hakkında").clicked() { self.about_open = true; ui.close_menu(); }
                });
            });
            ui.horizontal(|ui| {
                ui.heading("Dosya Bulucu");
                ui.separator();
                match self.status {
                    Some((e, t)) => { ui.label(format!("{e} girdi · {t} trigram")); }
                    None => { ui.label(egui::RichText::new("İndeks taranıyor, lütfen bekleyin...").color(egui::Color32::YELLOW)); }
                }
            });
        });

        // Alt Panel
        egui::TopBottomPanel::bottom("bottom").show(ctx, |ui| {
            ui.horizontal(|ui| {
                if let Some(e) = &self.error {
                    ui.colored_label(egui::Color32::RED, e);
                } else {
                    ui.label(format!("Ekranda: {} · Toplam: {} sonuç", self.results.len(), self.total));
                }
                if !self.selected.is_empty() {
                    ui.separator();
                    if ui.button(format!("🗑️ Seçilenleri Sil ({})", self.selected.len())).clicked() {
                        self.delete_confirm = true;
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label("limit:");
                    ui.add(egui::DragValue::new(&mut self.limit).range(1..=100_000).speed(10));
                });
            });
        });

        // Sağ Panel - Önizleme
                egui::SidePanel::right("preview_panel").resizable(true).default_width(320.0).min_width(200.0).show(ctx, |ui| {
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
                        if ui.button("🚀 Aç").clicked() { let _ = open_path(&path); }
                        if ui.button("📂 Klasörü Aç").clicked() { let _ = show_in_explorer(&path); }
                    });
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(&path).monospace().weak());
                    ui.separator();
                    if is_dir {
                        ui.label(egui::RichText::new("Klasör İçeriği:").strong());
                        egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
                            if let Ok(read_dir) = std::fs::read_dir(&path) {
                                let mut count = 0;
                                for e in read_dir.flatten() {
                                    if let Ok(file_type) = e.file_type() {
                                        let icon = if file_type.is_dir() { "📁" } else { "📄" };
                                        let name = e.file_name().to_string_lossy().into_owned();
                                        let lbl = ui.add(egui::Label::new(format!("{} {}", icon, name)).sense(egui::Sense::click()));
                                        if lbl.clicked() { let _ = open_path(e.path().to_str().unwrap_or("")); }
                                        count += 1;
                                    }
                                }
                                if count == 0 { ui.label("Klasör boş."); }
                            } else {
                                ui.label(egui::RichText::new("İçerik okunamadı.").color(egui::Color32::RED));
                            }
                        });
                                        } else {
                        let ext = std::path::Path::new(&path).extension().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
                        let is_media = ["mp4", "mkv", "avi", "mov", "wmv", "webm", "mp3", "wav", "flac", "m4a", "ogg", "aac"].contains(&ext.as_str());

                        if ["jpg", "jpeg", "png", "gif", "bmp", "webp"].contains(&ext.as_str()) {
                            self.media_preview.hide();
                            let uri = format!("file://{}", path.replace('\\', "/"));
                            let img = egui::Image::new(uri).max_width(ui.available_width());
                            if ui.add(img).clicked() { let _ = open_path(&path); }
                                                } else if is_media {
                            let rect = ui.available_rect_before_wrap();
                            let ppp = ui.ctx().pixels_per_point();
                            let x = (rect.min.x * ppp).round() as i32;
                            let y = (rect.min.y * ppp).round() as i32;
                            let w = (rect.width() * ppp).round() as i32;
                            let h = (rect.height() * ppp).round() as i32;
                            let ok = self.media_preview.show(&path, x, y, w, h);
                            if !ok {
                                ui.label(
                                    egui::RichText::new("Windows medya önizleyicisi bu dosya için açılamadı.")
                                        .color(egui::Color32::YELLOW),
                                );
                                ui.add_space(4.0);
                                if ui.button("▶ Harici oynatıcıda aç").clicked() {
                                    let _ = open_path(&path);
                                }
                            }
                            ctx.request_repaint_after(std::time::Duration::from_millis(100));
                        } else {
                            self.media_preview.hide();
                            ui.label("Görsel önizleme yok.");
                        }
                    }
                }
            }
        });

        // Orta panel - Sonuçlar
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.horizontal(|ui| {
                let response = ui.add_sized(
                    [ui.available_width() - 120.0, 34.0],
                    egui::TextEdit::singleline(&mut self.query).hint_text("ara…").font(egui::TextStyle::Monospace),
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
                        if ui.selectable_value(&mut self.file_kind, FileKind::All, "Her şey").changed() { changed = true; }
                        if ui.selectable_value(&mut self.file_kind, FileKind::Audio, "Ses").changed() { changed = true; }
                        if ui.selectable_value(&mut self.file_kind, FileKind::Compressed, "Sıkıştırılmış").changed() { changed = true; }
                        if ui.selectable_value(&mut self.file_kind, FileKind::Document, "Belge").changed() { changed = true; }
                        if ui.selectable_value(&mut self.file_kind, FileKind::Executable, "Çalıştırılabilir").changed() { changed = true; }
                        if ui.selectable_value(&mut self.file_kind, FileKind::Folder, "Klasör").changed() { changed = true; }
                        if ui.selectable_value(&mut self.file_kind, FileKind::Image, "Resim").changed() { changed = true; }
                        if ui.selectable_value(&mut self.file_kind, FileKind::Video, "Videolar").changed() { changed = true; }

                        if changed {
                            self.last_query = self.query.clone();
                            self.search(self.query.clone());
                        }
                    });
            });

            ui.separator();

            let mut pending_open: Option<usize> = None;
            let pending_error: Option<String> = None;
            let mut next_sort: Option<SortColumn> = None;

            let arrow_asc = if self.sort_asc { " ▲" } else { " ▼" };
            let name_lbl = format!("Adı{}", if self.sort_col == SortColumn::Name { arrow_asc } else { "" });
            let path_lbl = format!("Yol{}", if self.sort_col == SortColumn::Path { arrow_asc } else { "" });
            let size_lbl = format!("Boyut{}", if self.sort_col == SortColumn::Size { arrow_asc } else { "" });
            let date_lbl = format!("Değiştirme Tarihi{}", if self.sort_col == SortColumn::Date { arrow_asc } else { "" });

            TableBuilder::new(ui)
                .striped(true)
                .column(Column::initial(250.0).at_least(150.0).resizable(true))
                .column(Column::remainder().at_least(200.0).resizable(true))
                .column(Column::initial(80.0).at_least(60.0).resizable(true))
                .column(Column::initial(140.0).at_least(100.0).resizable(true))
                .header(22.0, |mut header| {
                    header.col(|ui| { if ui.button(name_lbl).clicked() { next_sort = Some(SortColumn::Name); } });
                    header.col(|ui| { if ui.button(path_lbl).clicked() { next_sort = Some(SortColumn::Path); } });
                    header.col(|ui| { if ui.button(size_lbl).clicked() { next_sort = Some(SortColumn::Size); } });
                    header.col(|ui| { if ui.button(date_lbl).clicked() { next_sort = Some(SortColumn::Date); } });
                })
                .body(|body| {
                    body.rows(24.0, self.results.len(), |mut row| {
                        let i = row.index();
                        let e = &self.results[i];
                        let selected = self.selected.contains(&i);
                        let checkmark = if selected { "☑ " } else { "  " };
                        let icon = if e.is_dir { "📁" } else { "📄" };
                        
                        let path_obj = std::path::Path::new(&e.path);
                        let parent = path_obj.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
                        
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
                            let lower_query = self.last_query.to_lowercase();

                            // Her orijinal karakterin lowercase'deki başlangıç byte'ını ve orijinal byte başlangıcını tut
                            let mut lower_name = String::with_capacity(name.len());
                            let mut spans: Vec<(usize, usize)> = Vec::new(); // (lower_byte_start, orig_byte_start)
                            for (orig_start, c) in name.char_indices() {
                                spans.push((lower_name.len(), orig_start));
                                for lc in c.to_lowercase() {
                                    lower_name.push(lc);
                                }
                            }
                            spans.push((lower_name.len(), name.len()));

                            if !lower_query.is_empty() && !lower_query.contains(':') && lower_name.contains(&lower_query) {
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
                                        job.append(&name[orig_cursor..orig_start], 0.0, default_fmt.clone());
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

                            let resp = ui.add(egui::Label::new(job).sense(egui::Sense::click())).on_hover_text(&e.path);
                            let entry_path = e.path.clone();

                            resp.context_menu(|ui| {
                                if ui.button("Aç").clicked() { let _ = open_path(&entry_path); ui.close_menu(); }
                                if ui.button("Klasörde Aç").clicked() { let _ = show_in_explorer(&entry_path); ui.close_menu(); }
                                if ui.button("Yolu kopyala").clicked() { ui.output_mut(|o| o.copied_text = entry_path.clone()); ui.close_menu(); }
                                ui.separator();
                                if ui.button("🗑️ Sil").clicked() {
                                    if !self.selected.contains(&i) { self.selected.clear(); self.selected.insert(i); }
                                    self.delete_confirm = true;
                                    ui.close_menu();
                                }
                            });

                            if resp.clicked() {
                                if ui.input(|i| i.modifiers.ctrl) {
                                    if self.selected.contains(&i) { self.selected.remove(&i); } else { self.selected.insert(i); }
                                } else if ui.input(|i| i.modifiers.shift) {
                                    if let Some(last) = self.last_clicked {
                                        let (start, end) = if last < i { (last, i) } else { (i, last) };
                                        for idx in start..=end { self.selected.insert(idx); }
                                    }
                                } else {
                                    self.selected.clear(); self.selected.insert(i);
                                }
                                self.last_clicked = Some(i);
                            }
                            if resp.double_clicked() { pending_open = Some(i); }
                        });

                        row.col(|ui| {
                            let mut rt = egui::RichText::new(&parent);
                            if selected { rt = rt.background_color(ui.visuals().selection.bg_fill); }
                            ui.add(egui::Label::new(rt));
                        });
                        row.col(|ui| { ui.label(e.size.map(format_size).unwrap_or_else(|| "—".into())); });
                        row.col(|ui| { ui.label(e.mtime_ft.map(format_date).unwrap_or_else(|| "—".into())); });
                    });
                });

            if let Some(col) = next_sort { self.set_sort(col); }
            if let Some(i) = pending_open {
                if let Some(e) = self.results.get(i) { self.selected.clear(); self.selected.insert(i); let _ = open_path(&e.path); }
            }
            if let Some(err) = pending_error { self.error = Some(err); }
        });

        // Toplu Silme Onay Penceresi
        if self.delete_confirm {
            let mut close = false;
            egui::Window::new("Silme Onayı").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
                ui.label(format!("Seçilen {} öğeyi silmek istediğinize emin misiniz?", self.selected.len()));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Evet, Sil").clicked() {
                        let mut sorted_indices: Vec<usize> = self.selected.iter().cloned().collect();
                        sorted_indices.sort_unstable_by(|a, b| b.cmp(a)); 
                        for &idx in &sorted_indices {
                            if let Some(entry) = self.results.get(idx) {
                                let path = entry.path.clone();
                                let p = std::path::Path::new(&path);
                                let _ = if p.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
                            }
                        }
                        for idx in sorted_indices { if idx < self.results.len() { self.results.remove(idx); } }
                        self.selected.clear();
                        close = true;
                    }
                    if ui.button("İptal").clicked() { close = true; }
                });
            });
            if close { self.delete_confirm = false; }
        }

        if self.about_open {
            let mut open = true;
            egui::Window::new("Hakkında").open(&mut open).resizable(false).collapsible(false).default_width(420.0).show(ctx, |ui| {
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
// Giriş Noktası
// ─────────────────────────────────────────────────────────────────────────

fn main() -> eframe::Result<()> {
    #[cfg(windows)]
    ensure_elevated(); // Kendini yönetici olarak başlatır

    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    
    let index_data = Arc::new(RwLock::new(None));
    let idx_clone = index_data.clone();

    // Arka planda indeksi oluştur
    std::thread::spawn(move || {
        let volumes = dosya_bulucu::mft::fixed_drive_roots();
        let mut raw = Vec::new();
        for (i, v) in volumes.iter().enumerate() {
            if let Ok(entries) = dosya_bulucu::mft::enumerate_volume(v) {
                raw.extend(entries.into_iter().map(|e| (i as u8, e)));
            }
        }
        let index = Index::build(volumes, raw);
        *idx_clone.write().unwrap() = Some(index);
    });

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1100.0, 700.0]).with_min_inner_size([800.0, 500.0]).with_title("Dosya Bulucu"),
        ..Default::default()
    };
    
    eframe::run_native("Dosya Bulucu", options, Box::new(move |cc| {
        egui_extras::install_image_loaders(&cc.egui_ctx);
        Ok(Box::new(DosyaBulApp::new(index_data)))
    }))
}