# SPEC.md — manga-live-translator

> Bu dosya projenin **tek doğruluk kaynağıdır** (Claude, Gemini ve insan geliştiriciler için).
> Şema, arayüz veya bütçe değişecekse **önce bu dosya güncellenir**, sonra kod.

- Sürüm: `spec_version = 2`
- Hedef cihaz: Samsung S25 (Android, 2340×1080)
- Dil kapsamı: `source_lang: "auto" | "ja" | "en"`, hedef `tr` (bkz. §1)

---

## 1. Amaç ve kapsam

Ekrandaki manga/webtoon/web metnini **cihaz üzerinde**, hızlı ve hafif çevirmek:

1. Ekranı yakala, balonları/metin bölgelerini bul.
2. Metni oku (OCR), bağlama duyarlı çevir.
3. Orijinal yazıyı sil (zemine göre `fill` / `feathered_fill` / `inpaint`).
4. Çeviriyi balona sığacak şekilde, orijinal stile yakın fontla üstüne yaz.
5. Kaydırırken çeviriyi balonlarla birlikte kaydır; yalnızca yeni görünen bölgeleri işle.

**Dil kapsamı (v2):**
- `ja → tr` (dikey/yatay manga) birincil kalite hedefidir.
- `en → tr` (İngilizce scanlation manga/webtoon) desteklenir.
- `auto`: bölge başına yazı sistemi sezgiseli (kana/kanji → `ja`, Latin → `en`). Dil çifti başına ayrı `model_id` yapılandırılır (`CoreConfig.models`).

**Kapsam dışı (v2):** bulut çeviri, hesap/sunucu, `FLAG_SECURE` korumalı içerik, ses çevirisi, **yakınlaştırma (pinch-zoom) altında takip** (zoom algılanırsa `lost_track`, bkz. §4).

## 2. Performans bütçesi

> Tüm sayılar **varsayımdır**; Aşama 2 benchmark'ı ile cihazda ölçülüp güncellenecek.

| Aşama | Bütçe (hedef) | İş parçacığı |
|---|---|---|
| Küçük görüntü üretimi (GPU küçültme, 1/8 gri) | ≤ 1 ms | Kotlin / GL |
| `on_scroll_tick` (köprü kopyası dahil) | ≤ 1.5 ms / kare | tracker |
| `on_keyframe` → bölge tespiti | ≤ 30 ms | vision |
| OCR (balon başına) | ≤ 40 ms | vision |
| Çeviri (balon başına) | ≤ 250 ms (ilk token ≤ 100 ms) | translate |
| `render_commands` + silme + çizim | ≤ 16 ms / kare | render |
| `feathered_fill` (bölge başına) | ≤ 2 ms | render |
| Yeni sayfa uçtan uca | hedef ≤ 800 ms, kabul ≤ 1200 ms | — |

Ek hedefler: sürekli kullanımda belirgin ısınma/yavaşlama olmaması; ekran sabitken ihmal edilebilir yük.

## 3. Mimari ve sorumluluk dağılımı

```
android-app (Kotlin)                    rust-core (Rust, UniFFI)
────────────────────────                ──────────────────────────────
MediaProjection yakalama                tracker.rs    kaydırma/sayfa/zoom tespiti,
GPU küçültme (1/8 gri küçük görüntü)                  sanal kamera, maske geçmişi
ROI kırpma (yalnızca istenen şerit)     vision.rs     tespit, OCR, silme, font stili
Overlay + render döngüsü                translator.rs çeviri hattı + önbellek
LLM çalıştırma (LiteRT/C++)  ◄──────►   `Translator` arayüzü
```

Kararlar:

