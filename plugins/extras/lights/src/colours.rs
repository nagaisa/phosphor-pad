//! Colours: themes along the light, gradients, and the colours of a music cover.

use super::lan::Rgb;

pub fn hex(s: &str) -> Option<Rgb> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    let n = u32::from_str_radix(s, 16).ok()?;
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

pub fn to_hex(c: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

/// Hue 0..360, saturation and value 0..1.
pub fn hsv(h: f32, s: f32, v: f32) -> Rgb {
    let h = h.rem_euclid(360.0) / 60.0;
    let c = v * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    [r, g, b].map(|u| ((u + m) * 255.0).round().clamp(0.0, 255.0) as u8)
}

pub fn to_hsv(c: Rgb) -> (f32, f32, f32) {
    let [r, g, b] = c.map(|u| u as f32 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (h, if max == 0.0 { 0.0 } else { d / max }, max)
}

pub fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    [0, 1, 2].map(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t).round() as u8)
}

pub fn scale(c: Rgb, k: f32) -> Rgb {
    c.map(|u| (u as f32 * k.clamp(0.0, 1.0)).round() as u8)
}

/// Colour stops along the light (bottom first), for a theme's name. `accent`: the phosphor colour;
/// `cover`: the cover's colours if wanted and known.
pub fn theme(name: &str, accent: Rgb, cover: Option<&[Rgb]>, custom: Rgb) -> Vec<Rgb> {
    match name {
        "sunset" => vec![[255, 60, 0], [255, 0, 90], [120, 0, 255]],
        "ocean" => vec![[0, 40, 255], [0, 170, 255], [0, 255, 170]],
        "aurora" => vec![[0, 255, 120], [0, 200, 255], [170, 0, 255]],
        "fire" => vec![[255, 0, 0], [255, 80, 0], [255, 190, 0]],
        "candy" => vec![[255, 0, 160], [160, 60, 255], [0, 200, 255]],
        // Kasane Teto: crimson to a soft pink
        "teto" => vec![[255, 0, 36], [255, 30, 80], [255, 120, 150]],
        "rainbow" => (0..7).map(|i| hsv(i as f32 * 50.0, 1.0, 1.0)).collect(),
        "custom" => vec![custom],
        "cover" => match cover {
            Some(c) if !c.is_empty() => c.to_vec(),
            _ => vec![accent, mix(accent, [255, 255, 255], 0.5)],
        },
        _ => vec![mix(accent, [0, 0, 0], 0.4), accent, mix(accent, [255, 255, 255], 0.45)],
    }
}

/// The colour at `x` (0..1, wrapping when `wrap`) along stops.
pub fn along(stops: &[Rgb], x: f32, wrap: bool) -> Rgb {
    match stops.len() {
        0 => [0, 0, 0],
        1 => stops[0],
        n => {
            let (span, x) = if wrap { (n as f32, x.rem_euclid(1.0) * n as f32) } else { ((n - 1) as f32, x.clamp(0.0, 1.0) * (n - 1) as f32) };
            let i = (x.floor() as usize).min(span as usize - if wrap { 1 } else { 0 }).min(n - 1);
            let j = if wrap { (i + 1) % n } else { (i + 1).min(n - 1) };
            mix(stops[i], stops[j], x - i as f32)
        }
    }
}

/// `n` segments of a gradient through `stops`, moved along by `shift` (0..1 is once round).
pub fn gradient(stops: &[Rgb], n: usize, shift: f32) -> Vec<Rgb> {
    let moving = shift != 0.0;
    (0..n).map(|i| {
        let x = if n > 1 { i as f32 / (n - 1) as f32 } else { 0.0 };
        if moving { along(stops, x * 0.999 + shift, true) } else { along(stops, x, false) }
    }).collect()
}

/// The main colours of a cover picture, strongest first (bright and saturated, up to 6). None if it
/// has no colour to speak of (black and white) or isn't a picture.
pub fn cover_colours(bytes: &[u8]) -> Option<Vec<Rgb>> {
    let img = image::load_from_memory(bytes).ok()?.thumbnail_exact(24, 24).to_rgb8();
    // twelve hue slices: how much colour each has, and the colour's average
    let mut slices = [(0f32, [0f32; 3]); 12];
    for p in img.pixels() {
        let (h, s, v) = to_hsv(p.0);
        if s < 0.25 || v < 0.2 {
            continue; // grey, white and black don't count
        }
        let w = s * v;
        let k = ((h / 30.0) as usize) % 12;
        slices[k].0 += w;
        for i in 0..3 {
            slices[k].1[i] += p.0[i] as f32 * w;
        }
    }
    let total: f32 = slices.iter().map(|s| s.0).sum();
    if total < 8.0 {
        return None;
    }
    let mut order: Vec<usize> = (0..12).filter(|k| slices[*k].0 > total * 0.04).collect();
    order.sort_by(|a, b| slices[*b].0.total_cmp(&slices[*a].0));
    let mut out: Vec<Rgb> = vec![];
    for k in order {
        let (w, sum) = slices[k];
        let avg = sum.map(|u| (u / w).round().clamp(0.0, 255.0) as u8);
        // bright and clear on the light
        let (h, s, _) = to_hsv(avg);
        let c = hsv(h, s.max(0.65), 1.0);
        if out.iter().all(|o| (to_hsv(*o).0 - h).abs().min(360.0 - (to_hsv(*o).0 - h).abs()) > 20.0) {
            out.push(c);
        }
        if out.len() == 6 {
            break;
        }
    }
    (!out.is_empty()).then_some(out)
}
