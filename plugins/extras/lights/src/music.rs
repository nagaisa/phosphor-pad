//! What the Audio Visualizer plugin hears, for Music Mirror.

use std::sync::Arc;
use std::time::Duration;

use phosphor_sdk::{Follow, PluginApi};

/// What a listener hears next.
pub enum Heard {
    /// A new frame: log-spaced levels, bass first (0..1)
    Sound(Vec<f32>),
    /// Nothing playing (or no audio right now)
    Quiet,
    /// The visualizer was turned off: listen again
    Gone,
}

/// Levels of what the computer plays, for as long as this is kept.
pub struct Music(Follow);

/// `n` bands; None while the Audio Visualizer plugin is off.
pub async fn listen(api: &Arc<PluginApi>, n: usize) -> Option<Music> {
    let mut f = api.follow(&format!("visualizer/bands:{n}"));
    let answers = async { while f.next().await.is_null() {} };
    tokio::time::timeout(Duration::from_millis(1500), answers).await.ok()?;
    Some(Music(f))
}

impl Music {
    /// Waits for the next frame, up to `wait`.
    pub async fn next(&mut self, wait: Duration) -> Heard {
        let Ok(v) = tokio::time::timeout(wait, self.0.next()).await else { return Heard::Quiet };
        if v.is_null() {
            return Heard::Gone;
        }
        match v["bands"].as_array() {
            Some(b) => Heard::Sound(b.iter().map(|x| x.as_f64().unwrap_or(0.0) as f32).collect()),
            None => Heard::Quiet,
        }
    }
}
