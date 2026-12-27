//! Music Mirror: the light shows the sound as it is, like the Audio Visualizer's bars. Each frame the
//! visualizer's bands (bass first) become segment colours straight away: no beats, tempo or song parts
//! are worked out or predicted, so it reacts to whatever plays as fast as the light can show it.

use serde_json::Value;

use super::colours::{along, hex, mix, scale};
use super::lan::Rgb;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Style {
    /// Bass at the bottom, treble at the top, each segment as loud as its band
    Spectrum,
    /// The spectrum twice, out from the middle (bass in the middle)
    Center,
    /// A level meter filling the light with the loudness
    Meter,
    /// A level meter growing out from the middle both ways with the loudness
    CenterMeter,
    /// Three level meters out from the middle, one each for the bass, mids and treble in their own
    /// colours, the shorter ones drawn over the longer so all three show
    CenterLayers,
    /// The whole light one colour: brightness by loudness, colour by where the sound is (bass to treble)
    Glow,
    /// The whole light pulses with the bass only
    Bass,
}

impl Style {
    pub const ALL: [Style; 7] = [
        Style::Spectrum, Style::Center, Style::Meter, Style::CenterMeter, Style::CenterLayers, Style::Glow, Style::Bass,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Style::Spectrum => "spectrum",
            Style::Center => "center",
            Style::Meter => "meter",
            Style::CenterMeter => "center_meter",
            Style::CenterLayers => "center_layers",
            Style::Glow => "glow",
            Style::Bass => "bass",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Style::Spectrum => "Spectrum",
            Style::Center => "Center",
            Style::Meter => "Meter",
            Style::CenterMeter => "Center Meter",
            Style::CenterLayers => "Center Layers",
            Style::Glow => "Glow",
            Style::Bass => "Bass",
        }
    }

    pub fn parse(s: &str) -> Style {
        Style::ALL.into_iter().find(|x| x.key() == s).unwrap_or(Style::Spectrum)
    }
}

/// Bands heard, bass to treble, 40 Hz to 11 kHz: about 1/12 of an octave each (a semitone), as fine as
/// the visualizer's analysis goes in the bass.
pub const BANDS: usize = 96;

/// How the mirror looks, from a Music Mirror key's settings.
#[derive(Debug, Clone)]
pub struct Look {
    pub style: Style,
    /// Multiplies what's heard (0.5..3)
    pub sensitivity: f32,
    /// How fast a segment falls back after a sound (brightness a second, 0.5..8)
    pub fall: f32,
    /// Never darker than this (0..0.5 of full)
    pub floor: f32,
    /// Never brighter than this (0.05..1)
    pub max: f32,
    /// Colours move along the light: times round a minute (0..30)
    pub motion: f32,
    /// Fit quiet and loud songs to the light's whole range
    pub auto_level: bool,
    /// How hard the loudness styles are to max out (0..1): 0 fills at the loudest band, higher needs the
    /// whole sound loud
    pub headroom: f32,
    /// A steady colour under the music so the light never goes dark between sounds
    pub base: Option<Base>,
}

/// The base under the music: one colour, or the mirror's own colours, at a brightness (0..1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Base {
    pub colour: Option<Rgb>,
    pub level: f32,
}

impl Look {
    pub fn from(s: &Value) -> Look {
        let num = |k: &str, d: f64| phosphor_sdk::num(&s[k]).unwrap_or(d) as f32;
        Look {
            style: Style::parse(s["style"].as_str().unwrap_or("")),
            sensitivity: (num("sensitivity", 100.0) / 100.0).clamp(0.5, 3.0),
            fall: match s["fall"].as_str().unwrap_or("") {
                "snappy" => 6.0,
                "smooth" => 1.2,
                _ => 3.0,
            },
            floor: (num("floor", 8.0) / 100.0).clamp(0.0, 0.5),
            max: (num("max", 100.0) / 100.0).clamp(0.05, 1.0),
            motion: num("motion", 4.0).clamp(0.0, 30.0),
            auto_level: s["auto_level"] != false,
            headroom: (num("headroom", 50.0) / 100.0).clamp(0.0, 1.0),
            base: (s["base"] == true).then(|| Base {
                colour: match s["base_colours"].as_str() {
                    Some("custom") => Some(hex(s["base_colour"].as_str().unwrap_or("")).unwrap_or([255, 120, 40])),
                    _ => None,
                },
                level: (num("base_level", 25.0) / 100.0).clamp(0.02, 1.0),
            }),
        }
    }

