# Aday Tespit ve OCR Modelleri Kaydı (SPEC §13)

> **Doğrulama Durumu Notu:**
> - **Kısmen Doğrulananlar (`[DOĞRULANMIŞ]`):** PaddleOCR / PaddleX resmi model listeleri ve `deepghs` ONNX deposu üzerindeki model adları, dil kapsamları ve referans boyutları (Claude S8 kontrolü).
> - **Doğrulanmayanlar (`[DOĞRULANMADI]`):** Mobil varyantların ONNX dönüşüm boyutları, lisans metinlerinin doğrudan repo/kart bazlı hukuki teyidi ve **Samsung S25 cihazındaki gerçek gecikme (`ms`) ile manga kırpıntısı doğruluk oranları**.
> - **Karar Kuralı:** Model listesi/doküman kontrolleri modellerin manga kırpıntısındaki gerçek doğruluğunu **göstermez**. Nihai seçim yalnızca `SPEC.md §13`'teki S25 ölçüm protokolü sonuçlarına (`karakter doğruluğu`, `ms/balon`, bellek/lisans) göre yapılacaktır (`SPEC §11.5`).

---

## 1. Balon ve Metin Bölgesi Tespiti (`TextDetector`)

| Aday Model | Kaynak Depo / Kart | Boyut | Lisans Durumu | Doğrulama ve Karar Notları |
| :--- | :--- | :--- | :--- | :--- |
| **`comic-text-detector`** | `https://github.com/dmMaze/comic-text-detector` | ~150–170 MB FP32 / ~40–45 MB INT8 `[DOĞRULANMADI]` | **GPL-3.0** `[DOĞRULANMADI — kaynak depo LICENSE dosyasından teyit edilmedi]` | **VARSAYILAN OLARAK DIŞLANDI.** *(Not: Önceki taslaktaki `zyddnys` atfı tutarsızdı; depo `dmMaze/comic-text-detector` altındadır, sahiplik/lisans kaynaktan teyit edilmelidir.)* GPL-3.0 copyleft koşulları kapalı kaynak ticari APK dağıtımıyla uyumsuz olabilir; yalnızca insan/hukuki onayla değerlendirilir. |
| **`RT-DETR` / `D-FINE` (Özel Hafif Model)** | `https://github.com/lyuwenyu/RT-DETR` veya `https://github.com/Peterande/D-FINE` | ~6–15 MB ONNX `[DOĞRULANMADI]` | Kod: **Apache-2.0** `[DOĞRULANMADI]`; Veri: **Manga109-s** (izinli) | **BİRİNCİL ADAY.** Ultralytics (AGPL-3.0) yerine Apache-2.0 kod tabanı kullanılmalıdır. Eğitim öncesi Manga109-s lisans koşullarının eğitilmiş ağırlıkların ticari dağıtımına izin verip vermediği ayrıca teyit edilmelidir (`DATASETS.md`). |

---

## 2. Optik Karakter Tanıma (`OcrEngine`: `ja` dikey+yatay, `en`)

| Aday Model | Kaynak Depo / Kart | Boyut | Lisans Durumu | Doğrulama ve Karar Notları |
| :--- | :--- | :--- | :--- | :--- |
| **`PP-OCRv5` (`PP-OCRv5_rec`)** | `https://github.com/PaddlePaddle/PaddleOCR` (PaddleX / PaddleOCR dokümanı) | Server: **~81 MB** `[DOĞRULANMIŞ — PaddleX listesi]`; Mobil varyant & ONNX: `[DOĞRULANMADI]` | **Apache-2.0** (PaddleOCR genel lisansı; v5 ağırlık kartı ayrıca `[DOĞRULANMADI]`) | **BİRİNCİL HAT KURULUM ADAYI.** `[DOĞRULANMIŞ]`: Tek modelle Basitleştirilmiş/Geleneksel Çince, İngilizce ve Japonca; el yazısı ve **dikey metin** dahil olarak tanımlanmaktadır. Mobil varyant boyutu, ONNX dönüşümü ve S25 `<= 40 ms/balon` bütçesi cihazda ölçülecektir. |
| **`PaddleOCRv3` (`japan_PP-OCRv3_rec`)** | `https://github.com/PaddlePaddle/PaddleOCR` (PaddleX / `deepghs` ONNX listesi) | Mobil: **~8.8–9.8 MB** `[DOĞRULANMIŞ — PaddleX/deepghs listesi]` | **Apache-2.0** `[DOĞRULANMADI]` | **YEDEK / HAFİF ADAY.** *(Not: Önceki taslaktaki `japan_PP-OCRv4_rec` adı PaddleOCR/PaddleX listelerinde bulunamadı (`[DOĞRULANAMADI]`); listede yer alan Japonca model `japan_PP-OCRv3_rec` olup kapsamı "Japonca + rakam" olarak geçmektedir.)* Manga fontları ve furigana başarımı S25 ölçümüyle test edilecektir. |
| **`manga-ocr` (`kha-white`)** | `https://github.com/kha-white/manga-ocr` | ~400+ MB FP32 / ~110 MB INT8 `[DOĞRULANMADI]` | **Apache-2.0** `[DOĞRULANMADI]` | Manga fontları ve furigana için eğitilmiştir; ancak yalnızca `ja` destekler ve autoregressive decoder nedeniyle S25'te `<= 40 ms/balon` bütçesini aşıp aşmadığı cihazda ölçülmelidir. |
| **`PARSeq` / `SVTR-Tiny`** | `https://github.com/baudm/parseq` | ~15–35 MB ONNX `[DOĞRULANMADI]` | **Apache-2.0** `[DOĞRULANMADI]` | Tek geçişli (non-autoregressive) mimari; `ja` + `en` çok dilli ağırlık veya ince ayar ile S25 `<= 40 ms/balon` bütçesi için alternatif test adayıdır. |
