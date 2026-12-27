//! Weather from Open-Meteo (free, no account or API key): now, details, the next hours and days.
//!
//! Only the place you set is sent (to look it up, then the forecast for its coordinates). Forecasts are
//! shared by every key showing the same place and refreshed every few minutes.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use parking_lot::Mutex;
use serde_json::{json, Value};
use tokio::sync::watch;

use phosphor_sdk::{Action, PluginApi, RouteResponse};

const VIEWS: [&str; 4] = ["now", "details", "hours", "days"];

/// The key's own view (Auto picks by shape), then the others, in the order a press steps through them.
fn cycle(show: &str, (w, h): (i64, i64)) -> Vec<&'static str> {
    let own = match show {
        "now" => "now", "details" => "details", "hours" => "hours", "days" => "days",
        _ if w >= 2 && h >= 2 => "dash",
        _ if h <= 1 && w >= 3 => "hours",
        _ => "now",
    };
    std::iter::once(own).chain(VIEWS.into_iter().filter(|v| *v != own)).collect()
}

/// WMO weather code → (description, icon kind).
fn condition(code: i64, day: bool) -> (&'static str, &'static str) {
    match code {
        0 => ("Clear", if day { "sun" } else { "moon" }),
        1 => ("Mostly clear", if day { "sun" } else { "moon" }),
        2 => ("Partly cloudy", if day { "partly" } else { "partly-night" }),
        3 => ("Overcast", "cloud"),
        45 | 48 => ("Fog", "fog"),
        51 | 53 | 55 => ("Drizzle", "drizzle"),
        56 | 57 => ("Freezing drizzle", "drizzle"),
        61 | 63 => ("Rain", "rain"),
        65 => ("Heavy rain", "rain"),
        66 | 67 => ("Freezing rain", "rain"),
        71 | 73 => ("Snow", "snow"),
        75 => ("Heavy snow", "snow"),
        77 => ("Snow grains", "snow"),
        80 | 81 => ("Showers", "rain"),
        82 => ("Heavy showers", "rain"),
        85 | 86 => ("Snow showers", "snow"),
        95 => ("Thunderstorm", "thunder"),
        96 | 99 => ("Thunder and hail", "thunder"),
        _ => ("Unknown", "cloud"),
    }
}

#[derive(Clone)]
struct Place {
    lat: f64,
    lon: f64,
    name: String,
}

struct Weather {
    api: Arc<PluginApi>,
    places: Mutex<HashMap<String, Place>>,              // what you typed → where it is
    cache: Mutex<HashMap<String, (Instant, Value)>>,    // place + units → forecast
    views: Mutex<HashMap<String, usize>>,               // key → view picked by pressing it
    changed: watch::Sender<u64>,
}

