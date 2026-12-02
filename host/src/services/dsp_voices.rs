//! the audio DSP's voices, they play their buffers, report on them and hand the mixer what they sound like

use zakuro_cpu::Bus;

use crate::memory::Memory;

pub const VOICES: usize = 24;
/// samples in one audio frame
pub const FRAME_SAMPLES: usize = 160;

const CONFIG_SIZE: u32 = 192;
const STATUS_SIZE: u32 = 12;
/// the 16 ADPCM coefficients each voice has
const COEFFICIENTS_SIZE: u32 = 32;
/// region 1 of the shared memory starts this many bytes after region 0
pub const REGION_STRIDE: u32 = 0x2_0000;

/// one frame of stereo samples
pub type Frame = [[i16; 2]; FRAME_SAMPLES];
/// one frame of an intermediate mix, two left and two right channels, one channel after the other like the title sees it
pub type QuadFrame = [[i32; FRAME_SAMPLES]; 4];

/// the loudest gain mixed the quick way
/// a sample times three of them (a fade between two can get there on the way) is still well within i32
const QUICK_GAIN: f32 = 16384.0;

/// how far thru a frame each of its samples is, for gains fading over it
const PROGRESS: [f32; FRAME_SAMPLES] = {
    let mut progress = [0.0; FRAME_SAMPLES];
    let mut i = 0;
    while i < FRAME_SAMPLES {
        progress[i] = i as f32 / (FRAME_SAMPLES - 1) as f32;
        i += 1;
    }
    progress
};

/// bits of a config's dirty word, which fields the title changed
mod dirty {
    pub const FORMAT: u32 = 1 << 0;
    pub const MONO_OR_STEREO: u32 = 1 << 1;
    pub const ADPCM_COEFFICIENTS: u32 = 1 << 2;
    pub const PARTIAL_EMBEDDED_BUFFER: u32 = 1 << 3;
    pub const PARTIAL_RESET: u32 = 1 << 4;
    pub const ENABLE: u32 = 1 << 16;
    pub const INTERPOLATION: u32 = 1 << 17;
    pub const RATE_MULTIPLIER: u32 = 1 << 18;
    pub const BUFFER_QUEUE: u32 = 1 << 19;
    pub const PLAY_POSITION: u32 = 1 << 21;
    pub const FILTERS_ENABLED: u32 = 1 << 22;
    pub const SIMPLE_FILTER: u32 = 1 << 23;
    pub const BIQUAD_FILTER: u32 = 1 << 24;
    /// one bit per intermediate mix from here up
    pub const GAIN: u32 = 1 << 25;
    pub const SYNC_COUNT: u32 = 1 << 28;
    pub const RESET: u32 = 1 << 29;
    pub const EMBEDDED_BUFFER: u32 = 1 << 30;
}

/// offsets into one voice's config
mod config {
    pub const DIRTY: u32 = 0x00;
    pub const GAIN: u32 = 0x04;
    pub const RATE_MULTIPLIER: u32 = 0x34;
    pub const INTERPOLATION: u32 = 0x38;
    pub const FILTERS_ENABLED: u32 = 0x3A;
    pub const SIMPLE_FILTER: u32 = 0x3C;
    pub const BIQUAD_FILTER: u32 = 0x40;
    pub const BUFFERS_DIRTY: u32 = 0x4A;
    pub const BUFFERS: u32 = 0x4C;
    pub const BUFFER_SIZE: u32 = 20;
    pub const ENABLE: u32 = 0xA0;
    pub const SYNC_COUNT: u32 = 0xA2;
    pub const PLAY_POSITION: u32 = 0xA4;
    pub const ADDRESS: u32 = 0xAC;
    pub const LENGTH: u32 = 0xB0;
    pub const FLAGS1: u32 = 0xB4;
    pub const ADPCM_YN: u32 = 0xB8;
    pub const FLAGS2: u32 = 0xBC;
    pub const BUFFER_ID: u32 = 0xBE;
}

/// addrs of the structs the voices use, in region 0
#[derive(Debug, Clone, Copy)]
pub struct Layout {
    pub configurations: u32,
    pub statuses: u32,
    pub coefficients: u32,
    pub frame_counter: u32,
}

/// where voices read their samples, physical memory
pub trait SampleMemory {
    fn physical(&mut self, address: u32, length: u32) -> Option<&[u8]>;
}

