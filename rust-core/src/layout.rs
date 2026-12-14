//! Çeviri metnini bölgeye sığdırma (SPEC.md §8).
//! Türkçe karakter genişlik sınıflarına göre tahmini yerleşim; gerçek yazı tipi ölçümü
//! Kotlin tarafında (`Paint.measureText`) yapılınca bu modül çekirdek tarafı yedek/ön-hesap olur.

use crate::TextStyle;

/// SPEC §8: CI ve yazı tipi doğrulamasında zorunlu Türkçe karakter kümesi.
pub const REQUIRED_TR_CHARS: &str = "çğıİöşüÇĞIİÖŞÜ";

const LINE_H_EM: f32 = 1.15;
const PADDING_FRAC: f32 = 0.08;

/// Döner: (yazı boyutu px, satırlar). `max_px`'ten başlar, sığana kadar küçültür, `min_px`'te durur.
pub fn fit_text(text: &str, box_w: f32, box_h: f32, min_px: f32, max_px: f32) -> (f32, Vec<String>) {
    fit_text_styled(text, box_w, box_h, min_px, max_px, TextStyle::Normal)
}

/// Konuşma stiline (`Shout` daha geniş glifler vb.) göre metni kutuya sığdırır.
pub fn fit_text_styled(
    text: &str,
    box_w: f32,
    box_h: f32,
    min_px: f32,
    max_px: f32,
    style: TextStyle,
) -> (f32, Vec<String>) {
    let w = (box_w * (1.0 - 2.0 * PADDING_FRAC)).max(1.0);
    let h = (box_h * (1.0 - 2.0 * PADDING_FRAC)).max(1.0);
    let style_scale = match style {
        TextStyle::Normal => 1.0,
        TextStyle::Shout => 1.08,
        TextStyle::Narration => 0.98,
        TextStyle::Handwritten => 1.02,
    };
    let mut size = max_px.max(min_px);
    loop {
        let lines = wrap(text, w, size * style_scale);
        let needed = lines.len() as f32 * size * LINE_H_EM;
        if needed <= h || size <= min_px {
            return (size, lines);
        }
        size = (size - 1.0).max(min_px);
    }
}

fn char_width_em(c: char) -> f32 {
    match c {
        ' ' => 0.28,
        'i' | 'ı' | 'l' | '1' | '.' | ',' | ':' | ';' | '!' | '\'' | '|' => 0.30,
        'İ' | 'I' | 'f' | 'j' | 'r' | 't' | '-' | '(' | ')' => 0.40,
        'W' | 'M' | 'w' | 'm' | 'G' | 'O' | 'Ö' | 'Q' | 'D' | 'Ü' | 'Ş' | 'Ç' | 'Ğ' => 0.66,
        c if c.is_uppercase() => 0.60,
        _ => 0.52,
    }
}

fn word_width_px(word: &str, eff_size: f32) -> f32 {
    word.chars().map(char_width_em).sum::<f32>() * eff_size
}

fn wrap(text: &str, width: f32, eff_size: f32) -> Vec<String> {
    let space_w = char_width_em(' ') * eff_size;
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut cur_w = 0.0f32;

    for word in text.split_whitespace() {
        let ww = word_width_px(word, eff_size);
        if ww > width {
            if !cur.is_empty() {
                lines.push(std::mem::take(&mut cur));
                cur_w = 0.0;
            }
            for ch in word.chars() {
                let cw = char_width_em(ch) * eff_size;
                if !cur.is_empty() && cur_w + cw > width {
                    lines.push(std::mem::take(&mut cur));
                    cur_w = 0.0;
                }
                cur.push(ch);
                cur_w += cw;
            }
            continue;
        }

        let need_w = if cur.is_empty() { ww } else { cur_w + space_w + ww };
        if need_w > width && !cur.is_empty() {
            lines.push(std::mem::take(&mut cur));
            cur.push_str(word);
            cur_w = ww;
        } else {
            if !cur.is_empty() {
                cur.push(' ');
            }
            cur.push_str(word);
            cur_w = need_w;
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_text_keeps_max_size() {
        let (size, lines) = fit_text("Merhaba", 400.0, 200.0, 14.0, 48.0);
        assert_eq!(size, 48.0);
        assert_eq!(lines, vec!["Merhaba".to_string()]);
    }

    #[test]
    fn long_text_shrinks_and_fits_height() {
        let text = "Bu oldukça uzun bir cümle ve balona sığması için küçülmesi gerekiyor değil mi";
        let (size, lines) = fit_text(text, 220.0, 120.0, 14.0, 48.0);
        assert!(size < 48.0);
        let needed = lines.len() as f32 * size * LINE_H_EM;
        assert!(needed <= 120.0 * (1.0 - 2.0 * PADDING_FRAC) + 0.01 || size <= 14.0);
    }

    #[test]
    fn very_long_word_is_split() {
        let (_, lines) = fit_text("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", 100.0, 400.0, 20.0, 20.0);
        assert!(lines.len() > 1);
    }

    #[test]
    fn turkish_pangram_wraps_cleanly() {
        let (size, lines) = fit_text_styled(
            "Pijamalı hasta yağız şoföre çabucak güvendi İSTANBUL",
            180.0,
            140.0,
            12.0,
            32.0,
            TextStyle::Shout,
        );
        assert!(!lines.is_empty());
        assert!(size >= 12.0);
    }
}
