/// Triangular PDF dither with 1st-order error-feedback noise shaping for float-to-integer quantization.
#[derive(Debug, Clone)]
pub struct TpdfDither {
    rng_state: u64,
    prev_err: Vec<f64>,
}

impl Default for TpdfDither {
    fn default() -> Self {
        Self::new()
    }
}

impl TpdfDither {
    pub fn new() -> Self {
        Self {
            rng_state: 0x9E37_79B9_7F4A_7C15,
            prev_err: Vec::new(),
        }
    }

    #[inline]
    fn next_uniform(&mut self) -> f64 {
        let mut x = self.rng_state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng_state = x;
        let bits = x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11;
        bits as f64 * (1.0 / ((1u64 << 53) as f64))
    }

    #[inline]
    fn next_tpdf(&mut self) -> f64 {
        self.next_uniform() - self.next_uniform()
    }

    /// Quantizes normalized `f64` samples in `[-1.0, 1.0]` into MSB-aligned `i32` containers.
    pub fn quantize_to_i32(
        &mut self,
        src: &[f64],
        channels: usize,
        bit_depth: u8,
        enable_dither: bool,
        out: &mut Vec<i32>,
    ) {
        out.clear();
        out.reserve(src.len());
        let ch = channels.max(1);
        if self.prev_err.len() != ch {
            self.prev_err.resize(ch, 0.0);
        }

        let effective_bits = match bit_depth {
            1..=16 => 16,
            17..=24 => 24,
            _ => 32,
        };
        let scale = (1i64 << (effective_bits - 1)) as f64;
        let max_q = scale - 1.0;
        let min_q = -scale;
        let shift = 32 - effective_bits;

        for (idx, &x) in src.iter().enumerate() {
            let c = idx % ch;
            let scaled = (x * scale).clamp(min_q, max_q);
            let shaped = if enable_dither && effective_bits < 32 {
                let err_fb = self.prev_err[c] * 0.5;
                let dither = self.next_tpdf();
                let v = scaled - err_fb + dither;
                let q = v.round().clamp(min_q, max_q);
                // Exact 1st-order FIR error-feedback noise shaping: H(z) = 1 - 0.5 * z^-1.
                self.prev_err[c] = q - (scaled - err_fb);
                q
            } else {
                scaled.round().clamp(min_q, max_q)
            };
            let val_i32 = shaped as i32;
            out.push(val_i32 << shift);
        }
    }
}