- **UniFFI tek köprüdür.** Ham işaretçi / ek JNI yüzeyi yok.
- **Köprüden yalnızca şunlar geçer:** (a) her karede ≈39 KB gri küçük görüntü, (b) istenen **ROI kırpıntıları**. Tam kare (≈10 MB RGBA) **asla** köprüden geçmez.
- **Küçültme Kotlin tarafında GPU'da** yapılır (yakalama yüzeyi → küçük hedef dokusu → küçük okuma). Gerekçe: tam kareyi CPU'da taramak ve köprüden kopyalamak bant genişliği ve GC maliyeti yaratır; ham işaretçi köprüsü ise "tek köprü" kuralını bozar. Aşama 2'de ölçülüp doğrulanacak (§13).
- **Küçük görüntü kapsamı:** ekranın üst `thumbW×scale` × `thumbH×scale` bölgesi (S25: 1080×2336; alt 4 piksel yok sayılır). Böylece ölçek iki eksende de tam `thumb_scale` (8) olur; aksi halde 2340/292 ≈ 8.014 gibi bir ölçek hatası uzun kaydırmada kamerayı sistematik kaydırır. Tracker `keyframe_roi`'yi bu 1080×2336 koordinatında üretir.
- `Translator` bir arayüzün arkasındadır; ilk uygulama Kotlin/C++ çalışma ortamında (NPU/GPU erişimi için).
- Önce çalışan uçtan uca Kotlin iskeleti; Rust ölçümde yavaş çıkan kısımlara girer.

## 4. Veri akışı

İki aşamalı kare girişi:

```
Her kare ─► [Kotlin] GPU ile 1/8 gri küçük görüntü (portre 135×292 ≈ 39 KB)
              │
              ▼
          on_scroll_tick(thumb, ts)  ──► TickResult { dx, dy, confidence,
              │                                        is_page_turn, lost_track,
              │                                        needs_keyframe, keyframe_roi }
              │
   camera += (dx, dy)      (sanal kamera, içerik koordinatı)
              │
   needs_keyframe? ──hayır──► render_commands(now) yeni kamerayla yeniden üretilir
              │
              evet
              ▼
   [Kotlin] yalnızca keyframe_roi'yi kırp ──► on_keyframe(frame_id, ts, roi, rgba)
              ▼
   vision: tespit (maskeli) ► OCR ► cache ► translator ► Region/RenderCommand güncelle
```

### 4.1 Sanal kamera ve sıfır kayma

- `MangaCore` kümülatif `camera = (camera_x, camera_y)` tutar (içerik koordinatı).
- Her `Region` **içerik koordinatında** saklanır (`content_rect`). Ekran konumu **her `render_commands(now_ms)` çağrısında** türetilir:
  `screen_x = content_x − camera_x`, `screen_y = content_y − camera_y`.
- Asenkron çeviri/OCR sonucu geç gelse bile balon kaymaz.
- **Kamera geçmişi:** çekirdek son ~500 ms için `(timestamp, camera)` halka tamponu tutar. `on_keyframe` içinde tespit edilen bölgeler, **işlendiği andaki değil, karenin yakalandığı andaki** kamerayla içerik koordinatına çevrilir.
- **Birikmiş sapma:** `dy` toplamı zamanla kayar. Her `on_keyframe`'de, bilinen bölgelerle eşleşen yeni tespitler kamerayı yeniden demirler (`re-anchor`); eşleşme yoksa bir sonraki keyframe'e kadar sapma kabul edilir.

### 4.2 Kendi çıktımızı görme (geri besleme) ve maske

`MediaProjection` overlay'i de yakalar. Önlemler:

- `tracker` ve `vision`, **ekranda gösterilen `RenderCommand` dikdörtgenlerini maskeler** (kayma hesabına ve OCR'a girmez).
- Yakalama, gösterimden gecikmeli olduğu için maske **anlık değil, geçmişten** alınır: çekirdek her `render_commands` çağrısında `(timestamp, maske dikdörtgenleri)` halka tamponuna yazar; kare `ts` için `ts − capture_latency_ms` anındaki maske kullanılır. `capture_latency_ms` `CoreConfig`'tedir ve benchmark'ta kalibre edilir.
- `is_page_turn` olduğunda çekirdek tüm bölgeleri siler; Kotlin overlay'i temizler ve **temizlemenin ekrana yansıdığı kareden sonra** keyframe alır (overlay'i gizleyip açma hilesi gerekmez, çünkü eski balonlar zaten geçersizdir).

