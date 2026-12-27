use serde_json::json;

use super::colours::*;
use super::lan::*;
use super::mirror::*;

fn look(s: serde_json::Value) -> Look {
    Look::from(&s)
}

fn brightness(c: Rgb) -> f32 {
    *c.iter().max().unwrap() as f32 / 255.0
}

#[test]
fn packets() {
    assert_eq!(stream_switch(true), vec![0xBB, 0x00, 0x01, 0xB1, 0x01, 0x0A]);
    assert_eq!(stream_switch(false), vec![0xBB, 0x00, 0x01, 0xB1, 0x00, 0x0B]);
    let f = stream_frame(&[[1, 2, 3], [4, 5, 6]], false);
    assert_eq!(&f[..6], &[0xBB, 0x00, 0x08, 0xB0, 0x00, 0x02]);
    assert_eq!(f.iter().fold(0u8, |a, b| a ^ b), 0, "the checksum makes the whole packet XOR to 0");
    assert_eq!(stream_frame(&vec![[0; 3]; 300], true)[5], 255, "at most 255 segments");
    assert_eq!(pt(&stream_switch(true))["pt"], "uwABsQEK");
    assert_eq!(describe("razer", &pt(&stream_frame(&[[9, 8, 7]; 4], false))), "4 segments, first rgb [9, 8, 7]");
    assert_eq!(describe("colorwc", &colour_data(None, 2700)), "white 2700K");
    assert_eq!(colour_data(Some([1, 2, 3]), 2700)["colorTemInKelvin"], 0);
    let st = Status::parse(&json!({"onOff": 1, "brightness": 40, "color": {"r": 0, "g": 0, "b": 0}, "colorTemInKelvin": 3000})).unwrap();
    assert!(st.on && st.brightness == 40 && st.white());
    assert!(Status::parse(&json!({})).is_none());
}

#[test]
fn colours_along_the_light() {
    assert_eq!(hex("#FF8000"), Some([255, 128, 0]));
    assert_eq!(to_hex([255, 128, 0]), "#ff8000");
    assert_eq!(hsv(0.0, 1.0, 1.0), [255, 0, 0]);
    assert_eq!(hsv(240.0, 1.0, 1.0), [0, 0, 255]);
    let g = gradient(&[[255, 0, 0], [0, 0, 255]], 5, 0.0);
    assert_eq!(g[0], [255, 0, 0]);
    assert_eq!(g[4], [0, 0, 255]);
    assert!(g[2][0] > 100 && g[2][2] > 100, "the middle is between: {:?}", g[2]);
    // flowing: the colours move along and come round again
    let a = gradient(&[[255, 0, 0], [0, 0, 255]], 6, 0.25);
    let b = gradient(&[[255, 0, 0], [0, 0, 255]], 6, 1.25);
    assert_eq!(a, b);
    assert_ne!(a, gradient(&[[255, 0, 0], [0, 0, 255]], 6, 0.0));
    for name in ["phosphor", "sunset", "ocean", "aurora", "fire", "candy", "teto", "rainbow", "cover", "custom"] {
        assert!(!theme(name, [0, 255, 100], None, [1, 2, 3]).is_empty(), "{name}");
    }
    assert_eq!(theme("cover", [0, 0, 0], Some(&[[9, 9, 9]]), [0, 0, 0]), vec![[9, 9, 9]]);
}

#[test]
fn cover_colours_from_a_picture() {
    use std::io::Cursor;
    let png = |f: &dyn Fn(u32, u32) -> Rgb| {
        let img = image::RgbImage::from_fn(48, 48, |x, y| image::Rgb(f(x, y)));
        let mut out = Cursor::new(vec![]);
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    };
    // mostly red, some blue, and grey that doesn't count
    let c = cover_colours(&png(&|x, y| if y < 8 { [128, 128, 128] } else if x < 32 { [180, 20, 20] } else { [20, 40, 180] })).unwrap();
    assert_eq!(c.len(), 2, "{c:?}");
    assert!(c[0][0] == 255 && c[0][2] < 80, "red first, at full brightness: {c:?}");
    assert!(c[1][2] == 255 && c[1][0] < 100, "then blue: {c:?}");
    assert!(cover_colours(&png(&|x, _| [x as u8 * 5; 3])).is_none(), "black and white: no colours");
    assert!(cover_colours(b"not a picture").is_none());
}

