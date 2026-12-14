# Veri Seti ve Lisans Kaydı (SPEC §9)

İzinsiz taranmış manga/webtoon içerikleri **kullanılmaz**. Yalnızca lisansı doğrulanmış açık kaynaklar ve proje içi üretilen veriler işlenir:

| Veri Seti / Kaynak | Kapsam | Lisans Durumu | Durum ve Kullanım |
| :--- | :--- | :--- | :--- |
| **Tatoeba (`ja-tr`, `en-tr`)** | Kısa günlük konuşma cümle çiftleri | **CC-BY 2.0 FR** | **Çift sayısı doğrulaması bekliyor** — `count_tatoeba_pairs.py` **yalnızca doğrudan `ja-tr` ve `en-tr` bağlarını** sayar (İngilizce pivot sayılmaz). Doğrudan `ja-tr` yetersiz çıkarsa İngilizce pivot veya sentetik artırım uygulanır. |
| **Manga109-s** | Yalnızca Japonca görsel + metin etiketi (`ja` monolingual) | **Başvuru tabanlı akademik/ticari ML deney izni** (üçüncü kişiye devredilemez; yayın/model atfı zorunlu; eğitilmiş ağırlıkların kapalı kaynak ticari APK dağıtımına izni ayrıca teyit edilmelidir) | **Paralel çeviri yok** — Yalnızca balon uzunluk dağılımı ve stil (`normal`/`shout`/`narration`) analizi için. |
| **Synthetic-Bubble-TR-v1** | Bağlamlı (`context` + `style`) balon diyalogları | **Proje içi üretim (MIT)** | **PLANLANDI** — Aşama 7'de üretilecek. |
| **Manual-Eval-JA-TR / EN-TR (`eval_*.jsonl`)** | Küçük değerlendirme seti iskeleti (`SPEC §9`, 5+4 örnek) | **Proje içi üretim (MIT)** | **AI TASLAĞI — İNSAN DOĞRULAMASI BEKLİYOR** — Ana dili Türkçe olan biri tarafından doğal manga üslubu açısından gözden geçirilip genişletilmelidir. Doğrulanana kadar model puanlama veya eğitim kararlarında kullanılmaz; eğitim verisiyle karıştırılmaz. |

## Temel Model Lisans Notları (`qlora_config.yaml`)

- **`Qwen/Qwen2.5-1.5B-Instruct` & `Qwen/Qwen2.5-0.5B-Instruct`:** Apache-2.0 olarak hedeflenir; ticari paketleme öncesi ilgili Hugging Face model kartındaki `LICENSE` dosyası doğrulamadan geçirilmelidir.
- **`google/gemma-2-2b-it`:** Gemma Terms of Use kapsamındadır; sınırsız açık kaynak lisansı değildir, kabul edilebilir kullanım kısıtlamaları model kartından teyit edilmelidir.
