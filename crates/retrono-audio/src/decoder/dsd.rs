use retrono_core::{AudioDecoder, AudioFormat, Codec, CoreError, CoreResult, DecodedChunk, SampleEncoding};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const BASE_DSD_RATE: u32 = 44_100;
const CHUNK_FRAMES_PER_CHANNEL: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DsdContainer {
    Dsf {
        block_size_per_channel: usize,
        lsb_first: bool,
    },
    Dff,
}

pub struct DsdDecoder {
    file: File,
    format: AudioFormat,
    container: DsdContainer,
    data_offset: u64,
    data_len: u64,
    bytes_read: u64,
    total_samples: u64,
    samples_remaining: u64,
    duration_secs: f64,
    raw_block: Vec<u8>,
}

impl DsdDecoder {
    pub fn open(path: &Path) -> CoreResult<Self> {
        let mut file = File::open(path)?;
        let mut magic = [0u8; 4];
        file.read_exact(&mut magic)?;
        file.seek(SeekFrom::Start(0))?;

        match &magic {
            b"DSD " => Self::parse_dsf(file),
            b"FRM8" => Self::parse_dff(file),
            _ => Err(CoreError::Unsupported("unrecognized DSD container".into())),
        }
    }

    fn parse_dsf(mut file: File) -> CoreResult<Self> {
        let mut dsd_hdr = [0u8; 28];
        file.read_exact(&mut dsd_hdr)?;
        if &dsd_hdr[0..4] != b"DSD " {
            return Err(CoreError::Unsupported("invalid DSF header".into()));
        }

        let mut fmt_hdr = [0u8; 52];
        file.read_exact(&mut fmt_hdr)?;
        if &fmt_hdr[0..4] != b"fmt " {
            return Err(CoreError::Unsupported("missing DSF fmt chunk".into()));
        }

        let channels = u32::from_le_bytes(fmt_hdr[24..28].try_into().unwrap()) as u16;
        let sample_rate = u32::from_le_bytes(fmt_hdr[28..32].try_into().unwrap());
        let bits_per_sample = u32::from_le_bytes(fmt_hdr[32..36].try_into().unwrap());
        let sample_count = u64::from_le_bytes(fmt_hdr[36..44].try_into().unwrap());
        let block_size = u32::from_le_bytes(fmt_hdr[44..48].try_into().unwrap()) as usize;

        if channels == 0 || sample_rate == 0 || block_size == 0 {
            return Err(CoreError::Unsupported("invalid DSF format parameters".into()));
        }

        let mut data_hdr = [0u8; 12];
        file.read_exact(&mut data_hdr)?;
        if &data_hdr[0..4] != b"data" {
            return Err(CoreError::Unsupported("missing DSF data chunk".into()));
        }
        let data_chunk_size = u64::from_le_bytes(data_hdr[4..12].try_into().unwrap());
        let data_len = data_chunk_size.saturating_sub(12);
        let data_offset = file.stream_position()?;
        let rate_multiplier = (sample_rate / BASE_DSD_RATE).max(1) as u16;
        let total_samples = if sample_count > 0 {
            sample_count
        } else {
            (data_len / channels as u64) * 8
        };

        Ok(Self {
            file,
            format: AudioFormat {
                codec: Codec::Dsd,
                encoding: SampleEncoding::Dsd { rate_multiplier },
                sample_rate,
                bit_depth: 1,
                channels,
            },
            // DSF stores 1-bit samples LSB-first; DoP and raw MSB pipelines expect MSB-first.
            container: DsdContainer::Dsf {
                block_size_per_channel: block_size,
                lsb_first: bits_per_sample == 1,
            },
            data_offset,
            data_len,
            bytes_read: 0,
            total_samples,
            samples_remaining: total_samples,
            duration_secs: total_samples as f64 / sample_rate as f64,
            raw_block: Vec::new(),
        })
    }