/// Bands (bass first) for a sound with this much bass, middle and treble.
fn sound(bass: f32, mid: f32, treble: f32, n: usize) -> Vec<f32> {
    (0..n).map(|i| {
        let x = i as f32 / (n - 1) as f32;
        bass * (1.0 - x * 2.0).max(0.0) + mid * (1.0 - (x - 0.5).abs() * 2.0) + treble * (x * 2.0 - 1.0).max(0.0)
    }).collect()
}

#[test]
fn spectrum_shows_the_sound_where_it_is() {
    let mut m = Mirror::new(look(json!({"style": "spectrum", "auto_level": false, "motion": 0})));
    let stops = [[255, 255, 255]];
    let n = 12;
    // bass: the bottom bright, the top near the floor
    let f = m.frame(&sound(1.0, 0.0, 0.0, m.look.bands(n)), n, 1.0 / 30.0, &stops);
    assert!(brightness(f[0]) > 0.9 && brightness(f[n - 1]) < 0.15, "{f:?}");
    // straight away to treble: the top lights at once (no waiting for a beat), the bottom falls back
    let f = m.frame(&sound(0.0, 0.0, 1.0, m.look.bands(n)), n, 1.0 / 30.0, &stops);
    assert!(brightness(f[n - 1]) > 0.9, "rises at once: {f:?}");
    assert!(brightness(f[0]) > 0.5, "falls back gradually, not cut: {f:?}");
    for _ in 0..30 {
        m.frame(&sound(0.0, 0.0, 1.0, m.look.bands(n)), n, 1.0 / 30.0, &stops);
    }
    let f = m.frame(&sound(0.0, 0.0, 1.0, m.look.bands(n)), n, 1.0 / 30.0, &stops);
    assert!(brightness(f[0]) < 0.15, "within a second it's down: {f:?}");
    // silence: never below the floor (8%)
    for _ in 0..60 {
        m.frame(&vec![0.0; m.look.bands(n)], n, 1.0 / 30.0, &stops);
    }
    let f = m.frame(&vec![0.0; m.look.bands(n)], n, 1.0 / 30.0, &stops);
    assert!(f.iter().all(|c| (0.06..0.12).contains(&brightness(*c))), "{f:?}");
}

#[test]
fn every_style_follows_the_loudness() {
    for style in Style::ALL {
        let mut m = Mirror::new(look(json!({"style": style.key(), "motion": 0})));
        let n = 10;
        let stops = theme("sunset", [0, 255, 0], None, [0, 0, 0]);
        let mean = |f: &[Rgb]| f.iter().map(|c| brightness(*c)).sum::<f32>() / f.len() as f32;
        let mut quiet = 0.0;
        for _ in 0..40 {
            let f = m.frame(&sound(0.05, 0.05, 0.02, m.look.bands(n)), n, 1.0 / 30.0, &stops);
            assert_eq!(f.len(), n);
            quiet = mean(&f);
        }
        let loud = mean(&m.frame(&sound(0.9, 0.8, 0.6, m.look.bands(n)), n, 1.0 / 30.0, &stops));
        assert!(loud > quiet + 0.3, "{style:?}: quiet {quiet:.2}, loud {loud:.2}");
    }
}

#[test]
fn meter_fills_with_the_loudness_and_center_is_symmetric() {
    let mut m = Mirror::new(look(json!({"style": "meter", "auto_level": false, "floor": 0, "motion": 0, "headroom": 0})));
    let stops = [[255, 255, 255]];
    let f = m.frame(&[0.5; 16], 10, 1.0 / 30.0, &stops);
    let lit = f.iter().filter(|c| brightness(**c) > 0.5).count();
    assert!((4..=6).contains(&lit), "half way: {lit} lit");
    assert!(brightness(f[0]) > 0.9 && brightness(f[9]) < 0.05, "from the bottom: {f:?}");

    let mut m = Mirror::new(look(json!({"style": "center", "auto_level": false, "motion": 0})));
    let f = m.frame(&sound(1.0, 0.2, 0.0, m.look.bands(11)), 11, 1.0 / 30.0, &stops);
    for i in 0..5 {
        assert_eq!(f[i], f[10 - i], "the same either side of the middle");
    }
    assert!(brightness(f[5]) > brightness(f[0]), "bass in the middle: {f:?}");
}

