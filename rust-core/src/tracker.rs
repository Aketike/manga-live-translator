//! tracker.rs — Maskeli 1B dikey çapraz korelasyon, alt-piksel tepe enterpolasyonu,
//! statik ekran hızlı yolu, yerleşme (settle) boşaltması, birikimli ROI teslimi,
//! sanal kamera ve kamera/maske geçmişi halka tamponları (SPEC v2 §4.1–§4.4).

use std::collections::VecDeque;
use crate::{CoreConfig, Rect, TickResult};

/// Maskeli alanda geçerli kabul edilen en düşük arka plan piksel oranı.
const MIN_VALID_PIXEL_RATIO: f32 = 0.15;
/// Sayfa çevirme fark oranı için kaba parlaklık farkı eşiği (0..255).
const PIXEL_DIFF_THRESHOLD: u8 = 20;
/// Statik ekran / yavaş kaydırma ayrımı için ince parlaklık farkı eşiği (0..255).
const FINE_DIFF_THRESHOLD: u8 = 2;
/// Statik ekran hızlı yolu için ince fark piksel oranı üst sınırı (SPEC §4.4).
const FINE_STATIC_RATIO: f32 = 0.001;
/// Hareket sayılacak minimum dikey kayma (ekran px).
const MOTION_EPSILON_PX: f32 = 0.5;
/// Sürekli kaydırmada yeni şerit tetikleme eşiği (ekran px).
const KEYFRAME_SCROLL_TRIGGER_PX: f32 = 140.0;
/// Kaydırma durduktan sonra kalan şeridin boşaltılma süresi (SPEC §4.4, ~100 ms).
const DEFAULT_SETTLE_MS: u64 = 100;
/// Konuşma balonlarının şerit sınırında bölünmemesi için taşma payı (ekran px).
const ROI_OVERLAP_MARGIN_PX: f32 = 160.0;
/// İkinci korelasyon tepesinin birincil tepeye oranı bu eşiği aşarsa belirsizlik cezası uygulanır.
const SCREENTONE_RATIO_THRESHOLD: f32 = 0.80;
/// İkinci tepe ile birincil tepe arasındaki minimum belirginlik farkı.
const MIN_PEAK_PROMINENCE: f32 = 0.10;
/// Referans kareye göre ölçülen küçük-piksel kayması bu değerin altındaysa referans korunur (alt-piksel birikimi).
const SUBPIXEL_HOLD_THUMB_PX: f32 = 0.75;
/// 0.75 sınırındaki f32 yuvarlama titremesini (bıçak sırtı) önleyen tolerans; etkin eşik 0.80.
const SUBPIXEL_HOLD_EPS: f32 = 0.05;
/// Alt-piksel bekleme adımının geçerli sayılması için ham (cezasız) korelasyon tepesi alt sınırı.
const SUBPIXEL_HOLD_MIN_RAW_PEAK: f32 = 0.50;

#[derive(Clone, Copy, Debug)]
pub struct CameraPose {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug)]
struct CameraSample {
    timestamp_ms: u64,
    pose: CameraPose,
}

#[derive(Clone, Debug)]
struct MaskSnapshot {
    timestamp_ms: u64,
    /// Ekran koordinatında aktif RenderCommand dikdörtgenleri.
    rects: Vec<Rect>,
}

/// Kare başına bellek ayırmayı önlemek için yeniden kullanılan çalışma tamponları.
#[derive(Default)]
struct ScratchBuffers {
    valid_mask: Vec<bool>,
    prev_rows: Vec<f32>,
    curr_rows: Vec<f32>,
    row_valid: Vec<bool>,
    hp_scratch: Vec<f32>,
    corr_scores: Vec<f32>,
}

impl ScratchBuffers {
    fn prepare(&mut self, w: usize, h: usize, max_shift: usize) {
        let pixels = w * h;
        if self.valid_mask.len() != pixels {
            self.valid_mask.resize(pixels, true);
        }
        if self.prev_rows.len() != h {
            self.prev_rows.resize(h, 0.0);
            self.curr_rows.resize(h, 0.0);
            self.row_valid.resize(h, false);
            self.hp_scratch.resize(h, 0.0);
        }
        let score_len = 2 * max_shift + 1;
        if self.corr_scores.len() != score_len {
            self.corr_scores.resize(score_len, -1.0);
        }
    }
}

