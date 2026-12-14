# android-app (Aşama 2)

Kotlin, harici bağımlılık yok (yalnızca Android framework API'leri). Hedef: Samsung S25, Android 15, portre.

## Kurulum
1. Android Studio → *Empty Views Activity*, paket adı `com.mangalive.translator`, **minSdk 34**, Kotlin.
2. Şablonun ürettiği `MainActivity` ve `res/layout` dosyalarını silin.
3. Bu klasörden `app/src/main/AndroidManifest.xml` ve `app/src/main/java/...` dosyalarını projeye kopyalayın.
4. S25'e kurun → *Başlat* → izinleri verin → manga okuyucuyu açın.
5. Ölçümler: `adb logcat -s bench` (her 2 sn'de JSON; aşama adları SPEC §2 ile aynı).

## Ne var
- `gl/GpuFrameReader.kt`: SurfaceTexture → GPU'da 1/8 gri küçük görüntü (135×292) ve ROI okuma. Tam kare CPU'ya okunmaz.
- `CaptureService.kt`: MediaProjection, kare hattı, boşta tick, keyframe işçisi.
- `overlay/OverlayController.kt`: dokunma geçiren SurfaceView overlay, Choreographer döngüsü.
- `core/`: SPEC §6'nın Kotlin karşılığı (`CorePort`) ve ölçüm için `FakeCore`.
- `bench/Bench.kt`: p50/p95 JSON günlüğü.

## Bilinen eksikler (TODO)
- UniFFI adaptörü (`CorePort` → Rust) yok; `FakeCore` kullanılıyor.
- `FEATHERED_FILL` / `INPAINT` çizimi yok (hepsi düz doldurma). Yazı tipi seçimi/satır kırma yok.
- Ekran döndürme desteklenmiyor (portre kilitli). Pinch-zoom takibi kapsam dışı.
- Keyframe çalışan thread meşgulken ROI düşürülür (`keyframes_dropped`); çekirdek tarafında birleştirmeli yeniden-isteme gerekir (SPEC §4.4).
- GPU okuması senkron `glReadPixels`; maliyeti yüksek çıkarsa PBO ile asenkron okuma denenecek.
- Kod bu ortamda derlenmedi/çalıştırılmadı (Android SDK yok); ilk derlemede düzeltme gerekebilir.
