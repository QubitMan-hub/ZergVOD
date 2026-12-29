//! Market value of gear from the Albion Data Project, cached for 6 hours in `prices.json`, the same
//! file ZergVOD 4 wrote.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::Value;
use zergvod_core::{atomic_write_json, AlbionServer};

use crate::api::{get_json, list, num, text, Fetch};
use crate::format::url_encode;

const FRESH_SECS: f64 = 6.0 * 3_600.0;
const KEEP_SECS: f64 = 7.0 * 86_400.0;

/// `<server>|<item>|<quality>` to price and the time it was asked for.
type Cache = BTreeMap<String, (f64, f64)>;

pub(crate) struct Prices {
    path: PathBuf,
    cache: Mutex<Option<Cache>>,
}

fn host(server: AlbionServer) -> &'static str {
    match server {
        AlbionServer::Americas => "https://west.albion-online-data.com",
        AlbionServer::Europe => "https://europe.albion-online-data.com",
        AlbionServer::Asia => "https://east.albion-online-data.com",
    }
}

fn parse_cache(json: &str) -> Cache {
    let entries: BTreeMap<String, Value> =
        serde_json::from_str(json.trim_start_matches('\u{feff}')).unwrap_or_default();
    entries
        .into_iter()
        .filter_map(|(key, v)| match list(&v) {
            [price, at] => Some((key, (num(price), num(at)))),
            _ => None,
        })
        .collect()
}

/// A number without `.0` if it is whole, as ZergVOD 4 wrote it.
pub(crate) fn json_number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 9e15 {
        Value::from(value as i64)
    } else {
        Value::from(value)
    }
}

impl Prices {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            cache: Mutex::new(None),
        }
    }

    /// What a player wore, in silver. Food and potions do not count. 0 if unknown.
    pub fn gear_value(
        &self,
        fetch: &dyn Fetch,
        server: AlbionServer,
        player: &Value,
        now_secs: f64,
    ) -> f64 {
        let Some(equipment) = player["Equipment"].as_object() else {
            return 0.0;
        };
        let items: Vec<(String, u32)> = equipment
            .iter()
            .filter(|(slot, _)| !matches!(slot.as_str(), "Potion" | "Food"))
            .map(|(_, item)| {
                let quality = (num(&item["Quality"]) as u32).max(1);
                (text(&item["Type"]), quality)
            })
            .filter(|(item, _)| !item.is_empty())
            .collect();
        if items.is_empty() {
            return 0.0;
        }
        let key = |item: &str, quality: u32| format!("{}|{item}|{quality}", server.as_str());

        // Held during the request, so that two callers do not ask for the same items.
        let mut guard = crate::lock(&self.cache);
        let cache = guard.get_or_insert_with(|| {
            std::fs::read_to_string(&self.path)
                .map_or_else(|_| Cache::new(), |json| parse_cache(&json))
        });
        let missing: Vec<&(String, u32)> = items
            .iter()
            .filter(|(item, quality)| {
                cache
                    .get(&key(item, *quality))
                    .is_none_or(|(_, at)| now_secs - at > FRESH_SECS)
            })
            .collect();
        if !missing.is_empty() {
            match request(fetch, server, &missing) {
                Ok(seen) => {
                    for (item, quality) in &missing {
                        let price = market_price(&seen, item, *quality);
                        cache.insert(key(item, *quality), (price, now_secs));
                    }
                    self.save(cache, now_secs);
                }
                Err(e) => tracing::info!("prices: {e}"),
            }
        }
        items
            .iter()
            .filter_map(|(item, quality)| cache.get(&key(item, *quality)))
            .map(|(price, _)| price)
            .sum()
    }

    fn save(&self, cache: &Cache, now_secs: f64) {
        let keep: BTreeMap<&String, [Value; 2]> = cache
            .iter()
            .filter(|(_, (_, at))| now_secs - at < KEEP_SECS)
            .map(|(key, (price, at))| (key, [json_number(*price), json_number(*at)]))
            .collect();
        if let Err(e) = atomic_write_json(&self.path, &keep) {
            tracing::info!("could not save prices: {e}");
        }
    }
}