pub struct Tracker {
    config: CoreConfig,
    prev_thumb: Vec<u8>,
    has_prev: bool,
    /// `prev_thumb` referans karesinin yakalanma zaman damgası (statik hızlı yolda korunur, RISK_B).
    ref_ts: u64,
    thumb_w: u32,
    thumb_h: u32,
    camera: CameraPose,
    /// Son şerit boşaltmasından bu yana biriken dikey kayma (ekran px).
    pending_dy: f32,
    /// Son gerçek hareketin görüldüğü zaman damgası (yerleşme hesabı için).
    last_motion_ms: u64,
    /// `on_keyframe` çağrılana kadar birleştirilerek korunan teslim edilmemiş ROI (ekran koord.).
    unacked_roi: Option<Rect>,
    camera_history: VecDeque<CameraSample>,
    mask_history: VecDeque<MaskSnapshot>,
    scratch: ScratchBuffers,
    /// Yüksek fark + düşük güven kaynaklı sayfa çevirme sayacı (telemetri/tanı).
    page_turn_count: u64,
}

impl Tracker {
    pub fn new(config: CoreConfig) -> Self {
        Self {
            config,
            prev_thumb: Vec::new(),
            has_prev: false,
            ref_ts: 0,
            thumb_w: 0,
            thumb_h: 0,
            camera: CameraPose { x: 0.0, y: 0.0 },
            pending_dy: 0.0,
            last_motion_ms: 0,
            unacked_roi: None,
            camera_history: VecDeque::with_capacity(128),
            mask_history: VecDeque::with_capacity(128),
            scratch: ScratchBuffers::default(),
            page_turn_count: 0,
        }
    }

    pub fn page_turn_count(&self) -> u64 {
        self.page_turn_count
    }

    pub fn current_camera(&self) -> CameraPose {
        self.camera
    }

    /// `render_commands` üretildiğinde o an ekrana çizilen kutuları maske geçmişine kaydeder (SPEC §4.2).
    pub fn record_overlay_masks(&mut self, timestamp_ms: u64, rects: Vec<Rect>) {
        self.mask_history.push_back(MaskSnapshot {
            timestamp_ms,
            rects,
        });
        self.prune_history(timestamp_ms);
    }

    /// `on_keyframe` çağrıldığında teslim edilen ROI'yi bekleyen istekten düşer (SPEC §4.4).
    pub fn ack_keyframe(&mut self, delivered_roi: Rect) {
        if let Some(pending) = self.unacked_roi {
            let tol = 4.0;
            let p_right = pending.x + pending.w;
            let p_bottom = pending.y + pending.h;
            let d_right = delivered_roi.x + delivered_roi.w;
            let d_bottom = delivered_roi.y + delivered_roi.h;

            // Kesişim yoksa bekleyen şeridi koru
            if d_right <= pending.x || delivered_roi.x >= p_right || d_bottom <= pending.y || delivered_roi.y >= p_bottom {
                return;
            }

            let covers_x = delivered_roi.x <= pending.x + tol && d_right >= p_right - tol;
            let covers_y = delivered_roi.y <= pending.y + tol && d_bottom >= p_bottom - tol;
            if covers_x && covers_y {
                self.unacked_roi = None;
            } else if covers_x && delivered_roi.y <= pending.y + tol {
                let new_top = d_bottom.min(p_bottom);
                let rem_h = p_bottom - new_top;
                self.unacked_roi = if rem_h > 4.0 {
                    Some(Rect { x: pending.x, y: new_top, w: pending.w, h: rem_h })
                } else {
                    None
                };
            } else if covers_x && d_bottom >= p_bottom - tol {
                let rem_h = delivered_roi.y - pending.y;
                self.unacked_roi = if rem_h > 4.0 {
                    Some(Rect { x: pending.x, y: pending.y, w: pending.w, h: rem_h })
                } else {
                    None
                };
            } else {
                // İç/kısmi yatay kesişimde veri kaybını önlemek için bekleyen ROI'yi koru
                self.unacked_roi = Some(pending);
            }
        }
    }

    /// `on_keyframe` yakalandığı andaki geçmiş kamera konumunu döner (SPEC §4.1).
    pub fn camera_at(&self, timestamp_ms: u64) -> CameraPose {
        if self.camera_history.is_empty() {
            return self.camera;
        }
        self.camera_history
            .iter()
            .min_by_key(|s| s.timestamp_ms.abs_diff(timestamp_ms))
            .map(|s| s.pose)
            .unwrap_or(self.camera)
    }

    /// Bilinen bölgelerle yeniden eşleşme sağlandığında birikmiş kamera sapmasını düzeltir (SPEC §4.1).
    pub fn reanchor_camera(&mut self, correction_dx: f32, correction_dy: f32) {
        self.camera.x += correction_dx;
        self.camera.y += correction_dy;
    }