#[test]
fn glow_colour_follows_bass_or_treble_and_auto_level_fills_quiet_songs() {
    let stops = [[255, 0, 0], [0, 0, 255]];
    let mut m = Mirror::new(look(json!({"style": "glow", "motion": 0})));
    let bassy = m.frame(&sound(0.8, 0.1, 0.0, 16), 4, 1.0 / 30.0, &stops)[0];
    let mut m = Mirror::new(look(json!({"style": "glow", "motion": 0})));
    let bright = m.frame(&sound(0.0, 0.1, 0.8, 16), 4, 1.0 / 30.0, &stops)[0];
    assert!(bassy[0] > bassy[2] && bright[2] > bright[0], "bass red, treble blue: {bassy:?} {bright:?}");

    // a quiet song: with auto level it still reaches full brightness after a few seconds
    let mut on = Mirror::new(look(json!({"style": "bass", "motion": 0})));
    let mut off = Mirror::new(look(json!({"style": "bass", "auto_level": false, "motion": 0})));
    let (mut a, mut b) = (0.0f32, 0.0f32);
    for i in 0..300 {
        let v = if i % 15 < 2 { 0.3 } else { 0.05 };
        a = a.max(brightness(on.frame(&[v; 16], 4, 1.0 / 30.0, &[[255, 255, 255]])[0]));
        b = b.max(brightness(off.frame(&[v; 16], 4, 1.0 / 30.0, &[[255, 255, 255]])[0]));
    }
    assert!(a > 0.95 && b < 0.4, "auto level {a:.2}, without {b:.2}");
}

#[test]
fn colours_move_with_motion() {
    let mut m = Mirror::new(look(json!({"style": "spectrum", "motion": 30})));
    let stops = theme("rainbow", [0, 0, 0], None, [0, 0, 0]);
    let first = m.frame(&[0.8; 6], 6, 1.0 / 30.0, &stops);
    for _ in 0..60 {
        m.frame(&[0.8; 6], 6, 1.0 / 30.0, &stops);
    }
    let later = m.frame(&[0.8; 6], 6, 1.0 / 30.0, &stops);
    assert_ne!(first, later);
}

#[test]
fn center_meter_grows_out_from_the_middle() {
    let stops = [[255, 255, 255]];
    for n in [10, 11, 14] {
        let mut m = Mirror::new(look(json!({"style": "center_meter", "auto_level": false, "floor": 0, "motion": 0})));
        let quiet = m.frame(&[0.3; 16], n, 1.0 / 30.0, &stops);
        let lit: Vec<usize> = (0..n).filter(|i| brightness(quiet[*i]) > 0.5).collect();
        assert!(!lit.is_empty() && lit.len() < n / 2 + 1, "{n}: a little lit {quiet:?}");
        for i in &lit {
            assert!((*i as f32 - (n - 1) as f32 / 2.0).abs() < n as f32 / 4.0, "{n}: lit near the middle {quiet:?}");
        }
        for i in 0..n / 2 {
            assert_eq!(quiet[i], quiet[n - 1 - i], "{n}: the same both ways");
        }
        assert!(brightness(quiet[0]) < 0.05, "{n}: ends dark when quiet");
        let mut m = Mirror::new(look(json!({"style": "center_meter", "auto_level": false, "floor": 0, "motion": 0})));
        let loud = m.frame(&[1.0; 16], n, 1.0 / 30.0, &stops);
        assert!(loud.iter().all(|c| brightness(*c) > 0.9), "{n}: all lit when loud {loud:?}");
    }
}

#[test]
fn center_layers_show_bass_mids_and_treble_in_their_colours() {
    let red = [255, 0, 0];
    let green = [0, 255, 0];
    let blue = [0, 0, 255];
    let stops = [red, green, blue];
    let n = 14;
    let new = || Mirror::new(look(json!({"style": "center_layers", "auto_level": false, "floor": 0, "motion": 0, "headroom": 0})));
    // loud bass only: red from the middle out to the ends, nothing else
    let mut m = new();
    let mut bands = vec![0.0; 16];
    bands[..4].fill(1.0);
    let f = m.frame(&bands, n, 1.0 / 30.0, &stops);
    assert!(f.iter().all(|c| c[0] > 200 && c[1] < 30 && c[2] < 30), "all red: {f:?}");
    // loud bass, half mids, a little treble: blue in the middle, green round it, red at the ends
    let mut m = new();
    bands[4..11].fill(0.55);
    bands[11..].fill(0.2);
    let f = m.frame(&bands, n, 1.0 / 30.0, &stops);
    assert!(f[6][2] > 200 && f[7][2] > 200, "treble in the middle: {f:?}");
    assert!(f[4][1] > 200 && f[9][1] > 200, "mids round it: {f:?}");
    assert!(f[0][0] > 200 && f[13][0] > 200, "bass at the ends: {f:?}");
    for i in 0..n / 2 {
        assert_eq!(f[i], f[n - 1 - i], "the same both ways");
    }
    // quiet: dark
    let mut m = new();
    let f = m.frame(&[0.0; 16], n, 1.0 / 30.0, &stops);
    assert!(f.iter().all(|c| brightness(*c) < 0.05), "dark when quiet: {f:?}");
}

