//! Search on explicit submit only. Never locate a user by IP. Coordinates
//! typed in the dialog use latitude,longitude and require no geocoding.
use super::{Error, Point, http};
use pinyin::ToPinyin;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt::Write;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub(crate) struct Place {
    pub name: String,
    pub area: String,
    pub latitude: f64,
    pub longitude: f64,
}
fn label_ok(s: &str) -> bool {
    s.len() <= 240
        && !s.chars().any(|ch| {
            ch.is_control() || matches!(ch,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
}
impl Place {
    pub(crate) fn from(v: &Value) -> Option<Self> {
        let place: Self = serde_json::from_value(v.clone()).ok()?;
        place.point()?;
        Some(place)
    }
    pub(crate) fn point(&self) -> Option<Point> {
        if self.name.trim().is_empty() || !label_ok(&self.name) || !label_ok(&self.area) {
            return None;
        }
        Point::new(self.latitude, self.longitude)
    }
    pub(crate) fn coordinates(&self) -> String {
        format!("{:.4}, {:.4}", self.latitude, self.longitude)
    }
}

fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.".contains(&b) {
            out.push(b as char)
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}
fn region_key(s: &str) -> &str {
    for suffix in [
        "특별자치시",
        "특별시",
        "광역시",
        "시",
        "市",
        "区",
        "區",
        "县",
        "縣",
    ] {
        if let Some(key) = s.strip_suffix(suffix).filter(|k| k.chars().count() >= 2) {
            return key;
        }
    }
    if s == "東京都" { "東京" } else { s }
}
fn pinyin(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        if let Some(p) = ch.to_pinyin() {
            out.push_str(p.plain())
        } else {
            out.push(ch)
        }
    }
    out
}
fn place(v: &Value) -> Option<Place> {
    let name = v["name"].as_str()?.trim();
    let mut parts = Vec::new();
    let identity = |v: &str| {
        region_key(v)
            .trim_end_matches('省')
            .replace('臺', "台")
            .replace('灣', "湾")
            .to_lowercase()
    };
    let mut seen = std::collections::HashSet::from([identity(name)]);
    let country = v["country_code"].as_str().unwrap_or("");
    let fields = if matches!(country, "CN" | "JP" | "KR" | "TW") {
        ["admin2", "admin1", "country"]
    } else {
        ["country", "admin1", "admin2"]
    };
    for key in fields {
        if let Some(a) = v[key]
            .as_str()
            .map(|s| s.split(" or ").next().unwrap_or(s).trim())
            && !a.is_empty()
            && seen.insert(identity(a))
        {
            parts.push(a);
        }
    }
    if parts.is_empty() && !country.is_empty() && country.len() == 2 {
        parts.push(country);
    }
    let point = Point::new(v["latitude"].as_f64()?, v["longitude"].as_f64()?)?;
    let place = Place {
        name: name.into(),
        area: parts.join(" · "),
        latitude: point.latitude(),
        longitude: point.longitude(),
    };
    place.point()?;
    Some(place)
}
fn city(s: &str, lang: &str) -> Result<Vec<Value>, Error> {
    let args = format!("name={}&count=12&language={lang}&format=json", encode(s));
    let bytes = http::get(http::Api::City, &args)?;
    let mut data: Value = serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
    if !data.is_object() || data.get("error").is_some() {
        return Err(Error::Invalid);
    }
    match data.get_mut("results") {
        None => Ok(Vec::new()),
        Some(Value::Array(rows)) => Ok(std::mem::take(rows)),
        _ => Err(Error::Invalid),
    }
}
pub(crate) fn lookup(input: &str, language: &str) -> Result<Vec<Place>, Error> {
    let lang = match language {
        "zh-CN" | "zh-TW" => "zh",
        "ja" => "ja",
        "ko" => "ko",
        _ => "en",
    };
    search(input, lang, |q| city(q, lang))
}
fn search(
    input: &str,
    lang: &str,
    mut fetch: impl FnMut(&str) -> Result<Vec<Value>, Error>,
) -> Result<Vec<Place>, Error> {
    let query = input.trim().replace('，', ",");
    if query.chars().count() < 2 || !label_ok(&query) {
        return Err(Error::Location);
    }
    if let Some((a, b)) = query.split_once(',') {
        let lat = a.trim().parse::<f64>();
        let lon = b.trim().parse::<f64>();
        if lat.is_ok() || lon.is_ok() {
            let point = Point::new(
                lat.map_err(|_| Error::Location)?,
                lon.map_err(|_| Error::Location)?,
            )
            .ok_or(Error::Location)?;
            return Ok(vec![Place {
                name: format!("{:.4}, {:.4}", point.latitude(), point.longitude()),
                area: String::new(),
                latitude: point.latitude(),
                longitude: point.longitude(),
            }]);
        }
    }
    // Administrative forms vary by language. In particular 東京 and 서울
    // often have no bare match while 東京都 and 서울특별시 do. Never turn
    // Japanese kanji into unrelated Chinese pinyin candidates.
    let query = query.replace('臺', "台");
    let stem = region_key(&query);
    let han =
        stem.chars().count() >= 2 && stem.chars().all(|c| ('\u{3400}'..='\u{9fff}').contains(&c));
    let mut options = vec![query.clone()];
    if stem != query {
        options.push(stem.to_owned());
    }
    if matches!(stem, "东京" | "東京") {
        options.push("東京都".into());
        options.push("Tokyo, JP".into());
    } else if han {
        if stem == query {
            options.push(format!("{stem}市"));
        }
        if lang == "zh" {
            options.push(pinyin(stem));
        }
    } else if stem == query
        && query
            .chars()
            .all(|c| ('\u{ac00}'..='\u{d7a3}').contains(&c))
    {
        options.push(format!(
            "{stem}{}",
            if stem == "서울" {
                "특별시"
            } else {
                "광역시"
            }
        ));
        options.push(format!("{stem}시"));
    }
    options.dedup();
    let mut result = Vec::new();
    let mut major = false;
    for q in options.into_iter().take(3) {
        let rows = match fetch(&q) {
            Ok(v) => v,
            Err(_) if !result.is_empty() => break,
            Err(e) => return Err(e),
        };
        for row in rows.iter().take(12) {
            let Some(place) = place(row) else { continue };
            let normalized = place.name.replace('臺', "台");
            let exact = region_key(&normalized).eq_ignore_ascii_case(stem)
                || (matches!(stem, "东京" | "東京")
                    && row["country_code"] == "JP"
                    && row["feature_code"] == "PPLC");
            if han && q.is_ascii() && !exact {
                continue;
            }
            let population = row["population"].as_u64().unwrap_or_default();
            let center = matches!(
                row["feature_code"].as_str(),
                Some("PPLC" | "PPLA" | "PPLA2" | "PCLA")
            );
            let important = center || population >= 100_000;
            major |= exact && (important || (query != stem && query == place.name));
            result.push(((exact, important, population, center), place));
        }
        // A Chinese city and several small towns can share a name. Try the
        // alternate 市 spelling and pinyin only if no clear match exists.
        if major {
            break;
        }
    }
    result.sort_by_key(|(rank, _)| std::cmp::Reverse(*rank));
    let mut seen = std::collections::BTreeSet::new();
    Ok(result
        .into_iter()
        .map(|(_, p)| p)
        .filter(|p| seen.insert(p.point()))
        .take(6)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn coordinates_are_local_and_invalid_coordinates_never_go_to_the_network() {
        let offline = |_: &str| panic!("unexpected lookup");
        let results = search("-23.5， 151.20", "zh", offline).unwrap();
        assert_eq!(results[0].latitude, -23.5);
        for s in ["902,40", "0,-181", "NaN,2", "1.3,foo", "1,a&b", "X"] {
            assert_eq!(search(s, "zh", |_| panic!()).unwrap_err(), Error::Location);
        }
        assert_eq!(encode("海& a#"), "%E6%B5%B7%26%20a%23");
    }
    #[test]
    fn deduplicates_different_spellings_of_the_same_location() {
        let p=place(&json!({"name":"台北市","admin2":"臺北市","admin1":"臺灣省 or 台灣省","country":"台湾","country_code":"TW","latitude":25.04,"longitude":121.52})).unwrap();
        assert_eq!(p.area, "臺灣省");
    }
    #[test]
    fn searches_use_local_forms_and_not_unrelated_homophones() {
        for (name, key, lang) in [
            ("東京", "東京都", "ja"),
            ("大阪", "大阪市", "ja"),
            ("서울", "서울특별시", "ko"),
            ("臺北", "台北市", "zh"),
        ] {
            let result = search(name, lang, |candidate| {
                assert!(!candidate.is_ascii(), "unexpected romanization {candidate}");
                Ok(if candidate == key {
                    vec![json!({"name":key,"feature_code":"PPLC","latitude":30.,"longitude":105.})]
                } else {
                    vec![]
                })
            })
            .unwrap();
            assert_eq!(result[0].name, key);
        }
        let unknown = search("春城", "zh", |name| {
            Ok(if name.is_ascii() {
                vec![json!({"name":"Chunchengwan","latitude":2.0,"longitude":3.0})]
            } else {
                vec![]
            })
        })
        .unwrap();
        assert!(unknown.is_empty());
    }
    #[test]
    fn city_qualifiers_and_duplicate_locations() {
        let mut queries = Vec::new();
        let rows=search("长沙","zh",|q|{
            queries.push(q.to_owned());
            Ok(if q=="长沙"{
                vec![json!({"name":"长沙","latitude":20,"longitude":110,"admin1":"海南","population":3})]
            }else{
                vec![json!({"name":"长沙市","latitude":28.2,"longitude":113,"admin1":"湖南","feature_code":"PPLA"});2]
            })
        }).unwrap();
        assert_eq!(queries, ["长沙", "长沙市"]);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].area, "湖南");
        assert!(
            Place::from(&json!({"name":"test\nbad","area":"","latitude":1,"longitude":1}))
                .is_none()
        );
    }
}
