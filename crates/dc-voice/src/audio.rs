//! Microphone capture and speaker playback (WASAPI on Windows via `cpal`).
//! Everything inside the voice engine is 48 kHz stereo f32; conversion to and
//! from the device's own format happens here.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use parking_lot::Mutex;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub const RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;
/// One 20 ms Opus frame, per channel.
pub const FRAME: usize = 960;
/// Cap on buffered playback per user (~200 ms) so latency can't build up.
const MAX_QUEUE: usize = FRAME * CHANNELS * 10;

/// Linear resampler + channel mapper for interleaved audio.
pub struct Converter {
    in_rate: u32,
    out_rate: u32,
    in_ch: usize,
    out_ch: usize,
    pos: f64,
    prev: Vec<f32>,
}

impl Converter {
    pub fn new(in_rate: u32, in_ch: usize, out_rate: u32, out_ch: usize) -> Self {
        Self { in_rate, out_rate, in_ch: in_ch.max(1), out_ch: out_ch.max(1), pos: 0.0, prev: vec![0.0; in_ch.max(1)] }
    }

    fn map_frame(&self, f: &[f32], out: &mut Vec<f32>) {
        match (self.in_ch, self.out_ch) {
            (a, b) if a == b => out.extend_from_slice(f),
            (1, n) => out.extend(std::iter::repeat(f[0]).take(n)),
            (_, 1) => out.push(f.iter().sum::<f32>() / f.len() as f32),
            (_, n) => {
                for i in 0..n {
                    out.push(f[i.min(f.len() - 1)]);
                }
            }
        }
    }

    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        let frames = input.len() / self.in_ch;
        if frames == 0 {
            return;
        }
        if self.in_rate == self.out_rate {
            for f in input.chunks_exact(self.in_ch) {
                self.map_frame(f, out);
            }
            return;
        }
        let step = self.in_rate as f64 / self.out_rate as f64;
        let mut tmp = vec![0.0f32; self.in_ch];
        // pos is relative to the frame before `input[0]` (the saved `prev`).
        while self.pos < frames as f64 {
            let i = self.pos.floor() as isize - 1;
            let t = (self.pos - self.pos.floor()) as f32;
            for c in 0..self.in_ch {
                let a = if i < 0 { self.prev[c] } else { input[i as usize * self.in_ch + c] };
                let b = input[(i + 1) as usize * self.in_ch + c];
                tmp[c] = a + (b - a) * t;
            }
            self.map_frame(&tmp, out);
            self.pos += step;
        }
        self.pos -= frames as f64;
        self.prev.copy_from_slice(&input[(frames - 1) * self.in_ch..frames * self.in_ch]);
    }
}

/// Per-user playback queues, mixed by the output callback.
#[derive(Default)]
pub struct Mixer {
    queues: HashMap<u32, VecDeque<f32>>,
    /// ssrc → linear gain (1.0 = 100%)
    gains: HashMap<u32, f32>,
}

impl Mixer {
    pub fn push(&mut self, ssrc: u32, pcm: &[f32]) {
        let q = self.queues.entry(ssrc).or_default();
        q.extend(pcm.iter().copied());
        while q.len() > MAX_QUEUE {
            q.pop_front();
        }
    }

    pub fn set_gain(&mut self, ssrc: u32, gain: f32) {
        self.gains.insert(ssrc, gain);
    }

    pub fn remove(&mut self, ssrc: u32) {
        self.queues.remove(&ssrc);
    }

    /// Fill `out` (48 kHz stereo) with the mix of everyone's audio.
    pub fn mix(&mut self, out: &mut [f32]) {
        out.iter_mut().for_each(|s| *s = 0.0);
        for (ssrc, q) in self.queues.iter_mut() {
            let g = *self.gains.get(ssrc).unwrap_or(&1.0);
            for s in out.iter_mut() {
                match q.pop_front() {
                    Some(v) => *s += v * g,
                    None => break,
                }
            }
        }
        for s in out.iter_mut() {
            *s = s.clamp(-1.0, 1.0);
        }
    }
}

