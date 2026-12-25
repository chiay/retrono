use retrono_core::{OpraProfile, PeQBand, PeQChannel, PeQFilterType};
use serde_json::Value;
use std::collections::HashMap;

pub const OPRA_DATABASE_URL: &str =
    "https://raw.githubusercontent.com/opra-project/OPRA/main/dist/database_v1.jsonl";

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

fn band(filter_type: PeQFilterType, freq_hz: f64, gain_db: f64, q: f64) -> PeQBand {
    PeQBand {
        enabled: true,
        filter_type,
        freq_hz,
        gain_db,
        q,
        channel: PeQChannel::Both,
    }
}

/// Curated offline starter catalog so OPRA works immediately with zero network access.
pub fn builtin_opra_profiles() -> Vec<OpraProfile> {
    use PeQFilterType::*;
    vec![
        OpraProfile {
            id: "sennheiser:hd600::harman".into(),
            vendor: "Sennheiser".into(),
            product: "HD 600".into(),
            author: "oratory1990".into(),
            details: "Harman AE/OE 2018 target".into(),
            gain_db: -5.5,
            bands: vec![
                band(LowShelf, 105.0, 5.5, 0.71),
                band(Bell, 3200.0, -2.5, 2.2),
                band(HighShelf, 10000.0, 1.5, 0.71),
            ],
        },
        OpraProfile {
            id: "sennheiser:hd650::harman".into(),
            vendor: "Sennheiser".into(),
            product: "HD 650".into(),
            author: "oratory1990".into(),
            details: "Harman AE/OE 2018 target".into(),
            gain_db: -6.0,
            bands: vec![
                band(LowShelf, 105.0, 5.5, 0.71),
                band(Bell, 180.0, -2.0, 0.7),
                band(Bell, 3000.0, -1.8, 2.5),
                band(HighShelf, 10000.0, 3.0, 0.71),
            ],
        },
        OpraProfile {
            id: "sennheiser:hd800s::harman".into(),
            vendor: "Sennheiser".into(),
            product: "HD 800 S".into(),
            author: "oratory1990".into(),
            details: "Harman AE/OE 2018 target".into(),
            gain_db: -5.8,
            bands: vec![
                band(LowShelf, 105.0, 5.5, 0.71),
                band(Bell, 2100.0, 2.5, 1.6),
                band(Bell, 5800.0, -4.5, 3.5),
                band(HighShelf, 10000.0, -1.5, 0.71),
            ],
        },
        OpraProfile {
            id: "hifiman:sundara::harman".into(),
            vendor: "HiFiMAN".into(),
            product: "Sundara".into(),
            author: "oratory1990".into(),
            details: "Harman AE/OE 2018 target".into(),
            gain_db: -5.5,
            bands: vec![
                band(LowShelf, 105.0, 5.5, 0.71),
                band(Bell, 2000.0, 2.2, 2.0),
                band(HighShelf, 10000.0, -2.0, 0.71),
            ],
        },
        OpraProfile {
            id: "hifiman:arya::harman".into(),
            vendor: "HiFiMAN".into(),
            product: "Arya".into(),
            author: "oratory1990".into(),
            details: "Harman AE/OE 2018 target".into(),
            gain_db: -5.0,
            bands: vec![
                band(LowShelf, 105.0, 4.5, 0.71),
                band(Bell, 1800.0, 3.0, 1.8),
                band(Bell, 4200.0, -2.5, 3.0),
            ],
        },
        OpraProfile {
            id: "beyerdynamic:dt1990pro::harman".into(),
            vendor: "Beyerdynamic".into(),
            product: "DT 1990 Pro".into(),
            author: "oratory1990".into(),
            details: "Analytical pads, Harman target".into(),
            gain_db: -4.8,
            bands: vec![
                band(LowShelf, 105.0, 4.5, 0.71),
                band(Bell, 4000.0, 2.0, 2.0),
                band(Bell, 8300.0, -6.5, 3.2),
            ],
        },
        OpraProfile {
            id: "beyerdynamic:dt770pro::harman".into(),
            vendor: "Beyerdynamic".into(),
            product: "DT 770 Pro".into(),
            author: "oratory1990".into(),
            details: "80/250 ohm, Harman target".into(),
            gain_db: -4.2,
            bands: vec![
                band(Bell, 210.0, 3.0, 1.4),
                band(Bell, 3700.0, 3.5, 2.5),
                band(Bell, 8500.0, -5.0, 3.0),
            ],
        },
        OpraProfile {
            id: "focal:clear::harman".into(),
            vendor: "Focal".into(),
            product: "Clear".into(),
            author: "oratory1990".into(),
            details: "Harman AE/OE 2018 target".into(),
            gain_db: -4.5,
            bands: vec![
                band(LowShelf, 105.0, 4.0, 0.71),
                band(Bell, 1300.0, -1.8, 2.0),
                band(HighShelf, 10000.0, 1.8, 0.71),
            ],
        },
        OpraProfile {
            id: "sony:mdr7506::harman".into(),
            vendor: "Sony".into(),
            product: "MDR-7506".into(),
            author: "AutoEQ".into(),
            details: "Harman AE/OE 2018 target".into(),
            gain_db: -4.5,
            bands: vec![
                band(LowShelf, 105.0, 4.0, 0.71),
                band(Bell, 3500.0, -3.2, 2.4),
                band(Bell, 9200.0, -3.8, 3.5),
            ],
        },
        OpraProfile {
            id: "moondrop:blessing3::harman".into(),
            vendor: "Moondrop".into(),
            product: "Blessing 3".into(),
            author: "AutoEQ".into(),
            details: "Harman IE 2019 target".into(),
            gain_db: -3.5,
            bands: vec![
                band(LowShelf, 105.0, 3.0, 0.71),
                band(Bell, 2800.0, -1.5, 2.0),
                band(HighShelf, 10000.0, -1.0, 0.71),
            ],
        },
    ]
}