    /// How many bands to ask the visualizer for: always the finest it's worth (each segment then shows
    /// the loudest of its own slice), whatever the style or number of segments.
    pub fn bands(&self, _n: usize) -> usize {
        BANDS
    }
}

/// The mirror's state between frames.
pub struct Mirror {
    pub look: Look,
    /// What each segment shows now (0..1), after falling
    shown: Vec<f32>,
    /// The loudest lately, for auto level
    peak: f32,
    /// Where the colours have moved to (0..1 round)
    drift: f32,
    /// The loudest lately of the bass, mids and treble each, for Center Layers' auto level
    parts_peak: [f32; 3],
    /// The level after auto level, for the debug panel
    pub level: f32,
}

impl Mirror {
    pub fn new(look: Look) -> Mirror {
        Mirror { look, shown: vec![], peak: 0.3, parts_peak: [0.3; 3], drift: 0.0, level: 0.0 }
    }

    /// Rises at once, falls at the look's rate.
    fn follow(&mut self, want: &[f32], dt: f32) {
        if self.shown.len() != want.len() {
            self.shown = want.to_vec();
            return;
        }
        let fall = self.look.fall * dt;
        for (s, w) in self.shown.iter_mut().zip(want) {
            *s = if *w >= *s { *w } else { (*s - fall).max(*w) };
        }
    }

