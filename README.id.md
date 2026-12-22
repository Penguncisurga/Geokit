# geokit

[![CI](https://github.com/Penguncisurga/Geokit/actions/workflows/ci.yml/badge.svg)](https://github.com/Penguncisurga/Geokit/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/Penguncisurga/Geokit)](https://github.com/Penguncisurga/Geokit/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![M8ven Score](https://m8ven.ai/badge/mcp/penguncisurga-geokit-nxg6u9?v=bc1361fa486393ce0cbcd69f61b98bd9)](https://m8ven.ai/mcp/penguncisurga-geokit-nxg6u9?s=readme)

> **Otomasi GIS yang patuh standar Indonesia: aturan PerKaBIG / SNI / KP-03 yang bisa dieksekusi, audit kepatuhan peta, dan kendali ArcGIS Pro atau ArcMap yang sudah kamu pakai lewat AI. Satu CLI Rust dengan MCP server bawaan.**

[Read in English (README.md)](README.md) · [Panduan SOP AI Agent (AGENT_GUIDE.md)](AGENT_GUIDE.md) · [Kompatibilitas](COMPATIBILITY.md) · [Troubleshooting](TROUBLESHOOTING.md) · [Changelog](CHANGELOG.md) · [Contributing](CONTRIBUTING.md)

---

## Apa yang membedakan `geokit`

`geokit` bukan aplikasi GIS baru, dan bukan sekadar jembatan ArcPy untuk agen AI. Ia bekerja di atas ArcGIS Pro / ArcMap (atau GDAL) dan mengerjakan tiga hal yang tidak diurus alat-alat itu:

1. **Regulasi sebagai kode.** Standar Indonesia diterapkan sebagai aturan yang teruji, dan setiap rumus, tabel, dan ambang menyebut sumbernya: hujan rancangan dan hidrograf satuan SNI 2415:2016, kapasitas saluran KP-03 2013, debit andalan SNI 6738:2015, USLE Permenhut P.32/2009, bobot longsor Permen PU 22/2007, serta layout peta PerKaBIG 3/2016 / SNI 6502.
2. **Audit kepatuhan peta.** `geokit qa --profile perkabig|figure` membaca layout yang sudah jadi dan melaporkan setiap syarat sebagai FAIL, WARN, INFO, atau PASS beserta pasal sumbernya. Peta tidak hanya dibuat, tetapi juga diperiksa.
3. **Fail-closed sejak desain.** Perintah tidak menebak. Koefisien yang tidak diisi, asumsi yang tidak dinyatakan, dan hasil yang gagal uji konservasi (misalnya volume hidrograf satuan meleset lebih dari 0,5%) menghentikan proses dengan alasannya, bukan menghasilkan peta yang tampak wajar tetapi salah.

| | Aplikasi GIS umum (QGIS, RustGIS, ...) | Jembatan MCP ArcPy | `geokit` |
|---|---|---|---|
| Berjalan di sesi ArcGIS Pro / ArcMap yang sudah ada | tidak | ya | ya, plus ArcMap 10.x dan GDAL |
| Standar Indonesia (SNI, PerKaBIG, KP-03) sebagai aturan yang dieksekusi | tidak | tidak | ya, dengan sumber |
| Mengaudit layout terhadap standar | tidak | tidak | ya (`qa --profile`) |
| Menolak asumsi yang tidak dinyatakan | tidak | tidak | ya |

---

## Kenapa `geokit`?

Proyek GIS sering dipenuhi folder yang berantakan, shapefile yang komponennya hilang, nama file penuh spasi/simbol, file `.lock` nyangkut, serta pekerjaan *geoprocessing* yang berulang-ulang (*reproject*, *clip*, *repair geometry*, *pack/unpack* `.gdb`, hitung luas/panjang).

`geokit` menggabungkan keduanya dalam **satu file `.exe` ringan**:

1. **Rapihin Struktur Data (100% Native Rust — jalan tanpa ArcGIS)**
   - Eksekusi sangat cepat tanpa butuh Python/ArcGIS.
   - Memperlakukan **paket shapefile** (`.shp`, `.shx`, `.dbf`, `.prj`, `.cpg`, `.shp.xml`, dll.), **sidecar raster** (`.tfw`, `.ovr`, `.aux.xml`, dll.), dan **File Geodatabase (`.gdb`)** sebagai satu kesatuan agar tidak pecah saat dipindah atau diganti namanya.
2. **Batch Geoprocessing (ArcGIS Pro / `arcpy`)**
   - Otomatis mendeteksi `propy.bat` di Windows (atau bisa diarahkan lewat `--propy` / `GEOKIT_PROPY`).
   - **Optimasi single-startup**: `import arcpy` hanya dijalankan **1× per batch** (bukan per file), sehingga jauh lebih cepat untuk puluhan/ratusan layer.
   - Skrip Python helper tertanam langsung di dalam binary — cukup simpan **1 file `geokit.exe`**.

---

## Instalasi

### Opsi 1: Minta AI Kamu yang Pasangkan *(Paling Mudah untuk Pemula!)*
Cukup *copy-paste* prompt ini ke **Claude Code, Antigravity, Cursor, Codex, atau Gemini CLI**:

```text
Tolong pasangkan geokit dari https://github.com/Penguncisurga/Geokit:
1. Jalankan one-line installer (`install.ps1` di Windows atau `install.sh` di Linux/macOS) agar binary terbaru terpasang ke PATH.
2. Jalankan `geokit doctor` untuk mengecek ArcGIS Pro, ArcMap 10.x, atau QGIS/GDAL di komputer saya.
3. Jika ArcMap 10.x terdeteksi, pastikan ArcMap sedang tutup lalu jalankan `geokit live install-addin`.
4. Daftarkan `geokit mcp` di konfigurasi MCP saya supaya kamu bisa langsung mengontrol ArcMap/ArcGIS saya.
```

### Opsi 2: Installer 1-Baris *(Tanpa Install Rust)*

**Windows (PowerShell):**
```powershell
irm https://raw.githubusercontent.com/Penguncisurga/Geokit/main/install.ps1 | iex
```

**Linux / macOS (Apple Silicon):**
```bash
curl -fsSL https://raw.githubusercontent.com/Penguncisurga/Geokit/main/install.sh | sh
```

### Opsi 3: Unduh Binary Manual
Unduh binary terbaru (`geokit-windows-x86_64.exe`, `geokit-linux-x86_64`, atau `geokit-macos-arm64`) di halaman [GitHub Releases](https://github.com/Penguncisurga/Geokit/releases), ubah namanya menjadi `geokit.exe`, lalu simpan di folder yang masuk `PATH`.

### Opsi 4: Build dari Source
Membutuhkan [Rust](https://rustup.rs/):

```bash
git clone https://github.com/Penguncisurga/Geokit.git
cd Geokit
cargo build --release --locked
```

Hasil kompilasi berada di `target/release/geokit.exe`.

---

## Mulai Cepat

Cek deteksi *environment* terlebih dahulu:

```bash
geokit doctor
```

---

## Daftar Perintah

### 1. Rapihin Struktur Data *(Tanpa ArcGIS)*

- **`geokit audit <folder> [--json]`** — Pindai folder GIS, rekap semua dataset, deteksi shapefile tidak lengkap (`.prj`/`.dbf`/`.shx` hilang), nama file bermasalah, dan file `.lock`.
- **`geokit organize <folder> [--output <folder>] [--dry-run]`** — Rapikan file ke folder standar (`01_Vector`, `02_Raster`, `03_Geodatabase`, `04_Projects`, `05_Tabular`) dengan aman.
- **`geokit sanitize <folder> [--dry-run]`** — Ubah nama file GIS menjadi `snake_case` aman untuk ArcGIS/GDB (tanpa spasi/simbol, awalan angka ditambah `l_`).
- **`geokit clean <folder> [--include-xml] [--dry-run]`** — Hapus file `.lock`, `.tmp`, `.bak` (dan opsional `.shp.xml` / `.aux.xml`).
- **`geokit report <folder> --out <laporan.html|.md|.json>`** — Buat laporan inventaris folder GIS siap kirim dalam format HTML, Markdown, atau JSON (tanpa butuh ArcGIS).

```bash
# Audit folder proyek
geokit audit ./proyek_das

# Pratinjau dulu sebelum memindahkan/mengubah nama
geokit sanitize ./proyek_das --dry-run
geokit organize ./proyek_das --dry-run

# Jalankan langsung
geokit sanitize ./proyek_das
geokit organize ./proyek_das
geokit clean ./proyek_das
```

---

### 2. Batch Geoprocessing *(ArcGIS Pro `arcpy`)*

- **`geokit gp info <path> [--json]`** — Lihat daftar layer, CRS/EPSG, tipe geometri, jumlah fitur, dan *field*.
- **`geokit gp project <input> --epsg <kode> --out <out>`** — Batch *reproject* vektor & raster.
- **`geokit gp clip <input> --aoi <batas> --out <out>`** — Batch *clip* vektor & raster terhadap poligon AOI.
- **`geokit gp merge <folder> --out <out>`** — Gabungkan beberapa shapefile/feature class sejenis.
- **`geokit gp pack <folder> --out <target.gdb>`** — Kemas semua shapefile (dan opsional `--include-rasters`) ke dalam `.gdb`.
- **`geokit gp unpack <input.gdb> --out <folder>`** — Ekstrak semua *feature class* dari `.gdb` ke shapefile.
- **`geokit gp repair <input>`** — Batch *Repair Geometry*.
- **`geokit gp buffer <input> --dist "50 Meters" --out <out> [--dissolve]`** — Batch *buffer*.
- **`geokit gp dissolve <input> --field <field> --out <out>`** — Batch *dissolve* berdasarkan atribut.
- **`geokit gp calc-geom <input> [--unit ha|m2|km2|km|m]`** — Batch hitung luas poligon (`AREA_HA`, `AREA_M2`, `AREA_KM2`) atau panjang garis (`LEN_KM`, `LEN_M`).
- **`geokit gp intersect <input> --with <overlay> --out <out>`** — Batch *intersect* layer vektor dengan layer overlay.
- **`geokit gp erase <input> --mask <mask> --out <out>`** — Batch *erase* fitur yang tumpang tindih dengan poligon mask.
- **`geokit gp spatial-join <input> --join <layer> --out <out> [--match intersect|within|contains|closest]`** — Batch *spatial join* atribut antar layer.
- **`geokit gp xy2shp <tabel.csv> --x-field lon --y-field lat --epsg 4326 --out <titik.shp>`** — Konversi tabel CSV koordinat X/Y (Lon/Lat) langsung menjadi titik `.shp`, `.gpkg`, atau `.gdb` (ArcGIS Pro, ArcMap, atau GDAL).
- **`geokit gp convert <input> --to shp|gpkg|geojson|kml|fgb --out <out>`** — Batch konversi format vektor antar SHP, GeoPackage, GeoJSON, KML, dan FlatGeobuf.
- **`geokit qa <input> [--expected-epsg 32748] [--check-nulls DESA,KELAS] [--check-overlaps]`** — Quality Assurance spasial: cek keseragaman CRS, geometri rusak (*CheckGeometry*), field wajib yang kosong/NULL, dan poligon tumpang tindih (*overlap*).
- **`geokit qa --profile perkabig|figure --project peta.aprx [--layout NAMA] [--journal elsevier] [--accuracy-json acc.json] [--out audit.md] [--strict]`** — Audit satu layout proyek ArcGIS Pro (hanya dibaca, tidak disimpan) terhadap PerKaBIG 3/2016 Peta Desa atau aturan gambar jurnal: skala dan kertas, CRS, ukuran teks dan garis, poligon yang terlalu kecil saat dicetak (FGDC), RGB/CMYK, unsur peta wajib, legenda vs layer, kelas CE90. Setiap temuan berstatus FAIL, WARN, INFO atau PASS beserta sumbernya.
- **`geokit gp values <input> [--field <kolom>] [--json]`** — Intip daftar *unique values* beserta jumlah fiturnya serta statistik numerik/raster (`min`, `max`, `mean`, `std`).
- **`geokit gp classify <input> --field <asal> --out-field <tujuan> --rules "<aturan>"`** — Skoring & klasifikasi otomatis berbasis kategori (`"Hutan=1;Sawah=3"`) atau rentang angka (`"<=8:1;8-15:2;>15:3"`).
- **`geokit gp calc-field <input> --field <tujuan> --expr "<rumus>"`** — Hitung total skor berbobot/rumus matematika antar kolom dengan aman (`"0.4 * SKOR_LERENG + 0.6 * SKOR_TANAH"`).
- **`geokit gp union <layer1> <layer2> [...] --out <out>`** — Overlay (*Union*) beberapa layer poligon (atau seluruh folder/`.gdb`) sekaligus untuk analisis kerawanan/kesesuaian multi-parameter.
- **`geokit gp summary <layer.shp|.geojson> --group-by KELAS [--out rekap.md|.csv|.html]`** — Buat tabel rekap luas (ha) & persentase (%) per kelas siap tempel ke Bab IV Word/Excel (**100% native Rust, tanpa butuh ArcGIS**).

> **Backend GDAL / QGIS:** Gunakan `--engine gdal` (atau otomatis via `--engine auto` jika ArcGIS Pro tidak terpasang) untuk menjalankan `info`, `project`, `clip`, `merge`, `pack` (`.gpkg`), dan `unpack` lewat `ogr2ogr` / `gdalwarp` (otomatis terdeteksi dari `PATH` maupun folder QGIS di Windows).

```bash
# Reproject semua layer ke UTM Zona 48S
geokit gp project ./01_Vector --epsg 32748 --out ./01_Vector_UTM48S

# Clip batch terhadap batas studi
geokit gp clip ./01_Vector_UTM48S --aoi ./batas_studi.shp --out ./hasil.gdb

# Hitung luas (hektar) untuk semua poligon di dalam .gdb
geokit gp calc-geom ./hasil.gdb --unit ha
```

---

### 3. Export Layout & Cek Broken Links *(ArcGIS Pro `.aprx`)*

- **`geokit layout list <path> [--json]`** — Tampilkan daftar layout dan ukuran halaman di satu `.aprx` atau folder proyek.
- **`geokit layout export <path> --out <folder> [--format pdf|png|jpg] [--dpi 300] [--filter <teks>]`** — Batch export semua layout `.aprx` ke PDF/PNG/JPG dalam 1 sesi `arcpy`.
- **`geokit map broken-links <path> [--json]`** — Deteksi layer dengan *broken data source* (tanda seru merah) di proyek `.aprx`.
- **`geokit map fix-links <aprx> --find <lama> --replace <baru> [--out <salinan.aprx>]`** — Perbaiki path data source yang pindah folder/drive secara massal.

```bash
# Export semua layout di folder proyek ke PDF 300 DPI
geokit layout export ./04_Projects --out ./exports --format pdf --dpi 300

# Cek layer rusak sebelum peta dikirim/dicetak
geokit map broken-links ./04_Projects
```

---

### 4. Raster & Hidrologi / DAS (`raster` & `hydro`)

- **`geokit raster mosaic <folder> --out <dem_gabungan.tif>`** — Gabungkan banyak tile DEMNAS/SRTM jadi satu GeoTIFF (ArcGIS Pro atau `--engine gdal`).
- **`geokit raster terrain <dem.tif> --out <folder> [--all | --slope --aspect --hillshade]`** — Hasilkan peta kemiringan lereng (*slope*), arah lereng (*aspect*), dan *hillshade* sekaligus.
- **`geokit raster zonal-stats <raster.tif> --zones <poligon> --zone-field <field> --out <stats.csv>`** — Hitung statistik zonal (min, max, mean, std, sum) per sub-DAS ke CSV/DBF.
- **`geokit raster reclass <in.tif> --rules "0-8:1;8-15:2;>15:3" --out <cls.tif> [--smooth]`** — Reklasifikasi raster kontinu ke kelas diskrit dengan opsi penghalusan *MajorityFilter* (`--smooth`).
- **`geokit raster weighted-sum --inputs "r1.tif:0.4,r2.tif:0.6" --out <out.tif> [--classes 5 --polygon-out <poly.shp> --smooth]`** — Overlay raster berbobot multi-parameter, otomatis reklasifikasi 1..N dan opsional ekspor langsung ke poligon bersih ter-*dissolve* (`KELAS`, `AREA_HA`).
- **`geokit raster interpolate <titik.shp> --field <kolom> --out <permukaan.tif> [--method idw|spline|kriging] [--mask <aoi>]`** — Interpolasi spasial data titik (mis. stasiun hujan/bor) menggunakan IDW, Spline, atau Ordinary Kriging.
- **`geokit raster index --type ndvi|ndwi|ndbi|savi|nbr --band-a <b1> --band-b <b2> --out <idx.tif>`** — Hitung indeks citra satelit (NDVI, NDWI, NDBI, SAVI, NBR) lengkap dengan opsi ekspor poligon kelas.
- **`geokit raster zonal-stats ... --coverage --percentiles 5,50,95`** — Tambah persentase sel tiap zona yang punya nilai (`COVER_PCT`) dan kolom persentil (ArcGIS Pro).
- **`geokit insar los-to-vertical <los.tif> --los-positive toward|away (--incidence <deg.tif> | --incidence-deg <deg> | --lv-theta <rad.tif>) [--scale 1000] -o <vertikal.tif>`** — Konversi InSAR line-of-sight ke vertikal (positif naik), dengan asumsi gerak vertikal saja (ArcGIS Pro).
- **`geokit insar validate-points <laju.tif> --points <gnss.shp> --ref-field <field> [--window 3] -o <val.csv>`** — Median jendela raster di tiap titik acuan di samping nilai acuannya; bias, MAE, RMSE, r (ArcGIS Pro).
- **`geokit raster distance <jalan.shp> --ref <dem.tif> -o <jarak.tif> [--max-distance <m>] [--aoi <das.shp>]`** — Jarak Euclidean (meter) dari titik/garis/poligon pada grid `--ref` (ukuran sel, extent, snap, CRS sama), siap untuk overlay berbobot (ArcGIS Pro).
- **`geokit raster density <toko.shp> --radius <m> --kernel quartic --ref <dem.tif> -o <kepadatan.tif> [--population-field <f>] [--area-unit km2|ha]`** — Kepadatan kernel titik/garis pada grid `--ref`; radius dan kernel wajib diisi (ArcGIS Pro hanya menyediakan kernel quartic).
- **`geokit raster rasterize <desa.shp> --field <atribut angka> --ref <dem.tif> -o <nilai.tif>`** — Atribut angka poligon (mis. data BPS per kelurahan) ke grid `--ref` berdasarkan pusat sel (ArcGIS Pro).
- **`geokit raster contour <dem.tif> --interval 25 --out <kontur.shp> [--index-every 4]`** — Buat garis kontur dari DEM lengkap dengan kolom `INDEX_KTR` (kontur indeks standar BIG RBI).
- **`geokit fetch osm --aoi <batas.shp> --layers road,river,building --out <folder>`** — Unduh otomatis data OpenStreetMap (jalan/sungai/bangunan) langsung sesuai AOI UTM/WGS84 jadi GeoJSON (**100% native Rust, tanpa ArcGIS**).
- **`geokit fetch dem --aoi <batas.shp> --out <folder> [--clip-aoi]`** — Unduh gratis DEM SRTM 30m (`.hgt`) sesuai AOI (**100% native Rust, tanpa API key**); tambahkan `--clip-aoi` untuk otomatis *mosaic*, *reproject* ke zona UTM AOI, dan *clip* langsung menjadi `dem_aoi_clipped.tif`!
- **`geokit webmap <layer1.shp> [layer2.shp ...] --field KELAS --out <peta.html>`** — Ekspor satu atau banyak shapefile UTM/WGS84 sekaligus menjadi **1 file `.html` peta interaktif multi-layer** (Leaflet + *checkbox layer switcher* + citra satelit + popup + slider transparansi + grafik luas) yang bisa dibuka di HP/browser tanpa install GIS!
- **`geokit hydro delineate <dem.tif> --out <folder> [--threshold 1000] [--pour-point <outlet.shp>]`** — Pipeline delineasi DAS otomatis: `Fill` → `FlowDirection` → `FlowAccumulation` → `Jaringan Sungai (.shp)` → `Poligon DAS (.shp)`.
- **`geokit hydro basin <dem.tif> --out <folder>`** — Delineasi otomatis seluruh poligon *Basin* dari DEM tanpa perlu titik outlet.
- **`geokit hydro design-storm <hujan_maks_tahunan.csv> --dist <distribusi> --alpha <0.2|0.1|0.05|0.01> --return-periods 2,5,10,25,50,100 [--durations-h 0.5,1,3,24] [--out <folder>]`** — Hujan rencana menurut SNI 2415:2016: keenam distribusi dihitung dan diuji (Chi-Kuadrat, Smirnov-Kolmogorov), distribusi pilihan pengguna memberi R24 per kala ulang, ditambah uji outlier K_n dan intensitas Mononobe, tanpa ArcGIS.
- **`geokit hydro unit-hydrograph --method <scs|nakayasu|snyder|itb1|itb2> --area-km2 <A> --dt-h <dt> [flag metode] [--tb-ratio <10-20>] [--normalize-volume] [--hyetograph <p_eff.csv> --baseflow-m3s <Q>] [--out <folder>]`** — Hidrograf satuan sintetik 1 mm menurut SNI 2415:2016 (SCS Tabel 13 atau segitiga, Nakayasu, Snyder-Alexeyev, ITB-1, ITB-2), semua koefisien diisi pengguna; volume dicek terhadap 1 mm × A dan perintah gagal bila selisihnya di atas 0,5% (bentuk yang kekal volume, atau `--normalize-volume`) atau 5% (rumus empiris mentah). Hyetograf hujan efektif menambah hidrograf banjir lewat konvolusi, tanpa ArcGIS.
- **`geokit hydro channel --shape <rectangular|trapezoid|triangle> --slope <S> --depth-m <h> [--width-m <b> | --economic] [--side-slope <m>] (--manning-n <n> | --strickler-k <k> | --n-bed <n> --n-bank <n>) [--floodplain-width <B> --bank-height <hb> --n-fp <n>] [--design-q-m3s <Q>] [--lining earth|lined] [--h-range <min:max:step>] [--out <folder>]`** — Kapasitas saluran terbuka Manning/Strickler (KP-03 2013, Permen PU 12/2014): penampang tunggal atau majemuk (bantaran sebagai sub-penampang), kekasaran campuran dasar dan talut (KP-03 Pers. 4-3), kelas Froude (KP-03 §4.3.1), tinggi jagaan (KP-03 Tabel 3-5 dan 4-4), kedalaman normal untuk debit rencana, dan kurva debit yang memberi peringatan (atau gagal dengan `--strict`) bila Q turun saat kedalaman naik, tanpa ArcGIS.
- **`geokit hydro musle [kejadian.csv] [--q-mm <mm> --qp <m3/s>] --area-ha <ha> --k <K> --k-unit us|si --ls <LS> --c <C> --p <P> [--out <folder>]`** — Hasil sedimen DAS per kejadian hujan dengan MUSLE (Williams 1975, bentuk SI seperti SWAT) dari tebal limpasan Q dan debit puncak qp, tanpa ArcGIS. Satuan K wajib dinyatakan (`--k-unit`).
- **`geokit hydro rainfall <hujan_stasiun.csv> --stations <stasiun.shp|.geojson> --id-field <ID> --catchment <das.shp|.geojson> --cell <m> [--fill nws-quadrant] [--na <kode>] [--out <folder>]`** — Hujan rata-rata DAS dari data stasiun tanpa ArcGIS: bobot Thiessen dari hitungan titik grid (NWS), dan bila diminta, pengisian data kosong cara kuadran NWS yang setiap nilainya ditandai dan dicatat stasiun acuannya.
- **`geokit hydro cn <tutupan_lahan.shp|.geojson|.csv> --rain-mm <P> --lulc-field PL --hsg-field HSG --preset klhk-tr55 [--lookup <cn.csv>] [--dual-hsg drained|undrained] [--arc 1|2|3] [--out <folder>]`** — Limpasan langsung metode SCS Curve Number (NEH-630 Bab 10 / TR-55) tanpa ArcGIS: CN per kelas × kelompok tanah hidrologi (HSG), CN komposit berbobot luas, tebal limpasan Q dan volumenya. Luas dihitung dari geometri (wajib CRS proyeksi meter) atau dari kolom hektare di CSV; bisa juga langsung `--cn-field`. Preset `klhk-tr55` adalah **asumsi draf** yang terdokumentasi (belum ada regulasi Indonesia yang memetakan kelas KLHK ke CN); sawah memakai CN 85 (SNI 2415:2016 Tabel 8), tambak dan rawa 98, sedangkan hutan mangrove, hutan rawa dan belukar rawa **wajib** diberi CN sendiri lewat `--lookup` (`class,a,b,c,d,source`). Laporan memuat luas dan persentase kelas lahan basah/sawah/tambak beserta rentang Q bila CN-nya diambil dari sumber lain (draf TR-55 vs Krisnayanti dkk. 2021).
  - **Mode raster (ArcGIS Pro + Spatial Analyst):** `geokit hydro cn <tutupan.tif> --rain-mm 100 --lulc-field PL --hsg-layer <tanah.shp|tanah.tif> --hsg-field HSG --preset klhk-tr55 [--lookup <cn.csv>] --raster-out <folder>` — raster tutupan lahan (integer, CRS proyeksi meter; nama kelas dari tabel atribut `--lulc-field`, atau nilai piksel dicocokkan lewat `--lookup`) digabung dengan HSG (raster atau poligon yang dirasterkan ke grid yang sama). Aturan CN, galat lahan basah, dan laporan sama dengan mode vektor; hasil tambahan `cn.tif` (CN per piksel) dan `q_mm.tif` (tebal limpasan, mm), awan = NoData. Luas sel tutupan lahan yang tidak punya HSG dicatat di laporan. ArcMap 10.x belum didukung.
- **`geokit hydro usle <satuan_lahan.shp|.geojson|.csv> (--r-field R | --r <nilai> | --r-csv <hujan_bulanan.csv> --r-method bols|lenvain) --k-field K --ls-field LS --c-field C --p-field P [--solum-field SOLUM] [--sdr vanoni|boyce|usda --subbasin-field DAS] [--out <folder>]`** — Prediksi erosi USLE A = R·K·LS·C·P (ton/ha/tahun) per satuan lahan menurut Permenhut P.32/Menhut-II/2009 Bab V (sudah dicabut, tetapi metodenya masih luas dipakai) tanpa ArcGIS. R dari atribut, satu nilai, atau CSV 12 bulan rata-rata jangka panjang (`MONTH`, `RAIN_CM`, untuk Bols juga `RAIN_DAYS`, `MAXP_CM`; minimal 10 tahun data). Hasil per unit: kelas erosi I–V, dan bila `--solum-field` (kedalaman tanah, cm) diberikan, Tingkat Bahaya Erosi (TBE, Tabel 17). Nilai tepat di batas kelas masuk kelas yang lebih tinggi. Dengan `--sdr` (tidak ada default) laporan menambah hasil sedimen per sub-DAS (SDR, ton/tahun, ton/ha/tahun, mm/tahun dengan `--bulk-density`, default 1,2 g/cm3). Laporan CSV/MD/JSON; belum menulis poligon hasil, gabungkan CSV ke poligon lewat `--id-field`.
  - **Mode raster (ArcGIS Pro + Spatial Analyst):** `geokit --engine arcgis hydro usle --dem dem.tif --slope-length 50 --r 1800 --k tanah.shp --k-field K --c tutupan.shp --c-field C --p 1 --solum 70 --subbasins das.shp --subbasin-field DAS --sdr usda --aoi batas_das.shp --raster-out hasil_raster --out laporan` — A dihitung per sel pada grid DEM (atau raster LS siap pakai lewat `--ls`), wajib CRS terproyeksi meter; `--aoi` membatasi hitungan ke sel yang pusatnya di dalam poligon (mis. batas DAS), sehingga luas, kelas, dan SDR hanya untuk DAS. Setiap faktor (R, K, C, P, solum, panjang lereng) boleh berupa angka, raster, atau poligon dengan atribut angka (`--k-field` dst.). LS dari DEM mengikuti P.32/2009 hal. 45–46: kemiringan ≤ 22% rumus Wischmeier & Smith, > 22% Gregory; panjang lereng L (m) diberikan pengguna. P.32/2009 sendiri menyarankan nomograf dan menyebut rumus ini kurang disarankan; catatan itu ikut di laporan. Untuk riset, `--ls-method moore-burch` atau `--ls-method desmet-govers` menurunkan LS dari akumulasi aliran D8 DEM tanpa `--slope-length` (Fill → Flow Direction → Flow Accumulation, lereng dan aspek dari DEM yang sudah di-fill). Moore & Burch (1986) memakai m = 0,4 dan n = 1,3 (`--ls-m`, `--ls-n`), seperti praktik JPPDAS 2024 dan BRIN 2022 pada DEMNAS. Desmet & Govers (1996) memakai S dan m McCool (`--rill-ratio low|moderate|high`). Kedua metode dihitung: A memakai metode yang dipilih, dan laporan memuat tabel perbandingan LS keduanya. `--max-slope-length 304.8` membatasi panjang aliran hulu sesuai batas RUSLE2; tanpa opsi ini tidak ada batas. DEM di-Fill dulu (seperti JPPDAS); untuk DAS tertutup/telaga pakai `--no-fill`, karena Fill meratakan lereng bawah cekungan. Laporan mencatat luas yang dinaikkan Fill. Raster `usle_a_ton_ha_yr.tif`, `erosion_class.tif`, `tbe_class.tif`, `ls.tif` baru ditulis setelah faktor lolos pemeriksaan (sel negatif, C/P > 1 ditolak). ArcMap 10.x dan GDAL belum didukung. Tambahkan `--t <erosi yang ditoleransi, t/ha/th>` untuk **Indeks Erosi P.61/2014** (IE = A/T): raster `indeks_erosi.tif` dan `indeks_erosi_kelas.tif` berlabel Sangat rendah–Sangat tinggi (Tabel 5), plus IE per DAS (ΣA ÷ ΣT) dengan kelas dan skornya. Nilai T diisi pengguna karena Tabel 4 hanya memberi rentang per tebal tanah; `--soil-depth` (cm) memeriksa T terhadap rentang itu.

```bash
# Buat slope, aspect, dan hillshade cepat lewat GDAL
geokit --engine gdal raster terrain ./02_Raster/dem_das.tif --out ./terrain --all

# Analisis kerawanan multi-parameter: reclass -> weighted-sum -> poligon 5 kelas bersih
geokit raster reclass ./slope.tif --rules "0-8:1;8-15:2;15-25:3;25-45:4;>45:5" --out ./slope_cls.tif --smooth
geokit raster weighted-sum --inputs "elev_cls.tif:0.5,slope_cls.tif:0.5" --out ./rawan.tif --classes 5 --smooth --polygon-out ./rawan_5kelas.shp

# Interpolasi titik curah hujan menjadi raster permukaan ter-clip AOI
geokit raster interpolate ./stasiun_hujan.shp --field CURAH_MM --method idw --mask ./batas_kab.shp --out ./hujan_idw.tif

# Delineasi DAS otomatis dari DEM + titik outlet
geokit hydro delineate ./02_Raster/dem_utm.tif --out ./hasil_das --threshold 500 --pour-point ./outlet.shp
```

---

### 5. Konfigurasi Proyek (`geokit.toml`)

Buat file konfigurasi awal di folder proyek:

```bash
geokit init
```

Kamu bisa mengubah nama folder `organize`, default EPSG untuk `gp project`, default DPI/format untuk `layout export`, dan path `propy.bat` di dalam `geokit.toml`.

---

### 6. Built-in MCP Server (`geokit mcp`) & Dukungan ArcMap 10.x (`.mxd`)

`geokit` sudah memiliki **MCP Server** bawaan (`geokit mcp`) via `stdio` dengan **26 tool GIS** (termasuk `geokit_daemon`, `geokit_topo`, `geokit_accuracy`, `geokit_survey`, `geokit_model`, `geokit_db`, dan `geokit_agri`) serta **3 SOP Playbook Prompt bawaan** (`peta_kerawanan`, `peta_persebaran`, `analisis_das` — lihat [AGENT_GUIDE.md](AGENT_GUIDE.md)), sehingga AI Agent (Antigravity, Claude Desktop, Cursor, VS Code) bisa mengolah folder bahan mentah menjadi peta analisis lengkap secara otomatis! Mendukung mode *read-only* (`GEOKIT_MCP_READONLY=1`) dan penguncian workspace (`GEOKIT_WORKSPACE_ROOT`). Tool ArcPy yang menghapus/menulis ulang data atau menjalankan Python/SQL bebas (`Delete*`, `Remove*`, `Truncate*`, `ImportToolbox`, `CalculateField`, `CalculateValue`, `Execute*SQL`) diblokir untuk `gp run` / `live run-gp` lewat MCP kecuali `GEOKIT_MCP_ALLOW_RUN_GP=1`; CLI tidak terpengaruh. Menimpa output lewat MCP (`overwrite`, atau push `geokit_db` dengan `mode: overwrite`) butuh `GEOKIT_MCP_ALLOW_OVERWRITE=1` di server MCP.

Tambahkan ke konfigurasi MCP client kamu:

```json
{
  "mcpServers": {
    "geokit": {
      "command": "geokit",
      "args": ["mcp"]
    }
  }
}
```

Untuk **ArcMap 10.x (`.mxd` / Python 2.7)** — *100% fitur didukung penuh*:
- Di komputer yang **hanya punya ArcMap 10.x** (tanpa ArcGIS Pro), `--engine auto` otomatis memilih **ArcMap 10.x** (`ArcGIS Pro → ArcMap 10.x → GDAL`) untuk semua perintah `gp`, `raster`, `hydro`, `layout`, dan `map`.
- File atau folder `.mxd` pada `geokit layout` dan `geokit map` otomatis dijalankan lewat Python 2.7 ArcMap (`arcpy.mapping`).
- Gunakan `--engine arcmap` (atau set `engine = "arcmap"` di `geokit.toml`) untuk memilih ArcMap 10.x secara eksplisit.

---

### 7. Kontrol Layar Live ArcMap 10.1–10.8 & ArcGIS Pro 2.x/3.x (`geokit live` & MCP `geokit_live`)

Kontrol jendela **ArcMap 10.1 – 10.8.2 ATAU ArcGIS Pro 2.x / 3.x yang sedang terbuka secara *real-time*** (seperti QGIS MCP) — termasuk **seluruh 800+ tool di ArcToolbox** — lewat protokol TCP lokal (`127.0.0.1:9877`) yang seragam!

**Setup ArcMap 10.x (Python Add-In otomatis nyala):**
1. **Tutup ArcMap**, lalu jalankan sekali:
   ```bash
   geokit live install-addin
   ```
2. **Buka ArcMap 10.x** — Live Bridge otomatis nyala di port `9877`.

**Setup ArcGIS Pro 2.x / 3.x (Toolbox 1-klik `.pyt` + simbologi CIM):**
1. Ekstrak skrip bridge & Toolbox 1-klik:
   ```bash
   geokit live install-pro-bridge
   ```
2. Di ArcGIS Pro Catalog -> Toolboxes -> Add Toolbox -> buka `%USERPROFILE%\.geokit\pro\GeoKit_Live_Bridge.pyt` lalu jalankan **`Start GeoKit Live Bridge`** (atau jalankan 1 baris skrip yang dicetak di Python Window ArcGIS Pro).

**Hubungkan ke AI Agent Mana Pun (Claude Desktop, Antigravity, Cursor, Claude Code, Codex):**
```json
{
  "mcpServers": {
    "geokit": {
      "command": "geokit",
      "args": ["mcp"]
    }
  }
}
```
*(Untuk Claude Code CLI: `claude mcp add geokit -- geokit mcp`)*

**Contoh Perintah Live:**

```bash
# Cek koneksi, daftar layer, & baca field + contoh baris atribut
geokit live ping
geokit live layers
geokit live layer-info batas_desa

# Tambah, rename legenda, zoom (padding + skala bulat), filter, style, label halo putih, layout PerKaBIG A4, export & simpan .mxd
geokit live add ./01_Vector/batas_desa.shp
geokit live rename batas_desa --name "Batas Administrasi Desa"
geokit live zoom "Batas Administrasi Desa" --padding 0.12 --scale auto
geokit live definition-query "Batas Administrasi Desa" --where "KECAMATAN = 'Boja'"
geokit live symbology "Batas Administrasi Desa" --lyr ./styles/batas_desa.lyr
# Full ArcObjects COM cartography (bebas N kelas, garis batas BIG, halo putih label, raster!)
geokit live style kerawanan_banjir --field KELAS_RWN --preset hazard-pastel --transparency 30
geokit live style overlay_skor --field TOTAL_SKOR --mode graduated --classes-count 5 --preset viridis
geokit live style sungai --preset stream --width 1.4
geokit live style batas_kab --preset boundary --outline-style admin-kab --outline-width 1.6
geokit live style dem_kendal --mode raster --preset terrain
geokit live style dem_kendal --mode raster --preset terrain --blend multiply   # ArcGIS Pro: tampilkan hillshade di bawahnya tanpa memudarkan warna
geokit live style kepadatan --field KELAS --mode graduated --classes-count 6 --preset colorbrewer-ylorrd   # ColorBrewer 2.0: palet yang dibuat untuk 6 kelas
geokit live order sungai --position top
geokit live labels "Batas Administrasi Desa" --show true --field NAMOBJ --halo true --font-size 8.5
# Layout 7-bagian PerKaBIG No. 3/2016 Pro (A4/A3/A1/A0, A2 dan --orientation portrait di Pro, 2 inset resmi, Arah Utara 'U' BIG, dual-grid ticks biru RBI!)
geokit live layout --template perkabig --paper a4 --title "PETA KERAWANAN BENCANA" --region "WILAYAH STUDI" --author "Laboratorium SIG" --inset-petunjuk ./batas_kabupaten.shp --inset-layer ./batas_provinsi.shp --grid-mode dual --north-style big --source "1. DEM SRTM 30m & Pengolahan GeoKit" --zoom-layer batas_studi --hide-legend "hillshade,Basemap" --grid true
geokit live select "Batas Administrasi Desa" --where "KELAS = 'Hutan'"
geokit live export --out ./peta_perkabig.png --dpi 300
# A1 dengan logo instansi (lebar 1,5 cm di A1, 3 cm di A0; A2-A4 wajib --logo-width-mm) dan orientasi yang memberi skala terbesar (Pro)
geokit live layout --template perkabig --paper a1 --orientation auto --logo ./logo.png --title "PETA DESA" --zoom-layer batas_desa
# Template layout dari instalasi ArcGIS Pro Anda sendiri (tidak dibundel GeoKit; nama yang salah menampilkan daftar yang tersedia)
geokit live layout --template esri --esri-name "Title Bar A4 Landscape" --map Map3 --title "PETA LOKASI" --zoom-layer batas_studi
# Gambar jurnal: Elsevier satu kolom (90 mm), teks 7 pt, grid DMS, legenda, panel "a", TIFF pada DPI minimum jurnal (Pro)
geokit live layout --template figure --journal elsevier --col single --grid-mode dms --legend --panel a --artwork combination --out ./fig1.tif --zoom-layer batas_studi
# Lembar RBI (SNI 6502, 1:10.000-1:250.000) dan peta KLHK (Perdirjen PKTL P.6/2017) pada ukuran kertas resmi
geokit live layout --template rbi --scale 25000 --map Map3 --zoom-layer batas_studi
geokit live layout --template klhk --scale 50000 --map Map3 --title "PETA AREAL KERJA" --area-layer batas_studi --signature-parties
# Peta geologi (SNI 13-4691-1998, potret 65x100 cm) dengan layer satuan batuan dan gambar penampang Anda
geokit live layout --template geologi --scale 50000 --map Map3 --region "DAERAH STUDI" --unit-layer satuan_batuan --section-image ./penampang.png
geokit live atlas Batas_Kecamatan --field WADMKC --out-dir ./atlas_out --format pdf --dpi 300 --scale auto --region-prefix "KECAMATAN"
geokit live save --out ./peta_kerja.mxd

# ArcGIS Pro: pilih peta/layout lewat nama persis, bukan tampilan yang sedang aktif
geokit live --map Map3 layers
geokit live create-layout --name "Atlas Desa" --paper a3 --orientation landscape --margin-mm 12 --activate   # halaman + satu map frame dari peta aktif (atau --map)
geokit live --layout "Atlas Desa" atlas Batas_Desa --field NAMOBJ --out-dir ./atlas_desa --format pdf
geokit live create-map --name "Analisis Banjir" --activate
geokit live activate --name "Map3"

# Cari & jalankan SEMUA tool di ArcToolbox (otomatis checkout ekstensi Spatial/3D/Network!)
geokit live tools slope
geokit live tool-usage Slope_sa
geokit live run-gp Buffer_analysis ./sungai.shp ./sungai_buf.shp "100 Meters"
```

---

### 8. Future-Proof ArcGIS Pro Tools, Generator Toolbox ModelBuilder (`.pyt`) & Pipeline

- **Otomatis ikut update versi ArcGIS Pro terbaru:**
  ```bash
  # Cari & jalankan SEMUA tool yang terpasang di versi ArcGIS Pro / ArcMap kamu
  geokit gp tools slope
  geokit gp tool-usage Slope_sa
  geokit gp run Buffer_analysis ./sungai.shp ./sungai_buf.shp "100 Meters"
  ```
- **Generator Python Toolbox (`.pyt`) siap pakai di ModelBuilder:**
  ```bash
  # Buat file .pyt dengan form GUI yang langsung bisa di-drag ke ModelBuilder
  geokit toolbox create GeoKit_DAS --out ./GeoKit_DAS.pyt --template das
  geokit toolbox create Batch_Prep --out ./Batch_Prep.pyt --template batch-prep
  ```
- **Jalankan model ModelBuilder dan script tool milikmu (`.atbx`, `.tbx`, `.pyt`) dengan parameter bernama:**
  ```bash
  # Daftar model dalam toolbox beserta parameternya (nama, tipe, wajib/opsional, default, pilihan)
  geokit gp model-info ./Analisis.atbx
  # Jalankan; parameter yang salah nama, dobel, atau wajib tapi kosong ditolak sebelum jalan
  geokit gp model-run ./Analisis.atbx KesesuaianLahan --param lereng=./slope.tif --param out_raster=./hasil/kesesuaian.tif
  # ArcGIS Pro live: jalankan di proyek yang terbuka dan tambahkan hasilnya ke Map3
  geokit live --map Map3 model-run ./Analisis.atbx KesesuaianLahan --param lereng=./slope.tif --param out_raster=./hasil/kesesuaian.tif
  ```
  Mengimpor toolbox berarti menjalankan Python di dalamnya, jadi lewat MCP agen hanya boleh memakai toolbox yang terdaftar di `GEOKIT_MCP_TRUSTED_TOOLBOXES` (path dipisah `;`).
- **Pipeline Resep & ModelBuilder+ (`pipeline.toml` → `.pyt` & Flowchart Bab III):**
  ```bash
  geokit pipeline init --out pipeline.toml
  geokit pipeline run pipeline.toml --dry-run
  geokit pipeline run pipeline.toml --resume
  geokit pipeline to-pyt pipeline.toml --out ./Workflow.pyt
  geokit pipeline graph pipeline.toml --out ./diagram_alir.html
  ```
- **Unduh Citra Tanpa API Key, Penginderaan Jauh, AHP, Uji Akurasi & Survei Drone:**
  ```bash
  # Sentinel-2 L2A bebas awan, Landsat C2 L2 (termasuk termal LST), & ESA WorldCover 10m gratis
  geokit fetch sentinel --aoi ./aoi.shp --max-cloud 10 --bands B02,B03,B04,B08,B11 --clip-aoi --out ./s2
  geokit fetch landsat --aoi ./aoi.shp --max-cloud 10 --bands red,nir,lst --clip-aoi --out ./landsat
  geokit fetch worldcover --aoi ./aoi.shp --year 2021 --clip-aoi --out ./worldcover

  # Komposit RGB multi-sensor & 15 indeks spektral (NDVI..NBR, MNDWI, EVI, BSI, LST °C, NDTI/TSS/Chl-a)
  geokit raster composite ./s2_stack.tif --sensor sentinel2 --preset true-color --out ./rgb.tif
  geokit raster index --multiband ./l8_stack.tif --sensor landsat8 --type lst --out ./lst_c.tif

  # Pembobotan AHP (Saaty CR < 0,10), GAP/EUDR Perkebunan, Uji Akurasi, Perubahan Lahan, Blok Terbang Drone & Self-Update
  geokit model ahp --criteria "Lereng,Hujan,Tanah" --pairs "Lereng:Hujan=2,Lereng:Tanah=4,Hujan:Tanah=2" --strict
  geokit model validate ./bahaya.shp --class-field KELAS --class-order Rendah,Sedang,Tinggi --inventory ./longsor.shp --expect high --inventory-use none --out ./validasi
  geokit model validate ./kelas_bahaya.tif --class-order 1,2,3 --inventory ./poligon_longsor.shp --inventory-where "ZONA = 'sumber'" --aoi ./aoi.shp --score ./indeks_kerentanan.tif --expect high --inventory-use none --out ./validasi   # ArcGIS Pro
  geokit model validate ./banjir/depth_1m.tif --benchmark ./banjir_observasi.tif --pred-threshold 0 --bench-threshold 0 --pred-nodata dry --bench-nodata masked --agreement-out ./sepakat.tif --out ./validasi   # ArcGIS Pro: CSI, POD, FAR, bias peta genangan (N1)
  geokit hazard landslide --config ./longsor.toml --out ./longsor [--physical-only]   # ArcGIS Pro: bobot & kelas preset Permen PU 22/2007, tabel skor dari pengguna (1/2/3)
  geokit hazard landslide --config ./longsor.toml --out ./longsor --inventory ./kejadian.shp --inventory-use none --live   # + validasi terhadap kejadian, hasil langsung masuk peta Pro yang terbuka
  geokit model overlay --config ./overlay_longsor.toml --out ./overlay --zones ./desa.shp --zone-field NAMA   # ArcGIS Pro: overlay berbobot, setiap bobot & skor wajib bersumber
  geokit model overlay --config ./overlay_longsor.toml --out ./overlay --inventory ./kejadian.shp --inventory-use fitted --expect high --live   # + validasi & peta live
  geokit agri eudr-check ./kebun.shp --exclude ./gambut.shp --peat-depth-field DEPTH_M --out ./eudr_out --strict
  geokit agri population ./kebun.shp --commodity sawit --exclude ./sungai.shp --buffer-preset sungai-besar --reserve-pct 10 --out ./populasi.md
  geokit agri slope-guide ./lereng.shp --slope-field LERENG_PCT --out ./konservasi_lereng.md
  geokit accuracy matrix ./validasi.csv --pred PRED --ref-field REF --out ./confusion.md
  geokit accuracy rmse ./icp.csv --pred Z_PETA --ref Z_GPS --pred-x X_PETA --pred-y Y_PETA --ref-x X_GPS --ref-y Y_GPS --scale 25000 --out ./ketelitian.md
  geokit gp change ./lc_2018.shp ./lc_2024.shp --field-t1 KELAS --field-t2 KELAS --out ./change.shp --table ./transisi.md
  geokit survey blocks ./aoi.shp --block-ha 50 --split-kml --out ./drone_blocks
  geokit update --check
  ```
- **Otomasi `.aprx` Lanjutan:**
  ```bash
  # Export seluruh halaman Spatial Map Series ArcGIS Pro sekaligus
  geokit layout map-series ./peta_desa.aprx --out ./exports/desa_all.pdf --dpi 300

  # Tambah layer + terapkan simbologi .lyrx langsung ke file .aprx
  geokit map add-layer ./proyek.aprx --layer ./batas_desa.shp --lyrx ./style_desa.lyrx
  ```

---

### 9. Topologi, PostGIS & Daemon ArcPy (Hot-Worker)

| Perintah | Deskripsi |
| :--- | :--- |
| `geokit topo check <layer> [--out-dir <dir>] [--min-sliver 100] [--strict] [--json]` | Cek topologi standar BIG: overlap, celah (gap), sliver (m²), dangle, duplikat, geometri tidak valid. `--out-dir` mengekspor layer kesalahan; `--strict` keluar dengan status gagal bila ada kesalahan. *(ArcGIS Pro atau ArcMap 10.x)* |
| `geokit topo fix <layer> --out <hasil> [--min-sliver 100]` | Bersihkan kesalahan topologi umum (`RepairGeometry` + hapus duplikat + eliminasi sliver) ke dataset baru. *(ArcGIS Pro atau ArcMap 10.x)* |
| `geokit db tables --dsn <dsn> [--schema public] [--json]` | Daftar tabel spasial di database PostgreSQL/PostGIS (hanya baca). *(GDAL)* |
| `geokit db push <file\|folder> --dsn <dsn> [--schema public] [--table <nama>] [--srid <epsg>] [--mode fail\|append\|overwrite] [--dry-run]` | Unggah banyak layer `.shp`/`.gpkg`/`.geojson`/`.kml`/`.gpx` ke PostGIS lewat `ogr2ogr` (indeks GIST, UTF-8). Bawaan `--mode fail` menolak menyentuh tabel yang sudah ada. *(GDAL)* |
| `geokit db pull --dsn <dsn> (--tables a,b \| --all) --out <dir\|file> [--to gpkg\|shp\|geojson] [--srid <epsg>] [--where "<sql>"] [--dry-run]` | Unduh banyak tabel PostGIS ke GeoPackage (bawaan), Shapefile, atau GeoJSON. *(GDAL)* |
| `geokit daemon start [--idle-minutes 30]` | Jalankan worker ArcPy "hangat" yang meng-*import* `arcpy` sekali saja, sehingga perintah `gp`/`raster`/`hydro`/`qa` berikutnya melewati jeda ±8 detik (5×–15× lebih cepat). `0` = tetap jalan sampai dihentikan. |
| `geokit daemon status` / `geokit daemon stop [--target all\|arcmap\|arcgis]` | Cek atau hentikan worker ArcMap / ArcGIS Pro. |

> **Kredensial PostGIS:** sebaiknya simpan di variabel lingkungan `GEOKIT_PG_DSN` daripada mengetik `--dsn` berisi kata sandi, agar tidak tercatat di riwayat terminal. `--dry-run` menampilkan rencana unggah/unduh tanpa terhubung ke database dan menyamarkan kredensial.

**Contoh:**

```bash
# Cek topologi sebelum kartografi; ekspor layer kesalahan untuk ditinjau
geokit topo check ./output/kerawanan.shp --out-dir ./output/topo_errors --strict
geokit topo fix ./output/kerawanan.shp --min-sliver 100 --out ./output/kerawanan_clean.shp

# Pulang-pergi PostGIS (DSN dibaca dari GEOKIT_PG_DSN)
geokit db tables
geokit db push ./01_Vector --schema studi --srid 32749 --dry-run
geokit db push ./01_Vector --schema studi --srid 32749
geokit db pull --schema studi --all --out ./from_postgis --to gpkg

# Worker hangat untuk sesi ArcPy yang panjang
geokit daemon start --idle-minutes 60
geokit daemon status
geokit daemon stop
```

---

## Roadmap

- [x] `geokit layout list` & `geokit layout export` — Ekspor massal layout `.aprx` & `.mxd` ke PDF/PNG/JPG
- [x] `geokit map broken-links` & `geokit map fix-links` — Deteksi dan perbaikan sumber data rusak di `.aprx` & `.mxd`
- [x] `geokit init` & `geokit.toml` — Templat folder kustom, EPSG bawaan, dan pengaturan layout per proyek
- [x] Backend opsional GDAL / QGIS CLI (`--engine auto|arcgis|arcmap|gdal`) untuk lingkungan lintas platform & tanpa ArcGIS
- [x] Geoprocessing overlay massal (`intersect`, `erase`, `spatial-join`)
- [x] Toolkit Raster & Hidrologi/DAS (`raster mosaic/terrain/zonal-stats`, `hydro delineate/basin`)
- [x] Server MCP bawaan (`geokit mcp`) + backend ArcMap 10.x (`.mxd` / Python 2.7)

---

## Lisensi

Proyek ini dirilis dengan [Lisensi MIT](LICENSE).
