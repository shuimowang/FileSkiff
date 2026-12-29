//! Latest successful forecast only. The cache is separate from the layout
//! revision, has no names or raw coordinates, and is safe to discard.
use super::{EXPIRES, MAX_PLACES, PROVIDER, Point, Report};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
};

pub(crate) const NAME: &str = "weather-cache.json";
const FORMAT: &str = "FileSkiff.Weather/1";
const MAX: u64 = 128 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileData {
    format: String,
    forecasts: BTreeMap<String, Report>,
}
fn key(point: Point) -> String {
    let mut sha = Sha256::new();
    sha.update(PROVIDER.id());
    sha.update(point.lat.to_be_bytes());
    sha.update(point.lon.to_be_bytes());
    format!("{:x}", sha.finalize())
}
fn decode(file: &File) -> Option<FileData> {
    let attr = file.metadata().ok()?;
    if !attr.is_file()
        || attr.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || attr.len() > MAX
    {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX {
        return None;
    }
    let data: FileData = serde_json::from_slice(&bytes).ok()?;
    (data.format == FORMAT
        && data.forecasts.len() <= MAX_PLACES
        && data
            .forecasts
            .iter()
            .all(|(k, r)| k.len() == 64 && k.bytes().all(|b| b.is_ascii_hexdigit()) && r.valid()))
    .then_some(data)
}
pub(crate) fn owns(file: &File) -> bool {
    decode(file).is_some()
}

fn read(storage: &Path) -> io::Result<FileData> {
    match OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(storage.join(NAME))
    {
        Ok(f) => decode(&f).ok_or(io::ErrorKind::InvalidData.into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(FileData {
            format: FORMAT.into(),
            forecasts: BTreeMap::new(),
        }),
        Err(e) => Err(e),
    }
}
fn write(storage: &Path, data: &FileData) -> io::Result<()> {
    let mut stage = tempfile::Builder::new()
        .prefix(".weather-")
        .suffix(".tmp")
        .tempfile_in(storage)?;
    let bytes = serde_json::to_vec(data)?;
    if bytes.len() as u64 > MAX {
        return Err(io::ErrorKind::InvalidData.into());
    }
    stage.write_all(&bytes)?;
    stage.persist(storage.join(NAME)).map_err(|e| e.error)?;
    Ok(())
}
pub(crate) fn load(storage: &Path, active: &[Point], now: u64) -> Vec<(Point, Report)> {
    let Ok(mut file) = read(storage) else {
        return vec![];
    };
    let before = file.forecasts.len();
    let keys: BTreeMap<_, _> = active.iter().map(|&p| (key(p), p)).collect();
    file.forecasts
        .retain(|k, r| keys.contains_key(k) && r.received <= now && now - r.received < EXPIRES);
    if before != file.forecasts.len() {
        let _ = write(storage, &file);
    }
    file.forecasts
        .into_iter()
        .map(|(k, v)| (keys[&k], v))
        .collect()
}
pub(crate) fn store(storage: &Path, point: Point, r: &Report) {
    if !r.valid() {
        return;
    }
    let Ok(mut file) = read(storage) else { return };
    file.forecasts.insert(key(point), r.clone());
    if file.forecasts.len() <= MAX_PLACES {
        let _ = write(storage, &file);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::weather::{Day, Hour};
    #[test]
    fn cache_is_bounded_pruned_on_removal_and_never_overwrites_unrelated_files() {
        let dir = tempfile::tempdir().unwrap();
        let storage = dir.path();
        let p = Point::new(35.451, 105.367).unwrap();
        let t = 1798560000;
        let current = Hour {
            time: t,
            temp: 6,
            rain: None,
            code: 3,
            day: true,
        };
        let r = Report {
            received: t,
            offset: 0,
            current: current.clone(),
            feels: Some(2),
            wind: None,
            humidity: Some(90),
            hours: vec![Hour {
                time: t + 3600,
                ..current
            }],
            days: vec![Day {
                time: t,
                low: 3,
                high: 6,
                code: 3,
                rain: Some(66),
            }],
        };
        assert!(load(storage, &[p], t).is_empty());
        let path = storage.join(NAME);
        assert!(!path.exists());
        store(storage, p, &r);
        assert!(owns(&File::open(&path).unwrap()));
        assert_eq!(load(storage, &[p], t + 1200).len(), 1);
        assert!(load(storage, &[p], t + EXPIRES).is_empty());
        store(storage, p, &r);
        assert!(load(storage, &[], t).is_empty());
        assert!(load(storage, &[p], t).is_empty());
        std::fs::write(&path, b"personal").unwrap();
        store(storage, p, &r);
        assert_eq!(std::fs::read(&path).unwrap(), b"personal");
        assert!(!owns(&File::open(&path).unwrap()));
    }
}
