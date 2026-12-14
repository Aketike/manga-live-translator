//! manga_core — arayüzler SPEC.md (spec_version = 2) §4–§6'ya göre.
//!
//! UniFFI niteleyicileri (`#[uniffi::export]`, `#[derive(uniffi::Record)]` vb.) uniffi sürümü
//! seçilince eklenecek; bu dosya şimdilik düz Rust tipleridir. Tüm bağımlılıklar `std`.

uniffi::setup_scaffolding!();

pub mod layout;
pub mod tracker;
pub mod translator;
pub mod vision;

use std::collections::VecDeque;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use tracker::{CameraPose, Tracker};
use translator::{cache_key, CachedEntry, TranslationCache};
use vision::{
    blank_rects, classify_background, crop_hash, HeuristicBubbleDetector, NoopOcr, OcrEngine, TextDetector,
};

// ---------------------------------------------------------------------------------------------
// Tipler (SPEC §5)
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn iou(&self, o: &Rect) -> f32 {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = self.right().min(o.right());
        let y1 = self.bottom().min(o.bottom());
        let inter = (x1 - x0).max(0.0) * (y1 - y0).max(0.0);
        let union = self.w * self.h + o.w * o.h - inter;
        if union <= 0.0 {
            0.0
        } else {
            inter / union
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegionKind { Bubble, Caption, Sfx, FreeText }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WritingDir { Vertical, Horizontal }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextStyle { Normal, Shout, Narration, Handwritten }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang { Ja, En, Tr }

#[derive(Clone, Debug, PartialEq)]
pub enum Background {
    Flat { rgb: u32 },
    Gradient,
    Textured,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EraseMode { Fill, FeatheredFill, Inpaint }

/// İçerik koordinatında bölge (SPEC §5.1).
#[derive(Clone, Debug)]
pub struct Region {
    pub id: String,
    pub page_id: String,
    pub content_rect: Rect,
    pub kind: RegionKind,
    pub writing_dir: WritingDir,
    pub bg: Background,
    pub style: TextStyle,
    pub source_lang: Lang,
}

#[derive(Clone, Debug)]
pub struct TextLayout {
    pub content: String,
    pub font_id: String,
    pub size_px: f32,
    pub lines: Vec<String>,
    pub rgb: u32,
}

/// Ekran koordinatında çizim komutu; `render_commands` içinde türetilir (SPEC §5.4).
#[derive(Clone, Debug)]
pub struct RenderCommand {
    pub region_id: String,
    pub bbox: Rect,
    pub erase_mode: EraseMode,
    pub erase_rgb: Option<u32>,
    pub text: TextLayout,
}

/// SPEC §5.5
#[derive(Clone, Debug)]
pub struct TickResult {
    pub dx: f32,
    pub dy: f32,
    pub confidence: f32,
    pub is_page_turn: bool,
    pub lost_track: bool,
    pub needs_keyframe: bool,
    pub keyframe_roi: Option<Rect>,
}

#[derive(Clone, Debug)]
pub struct KeyframeResult {
    pub new_regions: Vec<Region>,
}

/// Dikkat: tracker.rs testleri bu yapıyı alan alan kurar; alan eklemek önce tracker testlerini günceller.
#[derive(Clone, Debug)]
pub struct CoreConfig {
    pub thumb_scale: u32,          // 8
    pub page_turn_diff_ratio: f32, // 0.45
    pub min_confidence: f32,       // benchmark ile ayarlanır
    pub capture_latency_ms: u32,   // kalibre edilecek
    pub camera_history_ms: u32,    // ~500
    pub target_lang: Lang,         // Tr
}

#[derive(Clone, Debug)]
pub struct TranslationRequest {
    pub page_id: String,
    pub region_id: String,
    pub source_lang: Lang,
    pub target_lang: Lang,
    pub text: String,
    pub context: Vec<ContextItem>,
    pub style: TextStyle,
}

#[derive(Clone, Debug)]
pub struct ContextItem {
    pub region_id: String,
    pub text: String,
    pub translation: String,
}

#[derive(Clone, Debug)]
pub struct TranslationResult {
    pub region_id: String,
    pub text: String,
    pub model_id: String,
    pub latency_ms: u32,
    pub cached: bool,
}

/// Kotlin/C++ tarafında uygulanabilir (callback interface).
pub trait Translator: Send + Sync {
    fn translate(&self, req: TranslationRequest) -> TranslationResult;
}

// ---------------------------------------------------------------------------------------------
// Çekirdek durumu
// ---------------------------------------------------------------------------------------------

/// Aynı balonu eşleşmiş saymak için içerik uzayında asgari IoU.
const MATCH_IOU: f32 = 0.30;
/// Kamerayı yeniden demirlemek için kullanılacak eşleşmelerin asgari IoU'su.
const ANCHOR_IOU: f32 = 0.50;
/// Yeniden demirleme düzeltmesi bu aralıktaysa uygulanır (px); dışı yanlış eşleşme sayılır.
const ANCHOR_MIN_PX: f32 = 1.0;
const ANCHOR_MAX_PX: f32 = 60.0;
const MASK_LOG_MAX: usize = 128;

struct StoredRegion {
    region: Region,
    ocr_text: String,
    translation: Option<String>,
    layout: Option<TextLayout>,
    crop_hash: u64,
}

struct TranslateJob {
    epoch: u64,
    req: TranslationRequest,
}

struct CoreState {
    config: CoreConfig,
    tracker: Tracker,
    regions: Vec<StoredRegion>,
    page_seq: u64,
    region_seq: u64,
    /// Sayfa/izleme sıfırlanınca artar; eski çeviri/keyframe sonuçlarını atmak için.
    page_epoch: u64,
    /// `render_commands` çağrılarında ekrana verilen maskeler (vision için; tracker kendi kopyasını tutar).
    mask_log: VecDeque<(u64, Vec<Rect>)>,
    cache: TranslationCache,
    screen_w: f32,
    screen_h: f32,
}

impl CoreState {
    fn new(config: CoreConfig) -> Self {
        Self {
            tracker: Tracker::new(config.clone()),
            config,
            regions: Vec::new(),
            page_seq: 1,
            region_seq: 0,
            page_epoch: 0,
            mask_log: VecDeque::new(),
            cache: TranslationCache::new(512),
            screen_w: 0.0,
            screen_h: 0.0,
        }
    }

    fn clear_page(&mut self) {
        self.regions.clear();
        self.mask_log.clear();
        self.page_seq += 1;
        self.page_epoch += 1;
    }

    fn push_mask_log(&mut self, ts: u64, rects: Vec<Rect>) {
        self.mask_log.push_back((ts, rects));
        while self.mask_log.len() > MASK_LOG_MAX {
            self.mask_log.pop_front();
        }
    }

    fn masks_near(&self, ts: u64) -> Vec<Rect> {
        self.mask_log
            .iter()
            .min_by_key(|entry| entry.0.abs_diff(ts))
            .map(|entry| entry.1.clone())
            .unwrap_or_default()
    }

    fn prune_far_regions(&mut self) {
        let cam = self.tracker.current_camera();
        let sh = self.screen_h.max(1.0);
        let center = cam.y + sh / 2.0;
        self.regions
            .retain(|r| (r.region.content_rect.y + r.region.content_rect.h / 2.0 - center).abs() <= 3.0 * sh);
    }

    fn apply_translation(&mut self, epoch: u64, res: TranslationResult) {
        if epoch != self.page_epoch {
            return;
        }
        let target = self.config.target_lang;
        let mut to_cache: Option<(u64, CachedEntry)> = None;
        if let Some(sr) = self.regions.iter_mut().find(|r| r.region.id == res.region_id) {
            sr.layout = Some(make_layout(&sr.region, &res.text));
            sr.translation = Some(res.text.clone());
            to_cache = Some((
                cache_key(sr.crop_hash, target),
                CachedEntry {
                    ocr_text: sr.ocr_text.clone(),
                    lang: sr.region.source_lang,
                    translation: Some(res.text.clone()),
                },
            ));
        }
        if let Some((key, entry)) = to_cache {
            self.cache.put(key, entry);
        }
    }
}

fn font_for(style: TextStyle) -> &'static str {
    match style {
        TextStyle::Normal => "comic_normal",
        TextStyle::Shout => "comic_shout",
        TextStyle::Narration => "narration",
        TextStyle::Handwritten => "handwritten",
    }
}

fn make_layout(region: &Region, text: &str) -> TextLayout {
    let (size, lines) = layout::fit_text_styled(text, region.content_rect.w, region.content_rect.h, 14.0, 48.0, region.style);
    TextLayout {
        content: text.to_string(),
        font_id: font_for(region.style).to_string(),
        size_px: size,
        lines,
        rgb: 0x000000,
    }
}

fn to_content(roi: Rect, local: Rect, cam: CameraPose) -> Rect {
    Rect { x: roi.x + local.x + cam.x, y: roi.y + local.y + cam.y, w: local.w, h: local.h }
}

fn median_f32(v: &mut Vec<f32>) -> f32 {
    v.sort_by(|a, b| a.total_cmp(b));
    v[v.len() / 2]
}

/// Aynı sayfada, `before_y`'nin üstündeki en fazla 3 çevrilmiş balon (SPEC §5.3 `context`).
fn build_context(regions: &[StoredRegion], page_id: &str, before_y: f32) -> Vec<ContextItem> {
    let mut items: Vec<(f32, ContextItem)> = regions
        .iter()
        .filter(|r| r.region.page_id == page_id && r.region.content_rect.y < before_y)
        .filter_map(|r| {
            r.translation.as_ref().map(|t| {
                (
                    r.region.content_rect.y,
                    ContextItem {
                        region_id: r.region.id.clone(),
                        text: r.ocr_text.clone(),
                        translation: t.clone(),
                    },
                )
            })
        })
        .collect();
    items.sort_by(|a, b| a.0.total_cmp(&b.0));
    let keep_from = items.len().saturating_sub(3);
    items.into_iter().skip(keep_from).map(|(_, c)| c).collect()
}

struct Analyzed {
    det: vision::Detection,
    hash: u64,
    bg: Background,
    text: String,
    lang: Lang,
    translation: Option<String>,
}

// ---------------------------------------------------------------------------------------------
// MangaCore (SPEC §6)
// ---------------------------------------------------------------------------------------------

pub struct MangaCore {
    shared: Arc<Mutex<CoreState>>,
    job_tx: Mutex<Option<Sender<TranslateJob>>>,
    worker: Mutex<Option<JoinHandle<()>>>,
    detector: Box<dyn TextDetector>,
    ocr: Box<dyn OcrEngine>,
}

impl MangaCore {
    /// Varsayılan motorlarla: sezgisel balon bulucu + boş OCR (model bağlanana kadar bölge oluşmaz).
    pub fn new(config: CoreConfig, translator: Box<dyn Translator>) -> Self {
        Self::with_engines(config, translator, Box::new(HeuristicBubbleDetector::default()), Box::new(NoopOcr))
    }

    pub fn with_engines(
        config: CoreConfig,
        translator: Box<dyn Translator>,
        detector: Box<dyn TextDetector>,
        ocr: Box<dyn OcrEngine>,
    ) -> Self {
        let shared = Arc::new(Mutex::new(CoreState::new(config)));
        let (tx, rx) = channel::<TranslateJob>();
        let translator: Arc<dyn Translator> = Arc::from(translator);
        let worker_shared = Arc::clone(&shared);
        let handle = std::thread::spawn(move || {
            for job in rx {
                let res = translator.translate(job.req);
                if let Ok(mut st) = worker_shared.lock() {
                    st.apply_translation(job.epoch, res);
                }
            }
        });
        Self {
            shared,
            job_tx: Mutex::new(Some(tx)),
            worker: Mutex::new(Some(handle)),
            detector,
            ocr,
        }
    }

    /// Her karede. `gray_thumb`: 1/8 ölçek, 1 bayt/piksel (≈39 KB).
    pub fn on_scroll_tick(&self, gray_thumb: Vec<u8>, w: u32, h: u32, timestamp_ms: u64) -> TickResult {
        let mut st = self.shared.lock().unwrap();
        let scale = st.config.thumb_scale.max(1) as f32;
        st.screen_w = w as f32 * scale;
        st.screen_h = h as f32 * scale;
        let r = st.tracker.on_scroll_tick(gray_thumb, w, h, timestamp_ms);
        if r.is_page_turn || r.lost_track {
            st.clear_page();
        }
        r
    }

    /// Yalnızca `needs_keyframe == true` iken; yalnızca istenen ROI. Bloklayıcı; OCR/çeviri sırasında kilit tutulmaz.
    pub fn on_keyframe(&self, _frame_id: u64, timestamp_ms: u64, roi: Rect, roi_rgba: Vec<u8>) -> KeyframeResult {
        // 1) Kısa kilit: yakalama anındaki kamera, sayfa dönemi, maskeler.
        let (cam_then, epoch, page_id, target, masks) = {
            let st = self.shared.lock().unwrap();
            let lat = st.config.capture_latency_ms as u64;
            (
                st.tracker.camera_at(timestamp_ms),
                st.page_epoch,
                format!("p_{:04}", st.page_seq),
                st.config.target_lang,
                st.masks_near(timestamp_ms.saturating_sub(lat)),
            )
        };

        // 2) Kilitsiz: maskele, tespit et, özetle, sınıflandır, (önbellekte yoksa) OCR.
        let rw = roi.w.round() as usize;
        let rh = roi.h.round() as usize;
        let mut analyzed: Vec<Analyzed> = Vec::new();
        if rw > 0 && rh > 0 && roi_rgba.len() == rw * rh * 4 {
            let mut rgba = roi_rgba;
            let local: Vec<Rect> = masks
                .iter()
                .map(|m| Rect { x: m.x - roi.x, y: m.y - roi.y, w: m.w, h: m.h })
                .collect();
            blank_rects(&mut rgba, rw as u32, rh as u32, &local, 128);
            let dets = self.detector.detect(&rgba, rw as u32, rh as u32);
            let hashes: Vec<u64> = dets.iter().map(|d| crop_hash(&rgba, rw as u32, rh as u32, d.rect)).collect();
            let hits: Vec<Option<CachedEntry>> = {
                let st = self.shared.lock().unwrap();
                hashes.iter().map(|h| st.cache.get(cache_key(*h, target)).cloned()).collect()
            };
            for (i, det) in dets.into_iter().enumerate() {
                let bg = classify_background(&rgba, rw as u32, rh as u32, det.rect);
                let (text, lang, translation) = match &hits[i] {
                    Some(e) => (e.ocr_text.clone(), e.lang, e.translation.clone()),
                    None => {
                        let o = self.ocr.recognize(&rgba, rw as u32, rh as u32, det.rect, det.writing_dir);
                        (o.text, o.lang, None)
                    }
                };
                analyzed.push(Analyzed { det, hash: hashes[i], bg, text, lang, translation });
            }
        }

        // 3) Kısa kilit: eşleştir, yeniden demirle, bölge ekle, ack.
        let mut jobs: Vec<TranslateJob> = Vec::new();
        let mut created: Vec<Region> = Vec::new();
        {
            let mut st = self.shared.lock().unwrap();
            if st.page_epoch != epoch {
                // Bu sırada sayfa değişti; sonuç eski sayfaya ait. Yeni ROI zaten tracker tarafından istendi.
                return KeyframeResult { new_regions: Vec::new() };
            }

            let mut matches: Vec<Option<usize>> = Vec::with_capacity(analyzed.len());
            let mut dys: Vec<f32> = Vec::new();
            for a in analyzed.iter() {
                let cr = to_content(roi, a.det.rect, cam_then);
                let mut best: Option<(usize, f32)> = None;
                for (j, sr) in st.regions.iter().enumerate() {
                    let iou = cr.iou(&sr.region.content_rect);
                    if iou >= MATCH_IOU && best.map_or(true, |(_, b)| iou > b) {
                        best = Some((j, iou));
                    }
                }
                if let Some((j, iou)) = best {
                    if iou >= ANCHOR_IOU && !a.det.clipped {
                        dys.push(cr.y - st.regions[j].region.content_rect.y);
                    }
                }
                matches.push(best.map(|(j, _)| j));
            }

            // Yalnızca dikey yeniden demirleme (portre; kamera.x sabit kalır, SPEC §4.1).
            let mut corr_y = 0.0f32;
            if !dys.is_empty() {
                let mdy = median_f32(&mut dys);
                if mdy.abs() >= ANCHOR_MIN_PX && mdy.abs() <= ANCHOR_MAX_PX {
                    corr_y = -mdy;
                    st.tracker.reanchor_camera(0.0, corr_y);
                }
            }

            for (i, a) in analyzed.iter().enumerate() {
                if matches[i].is_some() || a.text.trim().is_empty() {
                    continue;
                }
                let mut cr = to_content(roi, a.det.rect, cam_then);
                cr.y += corr_y;
                st.region_seq += 1;
                let id = format!("r_{:06}", st.region_seq);
                let region = Region {
                    id: id.clone(),
                    page_id: page_id.clone(),
                    content_rect: cr,
                    kind: a.det.kind,
                    writing_dir: a.det.writing_dir,
                    bg: a.bg.clone(),
                    style: TextStyle::Normal,
                    source_lang: a.lang,
                };
                let mut sr = StoredRegion {
                    region: region.clone(),
                    ocr_text: a.text.clone(),
                    translation: None,
                    layout: None,
                    crop_hash: a.hash,
                };
                match &a.translation {
                    Some(t) => {
                        sr.layout = Some(make_layout(&sr.region, t));
                        sr.translation = Some(t.clone());
                    }
                    None => {
                        let context = build_context(&st.regions, &page_id, cr.y);
                        jobs.push(TranslateJob {
                            epoch,
                            req: TranslationRequest {
                                page_id: page_id.clone(),
                                region_id: id,
                                source_lang: a.lang,
                                target_lang: target,
                                text: a.text.clone(),
                                context,
                                style: TextStyle::Normal,
                            },
                        });
                    }
                }
                st.regions.push(sr);
                created.push(region);
            }

            // ack: teslim edilen ROI'yi ŞİMDİKİ ekran koordinatına çevir (tracker bekleyen ROI'yi her tick'te kaydırır).
            let cam_now = st.tracker.current_camera();
            let shifted = Rect {
                x: roi.x + cam_then.x - cam_now.x,
                y: roi.y + cam_then.y - cam_now.y,
                w: roi.w,
                h: roi.h,
            };
            st.tracker.ack_keyframe(shifted);
            st.prune_far_regions();
        }

        // 4) Kilit dışında çeviri işlerini kuyruğa ver.
        if !jobs.is_empty() {
            if let Some(tx) = self.job_tx.lock().unwrap().as_ref() {
                for j in jobs {
                    let _ = tx.send(j);
                }
            }
        }
        KeyframeResult { new_regions: created }
    }

    /// Render thread çağırır; `bbox`'lar güncel kameradan türetilir (SPEC §4.1).
    pub fn render_commands(&self, now_ms: u64) -> Vec<RenderCommand> {
        let mut st = self.shared.lock().unwrap();
        let cam = st.tracker.current_camera();
        let (sw, sh) = (st.screen_w, st.screen_h);
        let mut cmds: Vec<RenderCommand> = Vec::new();
        let mut rects: Vec<Rect> = Vec::new();
        for sr in st.regions.iter() {
            let layout = match &sr.layout {
                Some(l) => l,
                None => continue,
            };
            let cr = sr.region.content_rect;
            let bbox = Rect { x: cr.x - cam.x, y: cr.y - cam.y, w: cr.w, h: cr.h };
            if sw > 0.0 && sh > 0.0 && (bbox.right() < 0.0 || bbox.bottom() < 0.0 || bbox.x > sw || bbox.y > sh) {
                continue;
            }
            let (mode, rgb) = match &sr.region.bg {
                Background::Flat { rgb } => (EraseMode::Fill, Some(*rgb)),
                Background::Gradient => (EraseMode::FeatheredFill, None),
                Background::Textured => (EraseMode::Inpaint, None),
            };
            rects.push(bbox);
            cmds.push(RenderCommand {
                region_id: sr.region.id.clone(),
                bbox,
                erase_mode: mode,
                erase_rgb: rgb,
                text: layout.clone(),
            });
        }
        st.tracker.record_overlay_masks(now_ms, rects.clone());
        st.push_mask_log(now_ms, rects);
        cmds
    }

    pub fn shutdown(&self) {
        if let Ok(mut tx) = self.job_tx.lock() {
            *tx = None; // kanal kapanır, işçi çıkar
        }
        if let Ok(mut w) = self.worker.lock() {
            if let Some(h) = w.take() {
                let _ = h.join();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vision::OcrOutput;

    struct StubTranslator;
    impl Translator for StubTranslator {
        fn translate(&self, req: TranslationRequest) -> TranslationResult {
            TranslationResult {
                region_id: req.region_id,
                text: "Selam dünya".to_string(),
                model_id: "stub".to_string(),
                latency_ms: 1,
                cached: false,
            }
        }
    }

    struct FixedOcr;
    impl OcrEngine for FixedOcr {
        fn recognize(&self, _r: &[u8], _w: u32, _h: u32, _rect: Rect, _d: WritingDir) -> OcrOutput {
            OcrOutput { text: "こんにちは".to_string(), lang: Lang::Ja, confidence: 0.9 }
        }
    }

    fn cfg() -> CoreConfig {
        CoreConfig {
            thumb_scale: 8,
            page_turn_diff_ratio: 0.45,
            min_confidence: 0.65,
            capture_latency_ms: 16,
            camera_history_ms: 500,
            target_lang: Lang::Tr,
        }
    }

    #[test]
    fn keyframe_creates_region_translates_and_renders_in_screen_coords() {
        let core = MangaCore::with_engines(
            cfg(),
            Box::new(StubTranslator),
            Box::new(HeuristicBubbleDetector::default()),
            Box::new(FixedOcr),
        );
        let (w, h) = (135u32, 292u32);
        let t0 = core.on_scroll_tick(vec![255u8; (w * h) as usize], w, h, 1000);
        assert!(t0.needs_keyframe);

        // ROI: ekranın y=600..900 şeridi, gri zemin + beyaz balon + koyu metin bloğu
        let roi = Rect { x: 0.0, y: 600.0, w: 400.0, h: 300.0 };
        let (rw, rh) = (400usize, 300usize);
        let mut rgba = vec![255u8; rw * rh * 4];
        for y in 0..rh {
            for x in 0..rw {
                let g: u8 = if (120..220).contains(&x) && (100..130).contains(&y) {
                    20
                } else if (60..300).contains(&x) && (50..200).contains(&y) {
                    255
                } else {
                    120
                };
                let i = (y * rw + x) * 4;
                rgba[i] = g;
                rgba[i + 1] = g;
                rgba[i + 2] = g;
            }
        }
        let res = core.on_keyframe(1, 1000, roi, rgba);
        assert_eq!(res.new_regions.len(), 1);

        let mut cmds = Vec::new();
        for _ in 0..200 {
            cmds = core.render_commands(1100);
            if !cmds.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(cmds.len(), 1);
        let b = cmds[0].bbox;
        assert!((b.x - 60.0).abs() <= 4.0 && (b.y - 650.0).abs() <= 4.0, "{:?}", b);
        assert_eq!(cmds[0].text.content, "Selam dünya");
        core.shutdown();
    }
}