    fn parse_dff(mut file: File) -> CoreResult<Self> {
        let mut frm = [0u8; 16];
        file.read_exact(&mut frm)?;
        if &frm[0..4] != b"FRM8" || &frm[12..16] != b"DSD " {
            return Err(CoreError::Unsupported("invalid DFF/DSDIFF header".into()));
        }
        let total_end = 12u64.saturating_add(u64::from_be_bytes(frm[4..12].try_into().unwrap()));

        let mut sample_rate = 0u32;
        let mut channels = 0u16;
        let mut data_offset = 0u64;
        let mut data_len = 0u64;

        while file.stream_position()? + 12 <= total_end {
            let mut ch = [0u8; 12];
            if file.read_exact(&mut ch).is_err() {
                break;
            }
            let id = &ch[0..4];
            let size = u64::from_be_bytes(ch[4..12].try_into().unwrap());
            let body_start = file.stream_position()?;
            let body_end = body_start.saturating_add(size);

            if id == b"PROP" {
                let mut prop_type = [0u8; 4];
                file.read_exact(&mut prop_type)?;
                if &prop_type == b"SND " {
                    while file.stream_position()? + 12 <= body_end {
                        let mut sub = [0u8; 12];
                        file.read_exact(&mut sub)?;
                        let sub_id = &sub[0..4];
                        let sub_size = u64::from_be_bytes(sub[4..12].try_into().unwrap());
                        let sub_start = file.stream_position()?;
                        match sub_id {
                            b"FS  " if sub_size >= 4 => {
                                let mut b = [0u8; 4];
                                file.read_exact(&mut b)?;
                                sample_rate = u32::from_be_bytes(b);
                            }
                            b"CHNL" if sub_size >= 2 => {
                                let mut b = [0u8; 2];
                                file.read_exact(&mut b)?;
                                channels = u16::from_be_bytes(b);
                            }
                            _ => {}
                        }
                        file.seek(SeekFrom::Start(sub_start + sub_size + (sub_size & 1)))?;
                    }
                }
            } else if id == b"DSD " {
                data_offset = body_start;
                data_len = size;
                if sample_rate > 0 && channels > 0 {
                    break;
                }
            }
            file.seek(SeekFrom::Start(body_end + (size & 1)))?;
            if sample_rate > 0 && channels > 0 && data_len > 0 {
                break;
            }
        }

        if channels == 0 || sample_rate == 0 || data_len == 0 {
            return Err(CoreError::Unsupported("incomplete DFF metadata or missing DSD chunk".into()));
        }
        // Ensure data_len is aligned to channel count so EOF/seek cannot slip channel order.
        let ch_u64 = channels as u64;
        data_len -= data_len % ch_u64;
        if data_len == 0 {
            return Err(CoreError::Unsupported("empty aligned DFF DSD chunk".into()));
        }
        let rate_multiplier = (sample_rate / BASE_DSD_RATE).max(1) as u16;
        let total_samples = (data_len / ch_u64) * 8;
        file.seek(SeekFrom::Start(data_offset))?;

        Ok(Self {
            file,
            format: AudioFormat {
                codec: Codec::Dsd,
                encoding: SampleEncoding::Dsd { rate_multiplier },
                sample_rate,
                bit_depth: 1,
                channels,
            },
            container: DsdContainer::Dff,
            data_offset,
            data_len,
            bytes_read: 0,
            total_samples,
            samples_remaining: total_samples,
            duration_secs: total_samples as f64 / sample_rate as f64,
            raw_block: Vec::new(),
        })
    }
}

impl DsdDecoder {
    fn decode_into(&mut self, out: &mut Vec<u8>) -> CoreResult<bool> {
        let remaining = self.data_len.saturating_sub(self.bytes_read);
        if remaining == 0 || self.samples_remaining == 0 {
            return Ok(false);
        }
        let ch = self.format.channels as usize;

        match self.container {
            DsdContainer::Dsf {
                block_size_per_channel,
                lsb_first,
            } => {
                let raw_block_len = block_size_per_channel * ch;
                let to_read = (raw_block_len as u64).min(remaining) as usize;
                self.raw_block.resize(to_read, 0);
                let n = read_full_or_eof(&mut self.file, &mut self.raw_block)?;
                if n == 0 {
                    return Ok(false);
                }
                self.bytes_read += n as u64;
                // Avoid out-of-bounds panic on short/truncated DSF tail blocks.
                let (per_ch, stride) = if n >= raw_block_len {
                    (block_size_per_channel, block_size_per_channel)
                } else {
                    let pc = n / ch;
                    (pc, pc)
                };
                if per_ch == 0 {
                    return Ok(false);
                }
                // Trim Sony DSF trailing 0x00 block padding using `sample_count` (0x00 is full-scale -1.0 DC in DSD).
                let full_valid_bytes = (self.samples_remaining / 8) as usize;
                let rem_bits = (self.samples_remaining % 8) as u32;
                let needed_bytes = full_valid_bytes + usize::from(rem_bits > 0);
                let valid_per_ch = per_ch.min(needed_bytes);
                if valid_per_ch == 0 {
                    self.samples_remaining = 0;
                    return Ok(false);
                }
                out.clear();
                out.reserve(valid_per_ch * ch);
                for i in 0..valid_per_ch {
                    for c in 0..ch {
                        let mut byte = self.raw_block[c * stride + i];
                        if lsb_first {
                            byte = byte.reverse_bits();
                        }
                        if rem_bits > 0 && i == full_valid_bytes {
                            // Mask unused trailing bits with DSD silence pattern (0x69) in MSB-first order.
                            let valid_mask: u8 = !((1u8 << (8 - rem_bits)) - 1);
                            byte = (byte & valid_mask) | (0x69u8 & !valid_mask);
                        }
                        out.push(byte);
                    }
                }
                if valid_per_ch == needed_bytes && rem_bits > 0 {
                    self.samples_remaining = 0;
                } else {
                    self.samples_remaining = self
                        .samples_remaining
                        .saturating_sub(valid_per_ch as u64 * 8);
                }
                Ok(true)
            }
            DsdContainer::Dff => {
                let pair_stride = ch * 2;
                let align = if remaining >= pair_stride as u64 {
                    pair_stride
                } else {
                    ch
                };
                let want = (CHUNK_FRAMES_PER_CHANNEL * ch) as u64;
                let to_read = want.min(remaining) as usize;
                let aligned = to_read - (to_read % align);
                if aligned == 0 {
                    return Ok(false);
                }
                out.resize(aligned, 0);
                let n = read_full_or_eof(&mut self.file, out)?;
                if n == 0 {
                    out.clear();
                    return Ok(false);
                }
                let rem = n % align;
                if rem != 0 {
                    let _ = self.file.seek(SeekFrom::Current(-(rem as i64)));
                }
                out.truncate(n - rem);
                if out.is_empty() {
                    return Ok(false);
                }
                self.bytes_read += out.len() as u64;
                self.samples_remaining = self
                    .samples_remaining
                    .saturating_sub((out.len() as u64 / ch as u64) * 8);
                Ok(true)
            }
        }
    }
}