impl Weather {
    fn units(&self) -> &'static str {
        if self.api.setting_str("units") == "imperial" { "imperial" } else { "metric" }
    }
    fn refresh_every(&self) -> Duration {
        let m = phosphor_sdk::num(&self.api.settings()["refresh"]).unwrap_or(15.0).clamp(5.0, 180.0);
        Duration::from_secs_f64(m * 60.0)
    }

    async fn search(&self, name: &str, count: u32) -> Result<Vec<Value>> {
        let res: Value = self.api.http().get("https://geocoding-api.open-meteo.com/v1/search")
            .query(&[("name", name), ("count", &count.to_string()), ("language", "en"), ("format", "json")])
            .timeout(Duration::from_secs(10)).send().await?.error_for_status()?.json().await?;
        Ok(res["results"].as_array().cloned().unwrap_or_default())
    }

    /// Places matching what was typed, best first: "Springfield", "Springfield, Illinois, US",
    /// "springfield illinois" or "springfield il". The search only knows place names, so a region or
    /// country after the name (with or without a comma) is used to pick among the results.
    async fn lookup(&self, text: &str, count: u32) -> Result<Vec<Value>> {
        let text = text.trim();
        let tries: Vec<(String, Vec<String>, bool)> = if text.contains(',') {
            let mut parts = text.split(',').map(str::trim).filter(|s| !s.is_empty());
            let name = parts.next().unwrap_or("").to_string();
            vec![(name, parts.map(str::to_lowercase).collect(), true)]
        } else {
            // "new york" is a place, "springfield illinois" is a place and a state: try the whole text first,
            // then fewer words as the name and the rest as the region
            let words: Vec<&str> = text.split_whitespace().collect();
            (1..=words.len()).rev().map(|k| {
                let rest = words[k..].join(" ").to_lowercase();
                (words[..k].join(" "), if rest.is_empty() { vec![] } else { vec![rest] }, false)
            }).collect()
        };
        let mut fallback = vec![];
        for (name, quals, comma) in tries {
            if name.chars().count() < 2 {
                continue;
            }
            let found = self.search(&name, if quals.is_empty() { count } else { 50 }).await?; // more when picking by region
            if quals.is_empty() {
                if !found.is_empty() {
                    return Ok(found.into_iter().take(count as usize).collect());
                }
                continue;
            }
            let picked: Vec<Value> = found.iter().filter(|r| quals.iter().all(|q| region_matches(q, r))).cloned().collect();
            if !picked.is_empty() {
                return Ok(picked.into_iter().take(count as usize).collect());
            }
            if comma && fallback.is_empty() {
                fallback = found.into_iter().take(count as usize).collect(); // the name is right, the region unknown
            }
        }
        Ok(fallback)
    }

    /// "London", "London, England, GB" (from the suggestions) or "51.5, -0.12".
    async fn resolve(&self, text: &str) -> Result<Place> {
        let text = text.trim();
        if text.is_empty() {
            bail!("Set a location (Settings → Plugins → Weather, or on the key)");
        }
        if let Some(p) = self.places.lock().get(text) {
            return Ok(p.clone());
        }
        let nums: Vec<f64> = text.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        let place = if nums.len() == 2 && text.split(',').count() == 2 {
            Place { lat: nums[0], lon: nums[1], name: format!("{:.2}, {:.2}", nums[0], nums[1]) }
        } else {
            let found = self.lookup(text, 10).await?;
            let best = found.first().ok_or_else(|| anyhow!("Couldn't find \"{text}\""))?;
            Place { lat: best["latitude"].as_f64().unwrap_or(0.0), lon: best["longitude"].as_f64().unwrap_or(0.0),
                    name: best["name"].as_str().unwrap_or(text).to_string() }
        };
        self.places.lock().insert(text.to_string(), place.clone());
        Ok(place)
    }

    /// The forecast for a place, from the cache while it's fresh.
    async fn forecast(&self, location: &str) -> Result<Value> {
        let place = self.resolve(location).await?;
        let units = self.units();
        let key = format!("{:.3},{:.3},{units}", place.lat, place.lon);
        if let Some((at, v)) = self.cache.lock().get(&key)
            && at.elapsed() < self.refresh_every() {
                return Ok(v.clone());
            }
        let imperial = units == "imperial";
        let mut q: Vec<(&str, String)> = vec![
            ("latitude", place.lat.to_string()), ("longitude", place.lon.to_string()), ("timezone", "auto".into()), ("forecast_days", "6".into()),
            ("current", "temperature_2m,apparent_temperature,relative_humidity_2m,weather_code,wind_speed_10m,wind_direction_10m,is_day,precipitation".into()),
            ("hourly", "temperature_2m,weather_code,precipitation_probability,is_day".into()),
            ("daily", "weather_code,temperature_2m_max,temperature_2m_min,precipitation_probability_max,sunrise,sunset".into()),
        ];
        if imperial {
            q.extend([("temperature_unit", "fahrenheit".to_string()), ("wind_speed_unit", "mph".into()), ("precipitation_unit", "inch".into())]);
        }
        let r: Value = self.api.http().get("https://api.open-meteo.com/v1/forecast").query(&q)
            .timeout(Duration::from_secs(15)).send().await?.error_for_status()?.json().await?;
        let v = shape(&r, &place, imperial);
        self.cache.lock().insert(key, (Instant::now(), v.clone()));
        Ok(v)
    }
}

fn round(v: &Value) -> Value {
    v.as_f64().map_or(Value::Null, |x| json!(x.round() as i64))
}

