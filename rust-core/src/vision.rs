//! Bölge tespiti, OCR arayüzü, arka plan sınıflandırma, maskeleme ve kırpıntı özeti (SPEC.md §4–§5, §8).
//!
//! Model tabanlı tespit/OCR (ONNX Runtime) henüz bağlanmadı: model seçimi SPEC §13'te açık.
//! Şimdilik `TextDetector` / `OcrEngine` arayüzleri ve ardışık düzeni çalıştırmak için basit bir
//! sezgisel balon bulucu (`HeuristicBubbleDetector`) var; kalitesi yalnızca hat kurulumu içindir.

use crate::{Background, Lang, Rect, RegionKind, WritingDir};

#[derive(Clone, Debug)]
pub struct Detection {
    /// ROI yerel piksel koordinatı.
    pub rect: Rect,
    pub kind: RegionKind,
    pub writing_dir: WritingDir,
    /// ROI kenarına değiyorsa balon şeritte bölünmüş olabilir.
    pub clipped: bool,
}

#[derive(Clone, Debug)]
pub struct OcrOutput {
    pub text: String,
    pub lang: Lang,
    pub confidence: f32,
}

pub trait TextDetector: Send + Sync {
    fn detect(&self, rgba: &[u8], w: u32, h: u32) -> Vec<Detection>;
}

pub trait OcrEngine: Send + Sync {
    fn recognize(&self, rgba: &[u8], w: u32, h: u32, rect: Rect, dir: WritingDir) -> OcrOutput;
}

/// OCR modeli bağlanana kadar boş metin döner (bölge oluşturulmaz).
pub struct NoopOcr;

impl OcrEngine for NoopOcr {
    fn recognize(&self, _rgba: &[u8], _w: u32, _h: u32, _rect: Rect, _dir: WritingDir) -> OcrOutput {
        OcrOutput { text: String::new(), lang: Lang::Ja, confidence: 0.0 }
    }
}

/// Yazı sistemine göre kaba dil tahmini (`auto` kaynak dil için, SPEC §1).
pub fn guess_lang(text: &str) -> Lang {
    if text.chars().any(|c| matches!(c, '\u{3040}'..='\u{30FF}' | '\u{4E00}'..='\u{9FFF}')) {
        Lang::Ja
    } else {
        Lang::En
    }
}

fn lum(r: u8, g: u8, b: u8) -> u32 {
    (77 * r as u32 + 150 * g as u32 + 29 * b as u32) >> 8
}

/// Verilen dikdörtgenleri (ROI yerel) düz griyle boyar; overlay'imizi görmemek için (SPEC §4.2).
pub fn blank_rects(rgba: &mut [u8], w: u32, h: u32, rects: &[Rect], value: u8) {
    let (wi, hi) = (w as i32, h as i32);
    if rgba.len() != (w as usize) * (h as usize) * 4 {
        return;
    }
    for r in rects {
        let x0 = (r.x.floor() as i32).clamp(0, wi);
        let y0 = (r.y.floor() as i32).clamp(0, hi);
        let x1 = ((r.x + r.w).ceil() as i32).clamp(0, wi);
        let y1 = ((r.y + r.h).ceil() as i32).clamp(0, hi);
        for y in y0..y1 {
            for x in x0..x1 {
                let i = ((y * wi + x) * 4) as usize;
                rgba[i] = value;
                rgba[i + 1] = value;
                rgba[i + 2] = value;
                rgba[i + 3] = 255;
            }
        }
    }
}