### 4.3 Olay ayrımı: kaydırma / sayfa çevirme / takip kaybı

- **Kaydırma (webtoon):** faz korelasyonu güçlü, tutarlı bir kayma verir → `dy` uygulanır, yalnızca yeni şerit için keyframe istenir.
- **Sayfa çevirme (manga):** kareler arası piksel farkı oranı `page_turn_diff_ratio` (varsayılan 0.45) üstünde **ve** korelasyon güveni `min_confidence` altında → `is_page_turn = true`. (Yalnızca fark oranına bakılmaz: hızlı webtoon kaydırması da çok piksel değiştirir ama korelasyonu güçlüdür.)
- **Takip kaybı:** zayıf korelasyon ama düşük fark (ör. pinch-zoom, ani sıçrama) → `lost_track = true`; çekirdek bölgeleri geçersiz kılar, tam yeniden keyframe ister.
- 1/8 ölçekte tek karede güvenle izlenebilen azami kayma ≈ küçük görüntü yüksekliğinin yarısı (portre 135×292 için ≈ 146 küçük piksel ≈ 1168 ekran pikseli); aşılırsa veya korelasyon tepesi arama aralığının kenarına düşerse `lost_track`.
- **Alt-piksel doğruluğu:** küçük görüntüde 1 piksel = 8 ekran pikseli. Tepe noktası enterpolasyonu (alt-piksel) zorunludur; kaydırma durduğunda (art arda ~N karede `dy≈0`) 1/4 ölçekli bir doğrulama ile kamera hizası düzeltilir.

### 4.4 Statik ekran, keyframe teslimi ve yerleşme

- `VirtualDisplay` ekran değişmediğinde (genelde) kare üretmez. Bu yüzden Kotlin, son gerçek kareden ~120 ms sonra **tek bir boşta tick** gönderir (son dokudan yeniden okunan aynı küçük görüntü, yeni zaman damgası).
- Tracker: küçük görüntü maskeli fark oranı ≈ 0 ise korelasyon hesaplamaz; `dy = 0`, `confidence = 1`, olay yok (boşta CPU tasarrufu; düşük dokulu/beyaz ekranın `lost_track` sayılmasını önler).
- **Yerleşme:** son hareketten `settle_ms` (varsayılan ~100 ms) geçtiyse biriken `pending` şerit eşiğin altında olsa bile keyframe olarak boşaltılır; aksi halde kaydırma durduğunda son şerit hiç çevrilmez.
- **Teslim:** `needs_keyframe` / `keyframe_roi`, ilgili `on_keyframe` çağrılana kadar (birleştirilmiş ROI ile) tekrar bildirilir. Kotlin tarafı meşgulken ROI'yi düşürebilir; düşen şerit kaybolmaz, bir sonraki tick'te yeniden istenir.

## 5. Veri şemaları

JSON olarak tanımlanır (günlük/test/benchmark). UniFFI tipleri birebir karşılığıdır. Her mesajda `schema_version`.

### 5.1 Region (içerik koordinatında)

```json
{
  "schema_version": 2,
  "id": "r_000123",
  "page_id": "p_0042",
  "content_rect": [content_x, content_y, w, h],
  "kind": "bubble",
  "writing_dir": "vertical",
  "bg": { "type": "flat", "color": "#FFFFFF" },
  "style": "normal",
  "source_lang": "ja"
}
```

- `kind`: `bubble | caption | sfx | free_text`
- `bg.type`: `flat | gradient | textured` — silme modu seçimini belirler (§5.4)
- `style`: `normal | shout | narration | handwritten`
- `source_lang`: `ja | en` (`auto` çözümlenmiş halde yazılır)

### 5.2 OcrResult

```json
{ "schema_version": 2, "region_id": "r_000123", "text": "…", "lang": "ja", "confidence": 0.93 }
```

### 5.3 TranslationRequest / TranslationResult