impl AudioDecoder for DsdDecoder {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn duration_secs(&self) -> f64 {
        self.duration_secs
    }

    fn next_chunk(&mut self) -> CoreResult<Option<DecodedChunk>> {
        let mut out = Vec::new();
        if self.decode_into(&mut out)? {
            Ok(Some(DecodedChunk::DsdBytes(out)))
        } else {
            Ok(None)
        }
    }

    fn next_chunk_into(&mut self, buf: &mut DecodedChunk) -> CoreResult<bool> {
        if !matches!(buf, DecodedChunk::DsdBytes(_)) {
            *buf = DecodedChunk::DsdBytes(Vec::new());
        }
        let DecodedChunk::DsdBytes(out) = buf else {
            unreachable!();
        };
        self.decode_into(out)
    }

    fn seek(&mut self, position_secs: f64) -> CoreResult<()> {
        let clamped = position_secs.clamp(0.0, self.duration_secs.max(0.0));
        let ch = self.format.channels as u64;
        let target_byte = ((clamped * self.format.sample_rate as f64) / 8.0) as u64 * ch;
        let aligned = match self.container {
            DsdContainer::Dsf {
                block_size_per_channel,
                ..
            } => {
                let unit = block_size_per_channel as u64 * ch;
                (target_byte / unit) * unit
            }
            DsdContainer::Dff => (target_byte / ch) * ch,
        }
        .min(self.data_len - (self.data_len % ch));
        self.file.seek(SeekFrom::Start(self.data_offset + aligned))?;
        self.bytes_read = aligned;
        self.samples_remaining = self.total_samples.saturating_sub((aligned / ch) * 8);
        Ok(())
    }
}

fn read_full_or_eof(file: &mut File, mut buf: &mut [u8]) -> std::io::Result<usize> {
    let mut total = 0;
    while !buf.is_empty() {
        match file.read(buf) {
            Ok(0) => break,
            Ok(n) => {
                total += n;
                let rest = buf;
                buf = &mut rest[n..];
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(total)
}

/// Pack interleaved MSB-first DSD bytes into DoP v1.1 24-bit containers (MSB-aligned in `i32`).
/// Each output frame consumes 2 DSD bytes (16 DSD bits) per channel and alternates marker `0x05`/`0xFA`.
pub fn pack_dop_v11(
    dsd_bytes: &[u8],
    channels: usize,
    marker_toggle: &mut bool,
    out_i32: &mut Vec<i32>,
) {
    let pair_stride = channels * 2;
    let frames = dsd_bytes.len() / pair_stride;
    out_i32.clear();
    out_i32.reserve(frames * channels);

    for f in 0..frames {
        let marker: u32 = if *marker_toggle { 0xFA } else { 0x05 };
        *marker_toggle = !*marker_toggle;
        let base = f * pair_stride;
        for c in 0..channels {
            let b0 = dsd_bytes[base + c] as u32;
            let b1 = dsd_bytes[base + channels + c] as u32;
            let dop24 = (marker << 16) | (b0 << 8) | b1;
            out_i32.push((dop24 << 8) as i32);
        }
    }
}

/// Lightweight 16:1 decimation converting MSB-first 1-bit DSD bytes to MSB-aligned PCM `i32`.
pub fn dsd_to_pcm_decimate(dsd_bytes: &[u8], channels: usize, out_i32: &mut Vec<i32>) {
    let stride = channels * 2;
    let frames = dsd_bytes.len() / stride;
    out_i32.clear();
    out_i32.reserve(frames * channels);

    for f in 0..frames {
        let base = f * stride;
        for c in 0..channels {
            let ones = (dsd_bytes[base + c].count_ones()
                + dsd_bytes[base + channels + c].count_ones()) as i32;
            let bipolar = ones * 2 - 16; // -16..=+16
            out_i32.push((bipolar as i64 * (i32::MAX as i64 / 16)) as i32);
        }
    }
}
