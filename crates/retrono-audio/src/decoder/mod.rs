pub mod dsd;
pub mod symphonia_dec;

use retrono_core::{AudioDecoder, CoreResult};
use std::path::Path;

pub fn open_decoder(path: &Path) -> CoreResult<Box<dyn AudioDecoder>> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    match ext.as_str() {
        "dsf" | "dff" => Ok(Box::new(dsd::DsdDecoder::open(path)?)),
        _ => {
            #[cfg(feature = "ffmpeg")]
            {
                if matches!(ext.as_str(), "wv" | "ape" | "iso") {
                    return Err(retrono_core::CoreError::Unsupported(
                        "ffmpeg fallback decoder hook enabled; backend not yet linked".into(),
                    ));
                }
            }
            Ok(Box::new(symphonia_dec::SymphoniaDecoder::open(path)?))
        }
    }
}