```json
{
  "schema_version": 2,
  "page_id": "p_0042",
  "region_id": "r_000123",
  "source_lang": "ja",
  "target_lang": "tr",
  "text": "…",
  "context": [ { "region_id": "r_000122", "text": "…", "translation": "…" } ],
  "style": "normal"
}
```

```json
{
  "schema_version": 2,
  "region_id": "r_000123",
  "text": "…",
  "model_id": "ja-tr-int4-v1",
  "latency_ms": 180,
  "cached": false
}
```

### 5.4 RenderCommand (ekran koordinatı, çağrı anında türetilir)

```json
{
  "schema_version": 2,
  "region_id": "r_000123",
  "bbox": [screen_x, screen_y, w, h],
  "erase": { "mode": "fill", "color": "#FFFFFF" },
  "text": {
    "content": "…", "font_id": "comic_normal", "size_px": 22,
    "lines": ["…", "…"], "align": "center", "color": "#000000", "stroke": null
  }
}
```

`bbox`, `render_commands(now_ms)` içinde `content_rect` ve güncel kameradan hesaplanır; saklanmaz.

**Silme modu** (`erase.mode`), varsayılan eşleme `bg.type`'a göredir:

| `bg.type` | `erase.mode` | Açıklama | Hedef süre |
|---|---|---|---|
| `flat` | `fill` | Düz renk doldurma | ≈ 0 |
| `gradient` | `feathered_fill` | Kenar piksellerinden içe doğru yumuşatılmış renk geçişi | ≤ 2 ms |
| `textured` | `inpaint` | Karmaşık zemin; yalnızca gerektiğinde, ağır | ölçülecek |

Blur kullanılmaz (okunabilirliği bozar).

### 5.5 TickResult

```json
{
  "schema_version": 2,
  "dx": 0.0, "dy": -37.5,
  "confidence": 0.91,
  "is_page_turn": false,
  "lost_track": false,
  "needs_keyframe": true,
  "keyframe_roi": [x, y, w, h]
}
```

`dx`, `dy`: ekran pikseli, alt-piksel (kayan nokta), küçük görüntü ölçeğiyle çarpılmış. `keyframe_roi`: Kotlin'in kırpıp göndermesi gereken dikdörtgen (ekran koordinatı); `needs_keyframe == false` ise boş.

## 6. Rust çekirdek arayüzü (UniFFI taslağı)

Ayrıntılı tipler: `rust-core/src/lib.rs`.

```rust
impl MangaCore {
    pub fn new(config: CoreConfig, translator: Box<dyn Translator>) -> Self;

    /// Her karede çağrılır. gray_thumb: 1/8 ölçek, 1 bayt/piksel (≈39 KB).
    pub fn on_scroll_tick(&self, gray_thumb: Vec<u8>, w: u32, h: u32, timestamp_ms: u64) -> TickResult;

    /// Yalnızca needs_keyframe == true iken; yalnızca istenen ROI.
    pub fn on_keyframe(&self, frame_id: u64, timestamp_ms: u64, roi: Rect, roi_rgba: Vec<u8>) -> KeyframeResult;

    /// Render thread çağırır; bbox'lar güncel kameradan türetilir.
    pub fn render_commands(&self, now_ms: u64) -> Vec<RenderCommand>;

    pub fn shutdown(&self);
}
```

### 6.1 Çekirdek içi akış ve motorlar

- `MangaCore` durumu `Arc<Mutex<CoreState>>` (Tracker + Region deposu + önbellek) içindedir. `on_keyframe` kilidi yalnızca iki kısa aralıkta tutar (anlık görüntü alma, sonuç yazma); tespit/OCR/çeviri sırasında **kilit tutulmaz**. Çeviri ayrı bir işçi thread'de çalışır; sonuç sayfa dönemi (`page_epoch`) değiştiyse atılır.
- Tespit ve OCR `TextDetector` / `OcrEngine` arayüzleri arkasındadır (`MangaCore::with_engines`). Varsayılan: sezgisel balon bulucu (yalnızca hat kurulumu) + boş OCR. ONNX tabanlı gerçek motorlar model seçimi (§13) sonrası.
- `on_keyframe` sonunda teslim edilen ROI, **şimdiki ekran koordinatına** çevrilip `ack_keyframe`'e verilir (`roi + camera_at(ts) − camera_now`); çünkü tracker bekleyen ROI'yi her tick'te kaydırır.
- Yeniden demirleme yalnızca dikeydir (portre); eşleşme IoU ≥ 0.5, kırpık olmayan tespitler, medyan düzeltme 1–60 px aralığında uygulanır.