    /// Her karede 1/8 gri küçük görüntü ile çağrılır (SPEC §4, §5.5).
    pub fn on_scroll_tick(
        &mut self,
        gray_thumb: Vec<u8>,
        w: u32,
        h: u32,
        timestamp_ms: u64,
    ) -> TickResult {
        let expected_len = (w as usize) * (h as usize);
        if w == 0 || h == 0 || gray_thumb.len() != expected_len {
            return TickResult {
                dx: 0.0,
                dy: 0.0,
                confidence: 0.0,
                is_page_turn: false,
                lost_track: true,
                needs_keyframe: false,
                keyframe_roi: None,
            };
        }

        let scale = self.config.thumb_scale.max(1) as f32;
        let screen_w = (w as f32) * scale;
        let screen_h = (h as f32) * scale;
        let full_screen = Rect { x: 0.0, y: 0.0, w: screen_w, h: screen_h };

        // İlk kare veya boyut değişimi
        if !self.has_prev || self.thumb_w != w || self.thumb_h != h {
            self.reset_state(&gray_thumb, w, h, timestamp_ms, full_screen);
            return TickResult {
                dx: 0.0,
                dy: 0.0,
                confidence: 1.0,
                is_page_turn: false,
                lost_track: false,
                needs_keyframe: true,
                keyframe_roi: self.unacked_roi,
            };
        }

        let max_dy = (h / 2) as usize;
        self.scratch.prepare(w as usize, h as usize, max_dy);

        // SPEC §4.2: Önceki kare VE mevcut kare zaman damgalarındaki maskelerin birleşimi
        let lat = self.config.capture_latency_ms as u64;
        let prev_mask_ts = self.ref_ts.saturating_sub(lat);
        let curr_mask_ts = timestamp_ms.saturating_sub(lat);

        self.scratch.valid_mask.fill(true);
        stamp_masks_invalid(&mut self.scratch.valid_mask, w, h, scale, masks_at(&self.mask_history, prev_mask_ts));
        stamp_masks_invalid(&mut self.scratch.valid_mask, w, h, scale, masks_at(&self.mask_history, curr_mask_ts));

        let (diff_ratio, fine_diff_ratio, valid_ratio) =
            compute_masked_diff_ratio(&self.prev_thumb, &gray_thumb, &self.scratch.valid_mask);

        // Ekranın neredeyse tamamı overlay ile kaplıysa arka plan gözlemlenemez; sabit kabul et
        if valid_ratio < MIN_VALID_PIXEL_RATIO {
            self.prev_thumb.copy_from_slice(&gray_thumb);
            self.ref_ts = timestamp_ms;
            self.record_camera(timestamp_ms);
            self.flush_settled_strip(timestamp_ms, screen_w, screen_h);
            return TickResult {
                dx: 0.0,
                dy: 0.0,
                confidence: 1.0,
                is_page_turn: false,
                lost_track: false,
                needs_keyframe: self.unacked_roi.is_some(),
                keyframe_roi: self.unacked_roi,
            };
        }

        // SPEC §4.4 Hızlı yol: İnce eşikle statik/boşta tick -> korelasyonu atla.
        // Yavaş sürüklemede alt-piksel kaymanın birikmesi için prev_thumb yalnızca tam sıfır farkta yenilenir.
        if fine_diff_ratio <= FINE_STATIC_RATIO {
            if fine_diff_ratio == 0.0 {
                self.prev_thumb.copy_from_slice(&gray_thumb);
                self.ref_ts = timestamp_ms;
            }
            self.record_camera(timestamp_ms);
            self.flush_settled_strip(timestamp_ms, screen_w, screen_h);
            return TickResult {
                dx: 0.0,
                dy: 0.0,
                confidence: 1.0,
                is_page_turn: false,
                lost_track: false,
                needs_keyframe: self.unacked_roi.is_some(),
                keyframe_roi: self.unacked_roi,
            };
        }

        // Dikey 1B normalize çapraz korelasyon + alt-piksel + kenar/ikinci tepe koruması
        let (dy_thumb, confidence, raw_peak, ambiguous) = estimate_1d_shift_vertical(
            &self.prev_thumb,
            &gray_thumb,
            w as usize,
            h as usize,
            max_dy as i32,
            &mut self.scratch,
        );

        let low_confidence = confidence < self.config.min_confidence;
        let high_diff = diff_ratio >= self.config.page_turn_diff_ratio;

        // Alt-piksel bekleme adımı (RISK_A): referansa göre kayma < 0.75 küçük px ise `prev_thumb`/`ref_ts`
        // korunur; kayma sonraki karelerde birikip eşiği aşınca tek seferde (referansa göre) teslim edilir.
        // Belirsiz (screentone cezası uygulanmış) sonuçlar bu yola GİRMEZ; normal düşük güven akışına düşer.
        if !high_diff
            && !ambiguous
            && dy_thumb.abs() < SUBPIXEL_HOLD_THUMB_PX + SUBPIXEL_HOLD_EPS
            && raw_peak >= SUBPIXEL_HOLD_MIN_RAW_PEAK
        {
            self.record_camera(timestamp_ms);
            self.flush_settled_strip(timestamp_ms, screen_w, screen_h);
            return TickResult {
                dx: 0.0,
                dy: 0.0,
                confidence: raw_peak,
                is_page_turn: false,
                lost_track: false,
                needs_keyframe: self.unacked_roi.is_some(),
                keyframe_roi: self.unacked_roi,
            };
        }

        // SPEC §4.3 Olay ayrımı:
        // 1) Yüksek fark + düşük güven => Sayfa çevirme (manga)
        if high_diff && low_confidence {
            self.page_turn_count += 1;
            self.reset_state(&gray_thumb, w, h, timestamp_ms, full_screen);
            return TickResult {
                dx: 0.0,
                dy: 0.0,
                confidence,
                is_page_turn: true,
                lost_track: false,
                needs_keyframe: true,
                keyframe_roi: self.unacked_roi,
            };
        }

        // 2) Düşük güven + düşük fark => Pinch-zoom, kenar aşımı veya tekrarlı desen belirsizliği
        if low_confidence {
            self.reset_state(&gray_thumb, w, h, timestamp_ms, full_screen);
            return TickResult {
                dx: 0.0,
                dy: 0.0,
                confidence,
                is_page_turn: false,
                lost_track: true,
                needs_keyframe: true,
                keyframe_roi: self.unacked_roi,
            };
        }

        // 3) Geçerli dikey kaydırma: sanal kamerayı ve teslim edilmemiş ROI konumunu güncelle
        let dy_screen = dy_thumb * scale;
        self.camera.y -= dy_screen;

        // Henüz teslim edilmemiş ROI varsa yeni karedeki ekran konumuna kaydır
        if let Some(ref mut roi) = self.unacked_roi {
            shift_rect_clamped(roi, dy_screen, screen_h);
        }

        if dy_screen.abs() >= MOTION_EPSILON_PX {
            // Kaydırma yönü tersine döndüyse önceki yöndeki birikmiş şeridi önce boşalt
            if (self.pending_dy > 1.0 && dy_screen < -1.0)
                || (self.pending_dy < -1.0 && dy_screen > 1.0)
            {
                self.push_strip_to_unacked(self.pending_dy, screen_w, screen_h);
                self.pending_dy = 0.0;
            }
            self.pending_dy += dy_screen;
            self.last_motion_ms = timestamp_ms;
        }

        self.prev_thumb.copy_from_slice(&gray_thumb);
        self.ref_ts = timestamp_ms;
        self.record_camera(timestamp_ms);

        // Eşik aşıldıysa veya hareket durup yerleşme süresi dolduysa şeridi kuyruğa al
        if self.pending_dy.abs() >= KEYFRAME_SCROLL_TRIGGER_PX {
            let scrolled = self.pending_dy;
            self.pending_dy = 0.0;
            self.push_strip_to_unacked(scrolled, screen_w, screen_h);
        } else {
            self.flush_settled_strip(timestamp_ms, screen_w, screen_h);
        }

        TickResult {
            dx: 0.0,
            dy: dy_screen,
            confidence,
            is_page_turn: false,
            lost_track: false,
            needs_keyframe: self.unacked_roi.is_some(),
            keyframe_roi: self.unacked_roi,
        }
    }

