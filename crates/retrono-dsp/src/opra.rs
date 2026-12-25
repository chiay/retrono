use retrono_core::{OpraProfile, PeQBand, PeQChannel, PeQFilterType};
use serde_json::Value;
use std::collections::HashMap;

pub const OPRA_DATABASE_URL: &str =
    "https://raw.githubusercontent.com/opra-project/OPRA/main/dist/database_v1.jsonl";
pub const OPRA_REPO_URL: &str = "https://github.com/opra-project/OPRA";
pub const CC_BY_SA_4_URL: &str = "https://creativecommons.org/licenses/by-sa/4.0/";

/// Parses the `opra-project/OPRA` `dist/database_v1.jsonl` catalog format.
pub fn parse_opra_jsonl(input: &str) -> Vec<OpraProfile> {
    let mut vendors: HashMap<String, String> = HashMap::new();
    let mut products: HashMap<String, (String, String)> = HashMap::new();
    let mut raw_eqs: Vec<(String, Value)> = Vec::new();

    for line in input.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(obj) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let Some(rec_type) = obj.get("type").and_then(Value::as_str) else {
            continue;
        };
        let Some(id) = obj.get("id").and_then(Value::as_str) else {
            continue;
        };
        let Some(data) = obj.get("data") else {
            continue;
        };
        match rec_type {
            "vendor" => {
                if let Some(name) = data.get("name").and_then(Value::as_str) {
                    vendors.insert(id.to_string(), name.to_string());
                }
            }
            "product" => {
                let name = data
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or(id)
                    .to_string();
                let vendor_id = data
                    .get("vendor_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                products.insert(id.to_string(), (name, vendor_id));
            }
            "eq" => {
                if data.get("type").and_then(Value::as_str) == Some("parametric_eq") {
                    raw_eqs.push((id.to_string(), data.clone()));
                }
            }
            _ => {}
        }
    }

    let mut out = Vec::with_capacity(raw_eqs.len());
    for (id, data) in raw_eqs {
        let product_id = data.get("product_id").and_then(Value::as_str).unwrap_or("");
        let (product_name, vendor_id) = products
            .get(product_id)
            .cloned()
            .unwrap_or_else(|| (product_id.to_string(), String::new()));
        let vendor_name = vendors
            .get(&vendor_id)
            .cloned()
            .unwrap_or_else(|| vendor_id.clone());
        let author = data
            .get("author")
            .and_then(Value::as_str)
            .unwrap_or("OPRA")
            .to_string();
        let details = data
            .get("details")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let Some(params) = data.get("parameters") else {
            continue;
        };
        let gain_db = params.get("gain_db").and_then(Value::as_f64).unwrap_or(0.0);
        let Some(raw_bands) = params.get("bands").and_then(Value::as_array) else {
            continue;
        };

        let mut bands = Vec::with_capacity(raw_bands.len());
        for rb in raw_bands {
            let filter_type = match rb.get("type").and_then(Value::as_str).unwrap_or("peak_dip") {
                "low_shelf" => PeQFilterType::LowShelf,
                "high_shelf" => PeQFilterType::HighShelf,
                "low_pass" => PeQFilterType::LowPass,
                "high_pass" => PeQFilterType::HighPass,
                "band_pass" => PeQFilterType::BandPass,
                "notch" => PeQFilterType::Notch,
                _ => PeQFilterType::Bell,
            };
            let freq_hz = rb.get("frequency").and_then(Value::as_f64).unwrap_or(1000.0);
            let b_gain = rb.get("gain_db").and_then(Value::as_f64).unwrap_or(0.0);
            let q = rb.get("q").and_then(Value::as_f64).unwrap_or(0.71);
            bands.push(PeQBand {
                enabled: true,
                filter_type,
                freq_hz,
                gain_db: b_gain,
                q,
                channel: PeQChannel::Both,
            });
        }
        if !bands.is_empty() {
            out.push(OpraProfile {
                id,
                vendor: vendor_name,
                product: product_name,
                author,
                details,
                gain_db,
                bands,
            });
        }
    }
    out.sort_by(|a, b| a.display_name().cmp(&b.display_name()).then_with(|| a.author.cmp(&b.author)));
    out
}

pub fn search_opra(profiles: &[OpraProfile], query: &str, limit: usize) -> Vec<OpraProfile> {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    if tokens.is_empty() {
        return profiles.iter().take(limit).cloned().collect();
    }
    profiles
        .iter()
        .filter(|p| {
            let hay = format!("{} {} {} {}", p.vendor, p.product, p.author, p.details)
                .to_ascii_lowercase();
            tokens.iter().all(|t| hay.contains(t))
        })
        .take(limit)
        .cloned()
        .collect()
}

/// Loads generic offline starter headphone EQ curves from standalone JSON data
/// kept separate from Apache-2.0 source code.
pub fn builtin_opra_profiles() -> Vec<OpraProfile> {
    let raw = include_str!("../data/starter_eq_profiles.json");
    let Ok(mut doc) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let Some(profiles_val) = doc.get_mut("profiles").map(Value::take) else {
        return Vec::new();
    };
    serde_json::from_value(profiles_val).unwrap_or_default()
}
