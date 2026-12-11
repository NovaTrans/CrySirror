// Native WMA Lossless decoder (format tag 0x0163).  The bitstream and packet
// state machine follow FFmpeg libavcodec/wmalosslessdec.c (n7.1) and the C
// reference of lossless_audiodsp.c; the implementation is Rust and uses this
// crate's own bitreader.  Arithmetic follows upstream's wrapping integer
// semantics so the reconstructed PCM is bit-exact for valid streams.
//
// Like upstream, arithmetic-coded tiles and spliced packets are reported as
// unsupported (the tile is dropped) and the inverse LPC filter of bV3RTM
// streams is parsed but not applied.

use crate::asf::AudioStreamInfo;
use crate::error::{DecoderError, Result};
use crate::wma::PcmFrameF32;
use crate::wma::bitstream::GetBitContext;
use crate::wma::common::ff_wma_get_frame_len_bits;

const MAX_CHANNELS: usize = 8;
const MAX_SUBFRAMES: usize = 32;
const MAX_FRAMESIZE: usize = 32768;
const MAX_ORDER: usize = 256;
const BLOCK_MAX_SIZE: usize = 1 << 14;
/// `WMALL_COEFF_PAD_SIZE` in int16 elements.
const COEFF_PAD: usize = 8;

/// A failed subframe or frame; the caller marks packet loss as upstream does.
struct Bad;
type Step<T> = std::result::Result<T, Bad>;

fn bits(gb: &mut GetBitContext, n: u32) -> u32 {
    gb.get_bits(n as usize).unwrap_or(0)
}

fn bit(gb: &mut GetBitContext) -> bool {
    bits(gb, 1) != 0
}

fn sbits(gb: &mut GetBitContext, n: u32) -> i32 {
    if n == 0 { 0 } else { gb.get_sbits(n as usize).unwrap_or(0) }
}

/// `av_log2`.
fn log2(x: u32) -> u32 {
    if x == 0 { 0 } else { 31 - x.leading_zeros() }
}

/// Bits needed for values `0..x` rounded up, as the `cbits` loops upstream.
fn ceil_bits(x: u32) -> u32 {
    let c = log2(x);
    if (1u32 << c) < x { c + 1 } else { c }
}

fn sign(x: i32) -> i32 {
    (x > 0) as i32 - (x < 0) as i32
}

/// Read `n` (≤ 32) bits MSB-first at an arbitrary bit position; zero past the end.
fn read_bits_at(buf: &[u8], pos: usize, n: usize) -> u32 {
    let mut v = 0u32;
    for k in 0..n {
        let p = pos + k;
        let b = buf.get(p >> 3).map_or(0, |b| (b >> (7 - (p & 7))) & 1);
        v = (v << 1) | b as u32;
    }
    v
}

#[derive(Clone, Default)]
struct Channel {
    num_subframes: usize,
    subframe_len: [usize; MAX_SUBFRAMES],
    cur_subframe: usize,
    decoded_samples: usize,
    transient_counter: usize,
}

#[derive(Clone)]
struct Cdlms {
    order: usize,
    scaling: u32,
    coefs: Vec<i16>,
    /// int16 values in 16-bit streams (clipped to the sample range).
    prev: Vec<i32>,
    updates: Vec<i16>,
    recent: usize,
}

impl Default for Cdlms {
    fn default() -> Self {
        Self {
            order: 0,
            scaling: 0,
            coefs: vec![0; MAX_ORDER + COEFF_PAD],
            prev: vec![0; MAX_ORDER * 2 + COEFF_PAD],
            updates: vec![0; MAX_ORDER * 2 + COEFF_PAD],
            recent: 0,
        }
    }
}

pub(crate) struct WmaLosslessDecoder {
    sample_rate: u32,
    channels: usize,
    block_align: usize,
    bits_per_sample: u32,
    len_prefix: bool,
    dynamic_range_compression: bool,
    bv3rtm: bool,
    samples_per_frame: usize,
    log2_frame_size: u32,
    max_num_subframes: usize,
    min_samples_per_subframe: usize,
    max_frame_size: usize,

    // Packet state.
    packet_sequence_number: u8,
    packet_loss: bool,
    packet_done: bool,
    frame_data: Vec<u8>,
    pb_bits: usize,
    num_saved_bits: usize,
    frame_offset: usize,
    /// Read position of the frame reader inside `frame_data`.
    frame_pos: usize,
    pending: Vec<u8>,
    pending_pts_ms: Option<u32>,
    eof_done: bool,

    // Frame state.
    channel: Vec<Channel>,
    out: Vec<Vec<i32>>,
    out_pos: Vec<usize>,
    nb_samples: i32,
    parsed_all_subframes: bool,
    channel_indexes: Vec<usize>,

    do_ac_filter: bool,
    do_inter_ch_decorr: bool,
    do_mclms: bool,
    seekable_tile: bool,

    acfilter_order: usize,
    acfilter_scaling: u32,
    acfilter_coeffs: [i16; 16],
    acfilter_prev: Vec<[i32; 16]>,

    mclms_order: usize,
    mclms_scaling: u32,
    mclms_coeffs: Vec<i16>,
    mclms_coeffs_cur: Vec<i16>,
    mclms_prev: Vec<i32>,
    mclms_updates: Vec<i32>,
    mclms_recent: usize,

