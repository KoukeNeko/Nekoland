//! Exchange rates for the calculator's currencies, from ExchangeRate-API's open endpoint
//! (https://www.exchangerate-api.com), kept in the cache folder and asked again once half a
//! day old. Only the base currency is sent; nothing typed is.

use std::{collections::HashMap, path::PathBuf};

use gtk::glib;
use serde::{Deserialize, Serialize};

const URL: &str = "https://open.er-api.com/v6/latest/USD";
/// How old the rates kept may be before they are asked for again, in seconds.
const FRESH: i64 = 12 * 3600;

#[derive(Deserialize, Serialize)]
pub struct Rates {
    /// How many of each currency one US dollar is.
    rates: HashMap<String, f64>,
    /// When ExchangeRate-API last updated them, in seconds since the epoch.
    time_last_update_unix: i64,
    /// When they were asked for here.
    #[serde(default)]
    fetched: i64,
}

impl Rates {
    /// `amount` of `from` in `to`; None when either is not listed.
    pub fn convert(&self, amount: f64, from: &str, to: &str) -> Option<f64> {
        Some(amount * self.rates.get(to)? / self.rates.get(from)?)
    }

    /// The day they are from, as 12月9日.
    pub fn day(&self) -> String {
        glib::DateTime::from_unix_local(self.time_last_update_unix)
            .and_then(|time| time.format("%-m月%-d日"))
            .map(|day| day.to_string())
            .unwrap_or_default()
    }

    pub fn stale(&self) -> bool {
        super::store::now() - self.fetched > FRESH
    }
}

fn path() -> PathBuf {
    glib::user_cache_dir().join("nekoland").join("rates.json")
}

/// The rates kept from last time, however old.
pub fn kept() -> Option<Rates> {
    crate::atomic_write::read_json(&path())
}

/// Asks for today's rates and keeps them; blocks, so it runs on a thread of its own.
pub fn fetch() -> Option<Rates> {
    let answer = std::process::Command::new("curl")
        .args(["-fsS", "--max-time", "5", URL])
        .output()
        .inspect_err(|err| eprintln!("rates: curl: {err}"))
        .ok()?;
    if !answer.status.success() {
        eprintln!("rates: {}", String::from_utf8_lossy(&answer.stderr).trim());
        return None;
    }
    let mut rates = parse(&answer.stdout)?;
    rates.fetched = super::store::now();
    if let Ok(bytes) = serde_json::to_vec(&rates) {
        if let Err(err) = crate::atomic_write::write_atomic(&path(), bytes) {
            eprintln!("rates: {err}");
        }
    }
    Some(rates)
}

fn parse(answer: &[u8]) -> Option<Rates> {
    let value: serde_json::Value = serde_json::from_slice(answer).ok()?;
    if value.get("result")?.as_str()? != "success" {
        return None;
    }
    serde_json::from_value(value).ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn rates_are_read_from_the_answer_and_convert_through_the_dollar() {
        let answer = br#"{"result":"success","time_last_update_unix":1765238400,"base_code":"USD",
            "rates":{"USD":1,"EUR":0.5,"TWD":30}}"#;
        let rates = super::parse(answer).unwrap();
        assert_eq!(rates.convert(10.0, "EUR", "TWD"), Some(600.0));
        assert_eq!(rates.convert(10.0, "EUR", "XYZ"), None);
        assert!(super::parse(br#"{"result":"error","error-type":"unknown-code"}"#).is_none());
    }
}
