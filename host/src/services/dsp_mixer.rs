//! the audio DSP's final mixer, brings the voices' intermediate mixes together into what the speakers play

use zakuro_common::memory_map::PAGE_BITS;
use zakuro_cpu::Bus;

use super::dsp_voices::{Frame, QuadFrame, FRAME_SAMPLES, REGION_STRIDE};
use crate::memory::Memory;

/// bits of the config's dirty word
mod dirty {
    /// one bit per aux bus from here up
    pub const AUX_BUS_ENABLE: u32 = 1 << 8;
    pub const MASTER_VOLUME: u32 = 1 << 16;
    /// one bit per aux bus from here up
    pub const AUX_RETURN_VOLUME: u32 = 1 << 24;
    pub const OUTPUT_FORMAT: u32 = 1 << 26;
}

/// offsets into the config
mod config {
    pub const DIRTY: u32 = 0x00;
    pub const MASTER_VOLUME: u32 = 0x04;
    pub const AUX_RETURN_VOLUME: u32 = 0x08;
    pub const OUTPUT_FORMAT: u32 = 0x16;
    pub const AUX_BUS_ENABLE: u32 = 0x28;
}

/// bytes of one intermediate mix a title can process, 4 channels of 32 bit samples
const AUX_MIX_SIZE: u32 = 4 * FRAME_SAMPLES as u32 * 4;

/// addrs of the structs the mixer uses, in region 0
#[derive(Debug, Clone, Copy)]
pub struct Layout {
    pub configuration: u32,
    pub final_samples: u32,
    pub intermediate_samples: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Output {
    Mono,
    Stereo,
}

#[derive(Debug, Clone)]
pub struct Mixer {
    /// how loud each intermediate mix comes out, the first is the master volume, the others the aux returns
    volume: [f32; 3],
    /// do mixes 1 and 2 go thru the title first, for its effects
    aux: [bool; 2],
    output: Output,
    /// the mixes as they reach the output
    mixes: [QuadFrame; 3],
}

impl Default for Mixer {
    fn default() -> Self {
        Mixer { volume: [0.0; 3], aux: [false; 2], output: Output::Stereo, mixes: [[[0; FRAME_SAMPLES]; 4]; 3] }
    }
}

impl Mixer {
    /// mixes one frame from what the voices made (read is the region the title wrote last), returns what the speakers play
    pub fn tick(&mut self, memory: &mut Memory, layout: Layout, read: u32, mixes: [QuadFrame; 3]) -> Frame {
        let write = 1 - read;
        self.parse_config(memory, layout.configuration + read * REGION_STRIDE);

        // mixes 1 and 2 go out to the title, and what it made of the last ones comes back
        let (from, to) = (layout.intermediate_samples + read * REGION_STRIDE, layout.intermediate_samples + write * REGION_STRIDE);
        self.mixes[0] = mixes[0];
        for aux in 0..2 {
            let offset = aux as u32 * AUX_MIX_SIZE;
            if self.aux[aux] {
                read_mix(memory, from + offset, &mut self.mixes[aux + 1]);
                write_mix(memory, to + offset, &mixes[aux + 1]);
            } else {
                self.mixes[aux + 1] = mixes[aux + 1];
            }
        }

        let mut frame = [[0i16; 2]; FRAME_SAMPLES];
        for (volume, mix) in self.volume.iter().zip(&self.mixes) {
            // a mix at no volume adds nothing
            if *volume != 0.0 {
                downmix(&mut frame, mix, *volume, self.output);
            }
        }
        write_frame(memory, layout.final_samples + write * REGION_STRIDE, &frame);
        frame
    }