    fn reset_state(
        &mut self,
        thumb: &[u8],
        w: u32,
        h: u32,
        timestamp_ms: u64,
        initial_roi: Rect,
    ) {
        self.prev_thumb.resize(thumb.len(), 0);
        self.prev_thumb.copy_from_slice(thumb);
        self.has_prev = true;
        self.ref_ts = timestamp_ms;
        self.thumb_w = w;
        self.thumb_h = h;
        self.camera = CameraPose { x: 0.0, y: 0.0 };
        self.pending_dy = 0.0;
        self.last_motion_ms = timestamp_ms;
        self.unacked_roi = Some(initial_roi);
        self.camera_history.clear();
        self.mask_history.clear();
        self.record_camera(timestamp_ms);
    }

    fn record_camera(&mut self, timestamp_ms: u64) {
        self.camera_history.push_back(CameraSample {
            timestamp_ms,
            pose: self.camera,
        });
        self.prune_history(timestamp_ms);
    }

    fn prune_history(&mut self, now_ms: u64) {
        let keep_ms = (self.config.camera_history_ms as u64).max(500);
        while let Some(front) = self.camera_history.front() {
            if now_ms.saturating_sub(front.timestamp_ms) > keep_ms {
                self.camera_history.pop_front();
            } else {
                break;
            }
        }
        while let Some(front) = self.mask_history.front() {
            if now_ms.saturating_sub(front.timestamp_ms) > keep_ms {
                self.mask_history.pop_front();
            } else {
                break;
            }
        }
    }



