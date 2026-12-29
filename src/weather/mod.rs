//! Data boundary for desktop weather. Only the provider knows its endpoint,
//! fields and credentials. The renderer, scheduler and disk cache use metrics
//! and Unix timestamps. A future QWeather adapter supplies its own source ID,
//! attribution and WMO conversion, without putting credentials in the layout.
pub(crate) mod cache;
mod http;
mod meteo;
mod places;
pub(crate) mod schedule;
pub(crate) fn is_widget(spec: &serde_json::Value) -> bool {
    spec["kind"] == "weather"
}
pub(crate) fn point(spec: &serde_json::Value) -> Option<Point> {
    if !is_widget(spec) {
        return None;
    }
    let place = &spec["place"];
    Point::new(place["latitude"].as_f64()?, place["longitude"].as_f64()?)
}
pub(crate) use places::{Place, lookup};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) const MAX_PLACES: usize = 8;
pub(crate) const PERIOD: u64 = 30 * 60;
pub(crate) const EXPIRES: u64 = 24 * 3600;
pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Ord, PartialOrd)]
pub(crate) struct Point {
    lat: i32,
    lon: i32,
}
impl Point {
    pub(crate) fn new(lat: f64, lon: f64) -> Option<Self> {
        if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
            return None;
        }
        Some(Self {
            lat: (lat * 10_000.0).round() as i32,
            lon: (lon * 10_000.0).round() as i32,
        })
    }
    pub(crate) fn latitude(self) -> f64 {
        f64::from(self.lat) / 10000.
    }
    pub(crate) fn longitude(self) -> f64 {
        f64::from(self.lon) / 10000.
    }
}
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(crate) enum Error {
    Offline,
    Limited,
    Invalid,
    Location,
}
impl Error {
    pub(crate) fn text(self) -> &'static str {
        use crate::i18n::t;
        match self {
            Self::Offline => t(
                "暂时连不上天气服务，请检查网络。",
                "Cannot reach the weather service. Check your connection.",
            ),
            Self::Limited => t(
                "天气服务请求受限，请稍后再试。",
                "The weather service is busy. Try again later.",
            ),
            Self::Invalid => t(
                "天气数据不完整，请稍后再试。",
                "Incomplete weather data. Try again later.",
            ),
            Self::Location => t(
                "请输入地名或有效的纬度、经度。",
                "Enter a place or valid latitude and longitude.",
            ),
        }
    }
}
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub(crate) struct Hour {
    pub time: u64,
    pub temp: i16,
    pub code: u8,
    pub day: bool,
    pub rain: Option<u8>,
}
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub(crate) struct Day {
    pub time: u64,
    pub low: i16,
    pub high: i16,
    pub code: u8,
    pub rain: Option<u8>,
}
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub(crate) struct Report {
    pub received: u64,
    pub offset: i32,
    pub current: Hour,
    pub feels: Option<i16>,
    pub humidity: Option<u8>,
    pub wind: Option<f32>,
    pub hours: Vec<Hour>,
    pub days: Vec<Day>,
}
impl Report {
    // The next local midnight invalidates "today", even if this report
    // was loaded from a still-warm cache after the machine woke up.
    pub(crate) fn refresh_at(&self) -> u64 {
        let to_midnight = 86400 - self.local(self.received) % 86400;
        self.received + PERIOD.min(to_midnight)
    }
    pub(crate) fn local(&self, time: u64) -> u64 {
        time.saturating_add_signed(i64::from(self.offset))
    }
    pub(crate) fn valid(&self) -> bool {
        let temp = |t: i16| (-130..=100).contains(&t);
        let pct = |p: Option<u8>| p.is_none_or(|v| v <= 100);
        let hour = |h: &Hour| temp(h.temp) && h.code <= 99 && pct(h.rain);
        self.offset.abs_diff(0) <= 14 * 3600
            && hour(&self.current)
            && (1_000_000_000..=9_000_000_000).contains(&self.received)
            && self.received.abs_diff(self.current.time) <= 2 * 3600
            && self.feels.is_none_or(temp)
            && pct(self.humidity)
            && self.wind.is_none_or(|v| (0.0..=180.).contains(&v))
            && (1..=7).contains(&self.days.len())
            && (1..=24).contains(&self.hours.len())
            && self.hours.iter().all(|v| {
                hour(v) && v.time > self.current.time && v.time - self.current.time <= 86400
            })
            && self.hours.windows(2).all(|p| p[0].time < p[1].time)
            && self.days.iter().all(|v| {
                temp(v.low)
                    && temp(v.high)
                    && v.low <= v.high
                    && v.code <= 99
                    && pct(v.rain)
                    && v.time.abs_diff(self.current.time) <= 7 * 86400
            })
            && self.days.windows(2).all(|p| p[0].time < p[1].time)
    }
}
pub(crate) trait Provider: Sync {
    fn id(&self) -> &'static str;
    fn name(&self) -> &'static str;
    fn url(&self) -> &'static str;
    fn forecast(&self, point: Point) -> Result<Report, Error>;
}
pub(crate) const PROVIDER: &dyn Provider = &meteo::OpenMeteo;