    fn parse_config(&mut self, memory: &mut Memory, base: u32) {
        let flags = memory.read32(base + config::DIRTY);
        if flags == 0 {
            return;
        }
        let before = (self.volume, self.aux, self.output);
        let volume = |memory: &mut Memory, offset: u32| {
            let volume = f32::from_bits(memory.read32(base + offset));
            if volume.is_finite() { volume } else { 0.0 }
        };
        if flags & dirty::MASTER_VOLUME != 0 {
            self.volume[0] = volume(memory, config::MASTER_VOLUME);
        }
        for aux in 0..2 {
            if flags & (dirty::AUX_RETURN_VOLUME << aux) != 0 {
                self.volume[aux + 1] = volume(memory, config::AUX_RETURN_VOLUME + aux as u32 * 4);
            }
            if flags & (dirty::AUX_BUS_ENABLE << aux) != 0 {
                self.aux[aux] = memory.read16(base + config::AUX_BUS_ENABLE + aux as u32 * 2) != 0;
            }
        }
        if flags & dirty::OUTPUT_FORMAT != 0 {
            // surround comes out as stereo
            self.output = if memory.read16(base + config::OUTPUT_FORMAT) == 0 { Output::Mono } else { Output::Stereo };
        }
        if before != (self.volume, self.aux, self.output) {
            log::debug!(
                "dsp: mixer volumes {:?}, aux buses {:?}, {:?} output",
                self.volume, self.aux, self.output
            );
        }
        memory.write32(base + config::DIRTY, 0);
    }
}

/// where a channel's sample sits in a mix the title processes, channel by channel
fn sample_at(channel: usize, sample: usize) -> u32 {
    ((channel * FRAME_SAMPLES + sample) * 4) as u32
}

/// is every page of a range mapped
/// the DSP's memory always is (read and write),
/// and copying a range of it at once does the same as a word at a time since there's no GPU drawing to bring down
/// while the DSP runs
/// anywhere else goes a word at a time, missing each word like it did
fn mapped(memory: &Memory, address: u32, size: u32) -> bool {
    pages(address, size).all(|page| memory.is_readable(page, 1))
}

/// same for writing, a page can be readable and not writable
fn writable(memory: &Memory, address: u32, size: u32) -> bool {
    pages(address, size).all(|page| memory.is_writable(page, 1))
}

/// where each page a range touches starts
fn pages(address: u32, size: u32) -> impl Iterator<Item = u32> {
    (address >> PAGE_BITS..=(address + size - 1) >> PAGE_BITS).map(|page| page << PAGE_BITS)
}

/// reads what the title made of a mix, laid out channel by channel like ours
fn read_mix(memory: &mut Memory, address: u32, mix: &mut QuadFrame) {
    if !mapped(memory, address, AUX_MIX_SIZE) {
        for sample in 0..FRAME_SAMPLES {
            for (channel, values) in mix.iter_mut().enumerate() {
                values[sample] = memory.read32(address + sample_at(channel, sample)) as i32;
            }
        }
        return;
    }
    let mut bytes = [0; AUX_MIX_SIZE as usize];
    memory.read_bytes(address, &mut bytes);
    for (values, channel) in mix.iter_mut().zip(bytes.as_chunks::<{ FRAME_SAMPLES * 4 }>().0) {
        for (value, word) in values.iter_mut().zip(channel.as_chunks().0) {
            *value = i32::from_le_bytes(*word);
        }
    }
}

/// writes a mix out for the title to process
fn write_mix(memory: &mut Memory, address: u32, mix: &QuadFrame) {
    if !writable(memory, address, AUX_MIX_SIZE) {
        for sample in 0..FRAME_SAMPLES {
            for (channel, values) in mix.iter().enumerate() {
                memory.write32(address + sample_at(channel, sample), values[sample] as u32);
            }
        }
        return;
    }
    let mut bytes = [0; AUX_MIX_SIZE as usize];
    for (channel, values) in bytes.as_chunks_mut::<{ FRAME_SAMPLES * 4 }>().0.iter_mut().zip(mix) {
        for (word, value) in channel.as_chunks_mut().0.iter_mut().zip(values) {
            *word = value.to_le_bytes();
        }
    }
    memory.write_bytes(address, &bytes);
}

/// writes what the speakers play where the title finds it
fn write_frame(memory: &mut Memory, address: u32, frame: &Frame) {
    if !writable(memory, address, FRAME_SAMPLES as u32 * 4) {
        for (i, pair) in frame.iter().enumerate() {
            memory.write16(address + i as u32 * 4, pair[0] as u16);
            memory.write16(address + i as u32 * 4 + 2, pair[1] as u16);
        }
        return;
    }
    let mut bytes = [0; FRAME_SAMPLES * 4];
    for (out, [left, right]) in bytes.as_chunks_mut().0.iter_mut().zip(frame) {
        let ([a, b], [c, d]) = (left.to_le_bytes(), right.to_le_bytes());
        *out = [a, b, c, d];
    }
    memory.write_bytes(address, &bytes);
}

/// adds a four channel mix to the stereo output at a volume
fn downmix(frame: &mut Frame, mix: &QuadFrame, volume: f32, output: Output) {
    let clamp = |value: f32| (value as i32).clamp(-32768, 32767);
    for (sample, out) in frame.iter_mut().enumerate() {
        let [a, b, c, d] = std::array::from_fn(|channel| mix[channel][sample] as f32 * volume);
        let (left, right) = match output {
            Output::Mono => {
                let mono = clamp((a + b + c + d) / 2.0);
                (mono, mono)
            }
            Output::Stereo => (clamp(a + c), clamp(b + d)),
        };
        out[0] = (out[0] as i32 + left).clamp(-32768, 32767) as i16;
        out[1] = (out[1] as i32 + right).clamp(-32768, 32767) as i16;
    }
}