pub struct Shared {
    pub capture: Mutex<VecDeque<f32>>,
    pub mixer: Mutex<Mixer>,
    pub deafened: AtomicBool,
    pub muted: AtomicBool,
    pub noise_suppression: AtomicBool,
    /// Windows virtual-key code for push-to-talk; 0 = voice activity.
    pub ptt_key: std::sync::atomic::AtomicU32,
    /// Voice-activity threshold (RMS, f32 bits).
    pub vad_threshold: std::sync::atomic::AtomicU32,
    stop: AtomicBool,
}

/// RNNoise-based noise suppression on 48 kHz stereo frames.
pub struct Denoiser {
    st: Box<nnnoiseless::DenoiseState<'static>>,
    mono: Vec<f32>,
    out: Vec<f32>,
}

impl Default for Denoiser {
    fn default() -> Self {
        Self { st: nnnoiseless::DenoiseState::new(), mono: Vec::new(), out: vec![0.0; nnnoiseless::FRAME_SIZE] }
    }
}

impl Denoiser {
    /// Denoise in place. `frame` is interleaved stereo; output is the cleaned mono on both channels.
    pub fn process(&mut self, frame: &mut [f32]) {
        let n = nnnoiseless::FRAME_SIZE;
        self.mono.clear();
        self.mono.extend(frame.chunks_exact(CHANNELS).map(|f| (f[0] + f[1]) * 0.5 * 32767.0));
        if self.mono.len() % n != 0 {
            return;
        }
        for (k, chunk) in self.mono.chunks(n).enumerate() {
            self.st.process_frame(&mut self.out, chunk);
            for (i, v) in self.out.iter().enumerate() {
                let s = (v / 32767.0).clamp(-1.0, 1.0);
                let j = (k * n + i) * CHANNELS;
                frame[j] = s;
                frame[j + 1] = s;
            }
        }
    }
}

/// Is this Windows virtual key held down right now?
pub fn key_down(vk: u32) -> bool {
    #[cfg(windows)]
    unsafe {
        (windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0
    }
    #[cfg(not(windows))]
    {
        let _ = vk;
        false
    }
}

impl Shared {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            capture: Mutex::new(VecDeque::new()),
            mixer: Mutex::new(Mixer::default()),
            deafened: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            noise_suppression: AtomicBool::new(true),
            ptt_key: std::sync::atomic::AtomicU32::new(0),
            vad_threshold: std::sync::atomic::AtomicU32::new(0.01f32.to_bits()),
            stop: AtomicBool::new(false),
        })
    }

    /// Take one 20 ms frame (48 kHz stereo) of mic audio if available.
    pub fn take_frame(&self) -> Option<Vec<f32>> {
        let mut q = self.capture.lock();
        if q.len() < FRAME * CHANNELS {
            return None;
        }
        Some(q.drain(..FRAME * CHANNELS).collect())
    }
}