/// Lowest sell prices by item and quality, one per city.
fn request(
    fetch: &dyn Fetch,
    server: AlbionServer,
    missing: &[&(String, u32)],
) -> Result<BTreeMap<(String, u32), Vec<f64>>, String> {
    let ids: BTreeSet<&str> = missing.iter().map(|(item, _)| item.as_str()).collect();
    let ids: Vec<&str> = ids.into_iter().collect();
    let url = format!(
        "{}/api/v2/stats/prices/{}.json?qualities=1,2,3,4,5",
        host(server),
        url_encode(&ids.join(","), b",@")
    );
    let mut seen: BTreeMap<(String, u32), Vec<f64>> = BTreeMap::new();
    for row in list(&get_json(fetch, &url)?) {
        let price = num(&row["sell_price_min"]);
        if price > 0.0 {
            let key = (text(&row["item_id"]), num(&row["quality"]) as u32);
            seen.entry(key).or_default().push(price);
        }
    }
    Ok(seen)
}

/// The median over the cities is a fair cost of replacing an item. Any quality if the exact one is
/// not on sale.
fn market_price(seen: &BTreeMap<(String, u32), Vec<f64>>, item: &str, quality: u32) -> f64 {
    let mut prices = match seen.get(&(item.to_string(), quality)) {
        Some(prices) => prices.clone(),
        None => seen
            .iter()
            .filter(|((id, _), _)| id == item)
            .flat_map(|(_, prices)| prices.iter().copied())
            .collect(),
    };
    prices.sort_by(f64::total_cmp);
    prices.get(prices.len() / 2).copied().unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::FakeFetch;
    use serde_json::json;

    fn wearing() -> Value {
        json!({"Equipment": {
            "MainHand": {"Type": "T8_2H_BOW", "Quality": 2},
            "Bag": {"Type": "T4_BAG", "Quality": 0},
            "OffHand": null,
            "Potion": {"Type": "T4_POTION_HEAL"},
            "Food": {"Type": "T7_MEAL_PIE"}
        }})
    }

    #[test]
    fn reads_the_cache_of_version_4_without_a_request() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("prices.json");
        let old = r#"{"asia|T8_2H_BOW|2":[100000,1700000000],"asia|T4_BAG|1":[2500.5,1700000000]}"#;
        std::fs::write(&path, old).expect("cache");
        let fetch = FakeFetch::default();
        let value = Prices::new(path).gear_value(&fetch, AlbionServer::Asia, &wearing(), 1.7e9);
        assert_eq!(value, 102_500.5);
        assert!(fetch.requests().is_empty());
    }

    #[test]
    fn asks_once_takes_the_median_and_writes_the_same_form() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("prices.json");
        let rows = json!([
            {"item_id": "T8_2H_BOW", "quality": 2, "sell_price_min": 300},
            {"item_id": "T8_2H_BOW", "quality": 2, "sell_price_min": 100},
            {"item_id": "T8_2H_BOW", "quality": 2, "sell_price_min": 0},
            {"item_id": "T4_BAG", "quality": 3, "sell_price_min": 7}
        ]);
        let fetch = FakeFetch::default().answer("/api/v2/stats/prices/", &rows);
        let prices = Prices::new(path.clone());
        for _ in 0..2 {
            let value = prices.gear_value(&fetch, AlbionServer::Europe, &wearing(), 1_000.0);
            assert_eq!(value, 307.0);
        }
        assert_eq!(
            fetch.requests(),
            ["https://europe.albion-online-data.com/api/v2/stats/prices/T4_BAG,T8_2H_BOW.json?qualities=1,2,3,4,5"]
        );
        assert_eq!(
            std::fs::read_to_string(path)
                .expect("cache")
                .replace([' ', '\n', '\r'], ""),
            r#"{"europe|T4_BAG|1":[7,1000],"europe|T8_2H_BOW|2":[300,1000]}"#
        );
    }
}
