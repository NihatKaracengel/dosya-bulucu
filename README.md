# Dosya Bulucu

Windows NTFS dosya sisteminde **anlık, hızlı ve akıllı** dosya arama yapan; Everything benzeri, tek başına çalışan açık kaynaklı bir masaüstü uygulaması.

![Rust](https://img.shields.io/badge/Rust-2021-orange)
![Platform](https://img.shields.io/badge/Platform-Windows-blue)
![Lisans](https://img.shields.io/badge/Lisans-Apache%202.0-orange)
---

## Özellikler

- ⚡ **MFT üzerinden hızlı tarama** — `FSCTL_ENUM_USN_DATA` ile tüm sabit sürücüler taranır
- 🔍 **Everything uyumlu arama sözdizimi** — `ext:`, `size:`, `dm:`, `folder:`, `!`, `|`, tırnaklı ifadeler
- 🚀 **Paralel, tahsissiz arama** — Rayon + `memchr` ile büyük dizinlerde anında sonuç
- 🗂️ **Akıllı tür filtreleme** — Ses, Video, Resim, Belge, Çalıştırılabilir, Klasör, Sıkıştırılmış
- 🖼️ **Önizleme paneli** — resim önizleme, klasör içeriği listesi, medya dosyası hızlı açma
- ✅ **Çoklu seçim ve toplu silme** — Ctrl / Shift ile seçim, onaylı kalıcı silme
- 🔤 **Türkçe karakter güvenli vurgulama** — `İ`, `ş`, `ğ` gibi harflerde çökmeden eşleşme
- 🛡️ **Otomatik yönetici yükseltme** — MFT erişimi için UAC ile yeniden başlar
- 🖥️ **Konsol penceresi açılmaz** — Release derlemesi GUI alt sisteminde çalışır

---

## Arama Sözdizimi

| Örnek | Anlamı |
|---|---|
| `rapor` | Adında `rapor` geçen dosyalar |
| `rapor 2024` | Adında hem `rapor` hem `2024` geçenler (VE) |
| `rapor\|sunum` | `rapor` **veya** `sunum` geçenler |
| `!geçici` | Adında `geçici` geçmeyenler |
| `ext:pdf` | Sadece PDF dosyaları |
| `ext:jpg;png` | JPG veya PNG |
| `size:>100mb` | 100 MB'tan büyük |
| `size:<=1k` | 1 KB veya küçük |
| `dm:lastweek` | Son 7 günde değiştirilenler (`today`, `yesterday`, `lastmonth`, `lastyear`) |
| `folder:D:\yedek` | Belirli klasör altındakiler |
| `"yıllık rapor"` | Boşluk içeren tam ifade |

---

## Derleme ve Çalıştırma

### Gereksinimler
- Windows 10 / 11
- [Rust](https://rustup.rs) (1.75 veya üzeri, MSVC toolchain)
- Yönetici izni (MFT taraması için)

### Kurulum

```powershell
git clone https://github.com/NihatKaracengel/dosya-bulucu.git
cd dosya-bulucu
cargo run --release

## Lisans

Bu proje **[Apache License 2.0](LICENSE)** ile lisanslanmıştır.

- Kullanabilir, değiştirebilir, ticari olarak dahi dağıtabilirsiniz.
- Dağıttığınız her kopyada [LICENSE](LICENSE) dosyasını ve [NOTICE](NOTICE) dosyasını eklemek **zorundasınız**.
- Değiştirdiğiniz dosyalarda "bu dosya değiştirilmiştir" notu bulundurmalısınız (Apache 2.0 md. 4(b)).
- Atıf: **Nihat Karacengel** — https://github.com/NihatKaracengel/dosya-bulucu
- Ayrıca patent lisansı da verilir (Apache 2.0 md. 3); kullanıcılar patent davası açarsa lisans sona erer.

Detaylar: [LICENSE](LICENSE) · [NOTICE](NOTICE)

© 2026 Nihat Karacengel