/// Open-Meteo's answer → what the keys draw.
fn shape(r: &Value, place: &Place, imperial: bool) -> Value {
    let c = &r["current"];
    let day = c["is_day"].as_i64().unwrap_or(1) == 1;
    let code = c["weather_code"].as_i64().unwrap_or(-1);
    let (text, icon) = condition(code, day);
    let d = &r["daily"];
    let at = |a: &Value, i: usize| a.as_array().and_then(|x| x.get(i)).cloned().unwrap_or(Value::Null);
    let hm = |s: &Value| s.as_str().and_then(|s| s.split('T').nth(1)).unwrap_or("").to_string();
    // hourly from the current hour on
    let now_hour = c["time"].as_str().unwrap_or("").get(..13).unwrap_or("").to_string();
    let times = r["hourly"]["time"].as_array().cloned().unwrap_or_default();
    let start = times.iter().position(|t| t.as_str().is_some_and(|t| t.starts_with(&now_hour))).unwrap_or(0);
    let hours: Vec<Value> = (start..(start + 24).min(times.len())).map(|i| {
        let h = &r["hourly"];
        let (_, ic) = condition(at(&h["weather_code"], i).as_i64().unwrap_or(-1), at(&h["is_day"], i).as_i64().unwrap_or(1) == 1);
        json!({"t": times[i].as_str().and_then(|t| t.get(11..13)).unwrap_or(""), "temp": round(&at(&h["temperature_2m"], i)),
               "icon": ic, "rain": at(&h["precipitation_probability"], i)})
    }).collect();
    let n_days = d["time"].as_array().map_or(0, Vec::len);
    let days: Vec<Value> = (0..n_days).map(|i| {
        let date = at(&d["time"], i);
        let wd = date.as_str().and_then(|s| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()).map(|x| x.format("%a").to_string()).unwrap_or_default();
        let (txt, ic) = condition(at(&d["weather_code"], i).as_i64().unwrap_or(-1), true);
        json!({"d": if i == 0 { "Today".to_string() } else { wd }, "hi": round(&at(&d["temperature_2m_max"], i)), "lo": round(&at(&d["temperature_2m_min"], i)),
               "icon": ic, "text": txt, "rain": at(&d["precipitation_probability_max"], i)})
    }).collect();
    json!({
        "place": place.name,
        "units": {"temp": if imperial { "°F" } else { "°C" }, "wind": if imperial { "mph" } else { "km/h" }},
        "now": {"temp": round(&c["temperature_2m"]), "feels": round(&c["apparent_temperature"]), "humidity": round(&c["relative_humidity_2m"]),
                "wind": round(&c["wind_speed_10m"]), "windDir": round(&c["wind_direction_10m"]), "code": code, "text": text, "icon": icon, "day": day},
        "today": {"hi": round(&at(&d["temperature_2m_max"], 0)), "lo": round(&at(&d["temperature_2m_min"], 0)), "rain": at(&d["precipitation_probability_max"], 0),
                  "sunrise": hm(&at(&d["sunrise"], 0)), "sunset": hm(&at(&d["sunset"], 0))},
        "hours": hours,
        "days": days,
        "updated": chrono::Local::now().format("%H:%M").to_string(),
    })
}

const US_STATES: [(&str, &str); 51] = [
    ("al", "alabama"), ("ak", "alaska"), ("az", "arizona"), ("ar", "arkansas"), ("ca", "california"), ("co", "colorado"),
    ("ct", "connecticut"), ("de", "delaware"), ("dc", "district of columbia"), ("fl", "florida"), ("ga", "georgia"),
    ("hi", "hawaii"), ("id", "idaho"), ("il", "illinois"), ("in", "indiana"), ("ia", "iowa"), ("ks", "kansas"),
    ("ky", "kentucky"), ("la", "louisiana"), ("me", "maine"), ("md", "maryland"), ("ma", "massachusetts"),
    ("mi", "michigan"), ("mn", "minnesota"), ("ms", "mississippi"), ("mo", "missouri"), ("mt", "montana"),
    ("ne", "nebraska"), ("nv", "nevada"), ("nh", "new hampshire"), ("nj", "new jersey"), ("nm", "new mexico"),
    ("ny", "new york"), ("nc", "north carolina"), ("nd", "north dakota"), ("oh", "ohio"), ("ok", "oklahoma"),
    ("or", "oregon"), ("pa", "pennsylvania"), ("ri", "rhode island"), ("sc", "south carolina"), ("sd", "south dakota"),
    ("tn", "tennessee"), ("tx", "texas"), ("ut", "utah"), ("vt", "vermont"), ("va", "virginia"), ("wa", "washington"),
    ("wv", "west virginia"), ("wi", "wisconsin"), ("wy", "wyoming"),
];