    /// Kaydırma durduktan sonra `DEFAULT_SETTLE_MS` geçtiyse kalan şeridi boşaltır (SPEC §4.4).
    fn flush_settled_strip(&mut self, now_ms: u64, screen_w: f32, screen_h: f32) {
        if self.pending_dy.abs() >= MOTION_EPSILON_PX
            && now_ms.saturating_sub(self.last_motion_ms) >= DEFAULT_SETTLE_MS
        {
            let scrolled = self.pending_dy;
            self.pending_dy = 0.0;
            self.push_strip_to_unacked(scrolled, screen_w, screen_h);
        }
    }

    fn push_strip_to_unacked(&mut self, scrolled_dy: f32, screen_w: f32, screen_h: f32) {
        let strip_h = (scrolled_dy.abs() + ROI_OVERLAP_MARGIN_PX).min(screen_h);
        let strip_y = if scrolled_dy < 0.0 {
            (screen_h - strip_h).max(0.0)
        } else {
            0.0
        };
        let strip = Rect {
            x: 0.0,
            y: strip_y,
            w: screen_w,
            h: strip_h,
        };
        self.unacked_roi = Some(match self.unacked_roi {
            Some(existing) => rect_union(existing, strip),
            None => strip,
        });
    }
}

fn rect_union(a: Rect, b: Rect) -> Rect {
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    let x1 = (a.x + a.w).max(b.x + b.w);
    let y1 = (a.y + a.h).max(b.y + b.h);
    Rect {
        x: x0,
        y: y0,
        w: (x1 - x0).max(0.0),
        h: (y1 - y0).max(0.0),
    }
}

fn shift_rect_clamped(r: &mut Rect, dy: f32, screen_h: f32) {
    let y0 = (r.y + dy).clamp(0.0, screen_h);
    let y1 = (r.y + r.h + dy).clamp(0.0, screen_h);
    r.y = y0;
    r.h = (y1 - y0).max(0.0);
}

fn masks_at(hist: &VecDeque<MaskSnapshot>, target_ts: u64) -> &[Rect] {
    hist.iter()
        .min_by_key(|m| m.timestamp_ms.abs_diff(target_ts))
        .map(|m| m.rects.as_slice())
        .unwrap_or(&[])
}

fn stamp_masks_invalid(valid: &mut [bool], w: u32, h: u32, scale: f32, masks: &[Rect]) {
    for r in masks {
        let x0 = ((r.x / scale).floor() as i32).max(0) as u32;
        let y0 = ((r.y / scale).floor() as i32).max(0) as u32;
        let x1 = (((r.x + r.w) / scale).ceil() as i32).min(w as i32).max(0) as u32;
        let y1 = (((r.y + r.h) / scale).ceil() as i32).min(h as i32).max(0) as u32;

        for y in y0..y1 {
            let row_off = (y * w) as usize;
            for x in x0..x1 {
                valid[row_off + x as usize] = false;
            }
        }
    }
}

/// Döner: `(coarse_diff_ratio, fine_diff_ratio, valid_pixel_ratio)`.
fn compute_masked_diff_ratio(prev: &[u8], curr: &[u8], valid: &[bool]) -> (f32, f32, f32) {
    let total = valid.len() as f32;
    if total == 0.0 {
        return (0.0, 0.0, 0.0);
    }

    let mut total_valid = 0u32;
    let mut coarse_changed = 0u32;
    let mut fine_changed = 0u32;

    for i in 0..valid.len() {
        if valid[i] {
            total_valid += 1;
            let d = prev[i].abs_diff(curr[i]);
            if d > PIXEL_DIFF_THRESHOLD {
                coarse_changed += 1;
            }
            if d > FINE_DIFF_THRESHOLD {
                fine_changed += 1;
            }
        }
    }

    let valid_ratio = total_valid as f32 / total;
    if total_valid == 0 {
        return (0.0, 0.0, 0.0);
    }
    let denom = total_valid as f32;
    (coarse_changed as f32 / denom, fine_changed as f32 / denom, valid_ratio)
}