/// Owns the audio devices. Dropping it stops capture and playback.
pub struct AudioIo {
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for AudioIo {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Devices {
    pub input: Option<String>,
    pub output: Option<String>,
}

/// Which devices a connection uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioMode {
    /// Microphone in, speakers out (a normal call).
    Call,
    /// Capture what's playing on the speakers (Go Live audio), no playback.
    Loopback,
    /// Speakers only (watching a stream).
    ListenOnly,
}

pub fn list_devices() -> (Vec<String>, Vec<String>) {
    let host = cpal::default_host();
    let inputs = host.input_devices().map(|d| d.filter_map(|x| x.name().ok()).collect()).unwrap_or_default();
    let outputs = host.output_devices().map(|d| d.filter_map(|x| x.name().ok()).collect()).unwrap_or_default();
    (inputs, outputs)
}

impl AudioIo {
    /// Start capture and playback on a dedicated thread (cpal streams aren't `Send`).
    pub fn start(shared: Arc<Shared>, devices: Devices, mode: AudioMode) -> Self {
        let s = shared.clone();
        let thread = std::thread::Builder::new()
            .name("driftcord-audio".into())
            .spawn(move || {
                let streams = open_streams(&s, &devices, mode);
                if let Err(e) = &streams {
                    tracing::warn!("audio devices: {e}");
                }
                while !s.stop.load(Ordering::Relaxed) {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                drop(streams);
            })
            .expect("audio thread");
        Self { shared, thread: Some(thread) }
    }
}

fn pick(devs: impl Iterator<Item = cpal::Device>, name: &Option<String>) -> Option<cpal::Device> {
    let name = name.as_ref()?;
    devs.into_iter().find(|d| d.name().ok().as_ref() == Some(name))
}

fn open_streams(s: &Arc<Shared>, devices: &Devices, mode: AudioMode) -> Result<(Option<cpal::Stream>, Option<cpal::Stream>), String> {
    let host = cpal::default_host();
    let err = |e: cpal::StreamError| tracing::warn!("audio stream: {e}");

    // Go Live audio on Windows: everything playing except Driftcord itself,
    // so viewers don't hear the call echoed back.
    #[cfg(windows)]
    if mode == AudioMode::Loopback {
        let sh = s.clone();
        std::thread::Builder::new()
            .name("driftcord-loopback".into())
            .spawn(move || {
                if let Err(e) = process_loopback(&sh) {
                    tracing::warn!("process loopback failed: {e}");
                }
            })
            .map_err(|e| e.to_string())?;
    }

    // Microphone, or the speakers themselves for loopback (WASAPI supports
    // opening an input stream on an output device).
    let input = match mode {
        #[cfg(windows)]
        AudioMode::Loopback => None,
        AudioMode::Call => host.input_devices().ok().and_then(|d| pick(d, &devices.input)).or_else(|| host.default_input_device()),
        AudioMode::Loopback => host.output_devices().ok().and_then(|d| pick(d, &devices.output)).or_else(|| host.default_output_device()),
        AudioMode::ListenOnly => None,
    };
    let in_stream = match input {
        Some(dev) => {
            let cfg = match mode {
                AudioMode::Loopback => dev.default_output_config(),
                _ => dev.default_input_config(),
            }
            .map_err(|e| e.to_string())?;
            let ch = cfg.channels() as usize;
            let rate = cfg.sample_rate().0;
            let fmt = cfg.sample_format();
            let conv = Arc::new(Mutex::new(Converter::new(rate, ch, RATE, CHANNELS)));
            let sh = s.clone();
            let push = move |data: &[f32]| {
                let mut out = Vec::with_capacity(data.len() * 2);
                conv.lock().process(data, &mut out);
                let mut q = sh.capture.lock();
                q.extend(out);
                // Don't let a stalled sender build up seconds of delay.
                while q.len() > FRAME * CHANNELS * 10 {
                    q.pop_front();
                }
            };
            let stream = match fmt {
                cpal::SampleFormat::F32 => dev.build_input_stream(&cfg.into(), move |d: &[f32], _: &_| push(d), err, None),
                cpal::SampleFormat::I16 => dev.build_input_stream(
                    &cfg.into(),
                    move |d: &[i16], _: &_| push(&d.iter().map(|v| *v as f32 / 32768.0).collect::<Vec<_>>()),
                    err,
                    None,
                ),
                other => return Err(format!("unsupported mic format {other:?}")),
            }
            .map_err(|e| e.to_string())?;
            stream.play().map_err(|e| e.to_string())?;
            Some(stream)
        }
        None => None,
    };

    // Speakers
    let output = match mode {
        AudioMode::Loopback => None,
        _ => host.output_devices().ok().and_then(|d| pick(d, &devices.output)).or_else(|| host.default_output_device()),
    };
    let out_stream = match output {
        Some(dev) => {
            let cfg = dev.default_output_config().map_err(|e| e.to_string())?;
            let ch = cfg.channels() as usize;
            let rate = cfg.sample_rate().0;
            let fmt = cfg.sample_format();
            let conv = Arc::new(Mutex::new(Converter::new(RATE, CHANNELS, rate, ch)));
            let pending = Arc::new(Mutex::new(VecDeque::<f32>::new()));
            let sh = s.clone();
            let fill = move |len: usize| -> Vec<f32> {
                let mut p = pending.lock();
                while p.len() < len {
                    let mut frame = vec![0.0f32; FRAME * CHANNELS];
                    if !sh.deafened.load(Ordering::Relaxed) {
                        sh.mixer.lock().mix(&mut frame);
                    } else {
                        sh.mixer.lock().mix(&mut vec![0.0; FRAME * CHANNELS]);
                    }
                    let mut conv_out = Vec::with_capacity(frame.len() * 2);
                    conv.lock().process(&frame, &mut conv_out);
                    p.extend(conv_out);
                }
                p.drain(..len).collect()
            };
            let stream = match fmt {
                cpal::SampleFormat::F32 => dev.build_output_stream(
                    &cfg.into(),
                    move |d: &mut [f32], _: &_| d.copy_from_slice(&fill(d.len())),
                    err,
                    None,
                ),
                cpal::SampleFormat::I16 => dev.build_output_stream(
                    &cfg.into(),
                    move |d: &mut [i16], _: &_| {
                        let samples = fill(d.len());
                        for (o, v) in d.iter_mut().zip(samples) {
                            *o = (v * 32767.0) as i16;
                        }
                    },
                    err,
                    None,
                ),
                other => return Err(format!("unsupported speaker format {other:?}")),
            }
            .map_err(|e| e.to_string())?;
            stream.play().map_err(|e| e.to_string())?;
            Some(stream)
        }
        None => None,
    };
    Ok((in_stream, out_stream))
}

#[cfg(windows)]
fn process_loopback(s: &Arc<Shared>) -> Result<(), String> {
    use wasapi::{AudioClient, Direction, SampleType, StreamMode, WaveFormat};
    let _ = wasapi::initialize_mta();
    let format = WaveFormat::new(32, 32, &SampleType::Float, RATE as usize, CHANNELS, None);
    let mut client = AudioClient::new_application_loopback_client(std::process::id(), false).map_err(|e| e.to_string())?;
    client
        .initialize_client(&format, &Direction::Capture, &StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 200_000 })
        .map_err(|e| e.to_string())?;
    let events = client.set_get_eventhandle().map_err(|e| e.to_string())?;
    let capture = client.get_audiocaptureclient().map_err(|e| e.to_string())?;
    client.start_stream().map_err(|e| e.to_string())?;
    let mut bytes = VecDeque::new();
    while !s.stop.load(Ordering::Relaxed) {
        if events.wait_for_event(100).is_err() {
            continue;
        }
        if capture.read_from_device_to_deque(&mut bytes).is_err() {
            continue;
        }
        let n = bytes.len() / 4;
        let mut q = s.capture.lock();
        for _ in 0..n {
            let b = [bytes.pop_front().unwrap(), bytes.pop_front().unwrap(), bytes.pop_front().unwrap(), bytes.pop_front().unwrap()];
            q.push_back(f32::from_le_bytes(b));
        }
        while q.len() > FRAME * CHANNELS * 10 {
            q.pop_front();
        }
    }
    let _ = client.stop_stream();
    Ok(())
}

#[derive(Debug, Clone, Copy)]
pub enum Sound {
    Message,
    Join,
    Leave,
}

/// Note sequence for a sound: (frequency Hz, milliseconds).
pub fn sound_notes(s: Sound) -> &'static [(f32, u32)] {
    match s {
        Sound::Message => &[(880.0, 70), (1320.0, 110)],
        Sound::Join => &[(660.0, 80), (990.0, 120)],
        Sound::Leave => &[(990.0, 80), (660.0, 120)],
    }
}