`on_keyframe` bloklayıcıdır; Kotlin tarafı bir çalışan thread'den çağırır. Çeviri asenkron tamamlanır; sonuçlar bir sonraki `render_commands` çağrısında görünür.

## 7. Önbellek kuralları

- Anahtar: `hash(görüntü kırpıntısı) + source_lang + target_lang + model_id`.
- Aynı balon yeniden görününce OCR ve çeviri tekrarlanmaz.
- Sayfa değişince `context` sıfırlanır; çeviri önbelleği korunur.

## 8. Font ve yerleştirme

- Orijinal fontu birebir eşleştirmek hedef **değil**. `style` sınıflandırılır, 4–5 fontluk sabit setten seçilir.
- Fontlar **ç ğ ı İ ö ş ü** desteklemelidir (CI kontrolü).
- Balon iç dikdörtgenine sığana kadar yazı boyutu küçültülür (`min_size_px` alt sınır). Satır kırma kelime sonlarından yapılır.

## 9. Eğitim ve veri (`ml-training/`)

- Açık bir çok dilli modelin **QLoRA ile ince ayarı**; sıfırdan eğitim yok. Dil çifti başına ayrı sürüm (`ja-tr`, `en-tr`).
- **Veri politikası:** yalnızca lisanslı, açık lisanslı veya kendi ürettiğimiz paralel veri. İzinsiz taranmış manga/web içeriği kullanılmaz. Kaynak/lisans kaydı: `ml-training/DATASETS.md`.
- Elle hazırlanmış küçük test seti (ja→tr, en→tr); her model sürümü bununla puanlanır.

### 9.1 Ortak istem şablonu

Eğitim (`prepare_dataset.py`) ve cihaz içi çıkarım **aynı** `ml-training/PROMPT_TEMPLATE.txt` dosyasını kullanır (`[SYSTEM]` / `[USER]` bölümleri, `{source_lang} {target_lang} {style} {context_block} {text}` yer tutucuları, boş bağlam = `Yok`). Şablon değişirse `MODEL_TAG` (rust-core/src/translator.rs) artırılır.

## 10. Test ve benchmark

- Her aşama kendi süresini `latency_ms` ile JSON günlüğe yazar.
- `bench`: sabit kaydırma kaydı üzerinde aşama süreleri (p50/p95) ve ısınma eğrisi.
- **Tracker testleri:** kaydedilmiş kaydırma dizileri; sentetik overlay maskeli varyantlar (maske doğruluğu); hızlı fling; sayfa çevirme; pinch-zoom (beklenen: `lost_track`).
- **Kamera sapma testi:** uzun kaydırmada birikmiş hata ve re-anchor sonrası düzelme ölçülür.
- Her PR bütçe tablosundaki sapmayı belirtir.

## 11. Yapay zekâ ortakları için çalışma kuralları (Claude / Gemini)

1. Kod yazmadan önce bu dosyayı oku. Çelişki varsa kodu değil **SPEC'i** önce tartış.
2. Şema/arayüz değişikliği: `spec_version` artır, "Değişiklik günlüğü"ne satır ekle, sonra kodu güncelle.
3. Bir oturum başkasının yazdığı arayüzü sessizce değiştirmez.
4. Kendi alanın dışında (Kotlin yazarken Rust arayüzü vb.) değişiklik gerekirse isteği "Açık sorular"a yaz.
5. Ölçülmemiş performans iddiası yazma; sayıları benchmark çıktısından al.
6. Her teslimde: ne yapıldı, ne test edildi, ne edilmedi.