    movave_scaling: u32,
    quant_stepsize: i32,

    cdlms: Vec<Vec<Cdlms>>,
    cdlms_ttl: Vec<usize>,
    is_channel_coded: Vec<bool>,
    update_speed: Vec<i32>,
    transient: Vec<bool>,
    ave_sum: Vec<u32>,
    residues: Vec<Vec<i32>>,
}

impl WmaLosslessDecoder {
    pub fn new(info: &AudioStreamInfo) -> Result<Self> {
        if info.format_tag != 0x0163 {
            return Err(DecoderError::Unsupported(format!(
                "WMA Lossless decoder requires format tag 0x0163, got 0x{:04x}",
                info.format_tag
            )));
        }
        let block_align = info.block_align as usize;
        if block_align == 0 {
            return Err(DecoderError::InvalidData("WMA Lossless block_align is zero".into()));
        }
        let e = &info.extra_data;
        if e.len() < 18 {
            return Err(DecoderError::Unsupported(format!(
                "WMA Lossless extradata size {}",
                e.len()
            )));
        }
        let bits_per_sample = u16::from_le_bytes([e[0], e[1]]) as u32;
        if !matches!(bits_per_sample, 16 | 24) {
            return Err(DecoderError::InvalidData(format!(
                "WMA Lossless bit depth {bits_per_sample}"
            )));
        }
        let channel_mask = u32::from_le_bytes([e[2], e[3], e[4], e[5]]);
        let decode_flags = u16::from_le_bytes([e[14], e[15]]) as u32;
        let channels = if channel_mask != 0 {
            channel_mask.count_ones() as usize
        } else {
            info.channels as usize
        };
        if channels == 0 || channels > MAX_CHANNELS {
            return Err(DecoderError::Unsupported(format!(
                "WMA Lossless channel layout: stream={}, mask=0x{channel_mask:08x}",
                info.channels
            )));
        }

        let frame_len_bits = ff_wma_get_frame_len_bits(info.sample_rate as i32, 3, decode_flags);
        let samples_per_frame = 1usize << frame_len_bits.clamp(0, 15);
        if samples_per_frame > BLOCK_MAX_SIZE {
            return Err(DecoderError::InvalidData(format!(
                "WMA Lossless frame length {samples_per_frame}"
            )));
        }
        let max_num_subframes = 1usize << ((decode_flags & 0x38) >> 3);
        if max_num_subframes > MAX_SUBFRAMES {
            return Err(DecoderError::InvalidData(format!(
                "WMA Lossless subframe count {max_num_subframes}"
            )));
        }

        Ok(Self {
            sample_rate: info.sample_rate,
            channels,
            block_align,
            bits_per_sample,
            len_prefix: decode_flags & 0x40 != 0,
            dynamic_range_compression: decode_flags & 0x80 != 0,
            bv3rtm: decode_flags & 0x100 != 0,
            samples_per_frame,
            log2_frame_size: log2(block_align as u32) + 4,
            max_num_subframes,
            min_samples_per_subframe: samples_per_frame / max_num_subframes,
            max_frame_size: MAX_FRAMESIZE * channels,
            packet_sequence_number: 0,
            packet_loss: true,
            packet_done: false,
            frame_data: Vec::new(),
            pb_bits: 0,
            num_saved_bits: 0,
            frame_offset: 0,
            frame_pos: 0,
            pending: Vec::new(),
            pending_pts_ms: None,
            eof_done: false,
            channel: vec![Channel::default(); channels],
            out: vec![vec![0; samples_per_frame]; channels],
            out_pos: vec![0; channels],
            nb_samples: 0,
            parsed_all_subframes: false,
            channel_indexes: Vec::with_capacity(channels),
            do_ac_filter: false,
            do_inter_ch_decorr: false,
            do_mclms: false,
            seekable_tile: false,
            acfilter_order: 0,
            acfilter_scaling: 0,
            acfilter_coeffs: [0; 16],
            acfilter_prev: vec![[0; 16]; channels],
            mclms_order: 0,
            mclms_scaling: 0,
            mclms_coeffs: vec![0; MAX_CHANNELS * MAX_CHANNELS * 32],
            mclms_coeffs_cur: vec![0; MAX_CHANNELS * MAX_CHANNELS],
            mclms_prev: vec![0; MAX_CHANNELS * 2 * 32],
            mclms_updates: vec![0; MAX_CHANNELS * 2 * 32],
            mclms_recent: 0,
            movave_scaling: 0,
            quant_stepsize: 1,
            cdlms: vec![vec![Cdlms::default(); 9]; channels],
            cdlms_ttl: vec![0; channels],
            is_channel_coded: vec![false; channels],
            update_speed: vec![0; channels],
            transient: vec![false; channels],
            ave_sum: vec![0; channels],
            residues: vec![vec![0; BLOCK_MAX_SIZE]; channels],
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn channels(&self) -> u16 {
        self.channels as u16
    }

    /// Decode one ASF media object.  Complete `block_align` codec packets are
    /// decoded in order; an incomplete tail waits for the next object.
    pub fn decode_packet(&mut self, pkt: &[u8], pts_ms: u32) -> Result<Option<PcmFrameF32>> {
        let mut samples = Vec::new();
        if pkt.is_empty() {
            self.flush(&mut samples);
            return Ok(self.pack(samples, pts_ms));
        }
        if self.pending.is_empty() {
            self.pending_pts_ms = Some(pts_ms);
        }
        self.pending.extend_from_slice(pkt);
        let output_pts_ms = self.pending_pts_ms.unwrap_or(pts_ms);
        while self.pending.len() >= self.block_align {
            let block: Vec<u8> = self.pending.drain(..self.block_align).collect();
            self.decode_block(&block, &mut samples);
            if self.pending.is_empty() {
                self.pending_pts_ms = None;
            }
        }
        Ok(self.pack(samples, output_pts_ms))
    }

    fn pack(&self, samples: Vec<f32>, pts_ms: u32) -> Option<PcmFrameF32> {
        (!samples.is_empty()).then(|| PcmFrameF32 {
            pts_ms,
            sample_rate: self.sample_rate,
            channels: self.channels as u16,
            samples,
        })
    }

    /// Upstream's `decode_packet` with an empty packet, repeated while it
    /// still produces output (the drain loop of a delayed decoder).
    fn flush(&mut self, samples: &mut Vec<f32>) {
        if self.eof_done {
            return;
        }
        self.eof_done = true;
        self.packet_done = false;
        while self.num_saved_bits > self.frame_pos {
            self.nb_samples = 0;
            let before = self.frame_pos;
            if self.run_frame() == 0 {
                self.num_saved_bits = 0;
            }
            if self.nb_samples <= 0 || self.frame_pos == before {
                break;
            }
            self.emit(samples);
        }
    }

    /// One codec packet.  Upstream is called repeatedly on the same packet
    /// until `packet_done`; each of those calls is one pass of this loop.
    fn decode_block(&mut self, buf: &[u8], samples: &mut Vec<f32>) {
        let buf_bits = buf.len() * 8;
        let mut pgb = GetBitContext::new(buf);

        // First call: packet header and the frame continued from the
        // previous packet.
        self.nb_samples = 0;
        self.packet_done = false;
        let seq = bits(&mut pgb, 4) as u8;
        let _seekable_frame_in_packet = bit(&mut pgb);
        let _spliced = bit(&mut pgb);
        let mut prev_bits = bits(&mut pgb, self.log2_frame_size) as isize;
        if !self.packet_loss && (self.packet_sequence_number.wrapping_add(1) & 0x0f) != seq {
            self.packet_loss = true;
        }
        self.packet_sequence_number = seq;
        if prev_bits > 0 {
            let remaining = buf_bits as isize - pgb.bits_read() as isize;
            if prev_bits >= remaining {
                prev_bits = remaining;
                self.packet_done = true;
            }
            self.save_bits(buf, &mut pgb, prev_bits, true);
            if prev_bits < remaining && !self.packet_loss {
                self.run_frame();
            }
        }
        if self.packet_loss {
            self.num_saved_bits = 0;
            self.packet_loss = false;
            self.reset_writer();
        }
        self.end_call(buf, &mut pgb, samples);

        // Following calls: further frames of this packet.
        while !self.packet_done && !self.packet_loss {
            let before = (pgb.bits_read(), self.frame_pos, self.num_saved_bits);
            self.nb_samples = 0;
            let remaining = buf_bits as isize - pgb.bits_read() as isize;
            let log2 = self.log2_frame_size as isize;
            let frame_size = if remaining > log2 {
                pgb.show_bits(self.log2_frame_size as usize).unwrap_or(0) as isize
            } else {
                0
            };
            if self.len_prefix && remaining > log2 && frame_size != 0 && frame_size <= remaining {
                self.save_bits(buf, &mut pgb, frame_size, false);
                if !self.packet_loss {
                    self.packet_done = self.run_frame() == 0;
                }
            } else if !self.len_prefix && self.num_saved_bits > self.frame_pos {
                self.packet_done = self.run_frame() == 0;
            } else {
                self.packet_done = true;
            }
            self.end_call(buf, &mut pgb, samples);
            if !self.packet_done
                && before == (pgb.bits_read(), self.frame_pos, self.num_saved_bits)
            {
                break;
            }
        }
        // Upstream drops the rest of a packet whose decode reported loss;
        // the next packet header resynchronizes.
    }

    /// The common tail of upstream's `decode_packet`.
    fn end_call(&mut self, buf: &[u8], pgb: &mut GetBitContext, samples: &mut Vec<f32>) {
        let remaining = buf.len() as isize * 8 - pgb.bits_read() as isize;
        if remaining < 0 {
            self.packet_loss = true;
        }
        if self.packet_done && !self.packet_loss && remaining > 0 {
            self.save_bits(buf, pgb, remaining, false);
        }
        self.emit(samples);
    }

    fn emit(&mut self, samples: &mut Vec<f32>) {
        let n = (self.nb_samples.max(0) as usize).min(self.samples_per_frame);
        let scale = if self.bits_per_sample == 16 { 1.0 / 32768.0 } else { 1.0 / 2_147_483_648.0 };
        samples.reserve(n * self.channels);
        for i in 0..n {
            for c in 0..self.channels {
                samples.push(self.out[c][i] as f32 * scale);
            }
        }
        self.nb_samples = 0;
    }

    fn reset_writer(&mut self) {
        self.frame_data.clear();
        self.pb_bits = 0;
    }

    fn put_bits_from(&mut self, src: &[u8], pos: usize, n: usize) {
        for k in 0..n {
            if self.pb_bits % 8 == 0 {
                self.frame_data.push(0);
            }
            if read_bits_at(src, pos + k, 1) != 0 {
                let last = self.frame_data.len() - 1;
                self.frame_data[last] |= 0x80 >> (self.pb_bits % 8);
            }
            self.pb_bits += 1;
        }
    }

    /// Upstream `save_bits`: fill the bit reservoir with a (partial) frame.
    fn save_bits(&mut self, buf: &[u8], pgb: &mut GetBitContext, len: isize, append: bool) {
        let pos = pgb.bits_read();
        if !append {
            self.frame_offset = pos & 7;
            self.num_saved_bits = self.frame_offset;
            self.reset_writer();
        }
        let buflen = (self.num_saved_bits as isize + len + 8) >> 3;
        if len <= 0 || buflen > self.max_frame_size as isize {
            self.packet_loss = true;
            self.num_saved_bits = 0;
            return;
        }
        let len = len as usize;
        self.num_saved_bits += len;
        if append {
            self.put_bits_from(buf, pos, len);
        } else {
            self.put_bits_from(buf, pos & !7, self.num_saved_bits);
        }
        let _ = pgb.skip_bits(len);
        self.frame_pos = self.frame_offset;
    }

    /// Run `decode_frame` on the reservoir, keeping the reader position.
    fn run_frame(&mut self) -> i32 {
        let mut data = std::mem::take(&mut self.frame_data);
        let need = self.num_saved_bits.div_ceil(8);
        let pad = data.len();
        if pad < need {
            data.resize(need, 0);
        }
        let ret = match GetBitContext::new_window(
            &data,
            self.frame_pos.min(self.num_saved_bits),
            self.num_saved_bits,
        ) {
            Ok(mut gb) => {
                let r = self.decode_frame(&mut gb);
                self.frame_pos = gb.bits_read();
                r
            }
            Err(_) => {
                self.packet_loss = true;
                -1
            }
        };
        data.truncate(pad.max(self.pb_bits.div_ceil(8)));
        self.frame_data = data;
        ret
    }

    /// Upstream `decode_frame`: 1 when more frames follow, 0 for the last
    /// frame, negative on error.
    fn decode_frame(&mut self, gb: &mut GetBitContext) -> i32 {
        self.nb_samples = self.samples_per_frame as i32;
        self.out_pos.iter_mut().for_each(|p| *p = 0);
        let len = if self.len_prefix { bits(gb, self.log2_frame_size) as isize } else { 0 };

        if self.decode_tilehdr(gb).is_err() {
            self.packet_loss = true;
            self.nb_samples = 0;
            return -1;
        }
        if self.dynamic_range_compression {
            let _drc_gain = bits(gb, 8);
        }
        if bit(gb) {
            let skip_bits = log2(self.samples_per_frame as u32 * 2);
            if bit(gb) {
                let _start_skip = bits(gb, skip_bits);
            }
            if bit(gb) {
                let end_skip = bits(gb, skip_bits) as i32;
                self.nb_samples -= end_skip;
                if self.nb_samples <= 0 {
                    return -1;
                }
            }
        }

        self.parsed_all_subframes = false;
        for c in &mut self.channel {
            c.decoded_samples = 0;
            c.cur_subframe = 0;
        }
        while !self.parsed_all_subframes {
            let decoded = self.channel[0].decoded_samples;
            if self.decode_subframe(gb).is_err() {
                self.packet_loss = true;
                if self.nb_samples != 0 {
                    self.nb_samples = decoded as i32;
                }
                return 0;
            }
        }

        if self.len_prefix {
            let used = gb.bits_read() as isize - self.frame_offset as isize;
            if len != used + 2 {
                self.packet_loss = true;
                return 0;
            }
            let skip = len - used - 1;
            if skip > 0 {
                let _ = gb.skip_bits(skip as usize);
            }
        }
        bit(gb) as i32
    }

    fn decode_subframe_length(&self, gb: &mut GetBitContext, offset: usize) -> Step<usize> {
        let min = self.min_samples_per_subframe;
        if offset == self.samples_per_frame - min {
            return Ok(min);
        }
        let len = log2(self.max_num_subframes as u32 - 1) + 1;
        let ratio = bits(gb, len) as usize;
        let subframe_len = min * (ratio + 1);
        if subframe_len < min || subframe_len > self.samples_per_frame {
            return Err(Bad);
        }
        Ok(subframe_len)
    }

    fn decode_tilehdr(&mut self, gb: &mut GetBitContext) -> Step<()> {
        let n = self.channels;
        let spf = self.samples_per_frame;
        let mut num_samples = [0usize; MAX_CHANNELS];
        let mut contains = [false; MAX_CHANNELS];
        let mut channels_for_cur_subframe = n;
        let mut min_channel_len = 0usize;
        for c in &mut self.channel {
            c.num_subframes = 0;
        }
        let tile_aligned = bit(gb);
        let fixed_channel_layout = self.max_num_subframes == 1 || tile_aligned;

        loop {
            let mut in_use = false;
            for c in 0..n {
                contains[c] = if num_samples[c] == min_channel_len {
                    fixed_channel_layout
                        || channels_for_cur_subframe == 1
                        || min_channel_len == spf - self.min_samples_per_subframe
                        || bit(gb)
                } else {
                    false
                };
                in_use |= contains[c];
            }
            if !in_use {
                return Err(Bad);
            }
            let subframe_len = self.decode_subframe_length(gb, min_channel_len)?;
            if subframe_len == 0 {
                return Err(Bad);
            }
            min_channel_len += subframe_len;
            for c in 0..n {
                let chan = &mut self.channel[c];
                if contains[c] {
                    if chan.num_subframes >= MAX_SUBFRAMES {
                        return Err(Bad);
                    }
                    chan.subframe_len[chan.num_subframes] = subframe_len;
                    num_samples[c] += subframe_len;
                    chan.num_subframes += 1;
                    if num_samples[c] > spf {
                        return Err(Bad);
                    }
                } else if num_samples[c] <= min_channel_len {
                    if num_samples[c] < min_channel_len {
                        channels_for_cur_subframe = 0;
                        min_channel_len = num_samples[c];
                    }
                    channels_for_cur_subframe += 1;
                }
            }
            if min_channel_len >= spf {
                return Ok(());
            }
        }
    }

    fn decode_ac_filter(&mut self, gb: &mut GetBitContext) {
        self.acfilter_order = bits(gb, 4) as usize + 1;
        self.acfilter_scaling = bits(gb, 4);
        for i in 0..self.acfilter_order {
            self.acfilter_coeffs[i] = bits(gb, self.acfilter_scaling).wrapping_add(1) as i16;
        }
    }

    fn decode_mclms(&mut self, gb: &mut GetBitContext) {
        self.mclms_order = (bits(gb, 4) as usize + 1) * 2;
        self.mclms_scaling = bits(gb, 4);
        if bit(gb) {
            let cbits = ceil_bits(self.mclms_scaling + 1);
            let send_coef_bits = bits(gb, cbits) + 2;
            let n = self.channels;
            for i in 0..self.mclms_order * n * n {
                self.mclms_coeffs[i] = bits(gb, send_coef_bits) as i16;
            }
            for i in 0..n {
                for c in 0..i {
                    self.mclms_coeffs_cur[i * n + c] = bits(gb, send_coef_bits) as i16;
                }
            }
        }
    }

    fn decode_cdlms(&mut self, gb: &mut GetBitContext) -> Step<()> {
        let send_coef = bit(gb);
        for c in 0..self.channels {
            self.cdlms_ttl[c] = bits(gb, 3) as usize + 1;
            for i in 0..self.cdlms_ttl[c] {
                let order = (bits(gb, 7) as usize + 1) * 8;
                if order > MAX_ORDER {
                    self.cdlms[c][i].order = 0;
                    self.cdlms[0][0].order = 0;
                    return Err(Bad);
                }
                self.cdlms[c][i].order = order;
            }
            for i in 0..self.cdlms_ttl[c] {
                self.cdlms[c][i].scaling = bits(gb, 4);
            }
            if send_coef {
                for i in 0..self.cdlms_ttl[c] {
                    let lms = &mut self.cdlms[c][i];
                    let coefsend = bits(gb, ceil_bits(lms.order as u32)) as usize + 1;
                    let bitsend = bits(gb, ceil_bits(lms.scaling + 1)) + 2;
                    let shift_l = 32 - bitsend;
                    let shift_r = 32 - lms.scaling - 2;
                    for j in 0..coefsend {
                        let v = (bits(gb, bitsend) << shift_l) >> shift_r;
                        if let Some(slot) = lms.coefs.get_mut(j) {
                            *slot = v as i16;
                        }
                    }
                }
            }
            for i in 0..self.cdlms_ttl[c] {
                let lms = &mut self.cdlms[c][i];
                let o = lms.order;
                lms.coefs[o..o + COEFF_PAD].fill(0);
            }
        }
        Ok(())
    }

    fn decode_channel_residues(&mut self, gb: &mut GetBitContext, ch: usize, tile_size: usize) {
        let spf = self.samples_per_frame;
        let mut transient = bit(gb);
        if transient {
            let transient_pos = bits(gb, log2(tile_size as u32));
            if transient_pos != 0 {
                transient = false;
            }
            let counter = &mut self.channel[ch].transient_counter;
            *counter = (*counter).max(spf / 2);
        } else if self.channel[ch].transient_counter != 0 {
            transient = true;
        }
        self.transient[ch] = transient;

        let mov = self.movave_scaling;
        let mut i = 0;
        if self.seekable_tile {
            let ave_mean = bits(gb, self.bits_per_sample);
            self.ave_sum[ch] = ave_mean.wrapping_shl(mov + 1);
            let width = self.bits_per_sample + self.do_inter_ch_decorr as u32;
            self.residues[ch][0] = sbits(gb, width);
            i = 1;
        }
        while i < tile_size {
            let mut quo = 0u32;
            while bit(gb) {
                quo = quo.wrapping_add(1);
                if gb.bits_left() <= 0 {
                    return;
                }
            }
            if quo >= 32 {
                let n = bits(gb, 5) + 1;
                quo = quo.wrapping_add(bits(gb, n));
            }
            let sum = self.ave_sum[ch];
            let ave_mean = sum.wrapping_add(1 << mov) >> (mov + 1);
            let residue = if ave_mean <= 1 {
                quo
            } else {
                let rem_bits = 32 - (ave_mean - 1).leading_zeros();
                let rem = bits(gb, rem_bits);
                quo.checked_shl(rem_bits).unwrap_or(0).wrapping_add(rem)
            };
            self.ave_sum[ch] = residue.wrapping_add(sum).wrapping_sub(sum >> mov);
            let residue = (residue >> 1) ^ (residue & 1).wrapping_neg();
            self.residues[ch][i] = residue as i32;
            i += 1;
        }
    }

    fn decode_lpc(&mut self, gb: &mut GetBitContext) {
        let order = bits(gb, 5) + 1;
        let scaling = bits(gb, 4);
        let intbits = bits(gb, 3) + 1;
        let cbits = scaling + intbits;
        for _ in 0..self.channels {
            for _ in 0..order {
                let _coef = sbits(gb, cbits);
            }
        }
    }

    fn clear_codec_buffers(&mut self) {
        self.acfilter_coeffs = [0; 16];
        self.acfilter_prev.iter_mut().for_each(|p| *p = [0; 16]);
        self.mclms_coeffs.fill(0);
        self.mclms_coeffs_cur.fill(0);
        self.mclms_prev.fill(0);
        self.mclms_updates.fill(0);
        for ch in 0..self.channels {
            for lms in &mut self.cdlms[ch][..self.cdlms_ttl[ch]] {
                lms.coefs.fill(0);
                lms.prev.fill(0);
                lms.updates.fill(0);
            }
            self.ave_sum[ch] = 0;
        }
    }

    fn reset_codec(&mut self) {
        self.mclms_recent = self.mclms_order * self.channels;
        for ch in 0..self.channels {
            for lms in &mut self.cdlms[ch][..self.cdlms_ttl[ch]] {
                lms.recent = lms.order;
            }
            self.channel[ch].transient_counter = self.samples_per_frame;
            self.transient[ch] = true;
        }
    }

    fn mclms_update(&mut self, icoef: usize, pred: &[i32; MAX_CHANNELS]) {
        let order = self.mclms_order;
        let n = self.channels;
        let range = 1i32 << (self.bits_per_sample - 1);
        for ich in 0..n {
            let pred_error = self.residues[ich][icoef].wrapping_sub(pred[ich]);
            if pred_error == 0 {
                continue;
            }
            let dir = if pred_error > 0 { 1 } else { -1 };
            for i in 0..order * n {
                let c = &mut self.mclms_coeffs[i + ich * order * n];
                let u = self.mclms_updates[self.mclms_recent + i];
                *c = (*c as i32).wrapping_add(dir * u) as i16;
            }
            for j in 0..ich {
                let s = sign(self.residues[j][icoef]);
                let c = &mut self.mclms_coeffs_cur[ich * n + j];
                *c = c.wrapping_add((dir * s) as i16);
            }
        }
        for ich in (0..n).rev() {
            self.mclms_recent -= 1;
            let v = self.residues[ich][icoef];
            self.mclms_prev[self.mclms_recent] = v.clamp(-range, range - 1);
            self.mclms_updates[self.mclms_recent] = sign(v);
        }
        if self.mclms_recent == 0 {
            let k = order * n;
            self.mclms_prev.copy_within(0..k, k);
            self.mclms_updates.copy_within(0..k, k);
            self.mclms_recent = k;
        }
    }

    fn mclms_predict(&mut self, icoef: usize, pred: &mut [i32; MAX_CHANNELS]) {
        let order = self.mclms_order;
        let n = self.channels;
        for ich in 0..n {
            pred[ich] = 0;
            if !self.is_channel_coded[ich] {
                continue;
            }
            let mut p = 0i32;
            for i in 0..order * n {
                p = p.wrapping_add(
                    self.mclms_prev[i + self.mclms_recent]
                        .wrapping_mul(self.mclms_coeffs[i + order * n * ich] as i32),
                );
            }
            for i in 0..ich {
                p = p.wrapping_add(
                    self.residues[i][icoef].wrapping_mul(self.mclms_coeffs_cur[i + n * ich] as i32),
                );
            }
            p = p.wrapping_add(((1u32 << self.mclms_scaling) >> 1) as i32);
            p >>= self.mclms_scaling;
            pred[ich] = p;
            self.residues[ich][icoef] = self.residues[ich][icoef].wrapping_add(p);
        }
    }

    fn revert_mclms(&mut self, tile_size: usize) {
        let mut pred = [0i32; MAX_CHANNELS];
        for icoef in 0..tile_size {
            self.mclms_predict(icoef, &mut pred);
            self.mclms_update(icoef, &pred);
        }
    }

    fn set_update_speed(&mut self, ich: usize, speed: i32) {
        if self.update_speed[ich] != speed {
            for lms in &mut self.cdlms[ich][..self.cdlms_ttl[ich]] {
                let base = if self.bv3rtm { lms.recent } else { 0 };
                for u in &mut lms.updates[base..base + lms.order] {
                    *u = if speed == 16 { u.wrapping_mul(2) } else { *u / 2 };
                }
            }
        }
        self.update_speed[ich] = speed;
    }

    fn lms_update(&mut self, ich: usize, ilms: usize, input: i32) {
        let range = 1i32 << (self.bits_per_sample - 1);
        let speed = self.update_speed[ich];
        let lms = &mut self.cdlms[ich][ilms];
        let order = lms.order;
        let mut recent = lms.recent;
        if recent > 0 {
            recent -= 1;
        } else {
            lms.prev.copy_within(0..order, order);
            lms.updates.copy_within(0..order, order);
            recent = order - 1;
        }
        lms.prev[recent] = input.clamp(-range, range - 1);
        lms.updates[recent] = (sign(input) * speed) as i16;
        lms.updates[recent + (order >> 4)] >>= 2;
        lms.updates[recent + (order >> 3)] >>= 1;
        lms.recent = recent;
        lms.updates[recent + order..].fill(0);
    }

    /// `revert_cdlms16/32` with `scalarproduct_and_madd_int16/32`.
    fn revert_cdlms(&mut self, ch: usize, coef_begin: usize, coef_end: usize) {
        let round = if self.bits_per_sample > 16 { 8 } else { 16 };
        for ilms in (0..self.cdlms_ttl[ch]).rev() {
            for icoef in coef_begin..coef_end {
                let lms = &mut self.cdlms[ch][ilms];
                let residue = self.residues[ch][icoef];
                let mul = sign(residue);
                let len = lms.order.next_multiple_of(round);
                let recent = lms.recent;
                let mut res = 0i32;
                for k in 0..len {
                    res = res.wrapping_add((lms.coefs[k] as i32).wrapping_mul(lms.prev[recent + k]));
                    lms.coefs[k] = (lms.coefs[k] as i32)
                        .wrapping_add(mul * lms.updates[recent + k] as i32)
                        as i16;
                }
                let pred = (((1u32 << lms.scaling) >> 1).wrapping_add(res as u32)) as i32;
                let input = residue.wrapping_add(pred >> lms.scaling);
                self.lms_update(ch, ilms, input);
                self.residues[ch][icoef] = input;
            }
        }
    }

    fn revert_inter_ch_decorr(&mut self, tile_size: usize) {
        if self.channels != 2 || !(self.is_channel_coded[0] || self.is_channel_coded[1]) {
            return;
        }
        let (a, b) = self.residues.split_at_mut(1);
        for i in 0..tile_size {
            a[0][i] = a[0][i].wrapping_sub(b[0][i] >> 1);
            b[0][i] = b[0][i].wrapping_add(a[0][i]);
        }
    }

    fn revert_acfilter(&mut self, tile_size: usize) {
        let coeffs = self.acfilter_coeffs;
        let scaling = self.acfilter_scaling;
        let order = self.acfilter_order;
        for ich in 0..self.channels {
            let prev = &mut self.acfilter_prev[ich];
            let res = &mut self.residues[ich];
            for i in 0..order.min(tile_size) {
                let mut pred = 0i32;
                for j in 0..order {
                    let v = if i <= j { prev[j - i] } else { res[i - j - 1] };
                    pred = pred.wrapping_add((coeffs[j] as i32).wrapping_mul(v));
                }
                res[i] = res[i].wrapping_add(pred >> scaling);
            }
            for i in order..tile_size {
                let mut pred = 0i32;
                for j in 0..order {
                    pred = pred.wrapping_add(res[i - j - 1].wrapping_mul(coeffs[j] as i32));
                }
                res[i] = res[i].wrapping_add(pred >> scaling);
            }
            for j in (0..order).rev() {
                prev[j] = if tile_size <= j { prev[j - tile_size] } else { res[tile_size - j - 1] };
            }
        }
    }

    fn decode_subframe(&mut self, gb: &mut GetBitContext) -> Step<()> {
        let n = self.channels;
        let spf = self.samples_per_frame;
        let mut offset = spf;
        let mut subframe_len = spf;
        let mut total_samples = (spf * n) as isize;
        let len_of = |c: &Channel| c.subframe_len.get(c.cur_subframe).copied().unwrap_or(0);

        for c in &self.channel {
            if offset > c.decoded_samples {
                offset = c.decoded_samples;
                subframe_len = len_of(c);
            }
        }
        self.channel_indexes.clear();
        for (i, c) in self.channel.iter_mut().enumerate() {
            total_samples -= c.decoded_samples as isize;
            let cur = len_of(c);
            if offset == c.decoded_samples && subframe_len == cur {
                total_samples -= cur as isize;
                c.decoded_samples += cur;
                self.channel_indexes.push(i);
            }
        }
        if total_samples == 0 {
            self.parsed_all_subframes = true;
        }

        self.seekable_tile = bit(gb);
        if self.seekable_tile {
            self.clear_codec_buffers();
            if bit(gb) {
                // Arithmetic coding is not implemented upstream either.
                return Err(Bad);
            }
            self.do_ac_filter = bit(gb);
            self.do_inter_ch_decorr = bit(gb);
            self.do_mclms = bit(gb);
            if self.do_ac_filter {
                self.decode_ac_filter(gb);
            }
            if self.do_mclms {
                self.decode_mclms(gb);
            }
            self.decode_cdlms(gb)?;
            self.movave_scaling = bits(gb, 3);
            self.quant_stepsize = bits(gb, 8) as i32 + 1;
            self.reset_codec();
        }

        let rawpcm_tile = bit(gb);
        if !rawpcm_tile && self.cdlms[0][0].order == 0 {
            // Waiting for a seekable tile.
            self.nb_samples = 0;
            return Err(Bad);
        }
        self.is_channel_coded.iter_mut().for_each(|c| *c = true);
        if !rawpcm_tile {
            for i in 0..n {
                self.is_channel_coded[i] = bit(gb);
            }
            if self.bv3rtm && bit(gb) {
                self.decode_lpc(gb);
            }
        }
        if gb.bits_left() < 1 {
            return Err(Bad);
        }
        let padding_zeroes = if bit(gb) { bits(gb, 5) } else { 0 };
        if subframe_len > BLOCK_MAX_SIZE {
            return Err(Bad);
        }

        if rawpcm_tile {
            let width = self.bits_per_sample as i32 - padding_zeroes as i32;
            if width <= 0 {
                return Err(Bad);
            }
            for i in 0..n {
                for j in 0..subframe_len {
                    self.residues[i][j] = sbits(gb, width as u32);
                }
            }
        } else {
            if self.bits_per_sample < padding_zeroes {
                return Err(Bad);
            }
            for i in 0..n {
                if self.is_channel_coded[i] {
                    self.decode_channel_residues(gb, i, subframe_len);
                    self.set_update_speed(i, if self.seekable_tile { 16 } else { 8 });
                    self.revert_cdlms(i, 0, subframe_len);
                } else {
                    self.residues[i][..subframe_len].fill(0);
                }
            }
            if self.do_mclms {
                self.revert_mclms(subframe_len);
            }
            if self.do_inter_ch_decorr {
                self.revert_inter_ch_decorr(subframe_len);
            }
            if self.do_ac_filter {
                self.revert_acfilter(subframe_len);
            }
            if self.quant_stepsize != 1 {
                for ch in &mut self.residues {
                    for r in &mut ch[..subframe_len] {
                        *r = r.wrapping_mul(self.quant_stepsize);
                    }
                }
            }
        }

        for &c in &self.channel_indexes {
            let len = len_of(&self.channel[c]);
            let start = self.out_pos[c];
            if start + len > spf {
                return Err(Bad);
            }
            for j in 0..len {
                let r = self.residues[c][j];
                self.out[c][start + j] = if self.bits_per_sample == 16 {
                    (r as i16 as i32).wrapping_mul(1i32.wrapping_shl(padding_zeroes)) as i16 as i32
                } else {
                    (r as u32).wrapping_mul((256u64 << padding_zeroes) as u32) as i32
                };
            }
            self.out_pos[c] = start + len;
        }
        for &c in &self.channel_indexes {
            let chan = &mut self.channel[c];
            if chan.cur_subframe >= chan.num_subframes {
                return Err(Bad);
            }
            chan.cur_subframe += 1;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(extra: Vec<u8>) -> AudioStreamInfo {
        AudioStreamInfo {
            stream_number: 1,
            format_tag: 0x0163,
            channels: 2,
            bit_rate: 0,
            sample_rate: 44100,
            block_align: 13375,
            bits_per_sample: 16,
            extra_data: extra,
            ds_span: 0,
            ds_packet_size: 0,
            ds_chunk_size: 0,
        }
    }

    #[test]
    fn init_reads_stream_parameters() {
        let mut e = vec![0u8; 18];
        e[0] = 16;
        e[2] = 3;
        e[14] = 0xe0;
        let d = WmaLosslessDecoder::new(&info(e)).unwrap();
        assert_eq!(d.channels, 2);
        assert_eq!(d.samples_per_frame, 2048);
        assert!(d.len_prefix);
        assert_eq!(d.log2_frame_size, 17);
        assert_eq!(d.max_num_subframes, 16);
    }

    #[test]
    fn unary_rice_residues_round_trip_signs() {
        // movave_scaling 0: the running sum selects the remainder width.
        let mut e = vec![0u8; 18];
        e[0] = 16;
        e[2] = 1;
        let mut d = WmaLosslessDecoder::new(&info(e)).unwrap();
        // transient 0; unary 3 (1110) with no remainder while ave_mean <= 1;
        // unary 0 plus one remainder bit; unary 2 (110).
        let buf = [0b0111_0011, 0b1000_0000];
        let mut gb = GetBitContext::new(&buf);
        d.decode_channel_residues(&mut gb, 0, 3);
        assert_eq!(&d.residues[0][..3], &[-2, -1, 1]);
    }
}