    /// One frame for `n` segments (bottom first) from the visualizer's bands (bass first, 0..1), `dt` s
    /// after the last, with the colours `stops`.
    pub fn frame(&mut self, bands: &[f32], n: usize, dt: f32, stops: &[Rgb]) -> Vec<Rgb> {
        let n = n.max(1);
        let look = self.look.clone();
        self.drift = (self.drift + dt * look.motion / 60.0).rem_euclid(1.0);
        let loudest = bands.iter().cloned().fold(0.0f32, f32::max);
        // auto level: the loudest lately is "full", falling back slowly (about 6 s) so quiet songs fill too
        self.peak = if look.auto_level { loudest.max(self.peak - 0.12 * dt).max(0.25) } else { 1.0 };
        let fit = |v: f32| (v * look.sensitivity / self.peak).clamp(0.0, 1.0);
        let raw = bands;
        let bands: Vec<f32> = bands.iter().map(|b| fit(*b)).collect();
        let h = look.headroom;
        // the loudness of some bands: with no headroom the loudest of them, with more the more of them
        // must be loud too, and the top of the range is stretched, so only the loudest moments max it out
        let loudness = |b: &[f32]| -> f32 {
            if b.is_empty() {
                return 0.0;
            }
            let top = b.iter().cloned().fold(0.0f32, f32::max);
            let rms = (b.iter().map(|v| v * v).sum::<f32>() / b.len() as f32).sqrt();
            (top + (rms - top) * h).clamp(0.0, 1.0).powf(1.0 + 1.2 * h)
        };
        let overall = loudness(&bands);
        self.level = overall;
        let wrap = look.motion > 0.0;
        let drift = self.drift;
        let colour = |x: f32| along(stops, if wrap { x * 0.999 + drift } else { x }, wrap);
        let bright = |v: f32| look.max * (look.floor + (1.0 - look.floor) * v.clamp(0.0, 1.0).powf(1.4));
        let x_of = |i: usize| if n > 1 { i as f32 / (n - 1) as f32 } else { 0.0 };
        let out = match look.style {
            Style::Spectrum => {
                let want: Vec<f32> = (0..n).map(|i| span(&bands, i as f32 / n as f32, (i + 1) as f32 / n as f32)).collect();
                self.follow(&want, dt);
                (0..n).map(|i| scale(colour(x_of(i)), bright(self.shown[i]))).collect()
            }
            Style::Center => {
                let mid = (n - 1) as f32 / 2.0;
                let d = |i: usize| if n > 1 { (i as f32 - mid).abs() / mid.max(0.5) } else { 0.0 };
                // the middle segment(s) the lowest slice, each step out the next one up
                let steps = n.div_ceil(2) as f32;
                let want: Vec<f32> = (0..n).map(|i| {
                    let k = (i as f32 - mid).abs().floor();
                    span(&bands, k / steps, (k + 1.0) / steps)
                }).collect();
                self.follow(&want, dt);
                (0..n).map(|i| scale(colour(d(i).min(1.0)), bright(self.shown[i]))).collect()
            }
            Style::Meter => {
                self.follow(&[overall], dt);
                let fill = self.shown[0] * n as f32;
                (0..n).map(|i| {
                    let lit = (fill - i as f32).clamp(0.0, 1.0);
                    scale(colour(x_of(i)), bright(lit))
                }).collect()
            }
            Style::CenterMeter => {
                self.follow(&[overall], dt);
                // half the light each way: the middle lights first, the ends last
                let mid = (n - 1) as f32 / 2.0;
                let fill = self.shown[0] * n.div_ceil(2) as f32;
                (0..n).map(|i| {
                    let d = if n > 1 { (i as f32 - mid).abs() / mid.max(0.5) } else { 0.0 };
                    let step = (i as f32 - mid).abs().floor();
                    let lit = (fill - step).clamp(0.0, 1.0);
                    scale(colour(d.min(1.0)), bright(lit))
                }).collect()
            }
            Style::CenterLayers => {
                // the bass, mids and treble: the loudest band in each (bass the lowest quarter, treble the top
                // third), each fitted to its own loudest lately so the quieter treble still fills the light
                let len = raw.len();
                let part = |a: usize, b: usize| raw[a.min(len)..b.min(len)].iter().cloned().fold(0.0f32, f32::max);
                let slice = |a: usize, b: usize| &raw[a.min(len)..b.min(len)];
                let q = (len / 4).max(1);
                let t = len - len / 3;
                let heard = [part(0, q), part(q, t), part(t, len)];
                let mut want = [0.0f32; 3];
                for k in 0..3 {
                    self.parts_peak[k] = if look.auto_level { heard[k].max(self.parts_peak[k] - 0.12 * dt).max(0.2) } else { 1.0 };
                    let (a, b) = [(0, q), (q, t), (t, len)][k];
                    let fitted: Vec<f32> = slice(a, b).iter().map(|v| (v * look.sensitivity / self.parts_peak[k]).clamp(0.0, 1.0)).collect();
                    want[k] = loudness(&fitted);
                }
                self.follow(&want, dt);
                let levels = n.div_ceil(2) as f32;
                let mid = (n - 1) as f32 / 2.0;
                // the longest first, so the shorter ones sit inside it
                let mut order = [0usize, 1, 2];
                order.sort_by(|a, b| self.shown[*b].total_cmp(&self.shown[*a]));
                let hues = [colour(0.0), colour(0.5), colour(1.0)];
                (0..n).map(|i| {
                    let step = (i as f32 - mid).abs().floor();
                    let mut out = scale(hues[order[0]], bright(0.0));
                    for k in order {
                        let lit = (self.shown[k] * levels - step).clamp(0.0, 1.0);
                        // blend in by how lit, so an inner layer's edge doesn't dim the one under it
                        out = mix(out, scale(hues[k], bright(1.0)), lit);
                    }
                    out
                }).collect()
            }
            Style::Glow => {
                // where the sound is: 0 all bass, 1 all treble
                let total: f32 = bands.iter().sum();
                let centre = if total > 0.01 && bands.len() > 1 {
                    bands.iter().enumerate().map(|(i, b)| i as f32 * b).sum::<f32>() / total / (bands.len() - 1) as f32
                } else {
                    0.0
                };
                self.follow(&[overall], dt);
                vec![scale(colour((centre * 1.6 - 0.2).clamp(0.0, 1.0)), bright(self.shown[0])); n]
            }
            Style::Bass => {
                let k = (bands.len() / 4).max(1);
                let bass = loudness(&bands[..k.min(bands.len())]);
                self.follow(&[bass], dt);
                vec![scale(colour(0.0), bright(self.shown[0])); n]
            }
        };
        match look.base {
            // the music on top of the base: each colour channel the brighter of the two
            Some(base) => out.into_iter().enumerate().map(|(i, c)| {
                let b = scale(base.colour.unwrap_or_else(|| colour(x_of(i))), look.max * base.level);
                [c[0].max(b[0]), c[1].max(b[1]), c[2].max(b[2])]
            }).collect(),
            None => out,
        }
    }
}

/// The loudest band from `a` to `b` (0..1, bass to treble), so nothing between two segments is missed; a
/// slice narrower than a band reads the band it falls in.
fn span(bands: &[f32], a: f32, b: f32) -> f32 {
    let n = bands.len();
    if n == 0 {
        return 0.0;
    }
    let lo = ((a.clamp(0.0, 1.0) * n as f32).floor() as usize).min(n - 1);
    let hi = ((b.clamp(0.0, 1.0) * n as f32).ceil() as usize).clamp(lo + 1, n);
    bands[lo..hi].iter().cloned().fold(0.0f32, f32::max)
}
