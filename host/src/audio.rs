//! the console's sound, played on the host's default output device

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};

/// how much sound to keep waiting, in the console's samples, about 125 ms
/// more rides out uneven frames, less answers sooner
const TARGET: usize = 4096;
/// how much a queue that ran dry waits for before it plays again
const RESUME: usize = TARGET / 4;
/// the queue only stretches sound once it's down to this, about 63 ms
/// every stretch splices the sound, so smaller shortfalls are left to DRIFT
const STRETCH_BELOW: usize = TARGET / 2;
/// how much faster or slower than the rates say playback may go to keep the queue near its target, too little to hear
const DRIFT: f64 = 0.005;

/// the console's samples waiting to be played
struct Queue {
    samples: VecDeque<[f32; 2]>,
    /// how far the output is between the first two samples
    fraction: f64,
    /// console samples per output sample
    step: f64,
    /// ran dry, and waits to fill up b4 it plays again
    starved: bool,
    /// the last sample played, it fades out when the queue runs dry instead of stopping short
    last: [f32; 2],
    /// times the queue ran dry
    underruns: u64,
    /// how much a queue that ran dry waits for before it plays again
    refill: usize,
}

impl Queue {
    /// the next output sample, between two of the console's
    fn next(&mut self) -> [f32; 2] {
        if !self.starved && self.samples.len() < 2 {
            self.starved = true;
            self.underruns += 1;
        }
        if self.starved {
            if self.samples.len() < self.refill {
                self.last = self.last.map(|v| v * 0.995);
                return self.last;
            }
            self.starved = false;
            self.refill = RESUME;
        }
        let (a, b) = (self.samples[0], self.samples[1]);
        let t = self.fraction as f32;
        let out = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
        self.last = out;
        // a longer queue plays a little faster, a shorter one slower
        let error = (self.samples.len() as f64 - TARGET as f64) / TARGET as f64;
        self.fraction += self.step * (1.0 + error.clamp(-1.0, 1.0) * DRIFT);
        while self.fraction >= 1.0 && self.samples.len() > 1 {
            self.samples.pop_front();
            self.fraction -= 1.0;
        }
        out
    }

    /// stops it while the game's stopped, w/o counting that as running dry,
    /// and has it fill all the way up b4 it plays again, so the first frames after don't run it dry either
    fn hold(&mut self) {
        self.starved = true;
        self.refill = TARGET;
        self.underruns = 0;
    }

    /// drops what's queued, holding like above, fading out from what played last
    fn clear(&mut self) {
        self.samples.clear();
        self.fraction = 0.0;
        self.hold();
    }
}

/// the pieces of sound stretching moves around (about 16 ms) and how far apart they go out, half of that
const GRAIN: usize = 512;
const HOP: usize = GRAIN / 2;
/// how far a piece may shift (about 4 ms) to line up w/ the one b4
const SEARCH: usize = 128;
/// sound gets at most twice as long
const MOST_STRETCH: f64 = 2.0;

/// time stretching, sound made longer w/o its pitch changing, for when the emulation falls behind and the queue would run dry
/// overlapping pieces of it go out further apart than they came in, each shifted to line up w/ the one b4, that's WSOLA
struct Stretch {
    /// what came in and hasn't gone out yet
    input: Vec<[f32; 2]>,
    /// where in input the next piece is due
    position: f64,
    /// where the last piece came from, none before the first
    last: Option<usize>,
    /// the last piece's second half, the next one's first adds to it
    tail: Vec<[f32; 2]>,
    /// how much longer sound comes out, eased toward what the queue asks
    factor: f64,
    window: Vec<f32>,
}

impl Stretch {
    fn new() -> Stretch {
        // a periodic Hann window, whose halves add up to one
        let window = (0..GRAIN).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / GRAIN as f32).cos()).collect();
        Stretch { input: Vec::new(), position: 0.0, last: None, tail: vec![[0.0; 2]; HOP], factor: 1.0, window }
    }

    /// forgets what came in, to start over on other sound
    fn clear(&mut self) {
        self.input.clear();
        self.position = 0.0;
        self.last = None;
        self.tail.fill([0.0; 2]);
        self.factor = 1.0;
    }

    /// stretches samples by about factor, passing out what's ready
    fn process(&mut self, samples: &[[f32; 2]], factor: f64, out: &mut Vec<[f32; 2]>) {
        self.input.extend_from_slice(samples);
        self.factor += (factor - self.factor) * 0.2;
        // close to not stretching anymore, it stops
        if factor == 1.0 && self.factor < 1.001 {
            self.factor = 1.0;
        }
        let mono = |s: [f32; 2]| s[0] + s[1];
        loop {
            // not stretching, each piece follows on from the last, w/ no search and so no splice
            if let Some(last) = self.last.filter(|_| self.factor == 1.0) {
                self.position = (last + HOP) as f64;
            }
            let due = self.position as usize;
            let natural = self.last.map_or(due, |last| last + HOP);
            if due + SEARCH + GRAIN > self.input.len() || natural + GRAIN > self.input.len() {
                break;
            }
            // the piece around where it's due that most looks like the last one's continuation,
            // which is where it's due when nothing is stretched
            let start = if natural == due {
                due
            } else {
                let template = &self.input[natural..natural + HOP];
                let score = |candidate: usize| {
                    let (mut dot, mut energy) = (0.0f32, 1e-9f32);
                    for (a, &b) in self.input[candidate..candidate + HOP].iter().zip(template) {
                        dot += mono(*a) * mono(b);
                        energy += mono(*a) * mono(*a);
                    }
                    dot / energy.sqrt()
                };
                (due.saturating_sub(SEARCH)..=due + SEARCH)
                    .map(|candidate| (score(candidate), candidate))
                    // a tie, like in silence, goes to the piece nearest the natural one
                    .max_by(|(a, x), (b, y)| a.total_cmp(b).then(natural.abs_diff(*y).cmp(&natural.abs_diff(*x))))
                    .map_or(due, |(_, candidate)| candidate)
            };
            let piece = &self.input[start..start + GRAIN];
            let (first, second) = piece.split_at(HOP);
            let (rising, falling) = self.window.split_at(HOP);
            for ((tail, sample), w) in self.tail.iter_mut().zip(first).zip(rising) {
                out.push([tail[0] + sample[0] * w, tail[1] + sample[1] * w]);
            }
            for ((tail, sample), w) in self.tail.iter_mut().zip(second).zip(falling) {
                *tail = [sample[0] * w, sample[1] * w];
            }
            self.last = Some(start);
            self.position += HOP as f64 / self.factor;
        }
        // what no piece can reach anymore goes
        let used = (self.position as usize).min(self.last.unwrap_or(0)).saturating_sub(SEARCH);
        if used > 0 {
            self.input.drain(..used);
            self.position -= used as f64;
            self.last = self.last.map(|last| last - used);
        }
    }
}