/// Does a typed region ("illinois", "il", "us", "uk", "illin…") fit a search result?
fn region_matches(q: &str, r: &Value) -> bool {
    let f = |k: &str| r[k].as_str().unwrap_or("").to_lowercase();
    let (admin, cc, country) = (f("admin1"), f("country_code"), f("country"));
    let q = q.trim_end_matches('.');
    let q = match q { "usa" | "united states of america" => "us", "uk" => "gb", _ => q };
    if q == admin || q == cc || q == country || f("admin2") == q {
        return true;
    }
    if cc == "us" && US_STATES.iter().any(|(ab, name)| *ab == q && *name == admin) {
        return true;
    }
    // part of a name, while typing ("illin")
    q.chars().count() >= 3 && (admin.starts_with(q) || country.starts_with(q))
}

fn main() {
    phosphor_sdk::run(setup);
}

fn setup(api: &Arc<PluginApi>) -> Vec<Action> {
    let (tx, _) = watch::channel(0);
    let w = Arc::new(Weather { api: api.clone(), places: Mutex::default(), cache: Mutex::default(), views: Mutex::default(), changed: tx });

    // for the status line: the default location
    let w1 = w.clone();
    api.route("now", move |_q: HashMap<String, String>| {
        let w = w1.clone();
        async move {
            let v = match w.forecast(&w.api.setting_str("location")).await {
                Ok(f) => json!({"place": if w.api.settings()["status_place"] == json!(false) { Value::Null } else { f["place"].clone() }, "now": f["now"], "today": f["today"], "units": f["units"]}),
                Err(e) => json!({"error": e.to_string()}),
            };
            Ok(RouteResponse { status: 200, content_type: "application/json".into(), body: serde_json::to_vec(&v)?, cache: None })
        }
    });

    let (w2, w3, w4) = (w.clone(), w.clone(), w.clone());
    vec![Action::new("weather", "Weather").icon("i:sun").size(2, 1)
        .desc("Temperature and conditions, with details, the next hours or the next days. Works at any size; press to switch view.")
        .fields(json!([
            {"key": "location", "label": "Location", "type": "text", "suggest": true, "placeholder": "Same as the plugin setting",
             "help": "Leave empty to use the location from Settings → Plugins → Weather."},
            {"key": "show", "label": "Show", "type": "select", "default": "auto", "options": [
                {"value": "auto", "label": "Auto (best for the key's size)"}, {"value": "now", "label": "Now"},
                {"value": "details", "label": "Details (feels like, wind, humidity)"}, {"value": "hours", "label": "Next hours"},
                {"value": "days", "label": "Next days"}]},
            {"key": "show_place", "label": "Show the city name", "type": "toggle", "default": true},
            {"key": "on_press", "label": "When pressed", "type": "select", "default": "cycle", "options": [
                {"value": "cycle", "label": "Switch view"}, {"value": "refresh", "label": "Refresh now"}, {"value": "none", "label": "Nothing"}]},
        ]))
        .on_suggest_async(move |field: String, settings: Value| {
            let w = w2.clone();
            async move {
                let typed = settings[&field].as_str().unwrap_or("").trim().to_string();
                if field != "location" || typed.chars().count() < 2 {
                    return vec![];
                }
                w.lookup(&typed, 8).await.unwrap_or_default().iter().map(|r| {
                    let parts: Vec<&str> = [r["name"].as_str(), r["admin1"].as_str(), r["country_code"].as_str()].into_iter().flatten().filter(|s| !s.is_empty()).collect();
                    json!(parts.join(", "))
                }).collect()
            }
        })
        .on_press(move |ctx| {
            let w = w3.clone();
            async move {
                match ctx.str("on_press").as_str() {
                    "none" => {}
                    "refresh" => {
                        w.cache.lock().clear();
                    }
                    _ => {
                        let n = cycle(&ctx.str("show"), ctx.size()).len();
                        let mut views = w.views.lock();
                        let i = views.entry(ctx.key_id.clone()).or_insert(0);
                        *i = (*i + 1) % n; // 0 = the key's own view, then each other one
                    }
                }
                w.changed.send_modify(|n| *n += 1);
                Ok(())
            }
        })
        .on_mount(move |ctx| {
            let w = w4.clone();
            async move {
                let mut rx = w.changed.subscribe();
                let mut settings = w.api.watch_settings();
                loop {
                    let own = ctx.str("location");
                    let loc = if own.trim().is_empty() { w.api.setting_str("location") } else { own };
                    let views = cycle(&ctx.str("show"), ctx.size());
                    let pick = w.views.lock().get(&ctx.key_id).copied().unwrap_or(0);
                    let show = views[pick % views.len()].to_string();
                    match w.forecast(&loc).await {
                        Ok(f) => ctx.set(json!({"view": "weather", "wx": f, "wxShow": show, "wxPlace": ctx.bool("show_place", true), "sub": null, "icon": null})),
                        Err(e) => {
                            tracing::info!("weather: {e:#}");
                            let msg = e.to_string();
                            let sub = if msg.starts_with("Set a location") { "SET LOCATION" } else if msg.starts_with("Couldn't find") { "NOT FOUND" } else { "OFFLINE" };
                            ctx.set(json!({"view": null, "wx": null, "icon": "i:sun", "sub": sub}));
                        }
                    }
                    let every = w.refresh_every();
                    tokio::select! {
                        r = rx.changed() => if r.is_err() { return Ok(()) },
                        _ = settings.changed() => {}
                        _ = tokio::time::sleep(every) => {}
                    }
                }
            }
        })]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn regions() {
        let springfield = json!({"name": "Springfield", "admin1": "Illinois", "country_code": "US", "country": "United States"});
        let leeds = json!({"name": "Leeds", "admin1": "England", "country_code": "GB", "country": "United Kingdom"});
        for q in ["illinois", "il", "us", "usa", "illin", "united states"] {
            assert!(region_matches(q, &springfield), "{q}");
        }
        for q in ["oregon", "or", "gb", "tex"] {
            assert!(!region_matches(q, &springfield), "{q}");
        }
        for q in ["uk", "england", "gb", "united kingdom"] {
            assert!(region_matches(q, &leeds), "{q}");
        }
    }

    #[test]
    fn view_cycle() {
        assert_eq!(cycle("auto", (1, 1)), ["now", "details", "hours", "days"]);
        assert_eq!(cycle("auto", (2, 2)), ["dash", "now", "details", "hours", "days"]);
        assert_eq!(cycle("auto", (4, 1)), ["hours", "now", "details", "days"]);
        assert_eq!(cycle("days", (2, 1)), ["days", "now", "details", "hours"]);
    }

    #[test]
    fn shapes_a_forecast() {
        let r = json!({
            "current": {"time": "2026-12-14T15:00", "temperature_2m": 4.4, "apparent_temperature": 1.2, "relative_humidity_2m": 81,
                        "weather_code": 61, "wind_speed_10m": 14.6, "wind_direction_10m": 230, "is_day": 1},
            "hourly": {"time": ["2026-12-14T14:00", "2026-12-14T15:00", "2026-12-14T16:00"], "temperature_2m": [4.0, 4.4, 3.6],
                       "weather_code": [3, 61, 0], "precipitation_probability": [20, 70, 5], "is_day": [1, 1, 0]},
            "daily": {"time": ["2026-12-14", "2026-12-15"], "weather_code": [61, 0], "temperature_2m_max": [6.2, 7.5], "temperature_2m_min": [1.1, -0.6],
                      "precipitation_probability_max": [80, 0], "sunrise": ["2026-12-14T08:01", "x"], "sunset": ["2026-12-14T15:52", "x"]}
        });
        let v = shape(&r, &Place { lat: 0.0, lon: 0.0, name: "Testville".into() }, false);
        assert_eq!(v["now"]["temp"], 4);
        assert_eq!(v["now"]["text"], "Rain");
        assert_eq!(v["hours"][0]["t"], "15"); // starts at the current hour
        assert_eq!(v["hours"][1]["icon"], "moon");
        assert_eq!(v["days"][0]["d"], "Today");
        assert_eq!(v["days"][1]["d"], "Tue");
        assert_eq!(v["today"]["sunset"], "15:52");
        assert_eq!(v["units"]["temp"], "°C");
    }
}