#[test]
fn base_colour_keeps_the_light_on_under_the_music() {
    let stops = [[255, 0, 0], [0, 0, 255]];
    let mut m = Mirror::new(look(json!({"style": "center_layers", "auto_level": false, "floor": 0, "motion": 0,
        "base": true, "base_colours": "custom", "base_colour": "#00ff00", "base_level": 40})));
    let quiet = m.frame(&[0.0; 16], 10, 1.0 / 30.0, &stops);
    assert!(quiet.iter().all(|c| c[1] >= 100 && c[1] <= 104 && c[0] == 0 && c[2] == 0), "green at 40% when quiet: {quiet:?}");
    let loud = m.frame(&[1.0; 16], 10, 1.0 / 30.0, &stops);
    assert!(loud.iter().all(|c| c[1] >= 100 && (c[0] > 200 || c[2] > 200)), "music on top, base still there: {loud:?}");

    let mut m = Mirror::new(look(json!({"style": "meter", "auto_level": false, "floor": 0, "motion": 0, "base": true, "base_level": 20})));
    let quiet = m.frame(&[0.0; 16], 10, 1.0 / 30.0, &stops);
    assert!(quiet[0][0] > 40 && quiet[0][2] < 10 && quiet[9][2] > 40 && quiet[9][0] < 10, "the same colours dimmer: {quiet:?}");

    let mut m = Mirror::new(look(json!({"style": "meter", "auto_level": false, "floor": 0, "motion": 0})));
    let quiet = m.frame(&[0.0; 16], 10, 1.0 / 30.0, &stops);
    assert!(quiet.iter().all(|c| brightness(*c) < 0.02), "off without a base: {quiet:?}");
}

#[test]
fn harder_to_max_out_needs_the_whole_sound_loud() {
    let stops = [[255, 255, 255]];
    let n = 14;
    // one loud band, the rest middling: maxes out with no headroom, not with the default
    let mut bands = vec![0.5; 96];
    bands[10] = 1.0;
    let lit = |s: serde_json::Value, b: &[f32]| {
        let mut m = Mirror::new(look(s));
        let f = m.frame(b, n, 1.0 / 30.0, &stops);
        f.iter().filter(|c| brightness(**c) > 0.5).count()
    };
    for style in ["meter", "center_meter", "center_layers"] {
        let easy = lit(json!({"style": style, "auto_level": false, "floor": 0, "motion": 0, "headroom": 0}), &bands);
        let hard = lit(json!({"style": style, "auto_level": false, "floor": 0, "motion": 0}), &bands);
        let all = lit(json!({"style": style, "auto_level": false, "floor": 0, "motion": 0}), &[1.0; 96]);
        assert_eq!(easy, n, "{style}: maxed with no headroom");
        assert!(hard <= n * 3 / 4, "{style}: {hard} of {n} lit, should be well short of full");
        assert_eq!(all, n, "{style}: still fills when everything is loud");
    }
    for style in ["glow", "bass"] {
        let b = |s: serde_json::Value, x: &[f32]| brightness(Mirror::new(look(s)).frame(x, n, 1.0 / 30.0, &stops)[0]);
        let mut bass = vec![0.5; 96];
        bass[5] = 1.0;
        let easy = b(json!({"style": style, "auto_level": false, "floor": 0, "motion": 0, "headroom": 0}), &bass);
        let hard = b(json!({"style": style, "auto_level": false, "floor": 0, "motion": 0}), &bass);
        assert!(easy > 0.95 && hard < 0.75, "{style}: easy {easy:.2}, hard {hard:.2}");
    }
}