## 12. Aşamalar ve sahiplik (öneri)

1. SPEC + iskelet (**tamam, v2**).
2. **Kotlin tarafı:** MediaProjection, GPU 1/8 gri küçük görüntü, ROI kırpma, şeffaf overlay render döngüsü, benchmark iskeleti (gecikme ölçümü başlar).
3. **`tracker.rs`:** maskeli 1B faz korelasyonu, alt-piksel, olay ayrımı, sanal kamera, kamera/maske geçmişi. **`ml-training/`:** veri hazırlama + QLoRA yapılandırması.
4. `vision.rs`: tespit + OCR.
5. Çeviri: `Translator` uygulaması + önbellek.
6. Silme + yazı yerleştirme + font seçimi.
7. İnce ayar ve kalite ölçümü.

## 13. Açık sorular ve aday model ölçüm protokolü

### 13.1 Açık sorular

- GPU küçültme + ROI kırpma tam kare kopyasına göre gerçekten kazandırıyor mu? (Aşama 2'de ölç.)
- `capture_latency_ms` cihazda kaç? (Maske hizası için kalibre et.)
- Kamera sapması uzun kaydırmada ne kadar birikiyor; re-anchor yeterli mi?
- Çeviri modeli hangisi? OCR modeli hangisi (ONNX'e çevrilebilir, manga-uyumlu)?
- `feathered_fill` süresi gerçekte ≤ 2 ms mi; `inpaint` yalnızca `textured` için yeterince hafif mi?
- `VirtualDisplay` statik ekranda gerçekten kare üretmiyor mu? (Aşama 2'de `frame_interval_ms` ile doğrula; üretiyorsa boşta tick gereksiz olabilir.)
- İngilizce pivot (ja→en→tr) doğrudan ja→tr'ye göre ne kadar kalite kaybettiriyor?

### 13.2 Aday tespit ve OCR modelleri ölçüm protokolü (`ml-training/MODELS.md`)

Doküman veya model listesi kontrolleri modellerin manga kırpıntısındaki başarımını kanıtlamaz. `TextDetector` ve `OcrEngine` seçimi aşağıdaki standart protokole göre Samsung S25 üzerinde yapılan ölçümlerle belirlenir:

1. **Örnek manga kırpıntısı seti (lisans politikası §9 uyumlu):**
   - İzinsiz taranmış telifli manga/webtoon sayfaları **kesinlikle kullanılmaz**.
   - **Kaynaklar:** Başvuru izni alınmış **Manga109-s** örnekleri (kullanım/atıf koşullarına uyularak), açık lisanslı (CC-BY / CC0 / kamu malı) çizgi roman görselleri ve proje içi sentetik üretilmiş panel/balon kırpıntıları (`normal`, `shout`, `narration`, `handwritten` stilleri; düz/gradyan/dokulu zeminler).
   - **Asgari örneklem:** Tespit (`TextDetector`) için **≥ 50** tam ekran veya temsili ROI şeridi (1080×2336 ölçeğinde); OCR (`OcrEngine`) için **≥ 200** balon kırpıntısı (**120 `ja`** [80 dikey, 40 yatay; furigana'lı, kanji yoğun ve el yazısı alt kırılımlı] + **80 `en`** [çok satırlı ve farklı puntolu]).
   - Her kırpıntı insan doğrulamalı referans etiketle (`crop_id`, `source_lang`, `writing_dir`, `style`, `has_furigana`, `gt_text`) eşleştirilir.

2. **Ölçüm metrikleri ve kabul hedefleri (§2 bütçesiyle uyumlu):**
   - **Karakter Doğruluğu (`1 - CER`):** Levenshtein karakter hata oranından (`CER`) hesaplanır; `ja` (dikey, yatay, furigana) ve `en` alt kümeleri için ayrı raporlanır.
   - **Tam Balon Eşleşme Oranı (`Exact Match`):** Boşluk/noktalama normalizasyonu sonrası hatasız okunan balon yüzdesi.
   - **Gecikme (`ms/balon` ve `ms/ROI`):** Ön işleme (yeniden boyutlandırma / gerekirse 90° döndürme) dahil `p50` ve `p95` süreleri (`TextDetector ≤ 30 ms/ROI`, `OcrEngine ≤ 40 ms/balon`).
   - **Tespit Doğruluğu ve Kaynak Maliyeti:** `Recall@IoU≥0.5`, `Precision@IoU≥0.5`, ONNX model dosya boyutu (MB) ve çalışma zamanı tepe RAM artışı (MB).

3. **Samsung S25 cihaz koşul bilgisi:**
   - **Donanım / OS:** Samsung Galaxy S25 (2340×1080 portre, 120 Hz), Android 15; kullanılan çıkarım sağlayıcısı (ONNX Runtime CPU/XNNPACK veya NNAPI/QNN) sonuç tablosuna açıkça yazılır.
   - **Çalışma Koşulu:** Pil ≥ %50, şarj kablosu bağlı değil, Güç Tasarrufu modu kapalı (Standart performans profili), arka plan uygulamaları kapalı, ortam sıcaklığı ~20–25 °C.
   - **Isınma ve Tekrar:** İlk **20** kırpıntı/ROI *warm-up* olarak dışlanır; ardından tüm test seti en az **3 tam tur** koşulur. Sonuçlar `Bench.kt` JSON günlüğüyle uyumlu biçimde (`p50`, `p95`, soğuk ilk çıkarım süresi ve 5 dakikalık sürekli koşu sonundaki termal `p95` sapması) kaydedilir.

## Değişiklik günlüğü

- `spec_version 2` (errata-4, Gemini) — §13.2 aday tespit/OCR modelleri için S25 ölçüm protokolü eklendi (lisanslı/sentetik kırpıntı seti, karakter doğruluğu ve `ms/balon` metrikleri, S25 cihaz koşul standardı); `ml-training/MODELS.md` PaddleOCRv5 / `japan_PP-OCRv3_rec` / `dmMaze/comic-text-detector` doğrulama durumlarıyla güncellendi. Arayüz değişmedi.
- `spec_version 2` (errata-3, Claude) — `RenderCommand.fontId` Kotlin tarafına eklendi (geçici sistem yazı tipi eşlemesi); `lib.rs` yerleşimi `fit_text_styled(region.style)` ile yapar; `tracker.rs`'te `ref_ts` (referans kare zaman damgası) tanıtıldı.
- `spec_version 2` (errata-2, Claude) — §6.1 (çekirdek içi akış, motor arayüzleri, ack koordinat dönüşümü) ve §9.1 (ortak istem şablonu) eklendi. Arayüz değişmedi (`MangaCore::with_engines` eklendi, `new` aynı).
- `spec_version 2` (errata-1, Claude) — portre küçük görüntü boyutu düzeltildi (135×292; önceki metinde 292×135 yazıyordu) ve azami izlenebilir kayma ≈ 1168 px olarak düzeltildi; küçük görüntü kapsamı 8'in katı (tam ölçek) olarak sabitlendi; §4.4 eklendi (statik ekran, yerleşme, keyframe teslimi). Arayüz değişmedi.
- `spec_version 2` — iki aşamalı kare girişi (`on_scroll_tick` / `on_keyframe`, yalnızca küçük görüntü ve ROI köprüden geçer); sanal kamera ve içerik koordinatlı `Region`; maske geçmişiyle geri besleme önlemi; olay ayrımı (kaydırma / sayfa çevirme / takip kaybı); `fill | feathered_fill | inpaint`, `bg.type` genişletildi; `source_lang: auto | ja | en`. (Gemini incelemesi + Claude ekleri: GPU küçültme kararı, kamera geçmişi, alt-piksel/re-anchor, `lost_track`, zoom kapsam dışı.)
- `spec_version 1` — ilk taslak.