/// Render a sound to 48 kHz mono samples with soft fades.
pub fn synth(s: Sound) -> Vec<f32> {
    let mut out = Vec::new();
    for &(f, ms) in sound_notes(s) {
        let n = (RATE as u64 * ms as u64 / 1000) as usize;
        for i in 0..n {
            let env = (i.min(n - i) as f32 / 480.0).min(1.0);
            out.push((i as f32 * f * std::f32::consts::TAU / RATE as f32).sin() * 0.18 * env);
        }
    }
    out
}

/// Play a short UI sound on the default speakers (non-blocking).
pub fn play(s: Sound) {
    std::thread::spawn(move || {
        let samples = synth(s);
        let host = cpal::default_host();
        let Some(dev) = host.default_output_device() else { return };
        let Ok(cfg) = dev.default_output_config() else { return };
        let ch = cfg.channels() as usize;
        let mut conv = Converter::new(RATE, 1, cfg.sample_rate().0, ch);
        let mut data = Vec::new();
        conv.process(&samples, &mut data);
        let len = data.len();
        let data = Arc::new(Mutex::new(VecDeque::from(data)));
        let d2 = data.clone();
        let stream = match cfg.sample_format() {
            cpal::SampleFormat::F32 => dev.build_output_stream(
                &cfg.into(),
                move |out: &mut [f32], _: &_| {
                    let mut q = d2.lock();
                    for o in out.iter_mut() {
                        *o = q.pop_front().unwrap_or(0.0);
                    }
                },
                |_| {},
                None,
            ),
            cpal::SampleFormat::I16 => dev.build_output_stream(
                &cfg.into(),
                move |out: &mut [i16], _: &_| {
                    let mut q = d2.lock();
                    for o in out.iter_mut() {
                        *o = (q.pop_front().unwrap_or(0.0) * 32767.0) as i16;
                    }
                },
                |_| {},
                None,
            ),
            _ => return,
        };
        let Ok(stream) = stream else { return };
        let _ = stream.play();
        let secs = len as f64 / (RATE as f64 * ch as f64) + 0.15;
        std::thread::sleep(std::time::Duration::from_secs_f64(secs));
        drop(stream);
    });
}