/// 24x24 örneklemeli, hafif gürültüye dayanıklı FNV-1a özeti (önbellek anahtarı, SPEC §7).
pub fn crop_hash(rgba: &[u8], w: u32, h: u32, rect: Rect) -> u64 {
    const N: usize = 24;
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    if w == 0 || h == 0 || rgba.len() != (w as usize) * (h as usize) * 4 {
        return hash;
    }
    for j in 0..N {
        for i in 0..N {
            let fx = rect.x + (i as f32 + 0.5) * rect.w / N as f32;
            let fy = rect.y + (j as f32 + 0.5) * rect.h / N as f32;
            let x = (fx as i32).clamp(0, w as i32 - 1) as usize;
            let y = (fy as i32).clamp(0, h as i32 - 1) as usize;
            let idx = (y * w as usize + x) * 4;
            let l = (lum(rgba[idx], rgba[idx + 1], rgba[idx + 2]) >> 2) as u8;
            hash ^= l as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    hash
}

/// Bölge kenar şeridinden arka planı sınıflandırır: düz / gradyan / dokulu (SPEC §5.1, §5.4).
pub fn classify_background(rgba: &[u8], w: u32, h: u32, rect: Rect) -> Background {
    struct S {
        x: f32,
        y: f32,
        l: f32,
        r: u8,
        g: u8,
        b: u8,
    }
    let white = Background::Flat { rgb: 0xFFFFFF };
    let (wi, hi) = (w as i32, h as i32);
    if wi == 0 || hi == 0 || rgba.len() != (w as usize) * (h as usize) * 4 {
        return white;
    }
    let x0 = (rect.x as i32).clamp(0, wi - 1);
    let y0 = (rect.y as i32).clamp(0, hi - 1);
    let x1 = ((rect.x + rect.w) as i32).clamp(x0 + 1, wi);
    let y1 = ((rect.y + rect.h) as i32).clamp(y0 + 1, hi);
    let rw = x1 - x0;
    let rh = y1 - y0;
    let band = (rw.min(rh) / 10).max(2);
    let inset = 1;

    let mut samples: Vec<S> = Vec::new();
    for y in y0..y1 {
        for x in x0..x1 {
            let d = (x - x0).min(x1 - 1 - x).min(y - y0).min(y1 - 1 - y);
            if d < inset || d >= inset + band {
                continue;
            }
            let i = ((y * wi + x) * 4) as usize;
            let (r, g, b) = (rgba[i], rgba[i + 1], rgba[i + 2]);
            samples.push(S { x: (x - x0) as f32, y: (y - y0) as f32, l: lum(r, g, b) as f32, r, g, b });
        }
    }
    if samples.len() < 16 {
        return white;
    }

    let mut ls: Vec<f32> = samples.iter().map(|s| s.l).collect();
    ls.sort_by(|a, b| a.total_cmp(b));
    let med = ls[ls.len() / 2];
    let inliers: Vec<&S> = samples.iter().filter(|s| (s.l - med).abs() <= 10.0).collect();
    if inliers.len() as f32 / samples.len() as f32 >= 0.9 {
        let n = inliers.len() as u32;
        let (sr, sg, sb) = inliers
            .iter()
            .fold((0u32, 0u32, 0u32), |a, s| (a.0 + s.r as u32, a.1 + s.g as u32, a.2 + s.b as u32));
        return Background::Flat { rgb: ((sr / n) << 16) | ((sg / n) << 8) | (sb / n) };
    }

    // En küçük kareler: l ≈ a + b*x + c*y
    let n = samples.len() as f32;
    let mx = samples.iter().map(|s| s.x).sum::<f32>() / n;
    let my = samples.iter().map(|s| s.y).sum::<f32>() / n;
    let ml = samples.iter().map(|s| s.l).sum::<f32>() / n;
    let (mut sxx, mut syy, mut sxy, mut sxl, mut syl) = (0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for s in &samples {
        let dx = s.x - mx;
        let dy = s.y - my;
        let dl = s.l - ml;
        sxx += dx * dx;
        syy += dy * dy;
        sxy += dx * dy;
        sxl += dx * dl;
        syl += dy * dl;
    }
    let det = sxx * syy - sxy * sxy;
    if det.abs() > 1e-3 {
        let b = (sxl * syy - syl * sxy) / det;
        let c = (syl * sxx - sxl * sxy) / det;
        let mut res = 0.0f32;
        for s in &samples {
            let pred = ml + b * (s.x - mx) + c * (s.y - my);
            res += (s.l - pred) * (s.l - pred);
        }
        let rstd = (res / n).sqrt();
        let span = b.abs() * rw as f32 + c.abs() * rh as f32;
        if rstd <= 8.0 && span >= 12.0 {
            return Background::Gradient;
        }
    }
    Background::Textured
}

/// Parlak bağlı bileşenlerden balon adayı çıkarır (yalnızca hat kurulumu için).
pub struct HeuristicBubbleDetector {
    pub bright_min: u8,
    pub dark_max: u8,
    pub min_side_px: u32,
    pub max_area_frac: f32,
    pub min_fill: f32,
    pub min_ink: f32,
    pub max_ink: f32,
    pub min_dark_px: u32,
}

impl Default for HeuristicBubbleDetector {
    fn default() -> Self {
        Self {
            bright_min: 215,
            dark_max: 100,
            min_side_px: 40,
            max_area_frac: 0.6,
            min_fill: 0.45,
            min_ink: 0.01,
            max_ink: 0.40,
            min_dark_px: 12,
        }
    }
}

impl TextDetector for HeuristicBubbleDetector {
    fn detect(&self, rgba: &[u8], w: u32, h: u32) -> Vec<Detection> {
        let (w, h) = (w as usize, h as usize);
        if w < 8 || h < 8 || rgba.len() != w * h * 4 {
            return Vec::new();
        }
        // Yarı çözünürlükte gri
        let hw = w / 2;
        let hh = h / 2;
        let mut gray = vec![0u8; hw * hh];
        for y in 0..hh {
            for x in 0..hw {
                let mut sum = 0u32;
                for dy in 0..2 {
                    for dx in 0..2 {
                        let i = ((2 * y + dy) * w + (2 * x + dx)) * 4;
                        sum += lum(rgba[i], rgba[i + 1], rgba[i + 2]);
                    }
                }
                gray[y * hw + x] = (sum / 4) as u8;
            }
        }
        // Koyu piksel integral görüntüsü
        let iw = hw + 1;
        let mut integral = vec![0u32; iw * (hh + 1)];
        for y in 0..hh {
            let mut row = 0u32;
            for x in 0..hw {
                if gray[y * hw + x] < self.dark_max {
                    row += 1;
                }
                integral[(y + 1) * iw + (x + 1)] = integral[y * iw + (x + 1)] + row;
            }
        }
        let dark_in = |x0: usize, y0: usize, x1: usize, y1: usize| -> u32 {
            integral[y1 * iw + x1] + integral[y0 * iw + x0] - integral[y0 * iw + x1] - integral[y1 * iw + x0]
        };

        let min_side = ((self.min_side_px / 2) as usize).max(4);
        let n = hw * hh;
        let mut label = vec![0u32; n];
        let mut next = 0u32;
        let mut stack: Vec<usize> = Vec::new();
        let mut out: Vec<Detection> = Vec::new();

        for start in 0..n {
            if gray[start] < self.bright_min || label[start] != 0 {
                continue;
            }
            next += 1;
            label[start] = next;
            stack.clear();
            stack.push(start);
            let (mut x0, mut y0, mut x1, mut y1) = (start % hw, start / hw, start % hw, start / hw);
            let mut area = 0usize;
            while let Some(p) = stack.pop() {
                area += 1;
                let px = p % hw;
                let py = p / hw;
                x0 = x0.min(px);
                y0 = y0.min(py);
                x1 = x1.max(px);
                y1 = y1.max(py);
                if px > 0 {
                    let q = p - 1;
                    if gray[q] >= self.bright_min && label[q] == 0 {
                        label[q] = next;
                        stack.push(q);
                    }
                }
                if px + 1 < hw {
                    let q = p + 1;
                    if gray[q] >= self.bright_min && label[q] == 0 {
                        label[q] = next;
                        stack.push(q);
                    }
                }
                if py > 0 {
                    let q = p - hw;
                    if gray[q] >= self.bright_min && label[q] == 0 {
                        label[q] = next;
                        stack.push(q);
                    }
                }
                if py + 1 < hh {
                    let q = p + hw;
                    if gray[q] >= self.bright_min && label[q] == 0 {
                        label[q] = next;
                        stack.push(q);
                    }
                }
            }

            let bw = x1 - x0 + 1;
            let bh = y1 - y0 + 1;
            if bw < min_side || bh < min_side {
                continue;
            }
            let bbox_area = (bw * bh) as f32;
            if bbox_area > self.max_area_frac * n as f32 {
                continue;
            }
            if (area as f32) / bbox_area < self.min_fill {
                continue;
            }
            let dark = dark_in(x0, y0, x1 + 1, y1 + 1);
            let ink = dark as f32 / bbox_area;
            if dark < self.min_dark_px || ink < self.min_ink || ink > self.max_ink {
                continue;
            }
            let clipped = x0 == 0 || y0 == 0 || x1 + 1 == hw || y1 + 1 == hh;
            let writing_dir = if bh as f32 > 1.6 * bw as f32 { WritingDir::Vertical } else { WritingDir::Horizontal };
            out.push(Detection {
                rect: Rect { x: (x0 * 2) as f32, y: (y0 * 2) as f32, w: (bw * 2) as f32, h: (bh * 2) as f32 },
                kind: RegionKind::Bubble,
                writing_dir,
                clipped,
            });
        }
        out.sort_by(|a, b| a.rect.y.total_cmp(&b.rect.y));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(w: usize, h: usize, f: impl Fn(usize, usize) -> u8) -> Vec<u8> {
        let mut v = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let g = f(x, y);
                let i = (y * w + x) * 4;
                v[i] = g;
                v[i + 1] = g;
                v[i + 2] = g;
                v[i + 3] = 255;
            }
        }
        v
    }

    #[test]
    fn detects_white_bubble_with_text_block() {
        let img = image(400, 300, |x, y| {
            if (120..220).contains(&x) && (100..130).contains(&y) {
                20
            } else if (60..300).contains(&x) && (50..200).contains(&y) {
                255
            } else {
                120
            }
        });
        let dets = HeuristicBubbleDetector::default().detect(&img, 400, 300);
        assert_eq!(dets.len(), 1);
        let r = dets[0].rect;
        assert!((r.x - 60.0).abs() <= 4.0 && (r.y - 50.0).abs() <= 4.0, "{:?}", r);
        assert!((r.w - 240.0).abs() <= 4.0 && (r.h - 150.0).abs() <= 4.0, "{:?}", r);
        assert!(!dets[0].clipped);
    }

    #[test]
    fn plain_white_page_is_not_a_bubble() {
        let img = image(400, 300, |_, _| 255);
        assert!(HeuristicBubbleDetector::default().detect(&img, 400, 300).is_empty());
    }

    #[test]
    fn classifies_flat_gradient_textured() {
        let rect = Rect { x: 0.0, y: 0.0, w: 200.0, h: 100.0 };
        let flat = image(200, 100, |_, _| 250);
        assert!(matches!(classify_background(&flat, 200, 100, rect), Background::Flat { .. }));
        let grad = image(200, 100, |x, _| (120 + x * 135 / 200) as u8);
        assert_eq!(classify_background(&grad, 200, 100, rect), Background::Gradient);
        let tex = image(200, 100, |x, y| if (x / 2 + y / 2) % 2 == 0 { 40 } else { 220 });
        assert_eq!(classify_background(&tex, 200, 100, rect), Background::Textured);
    }

    #[test]
    fn blank_rects_and_crop_hash() {
        let mut img = image(100, 100, |_, _| 255);
        let rect = Rect { x: 10.0, y: 10.0, w: 50.0, h: 50.0 };
        let h1 = crop_hash(&img, 100, 100, rect);
        assert_eq!(h1, crop_hash(&img, 100, 100, rect));
        blank_rects(&mut img, 100, 100, &[rect], 128);
        assert_eq!(img[(20 * 100 + 20) * 4], 128);
        assert_ne!(h1, crop_hash(&img, 100, 100, rect));
    }

    #[test]
    fn guesses_language_by_script() {
        assert_eq!(guess_lang("こんにちは"), Lang::Ja);
        assert_eq!(guess_lang("Hello there"), Lang::En);
    }
}