/// Maskeli dikey 1B normalize çapraz korelasyon + parabolik alt-piksel enterpolasyonu.
/// Döner: `(kayma, ceza_uygulanmış_güven, ham_tepe, belirsiz_mi)`.
fn estimate_1d_shift_vertical(
    prev: &[u8],
    curr: &[u8],
    w: usize,
    h: usize,
    max_dy: i32,
    scratch: &mut ScratchBuffers,
) -> (f32, f32, f32, bool) {
    let min_valid_cols = ((w as f32) * MIN_VALID_PIXEL_RATIO).max(1.0) as usize;

    for y in 0..h {
        let off = y * w;
        let mut sum_p = 0.0f32;
        let mut sum_c = 0.0f32;
        let mut cnt = 0usize;
        for x in 0..w {
            if scratch.valid_mask[off + x] {
                sum_p += prev[off + x] as f32;
                sum_c += curr[off + x] as f32;
                cnt += 1;
            }
        }
        if cnt >= min_valid_cols {
            scratch.prev_rows[y] = sum_p / cnt as f32;
            scratch.curr_rows[y] = sum_c / cnt as f32;
            scratch.row_valid[y] = true;
        } else {
            scratch.prev_rows[y] = 0.0;
            scratch.curr_rows[y] = 0.0;
            scratch.row_valid[y] = false;
        }
    }

    high_pass_1d(&mut scratch.prev_rows, &scratch.row_valid, &mut scratch.hp_scratch);
    high_pass_1d(&mut scratch.curr_rows, &scratch.row_valid, &mut scratch.hp_scratch);

    correlate_1d_with_subpixel(
        &scratch.prev_rows,
        &scratch.curr_rows,
        &scratch.row_valid,
        max_dy,
        &mut scratch.corr_scores,
    )
}

fn high_pass_1d(sig: &mut [f32], valid: &[bool], scratch: &mut [f32]) {
    let n = sig.len();
    scratch[..n].copy_from_slice(&sig[..n]);
    for i in 0..n {
        if !valid[i] {
            sig[i] = 0.0;
            continue;
        }
        let lo = i.saturating_sub(3);
        let hi = (i + 3).min(n - 1);
        let mut sum = 0.0f32;
        let mut cnt = 0usize;
        for j in lo..=hi {
            if valid[j] {
                sum += scratch[j];
                cnt += 1;
            }
        }
        if cnt > 0 {
            sig[i] = scratch[i] - (sum / cnt as f32);
        }
    }
}

