use super::{Day, Error, Hour, Point, Provider, Report, http, now};
use serde_json::Value;

pub(super) struct OpenMeteo;
impl Provider for OpenMeteo {
    fn id(&self) -> &'static str {
        "open-meteo-v1"
    }
    fn name(&self) -> &'static str {
        "Open-Meteo"
    }
    fn url(&self) -> &'static str {
        "https://open-meteo.com/"
    }
    fn forecast(&self, point: Point) -> Result<Report, Error> {
        let args = format!(
            "latitude={:.4}&longitude={:.4}&current=temperature_2m,apparent_temperature,relative_humidity_2m,weather_code,is_day,wind_speed_10m&hourly=temperature_2m,weather_code,is_day,precipitation_probability&daily=temperature_2m_max,temperature_2m_min,weather_code,precipitation_probability_max&wind_speed_unit=ms&timeformat=unixtime&timezone=auto&forecast_days=7",
            point.latitude(),
            point.longitude()
        );
        let bytes = http::get(http::Api::Forecast, &args)?;
        parse(&bytes, now()).ok_or(Error::Invalid)
    }
}
fn temp(v: &Value) -> Option<i16> {
    v.as_f64()
        .filter(|n| (-130.0..=100.).contains(n))
        .map(|n| n.round() as i16)
}
fn percent(v: &Value) -> Option<u8> {
    v.as_f64()
        .filter(|n| (0.0..=100.).contains(n))
        .map(|n| n.round() as u8)
}
fn code(v: &Value) -> Option<u8> {
    v.as_u64().filter(|n| *n <= 99).map(|n| n as u8)
}
fn hour(src: &Value, index: Option<usize>) -> Option<Hour> {
    let at = |k: &str| index.map_or(&src[k], |i| &src[k][i]);
    Some(Hour {
        time: at("time").as_u64()?,
        temp: temp(at("temperature_2m"))?,
        code: code(at("weather_code"))?,
        day: at("is_day").as_u64()? == 1,
        rain: percent(at("precipitation_probability")),
    })
}
fn parse(bytes: &[u8], received: u64) -> Option<Report> {
    let v: Value = serde_json::from_slice(bytes).ok()?;
    let src = &v["current"];
    let current = hour(src, None)?;
    let offset = i32::try_from(v["utc_offset_seconds"].as_i64()?).ok()?;
    let h = &v["hourly"];
    let d = &v["daily"];
    let hours = (0..h["time"].as_array()?.len().min(192))
        .filter_map(|i| hour(h, Some(i)))
        .filter(|h| h.time > current.time && h.time - current.time <= 86400)
        .take(24)
        .collect();
    let days = (0..d["time"].as_array()?.len().min(7))
        .filter_map(|i| {
            Some(Day {
                time: d["time"][i].as_u64()?,
                low: temp(&d["temperature_2m_min"][i])?,
                high: temp(&d["temperature_2m_max"][i])?,
                code: code(&d["weather_code"][i])?,
                rain: percent(&d["precipitation_probability_max"][i]),
            })
        })
        .collect();
    let report = Report {
        received,
        offset,
        current,
        days,
        hours,
        wind: src["wind_speed_10m"]
            .as_f64()
            .filter(|n| (0.0..=180.0).contains(n))
            .map(|n| n as f32),
        humidity: percent(&src["relative_humidity_2m"]),
        feels: temp(&src["apparent_temperature"]),
    };
    report.valid().then_some(report)
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn missing_rain_is_unknown_and_hourly_values_remain_aligned() {
        let t = 1798560000u64;
        let mut data = json!({"utc_offset_seconds":28800,
            "current":{"time":t,"temperature_2m":-1.8,"weather_code":73,"is_day":0},
            "hourly":{"time":[t,t+3600,t+7200,t+10800],"temperature_2m":[0,null,1.4,2.9],"weather_code":[0,1,2,3],"is_day":[0,0,1,1],"precipitation_probability":[52,30,null,0]},
            "daily":{"time":[t],"weather_code":[61],"temperature_2m_max":[4.6],"temperature_2m_min":[-9]}});
        let read = |v: &Value| parse(&serde_json::to_vec(v).unwrap(), t + 15);
        let report = read(&data).unwrap();
        assert_eq!((report.current.temp, report.feels), (-2, None));
        assert_eq!(report.hours.len(), 2);
        assert_eq!(report.hours[0].rain, None);
        assert_eq!(report.hours[1].rain, Some(0));
        assert_eq!(report.local(report.hours[0].time) % 86400, 7200);
        assert_eq!(report.days[0].high, 5);
        data["current"]["temperature_2m"] = Value::Null;
        assert!(read(&data).is_none());
        assert!(parse(b"{} ", t).is_none());
    }
}