pub struct Audio {
    queue: Arc<Mutex<Queue>>,
    /// 0 to 1, applied as samples come in
    volume: std::cell::Cell<f32>,
    stretch: std::cell::RefCell<Stretch>,
    _stream: cpal::Stream,
}

impl Audio {
    /// opens the default output for sound made at rate samples a second
    pub fn open(rate: f64) -> Result<Audio, String> {
        let host = cpal::default_host();
        let device = host.default_output_device().ok_or("there is no sound output device")?;
        let supported = device.default_output_config().map_err(|e| e.to_string())?;
        let format = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();
        let queue = Arc::new(Mutex::new(Queue {
            samples: VecDeque::new(),
            fraction: 0.0,
            step: rate / config.sample_rate.0 as f64,
            starved: true,
            last: [0.0; 2],
            underruns: 0,
            refill: RESUME,
        }));
        let stream = match format {
            SampleFormat::F32 => stream::<f32>(&device, &config, queue.clone()),
            SampleFormat::I16 => stream::<i16>(&device, &config, queue.clone()),
            SampleFormat::U16 => stream::<u16>(&device, &config, queue.clone()),
            SampleFormat::I32 => stream::<i32>(&device, &config, queue.clone()),
            other => return Err(format!("the output takes {other} samples, which Zakuro does not make")),
        }?;
        stream.play().map_err(|e| e.to_string())?;
        Ok(Audio { queue, volume: std::cell::Cell::new(1.0), stretch: std::cell::RefCell::new(Stretch::new()), _stream: stream })
    }

    /// how many times the sound ran dry since the last call
    pub fn take_underruns(&self) -> u64 {
        self.queue.lock().map(|mut queue| std::mem::take(&mut queue.underruns)).unwrap_or(0)
    }

    /// stops the sound while the game's stopped, see Queue::hold
    pub fn hold(&self) {
        if let Ok(mut queue) = self.queue.lock() {
            queue.hold();
        }
    }

    /// drops the sound queued and half stretched, for a game starting or stopping, so none of the last one's plays at the start of the next
    pub fn clear(&self) {
        if let Ok(mut queue) = self.queue.lock() {
            queue.clear();
        }
        self.stretch.borrow_mut().clear();
    }

    pub fn set_volume(&self, volume: f32) {
        self.volume.set(volume.clamp(0.0, 1.0));
    }

    /// queues what the console played, stretched when the queue runs low so it plays on instead of stopping
    pub fn push(&self, samples: &[[i16; 2]]) {
        let scale = self.volume.get() / 32768.0;
        let samples: Vec<[f32; 2]> = samples.iter().map(|s| s.map(|v| v as f32 * scale)).collect();
        let Ok(mut queue) = self.queue.lock() else { return };
        enqueue(&mut queue, &mut self.stretch.borrow_mut(), &samples);
    }
}

/// adds what the console played to the queue, stretched by how far the queue ran down
fn enqueue(queue: &mut Queue, stretch: &mut Stretch, samples: &[[f32; 2]]) {
    let short = STRETCH_BELOW.saturating_sub(queue.samples.len()) as f64 / STRETCH_BELOW as f64;
    let mut stretched = Vec::with_capacity(samples.len() * 2);
    stretch.process(samples, (1.0 + short).min(MOST_STRETCH), &mut stretched);
    queue.samples.extend(stretched);
    // way ahead after a stall on the output side, it drops the oldest instead of lagging behind the picture
    if queue.samples.len() > TARGET * 4 {
        let excess = queue.samples.len() - TARGET;
        queue.samples.drain(..excess);
    }
}

fn stream<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    queue: Arc<Mutex<Queue>>,
) -> Result<cpal::Stream, String> {
    let channels = config.channels as usize;
    device
        .build_output_stream(
            config,
            move |out: &mut [T], _| {
                let Ok(mut queue) = queue.lock() else { return };
                for frame in out.chunks_mut(channels) {
                    let [left, right] = queue.next();
                    match frame {
                        [mono] => *mono = T::from_sample((left + right) / 2.0),
                        [l, r, rest @ ..] => {
                            *l = T::from_sample(left);
                            *r = T::from_sample(right);
                            rest.fill(T::EQUILIBRIUM);
                        }
                        [] => {}
                    }
                }
            },
            |error| log::warn!("sound output, {error}"),
            None,
        )
        .map_err(|e| e.to_string())
}