/// `curr[i + d] ≈ prev[i]` olacak şekilde `d` kaymasını ve [0, 1] arası NCC güvenini hesaplar.
/// Kenar tepeleri ve tekrarlı ekran tonu (screentone) çoklu tepeleri güveni düşürür (SPEC §4.3).
fn correlate_1d_with_subpixel(
    prev: &[f32],
    curr: &[f32],
    valid: &[bool],
    max_shift: i32,
    scores: &mut [f32],
) -> (f32, f32, f32, bool) {
    let n = prev.len() as i32;
    let range = max_shift.min(n / 2).max(1);
    let len = (2 * range + 1) as usize;
    scores[..len].fill(-1.0);

    let mut best_idx = range as usize;
    let mut best_score = -1.0f32;

    for (idx, d) in (-range..=range).enumerate() {
        let mut dot = 0.0f32;
        let mut norm_p = 0.0f32;
        let mut norm_c = 0.0f32;
        let mut overlap = 0usize;

        for i in 0..n {
            let j = i + d;
            if j >= 0 && j < n {
                let iu = i as usize;
                let ju = j as usize;
                if valid[iu] && valid[ju] {
                    let p = prev[iu];
                    let c = curr[ju];
                    dot += p * c;
                    norm_p += p * p;
                    norm_c += c * c;
                    overlap += 1;
                }
            }
        }

        if overlap >= 8 && norm_p > 1e-6 && norm_c > 1e-6 {
            let ncc = (dot / (norm_p.sqrt() * norm_c.sqrt())).clamp(-1.0, 1.0);
            scores[idx] = ncc;
            if ncc > best_score {
                best_score = ncc;
                best_idx = idx;
            }
        }
    }

    if best_score <= 0.0 {
        return (0.0, 0.0, 0.0, false);
    }

    // SPEC §4.3: Tepe arama aralığının kenarına düşerse takip kaybı
    if best_idx == 0 || best_idx + 1 >= len {
        return (0.0, 0.0, 0.0, false);
    }

    // İkinci yerel tepe kontrolü (tekrarlı desen / ekran tonu belirsizliği)
    let mut second_peak = -1.0f32;
    for i in 1..(len - 1) {
        if i.abs_diff(best_idx) < 2 {
            continue;
        }
        let s = scores[i];
        if s >= scores[i - 1] && s >= scores[i + 1] && s > second_peak {
            second_peak = s;
        }
    }

    let mut effective_conf = best_score;
    let mut ambiguous = false;
    if second_peak > 0.0 && second_peak >= SCREENTONE_RATIO_THRESHOLD * best_score {
        let prominence = (best_score - second_peak).max(0.0);
        if prominence < MIN_PEAK_PROMINENCE {
            effective_conf *= (prominence / MIN_PEAK_PROMINENCE).clamp(0.0, 1.0);
            ambiguous = true;
        }
    }

    // Parabolik alt-piksel enterpolasyonu (SPEC §4.3)
    let l = scores[best_idx - 1];
    let c = scores[best_idx];
    let r = scores[best_idx + 1];
    let denom = 2.0 * (l - 2.0 * c + r);
    let subpixel = if denom.abs() > 1e-6 {
        ((l - r) / denom).clamp(-0.5, 0.5)
    } else {
        0.0
    };

    let best_d = (best_idx as i32 - range) as f32 + subpixel;
    (best_d, effective_conf, best_score, ambiguous)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Lang;

    fn test_config() -> CoreConfig {
        CoreConfig {
            thumb_scale: 8,
            page_turn_diff_ratio: 0.45,
            min_confidence: 0.65,
            capture_latency_ms: 16,
            camera_history_ms: 500,
            target_lang: Lang::Tr,
        }
    }

    fn make_patterned_thumb(w: u32, h: u32, offset_y: i32) -> Vec<u8> {
        let mut buf = vec![0u8; (w * h) as usize];
        for y in 0..h {
            let src_y = (y as i32 - offset_y).max(0) as u32;
            let band = ((src_y * 7) % 180 + ((src_y / 11) * 53) % 75) as u8;
            for x in 0..w {
                let col_mod = ((x * 3) % 20) as u8;
                buf[(y * w + x) as usize] = band.saturating_add(col_mod);
            }
        }
        buf
    }

    #[test]
    fn static_white_screen_does_not_lose_track() {
        let mut tracker = Tracker::new(test_config());
        let (w, h) = (135, 292);
        let white = vec![255u8; (w * h) as usize];

        let t0 = tracker.on_scroll_tick(white.clone(), w, h, 1000);
        assert!(t0.needs_keyframe);
        tracker.ack_keyframe(t0.keyframe_roi.unwrap());

        let t1 = tracker.on_scroll_tick(white, w, h, 1120);
        assert!(!t1.lost_track);
        assert!(!t1.is_page_turn);
        assert!(!t1.needs_keyframe);
        assert_eq!(t1.confidence, 1.0);
    }

    #[test]
    fn settle_flushes_small_scroll_strip_and_persists_until_acked() {
        let mut tracker = Tracker::new(test_config());
        let (w, h) = (135, 292);

        let f0 = make_patterned_thumb(w, h, 0);
        let t0 = tracker.on_scroll_tick(f0, w, h, 1000);
        tracker.ack_keyframe(t0.keyframe_roi.unwrap());

        // Küçük kaydırma: 10 küçük piksel = 80 ekran pikseli (< 140 px eşiği)
        let f1 = make_patterned_thumb(w, h, -10);
        let t1 = tracker.on_scroll_tick(f1.clone(), w, h, 1016);
        assert!(!t1.needs_keyframe);

        // 120 ms sonra boşta tick -> yerleşme (settle) tetiklenir
        let t2 = tracker.on_scroll_tick(f1.clone(), w, h, 1136);
        assert!(t2.needs_keyframe);
        let roi = t2.keyframe_roi.unwrap();

        // Kotlin meşgulken bir sonraki tick'te aynı ROI yeniden bildirilmeli
        let t3 = tracker.on_scroll_tick(f1, w, h, 1152);
        assert!(t3.needs_keyframe);

        // Teslim edilince temizlenmeli
        tracker.ack_keyframe(roi);
    }

    #[test]
    fn tracks_vertical_scroll_with_overlay_mask() {
        let mut tracker = Tracker::new(test_config());
        let (w, h) = (135, 292);

        let f0 = make_patterned_thumb(w, h, 0);
        let t0 = tracker.on_scroll_tick(f0, w, h, 1000);
        tracker.ack_keyframe(t0.keyframe_roi.unwrap());

        tracker.record_overlay_masks(
            1000,
            vec![Rect { x: 100.0, y: 400.0, w: 800.0, h: 600.0 }],
        );

        let mut f1 = make_patterned_thumb(w, h, -20);
        for y in 50..125 {
            for x in 12..112 {
                f1[(y * w + x) as usize] = 255;
            }
        }

        let t1 = tracker.on_scroll_tick(f1, w, h, 1016);
        assert!(!t1.is_page_turn);
        assert!(!t1.lost_track);
        assert!(t1.confidence > 0.85, "conf={}", t1.confidence);
        assert!((t1.dy - (-160.0)).abs() < 4.0, "dy={}", t1.dy);
        assert!(t1.needs_keyframe);
    }

    /// Aperiyodik deterministik satır hash'i (periyodik harmonik / screentone cezasını tetiklemez).
    fn row_hash(y: u32) -> u32 {
        let mut v = y.wrapping_mul(2654435761).wrapping_add(12345);
        v ^= v >> 16;
        v = v.wrapping_mul(0x7feb352d);
        v ^= v >> 15;
        v = v.wrapping_mul(0x846ca68b);
        v ^= v >> 16;
        v
    }

    /// Hash tabanlı aperiyodik doku + panel kenarı profili (koyu çizgi / açık oluk); alt-piksel kaydırmalı.
    fn make_subpixel_thumb(w: u32, h: u32, offset_y_thumb: f32) -> Vec<u8> {
        let row_base = |yy: u32| -> f32 {
            match yy {
                40..=42 | 150..=152 | 236..=237 => 10.0,   // panel kenarı (koyu)
                43..=44 | 153..=154 => 235.0,              // panel oluğu (açık)
                _ => 30.0 + (row_hash(yy) % 150) as f32,
            }
        };
        let sample = |sy: f32, x: u32| -> f32 {
            let y0 = sy.floor().max(0.0) as u32;
            let y1 = y0 + 1;
            let frac = sy - sy.floor();
            let col_mod = ((x * 3) % 20) as f32;
            let v0 = (row_base(y0) + col_mod).min(255.0);
            let v1 = (row_base(y1) + col_mod).min(255.0);
            v0 * (1.0 - frac) + v1 * frac
        };
        let mut buf = vec![0u8; (w * h) as usize];
        for y in 0..h {
            let sy = (y as f32 - offset_y_thumb).max(0.0);
            for x in 0..w {
                buf[(y * w + x) as usize] = sample(sy, x).round() as u8;
            }
        }
        buf
    }

    #[test]
    fn slow_scroll_accumulates() {
        let mut tracker = Tracker::new(test_config());
        let (w, h) = (135, 292);

        let f0 = make_subpixel_thumb(w, h, 0.0);
        let t0 = tracker.on_scroll_tick(f0, w, h, 1000);
        tracker.ack_keyframe(t0.keyframe_roi.unwrap());

        // Her tick 2 ekran px (= 0.25 küçük görüntü px), 60 tick => toplam ~120 ekran px.
        // Not (RISK_A): Parabolik alt-piksel enterpolasyonunda pixel-locking yanlılığı oluşursa
        // `cargo test -- --nocapture` çıktısındaki tick dağılımı incelenmelidir.
        let mut total_dy = 0.0f32;
        let mut nonzero_ticks = 0usize;
        for step in 1..=60 {
            let offset_thumb = -(step as f32) * 0.25;
            let fk = make_subpixel_thumb(w, h, offset_thumb);
            let tk = tracker.on_scroll_tick(fk, w, h, 1000 + step * 16);
            assert!(!tk.is_page_turn);
            assert!(!tk.lost_track);
            if tk.dy.abs() > 0.0 {
                nonzero_ticks += 1;
            }
            total_dy += tk.dy;
        }
        eprintln!(
            "slow_scroll_accumulates: total_dy={:.3} (expected -120.0), nonzero_ticks={}/60",
            total_dy, nonzero_ticks
        );
        assert!(
            (total_dy - (-120.0)).abs() <= 8.0,
            "total_dy={} (nonzero_ticks={}/60)",
            total_dy,
            nonzero_ticks
        );
    }

    #[test]
    fn ref_ts_preserves_reference_frame_timestamp_during_subthreshold_drift() {
        let mut tracker = Tracker::new(test_config());
        let (w, h) = (135, 292);

        let f0 = make_patterned_thumb(w, h, 0);
        let t0 = tracker.on_scroll_tick(f0.clone(), w, h, 1000);
        tracker.ack_keyframe(t0.keyframe_roi.unwrap());
        assert_eq!(tracker.ref_ts, 1000);

        // Tek piksel küçük değişim (fine_diff_ratio <= 0.001, != 0): prev_thumb korunur, ref_ts 1000 kalmalı
        let mut f_tiny = f0;
        f_tiny[0] = f_tiny[0].saturating_add(5);
        let _ = tracker.on_scroll_tick(f_tiny, w, h, 1050);
        assert_eq!(tracker.ref_ts, 1000);
    }
}