/// Root-mean-square level of a frame, 0.0–1.0.
pub fn rms(frame: &[f32]) -> f32 {
    if frame.is_empty() {
        return 0.0;
    }
    (frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_rate_maps_channels() {
        let mut c = Converter::new(48_000, 1, 48_000, 2);
        let mut out = vec![];
        c.process(&[0.5, -0.5], &mut out);
        assert_eq!(out, vec![0.5, 0.5, -0.5, -0.5]);
    }

    #[test]
    fn resample_44k_to_48k_count() {
        let mut c = Converter::new(44_100, 2, 48_000, 2);
        let mut out = vec![];
        for _ in 0..100 {
            c.process(&vec![0.1; 441 * 2], &mut out);
        }
        // 1 second in → ~1 second out (48000 stereo frames)
        let frames = out.len() / 2;
        assert!((47_990..=48_010).contains(&frames), "{frames}");
        assert!(out.iter().skip(4).all(|s| (s - 0.1).abs() < 1e-5));
    }

    #[test]
    fn denoiser_keeps_frame_size_and_quiets_noise() {
        let mut d = Denoiser::default();
        let mut level = 1.0;
        for n in 0..50u32 {
            // Pseudo-random hiss
            let mut frame: Vec<f32> = (0..FRAME * CHANNELS)
                .map(|i| (((i as u32).wrapping_mul(2654435761).wrapping_add(n * 97)) % 1000) as f32 / 1000.0 * 0.1 - 0.05)
                .collect();
            d.process(&mut frame);
            assert_eq!(frame.len(), FRAME * CHANNELS);
            level = rms(&frame);
        }
        assert!(level < 0.02, "noise left: {level}");
    }

    #[test]
    fn sounds_have_length_and_stay_quiet() {
        for s in [Sound::Message, Sound::Join, Sound::Leave] {
            let v = synth(s);
            assert!(v.len() > 4800);
            assert!(v.iter().all(|x| x.abs() <= 0.2));
        }
    }

    #[test]
    fn mixer_sums_and_applies_gain() {
        let mut m = Mixer::default();
        m.push(1, &[0.2, 0.2]);
        m.push(2, &[0.3, 0.3]);
        m.set_gain(2, 2.0);
        let mut out = [0.0; 4];
        m.mix(&mut out);
        assert!((out[0] - 0.8).abs() < 1e-6);
        assert_eq!(out[2], 0.0);
    }
}