impl SampleMemory for Memory {
    fn physical(&mut self, address: u32, length: u32) -> Option<&[u8]> {
        let pointer = self.phys_ptr(address, length)?;
        // seguro: phys_ptr garante `length` bytes contíguos na memória física do host
        Some(unsafe { std::slice::from_raw_parts(pointer, length as usize) })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Pcm8,
    Pcm16,
    Adpcm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Interpolation {
    /// the firmware's polyphase filter, played as linear (close enough)
    Polyphase,
    Linear,
    None,
}

#[derive(Debug, Clone, Copy)]
struct Buffer {
    address: u32,
    length: u32,
    format: Format,
    stereo: bool,
    looping: bool,
    id: u16,
    /// the ADPCM history to start from, when the title set it
    adpcm: Option<[i16; 2]>,
    /// queued buffers report when they start, the embedded one doesn't
    from_queue: bool,
    play_position: u32,
    has_played: bool,
}

/// the first order filter, y = b0 x + a1 y1, w/ 15 fraction bits
#[derive(Debug, Clone, Copy)]
struct SimpleFilter {
    b0: i32,
    a1: i32,
    y1: [i32; 2],
}

impl Default for SimpleFilter {
    fn default() -> Self {
        SimpleFilter { b0: 1 << 15, a1: 0, y1: [0; 2] }
    }
}

/// the second order filter, w/ 14 fraction bits and its feedback negated
#[derive(Debug, Clone, Copy)]
struct BiquadFilter {
    b: [i32; 3],
    a: [i32; 2],
    x: [[i32; 2]; 2],
    y: [[i32; 2]; 2],
}

impl Default for BiquadFilter {
    fn default() -> Self {
        BiquadFilter { b: [1 << 14, 0, 0], a: [0; 2], x: [[0; 2]; 2], y: [[0; 2]; 2] }
    }
}

/// what an ADPCM buffer got decoded from, its bytes plus the coefficients and history decoding started w/, and the history it left
#[derive(Debug, Clone)]
struct AdpcmSource {
    data: Vec<u8>,
    count: usize,
    coefficients: [i16; 16],
    start: [i16; 2],
    end: [i16; 2],
}

#[derive(Debug, Clone, Default)]
struct Filters {
    simple: Option<SimpleFilter>,
    biquad: Option<BiquadFilter>,
}

impl Filters {
    fn process(&mut self, samples: &mut [[i16; 2]]) {
        for sample in samples {
            for (channel, out) in sample.iter_mut().enumerate() {
                let mut value = *out as i32;
                if let Some(f) = &mut self.simple {
                    value = ((f.b0 * value + f.a1 * f.y1[channel]) >> 15).clamp(-32768, 32767);
                    f.y1[channel] = value;
                }
                if let Some(f) = &mut self.biquad {
                    let x0 = value;
                    value = ((f.b[0] * x0 + f.b[1] * f.x[0][channel] + f.b[2] * f.x[1][channel]
                        + f.a[0] * f.y[0][channel]
                        + f.a[1] * f.y[1][channel])
                        >> 14)
                        .clamp(-32768, 32767);
                    f.x[1][channel] = f.x[0][channel];
                    f.x[0][channel] = x0;
                    f.y[1][channel] = f.y[0][channel];
                    f.y[0][channel] = value;
                }
                *out = value as i16;
            }
        }
    }
}

#[derive(Debug, Clone)]
struct Voice {
    enabled: bool,
    sync_count: u16,
    rate: f64,
    format: Format,
    stereo: bool,
    interpolation: Interpolation,
    filters: Filters,
    /// how loud the voice is in each channel of each intermediate mix
    gain: [[f32; 4]; 3],
    /// the gains a mix fades from over the next frame, after they changed
    ramp: [Option<[f32; 4]>; 3],
    coefficients: [i16; 16],
    /// the last two ADPCM samples, the next ones follow on from them
    history: [i16; 2],
    queue: Vec<Buffer>,
    playing: Option<Buffer>,
    /// an ADPCM buffer, decoded when it started
    decoded: Vec<i16>,
    /// what decoded came from
    /// a looping buffer comes around the same again and again and doesn't get decoded again
    decoded_from: Option<AdpcmSource>,
    /// samples left in the buffer being played, and how long it is
    remaining: u32,
    length: u32,
    /// input consumed but not a whole sample yet
    fraction: f64,
    current_buffer_id: u16,
    last_buffer_id: u16,
    /// set when a new queued buffer starts, reported once
    buffer_update: bool,
    /// where in its buffer the voice was at the start of the frame
    position: u32,
    /// what the voice played this frame
    frame: Frame,
    /// the buffer ran out on the frame's last sample,
    /// so the next one waiting follows on from the next frame's first like on the console,
    /// not after a frame of silence
    ran_out_at_frame_end: bool,
}

impl Default for Voice {
    fn default() -> Self {
        Voice {
            enabled: false,
            sync_count: 0,
            rate: 1.0,
            format: Format::Pcm16,
            stereo: false,
            interpolation: Interpolation::Polyphase,
            filters: Filters::default(),
            gain: [[0.0; 4]; 3],
            ramp: [None; 3],
            coefficients: [0; 16],
            history: [0; 2],
            queue: Vec::new(),
            playing: None,
            decoded: Vec::new(),
            decoded_from: None,
            remaining: 0,
            length: 0,
            fraction: 0.0,
            current_buffer_id: 0,
            last_buffer_id: 0,
            buffer_update: false,
            position: 0,
            frame: [[0; 2]; FRAME_SAMPLES],
            ran_out_at_frame_end: false,
        }
    }
}

impl Voice {
    /// starts the next buffer, the lowest id waiting
    fn dequeue(&mut self, memory: &mut impl SampleMemory) -> bool {
        let Some(index) = (0..self.queue.len()).min_by_key(|&i| self.queue[i].id) else {
            return false;
        };
        let buffer = self.queue[index];
        if buffer.looping {
            self.queue[index].has_played = true;
        } else {
            self.queue.remove(index);
        }

        // only the first time thru starts at the play position
        let start = if buffer.has_played { 0 } else { buffer.play_position.min(buffer.length) };
        self.length = buffer.length;
        self.remaining = buffer.length - start;
        self.position = start;
        self.fraction = 0.0;
        self.current_buffer_id = buffer.id;
        self.last_buffer_id = 0;
        self.buffer_update = buffer.from_queue && !buffer.has_played;

        if let Some(history) = buffer.adpcm {
            self.history = history;
        }
        if buffer.format == Format::Adpcm {
            let bytes = buffer.length.div_ceil(14) * 8;
            match memory.physical(buffer.address & !3, bytes) {
                Some(data) => self.decode(data, buffer.length as usize),
                None => {
                    self.forget_decoded();
                    log::debug!("dsp: an ADPCM buffer at 0x{:08X} is not in memory", buffer.address);
                }
            }
        } else {
            self.forget_decoded();
        }
        self.playing = Some(buffer);
        true
    }

    /// decodes an ADPCM buffer on from the history, unless decoded already holds it, which leaves the history where decoding it again would
    fn decode(&mut self, data: &[u8], count: usize) {
        let start = self.history;
        if let Some(source) = &self.decoded_from {
            if source.count == count
                && source.start == start
                && source.coefficients == self.coefficients
                && source.data == data
            {
                self.history = source.end;
                return;
            }
        }
        decode_adpcm(data, count, &self.coefficients, &mut self.history, &mut self.decoded);
        let mut copy = self.decoded_from.take().map(|source| source.data).unwrap_or_default();
        copy.clear();
        copy.extend_from_slice(data);
        self.decoded_from =
            Some(AdpcmSource { data: copy, count, coefficients: self.coefficients, start, end: self.history });
    }

    fn forget_decoded(&mut self) {
        self.decoded.clear();
        self.decoded_from = None;
    }

    /// plays one audio frame's worth of input
    fn play_frame(&mut self, memory: &mut impl SampleMemory) {
        self.frame = [[0; 2]; FRAME_SAMPLES];
        let follows_on = std::mem::take(&mut self.ran_out_at_frame_end) && !self.queue.is_empty();
        if self.remaining == 0 && !follows_on {
            if self.dequeue(memory) {
                return;
            }
            // out of buffers, the voice turns itself off and reports the buffer it finished as the last one w/ none current
            // a title waits on that to know its sound is over
            self.enabled = false;
            self.buffer_update = true;
            self.last_buffer_id = self.current_buffer_id;
            self.current_buffer_id = 0;
            self.position = 0;
            return;
        }

        self.position = self.length - self.remaining;
        let mut output = 0;
        while output < FRAME_SAMPLES {
            if self.remaining == 0 && !self.dequeue(memory) {
                break;
            }
            output = self.play_buffer(memory, output);
        }
        self.ran_out_at_frame_end = self.remaining == 0 && output == FRAME_SAMPLES;
        self.filters.process(&mut self.frame[..output]);
    }

    /// plays the buffer at hand into the frame from output on,
    /// at least one sample and on till the frame is full or the buffer ran out, returns where the frame got to
    /// the samples come straight from the buffer's memory when all of it is there
    fn play_buffer(&mut self, memory: &mut impl SampleMemory, output: usize) -> usize {
        let Some(buffer) = self.playing else {
            return self.play_from::<false>(output, 0, |_| [0; 2]);
        };
        let last = buffer.length.saturating_sub(1);
        let size = match buffer.format {
            Format::Adpcm => {
                let decoded = std::mem::take(&mut self.decoded);
                // the samples up to last, all there unless the title made the buffer longer, read w/o checking each
                let output = match decoded.get(..=last as usize) {
                    Some(samples) => self.play_from::<false>(output, last, |index| [samples[index as usize]; 2]),
                    None => self.play_from::<false>(output, last, |index| {
                        [decoded.get(index as usize).copied().unwrap_or(0); 2]
                    }),
                };
                self.decoded = decoded;
                return output;
            }
            Format::Pcm8 => 1,
            Format::Pcm16 => 2,
        };
        let channels = if buffer.stereo { 2 } else { 1 };
        let bytes = buffer.length.checked_mul(size * channels).filter(|_| buffer.length != 0);
        let data = bytes.and_then(|bytes| memory.physical(buffer.address & !3, bytes));
        match (data, buffer.format, buffer.stereo) {
            (Some(data), Format::Pcm8, false) => self.play_from::<false>(output, last, |index| {
                [data[index as usize] as i8 as i16 * 256; 2]
            }),
            (Some(data), Format::Pcm8, true) => self.play_from::<true>(output, last, |index| {
                let at = index as usize * 2;
                [data[at] as i8 as i16 * 256, data[at + 1] as i8 as i16 * 256]
            }),
            (Some(data), Format::Pcm16, false) => self.play_from::<false>(output, last, |index| {
                let at = index as usize * 2;
                [i16::from_le_bytes([data[at], data[at + 1]]); 2]
            }),
            (Some(data), Format::Pcm16, true) => self.play_from::<true>(output, last, |index| {
                let at = index as usize * 4;
                [i16::from_le_bytes([data[at], data[at + 1]]), i16::from_le_bytes([data[at + 2], data[at + 3]])]
            }),
            // not all of it in memory, each sample read as it comes
            _ => self.play_from::<true>(output, last, |index| read_pcm(memory, &buffer, index)),
        }
    }

    /// plays input into the frame from output on (read gives the buffer's samples by index) up to last,
    /// at least one sample and on till the frame is full or the buffer ran out, returns where the frame got to
    /// w/o STEREO both channels of each input sample are the same and only the first gets worked out
    fn play_from<const STEREO: bool>(
        &mut self,
        mut output: usize,
        last: u32,
        mut read: impl FnMut(u32) -> [i16; 2],
    ) -> usize {
        let fits = self.rate < (1u32 << 31) as f64;
        loop {
            if fits && self.remaining > 0 && (0.0..1.0).contains(&self.fraction) {
                // a whole rate from no fraction leaves none, nothing to interpolate
                let whole = self.fraction == 0.0 && self.rate == (self.rate as u32) as f64;
                return if self.interpolation == Interpolation::None || whole {
                    self.play_steady::<STEREO, false>(output, last, read)
                } else {
                    self.play_steady::<STEREO, true>(output, last, read)
                };
            }
            // a sample the long way, for a buffer that started spent, a fraction of one or more, or a rate past what u32 counts
            let at = self.length - self.remaining;
            let x0 = read(at.min(last));
            self.frame[output] = if self.interpolation == Interpolation::None || self.fraction == 0.0 {
                x0
            } else {
                lerp::<STEREO>(x0, read((at + 1).min(last)), self.fraction)
            };
            output += 1;
            // each output sample eats rate input samples
            let input = self.fraction + self.rate;
            let consumed = (input as u32).min(self.remaining);
            self.fraction = (input - consumed as f64).max(0.0);
            self.remaining -= consumed;
            if output == FRAME_SAMPLES || self.remaining == 0 {
                return output;
            }
        }
    }

    /// plays on like play_from, w/ the fraction below one, so each output sample eats the whole of the rate or one more
    /// and the fraction is left to a subtraction instead of a trip thru integers
    /// LERP interpolates, which at no fraction gives the input sample as is
    fn play_steady<const STEREO: bool, const LERP: bool>(
        &mut self,
        mut output: usize,
        last: u32,
        mut read: impl FnMut(u32) -> [i16; 2],
    ) -> usize {
        let (length, rate) = (self.length, self.rate);
        let (mut remaining, mut fraction) = (self.remaining, self.fraction);
        let whole = rate as u32;
        let (below, above) = (whole as f64, whole as f64 + 1.0);
        loop {
            let at = length - remaining;
            let x0 = read(at.min(last));
            self.frame[output] = if LERP { lerp::<STEREO>(x0, read((at + 1).min(last)), fraction) } else { x0 };
            output += 1;
            let input = fraction + rate;
            let over = input >= above;
            let consumed = whole + over as u32;
            if consumed >= remaining {
                // the buffer runs out w/ this sample
                let consumed = (input as u32).min(remaining);
                fraction = (input - consumed as f64).max(0.0);
                remaining -= consumed;
                break;
            }
            fraction = input - if over { above } else { below };
            remaining -= consumed;
            if output == FRAME_SAMPLES {
                break;
            }
        }
        self.remaining = remaining;
        self.fraction = fraction;
        output
    }

    /// adds what the voice played to the intermediate mixes, each fading from the gains it had when they just changed
    fn mix_into(&mut self, mixes: &mut [QuadFrame; 3]) {
        let ramps = std::mem::take(&mut self.ramp);
        if !self.enabled {
            return;
        }
        let inputs = [self.frame.map(|[left, _]| left as f32), self.frame.map(|[_, right]| right as f32)];
        for ((mix, gains), from) in mixes.iter_mut().zip(self.gain).zip(ramps) {
            for (channel, out) in mix.iter_mut().enumerate() {
                let (input, gain) = (&inputs[channel & 1], gains[channel]);
                match from.map(|from| from[channel]) {
                    // a gain fading to where it was stays put, same to the last bit except the sign of a zero,
                    // which adds nothing either way
                    Some(from) if from != gain => fade(out, input, from, gain),
                    _ if gain == 0.0 => {}
                    _ => add(out, input, gain),
                }
            }
        }
    }
}

/// the sample a fraction of the way from one input to the next, both channels or w/o STEREO the first for both
fn lerp<const STEREO: bool>(x0: [i16; 2], x1: [i16; 2], fraction: f64) -> [i16; 2] {
    let between = |a: i16, b: i16| (a as f64 + (b as f64 - a as f64) * fraction) as i16;
    let left = between(x0[0], x1[0]);
    [left, if STEREO { between(x0[1], x1[1]) } else { left }]
}

/// one sample of a PCM buffer read from memory by itself, both channels
fn read_pcm(memory: &mut impl SampleMemory, buffer: &Buffer, index: u32) -> [i16; 2] {
    let channels = if buffer.stereo { 2 } else { 1 };
    let at = buffer.address & !3;
    if buffer.format == Format::Pcm8 {
        return match memory.physical(at + index * channels, channels) {
            Some(data) => [data[0] as i8 as i16 * 256, data[data.len() - 1] as i8 as i16 * 256],
            None => [0; 2],
        };
    }
    match memory.physical(at + index * channels * 2, channels * 2) {
        Some(data) => [
            i16::from_le_bytes([data[0], data[1]]),
            i16::from_le_bytes([data[data.len() - 2], data[data.len() - 1]]),
        ],
        None => [0; 2],
    }
}

/// adds samples to a channel of a mix at a steady gain
fn add(out: &mut [i32; FRAME_SAMPLES], input: &[f32; FRAME_SAMPLES], gain: f32) {
    if gain.abs() <= QUICK_GAIN {
        for (out, sample) in out.iter_mut().zip(input) {
            // safe bc a sample is 32768 at most either way,
            // so the product fits in 2^29 and truncates the same as the saturating cast,
            // just four at a time instead of one
            *out += unsafe { (gain * sample).to_int_unchecked::<i32>() };
        }
    } else {
        for (out, sample) in out.iter_mut().zip(input) {
            *out += (gain * sample) as i32;
        }
    }
}

/// adds samples to a channel of a mix at a gain going from one value to
/// another over the frame
fn fade(out: &mut [i32; FRAME_SAMPLES], input: &[f32; FRAME_SAMPLES], from: f32, to: f32) {
    let change = to - from;
    if from.abs() <= QUICK_GAIN && to.abs() <= QUICK_GAIN {
        for ((out, sample), progress) in out.iter_mut().zip(input).zip(PROGRESS) {
            // safe bc the change is within two quick gains and the gain on the way within three,
            // so like in add the product is well within i32
            *out += unsafe { ((from + change * progress) * sample).to_int_unchecked::<i32>() };
        }
    } else {
        for ((out, sample), progress) in out.iter_mut().zip(input).zip(PROGRESS) {
            *out += ((from + change * progress) * sample) as i32;
        }
    }
}

/// GC ADPCM, 8 byte frames holding a header and 14 samples of 4 bits, each predicted from the two b4 it, decoded into samples
fn decode_adpcm(data: &[u8], count: usize, coefficients: &[i16; 16], history: &mut [i16; 2], samples: &mut Vec<i16>) {
    samples.clear();
    samples.reserve(count);
    let [mut yn1, mut yn2] = history.map(|h| h as i32);
    for frame in data.chunks(8) {
        let header = frame[0];
        let scale = 1 << (header & 0xF);
        let predictor = ((header >> 4) & 7) as usize;
        let (c1, c2) = (coefficients[predictor * 2] as i32, coefficients[predictor * 2 + 1] as i32);
        let mut decode = |nibble: u8| {
            // the nibble is signed
            let xn = (((nibble as i32) << 28) >> 28) * scale;
            let value = (((xn << 11) + 0x400 + c1 * yn1 + c2 * yn2) >> 11).clamp(-32768, 32767);
            yn2 = yn1;
            yn1 = value;
            value as i16
        };
        // a whole frame goes w/o counting each sample
        if frame.len() == 8 && count - samples.len() >= 14 {
            let mut decoded = [0; 14];
            for (pair, &byte) in decoded.as_chunks_mut().0.iter_mut().zip(&frame[1..]) {
                *pair = [decode(byte >> 4), decode(byte & 0xF)];
            }
            samples.extend_from_slice(&decoded);
            continue;
        }
        for &byte in &frame[1..] {
            for nibble in [byte >> 4, byte & 0xF] {
                if samples.len() == count {
                    *history = [yn1 as i16, yn2 as i16];
                    return;
                }
                samples.push(decode(nibble));
            }
        }
    }
    *history = [yn1 as i16, yn2 as i16];
}

#[derive(Debug, Clone)]
pub struct Voices {
    voices: Vec<Voice>,
}

impl Default for Voices {
    fn default() -> Self {
        Voices {
            voices: vec![Voice::default(); VOICES],
        }
    }
}

impl Voices {
    /// one audio frame, take in what the title changed, play, report, return the three intermediate mixes the voices made
    pub fn tick(&mut self, memory: &mut Memory, layout: Layout) -> [QuadFrame; 3] {
        let read = current_region(memory, layout);
        let write = 1 - read;
        if log::log_enabled!(log::Level::Trace) {
            log::trace!(
                "dsp: tick, frame counters {} / {}, reading region {read}",
                memory.read16(layout.frame_counter),
                memory.read16(layout.frame_counter + REGION_STRIDE),
            );
        }
        let configurations = layout.configurations + read * REGION_STRIDE;
        let coefficients = layout.coefficients + read * REGION_STRIDE;
        let statuses = layout.statuses + write * REGION_STRIDE;

        let mut mixes = [[[0; FRAME_SAMPLES]; 4]; 3];
        for (index, voice) in self.voices.iter_mut().enumerate() {
            let base = configurations + index as u32 * CONFIG_SIZE;
            let was_enabled = voice.enabled;
            let queued = voice.queue.len();
            parse_config(voice, memory, base, coefficients + index as u32 * COEFFICIENTS_SIZE);
            if voice.enabled != was_enabled || voice.queue.len() > queued {
                log::debug!(
                    "dsp: voice {index} {} with {} queued (ids {:?}), rate {}, playing {} with {} left, \
                     {:?} {} {:?}, gains {:?}",
                    if voice.enabled { "on" } else { "off" },
                    voice.queue.len(),
                    voice.queue.iter().map(|b| (b.id, b.length, b.looping)).collect::<Vec<_>>(),
                    voice.rate,
                    voice.current_buffer_id,
                    voice.remaining,
                    voice.format,
                    if voice.stereo { "stereo" } else { "mono" },
                    voice.interpolation,
                    voice.gain,
                );
            }
            if voice.enabled {
                voice.play_frame(memory);
            }
            voice.mix_into(&mut mixes);
            write_status(voice, memory, statuses + index as u32 * STATUS_SIZE);
        }
        mixes
    }
}

/// which region the title wrote last, allowing for the frame counters wrapping around
pub fn current_region(memory: &mut Memory, layout: Layout) -> u32 {
    let first = memory.read16(layout.frame_counter);
    let second = memory.read16(layout.frame_counter + REGION_STRIDE);
    if first == 0xFFFF && second != 0xFFFE {
        return 1;
    }
    if second == 0xFFFF && first != 0xFFFE {
        return 0;
    }
    if first > second {
        0
    } else {
        1
    }
}

/// reads a 32 bit value the way the DSP stores it, high half first
fn read_dsp32(memory: &mut Memory, address: u32) -> u32 {
    ((memory.read16(address) as u32) << 16) | memory.read16(address + 2) as u32
}

fn write_dsp32(memory: &mut Memory, address: u32, value: u32) {
    memory.write16(address, (value >> 16) as u16);
    memory.write16(address + 2, value as u16);
}

/// applies whatever the title changed in a voice's config, then clears its dirty flags like the firmware does
fn parse_config(voice: &mut Voice, memory: &mut Memory, base: u32, coefficients: u32) {
    let flags = memory.read32(base + config::DIRTY);
    if flags == 0 {
        return;
    }

    if flags & dirty::RESET != 0 {
        *voice = Voice::default();
    }
    if flags & dirty::PARTIAL_RESET != 0 {
        voice.queue.clear();
        voice.ran_out_at_frame_end = false;
    }
    if flags & dirty::ENABLE != 0 {
        voice.enabled = memory.read8(base + config::ENABLE) != 0;
        voice.ran_out_at_frame_end = false;
    }
    if flags & dirty::SYNC_COUNT != 0 {
        voice.sync_count = memory.read16(base + config::SYNC_COUNT);
    }
    if flags & dirty::RATE_MULTIPLIER != 0 {
        let rate = f32::from_bits(memory.read32(base + config::RATE_MULTIPLIER)) as f64;
        voice.rate = if rate > 0.0 && rate.is_finite() { rate } else { 1.0 };
    }
    if flags & dirty::INTERPOLATION != 0 {
        voice.interpolation = match memory.read8(base + config::INTERPOLATION) {
            1 => Interpolation::Linear,
            2 => Interpolation::None,
            _ => Interpolation::Polyphase,
        };
    }
    if flags & dirty::ADPCM_COEFFICIENTS != 0 {
        for (i, coefficient) in voice.coefficients.iter_mut().enumerate() {
            *coefficient = memory.read16(coefficients + i as u32 * 2) as i16;
        }
    }
    for mix in 0..3 {
        if flags & (dirty::GAIN << mix) != 0 {
            voice.ramp[mix] = Some(voice.gain[mix]);
            for channel in 0..4 {
                let at = base + config::GAIN + (mix as u32 * 4 + channel as u32) * 4;
                let gain = f32::from_bits(memory.read32(at));
                voice.gain[mix][channel] = if gain.is_finite() { gain } else { 0.0 };
            }
        }
    }
    if flags & dirty::FILTERS_ENABLED != 0 {
        let enabled = memory.read16(base + config::FILTERS_ENABLED);
        // a filter switched off forgets its state and coefficients
        if enabled & 1 == 0 {
            voice.filters.simple = None;
        } else if voice.filters.simple.is_none() {
            voice.filters.simple = Some(SimpleFilter::default());
        }
        if enabled & 2 == 0 {
            voice.filters.biquad = None;
        } else if voice.filters.biquad.is_none() {
            voice.filters.biquad = Some(BiquadFilter::default());
        }
    }
    let half = |memory: &mut Memory, offset: u32| memory.read16(base + offset) as i16 as i32;
    if flags & dirty::SIMPLE_FILTER != 0 {
        let filter = voice.filters.simple.get_or_insert_with(SimpleFilter::default);
        filter.b0 = half(memory, config::SIMPLE_FILTER);
        filter.a1 = half(memory, config::SIMPLE_FILTER + 2);
    }
    if flags & dirty::BIQUAD_FILTER != 0 {
        let filter = voice.filters.biquad.get_or_insert_with(BiquadFilter::default);
        let field = |memory: &mut Memory, i: u32| memory.read16(base + config::BIQUAD_FILTER + i * 2) as i16 as i32;
        filter.a = [field(memory, 1), field(memory, 0)];
        filter.b = [field(memory, 4), field(memory, 3), field(memory, 2)];
    }
    // the embedded buffer brings its format along
    let flags1 = memory.read16(base + config::FLAGS1);
    if flags & (dirty::FORMAT | dirty::EMBEDDED_BUFFER) != 0 {
        voice.format = match (flags1 >> 2) & 3 {
            0 => Format::Pcm8,
            2 => Format::Adpcm,
            _ => Format::Pcm16,
        };
    }
    if flags & (dirty::MONO_OR_STEREO | dirty::EMBEDDED_BUFFER) != 0 {
        voice.stereo = flags1 & 3 == 2;
    }

    let play_position = if flags & dirty::PLAY_POSITION != 0 {
        read_dsp32(memory, base + config::PLAY_POSITION)
    } else {
        0
    };

    // the title made the buffer that's already playing longer
    if flags & dirty::PARTIAL_EMBEDDED_BUFFER != 0 {
        let length = read_dsp32(memory, base + config::LENGTH);
        let played = voice.length - voice.remaining;
        voice.length = length.max(played);
        voice.remaining = voice.length - played;
        if let Some(playing) = &mut voice.playing {
            playing.length = voice.length;
        }
    }

    if flags & dirty::EMBEDDED_BUFFER != 0 {
        let flags2 = memory.read16(base + config::FLAGS2);
        voice.queue.push(Buffer {
            address: read_dsp32(memory, base + config::ADDRESS),
            length: read_dsp32(memory, base + config::LENGTH),
            format: voice.format,
            stereo: voice.stereo,
            looping: flags2 & 0x2 != 0,
            id: memory.read16(base + config::BUFFER_ID),
            adpcm: (flags2 & 1 != 0).then(|| {
                [
                    memory.read16(base + config::ADPCM_YN) as i16,
                    memory.read16(base + config::ADPCM_YN + 2) as i16,
                ]
            }),
            from_queue: false,
            play_position,
            has_played: false,
        });
    }

    if flags & dirty::BUFFER_QUEUE != 0 {
        let queued = memory.read16(base + config::BUFFERS_DIRTY);
        for slot in 0..4 {
            if queued & (1 << slot) == 0 {
                continue;
            }
            let buffer = base + config::BUFFERS + slot * config::BUFFER_SIZE;
            let length = read_dsp32(memory, buffer + 4);
            if length != 0 {
                voice.queue.push(Buffer {
                    address: read_dsp32(memory, buffer),
                    length,
                    format: voice.format,
                    stereo: voice.stereo,
                    looping: memory.read8(buffer + 15) != 0,
                    id: memory.read16(buffer + 16),
                    adpcm: (memory.read8(buffer + 14) != 0)
                        .then(|| [memory.read16(buffer + 10) as i16, memory.read16(buffer + 12) as i16]),
                    from_queue: true,
                    play_position: 0,
                    has_played: false,
                });
            }
        }
        memory.write16(base + config::BUFFERS_DIRTY, 0);
    }

    memory.write32(base + config::DIRTY, 0);
}

fn write_status(voice: &mut Voice, memory: &mut Memory, base: u32) {
    memory.write8(base, voice.enabled as u8);
    memory.write8(base + 1, voice.buffer_update as u8);
    voice.buffer_update = false;
    memory.write16(base + 2, voice.sync_count);
    write_dsp32(memory, base + 4, voice.position);
    memory.write16(base + 8, voice.current_buffer_id);
    memory.write16(base + 10, voice.last_buffer_id);
}

