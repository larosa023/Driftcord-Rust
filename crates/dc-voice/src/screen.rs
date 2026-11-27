//! Screen/window capture (Windows Graphics Capture) and H.264 encode/decode
//! (OpenH264, built from source) for Go Live.

use openh264::decoder::Decoder;
use openh264::encoder::{BitRate, Encoder, EncoderConfig, FrameRate, IntraFramePeriod, UsageType};
use openh264::formats::{RgbaSliceU8, YUVBuffer, YUVSource};
use openh264::OpenH264API;
use tokio::sync::mpsc::UnboundedSender;

#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    /// `monitor:<index>` or `window:<title>`
    pub id: String,
    pub name: String,
    pub is_window: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StreamConfig {
    pub max_width: u32,
    pub max_height: u32,
    pub fps: u32,
    pub bitrate: u32,
}

impl Default for StreamConfig {
    fn default() -> Self {
        Self { max_width: 1280, max_height: 720, fps: 30, bitrate: 2_500_000 }
    }
}

impl StreamConfig {
    pub fn preset(quality: &str) -> Self {
        match quality {
            "1080p60" => Self { max_width: 1920, max_height: 1080, fps: 60, bitrate: 8_000_000 },
            "1080p30" => Self { max_width: 1920, max_height: 1080, fps: 30, bitrate: 5_000_000 },
            "720p60" => Self { max_width: 1280, max_height: 720, fps: 60, bitrate: 4_000_000 },
            _ => Self::default(),
        }
    }

    /// Output size for a source of `w`×`h`: fits the limits, keeps aspect, even numbers.
    pub fn fit(&self, w: u32, h: u32) -> (u32, u32) {
        let scale = (self.max_width as f64 / w.max(1) as f64).min(self.max_height as f64 / h.max(1) as f64).min(1.0);
        let even = |v: f64| ((v.round() as u32) & !1).max(2);
        (even(w as f64 * scale), even(h as f64 * scale))
    }
}

/// Nearest-neighbour RGBA resize. Fast and good enough for screen content
/// scaled down by modest factors.
pub fn scale_rgba(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32, out: &mut Vec<u8>) {
    out.resize((dw * dh * 4) as usize, 0);
    if sw == dw && sh == dh {
        out.copy_from_slice(&src[..(dw * dh * 4) as usize]);
        return;
    }
    for y in 0..dh {
        let sy = (y as u64 * sh as u64 / dh as u64) as u32;
        let src_row = (sy * sw * 4) as usize;
        let dst_row = (y * dw * 4) as usize;
        for x in 0..dw {
            let sx = (x as u64 * sw as u64 / dw as u64) as u32;
            let s = src_row + (sx * 4) as usize;
            let d = dst_row + (x * 4) as usize;
            out[d..d + 4].copy_from_slice(&src[s..s + 4]);
        }
    }
}

pub struct H264Encoder {
    enc: Encoder,
    cfg: StreamConfig,
    scaled: Vec<u8>,
}

impl H264Encoder {
    pub fn new(cfg: StreamConfig) -> Result<Self, String> {
        let config = EncoderConfig::new()
            .bitrate(BitRate::from_bps(cfg.bitrate))
            .max_frame_rate(FrameRate::from_hz(cfg.fps as f32))
            .usage_type(UsageType::ScreenContentRealTime)
            .skip_frames(true)
            .intra_frame_period(IntraFramePeriod::from_num_frames(cfg.fps * 2));
        let enc = Encoder::with_api_config(OpenH264API::from_source(), config).map_err(|e| e.to_string())?;
        Ok(Self { enc, cfg, scaled: Vec::new() })
    }

    pub fn force_keyframe(&mut self) {
        self.enc.force_intra_frame();
    }

    /// Encode one RGBA frame; returns an Annex-B access unit (empty if skipped).
    pub fn encode_rgba(&mut self, rgba: &[u8], w: u32, h: u32) -> Result<Vec<u8>, String> {
        let (dw, dh) = self.cfg.fit(w, h);
        let mut scaled = std::mem::take(&mut self.scaled);
        scale_rgba(rgba, w, h, dw, dh, &mut scaled);
        let yuv = YUVBuffer::from_rgb_source(RgbaSliceU8::new(&scaled, (dw as usize, dh as usize)));
        let r = self.enc.encode(&yuv).map(|bs| bs.to_vec()).map_err(|e| e.to_string());
        self.scaled = scaled;
        r
    }
}

pub struct H264Decoder {
    dec: Decoder,
}

/// A decoded frame in BGRA order (what GPUI expects).
pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

impl H264Decoder {
    pub fn new() -> Result<Self, String> {
        Ok(Self { dec: Decoder::new().map_err(|e| e.to_string())? })
    }

    pub fn decode(&mut self, access_unit: &[u8]) -> Option<VideoFrame> {
        let yuv = self.dec.decode(access_unit).ok()??;
        let (w, h) = yuv.dimensions();
        let mut rgba = vec![0u8; w * h * 4];
        yuv.write_rgba8(&mut rgba);
        for px in rgba.chunks_exact_mut(4) {
            px.swap(0, 2);
        }
        Some(VideoFrame { width: w as u32, height: h as u32, bgra: rgba })
    }
}

/// Running capture. Dropping it stops capturing.
pub struct Capture {
    #[cfg(windows)]
    control: Option<windows_capture::capture::CaptureControl<win::Handler, Box<dyn std::error::Error + Send + Sync>>>,
    /// Camera thread stop flag.
    stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        #[cfg(windows)]
        if let Some(c) = self.control.take() {
            let _ = c.stop();
        }
        if let Some(s) = &self.stop {
            s.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// Webcam names, in device order.
pub fn cameras() -> Vec<String> {
    #[cfg(windows)]
    {
        nokhwa::query(nokhwa::utils::ApiBackend::Auto).map(|l| l.iter().map(|c| c.human_name()).collect()).unwrap_or_default()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Start the webcam (`index` into [`cameras`]); encoded frames go to `tx`.
pub fn start_camera(index: usize, cfg: StreamConfig, tx: UnboundedSender<Vec<u8>>) -> Result<Capture, String> {
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    let stop = Arc::new(AtomicBool::new(false));
    #[cfg(windows)]
    {
        use std::sync::atomic::Ordering;
        let flag = stop.clone();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        std::thread::Builder::new()
            .name("driftcord-camera".into())
            .spawn(move || {
                use nokhwa::pixel_format::RgbAFormat;
                use nokhwa::utils::{CameraIndex, RequestedFormat, RequestedFormatType};
                let fmt = RequestedFormat::new::<RgbAFormat>(RequestedFormatType::AbsoluteHighestFrameRate);
                let mut cam = match nokhwa::Camera::new(CameraIndex::Index(index as u32), fmt) {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = ready_tx.send(Err(e.to_string()));
                        return;
                    }
                };
                if let Err(e) = cam.open_stream() {
                    let _ = ready_tx.send(Err(e.to_string()));
                    return;
                }
                let mut enc = match H264Encoder::new(cfg) {
                    Ok(e) => e,
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                let _ = ready_tx.send(Ok(()));
                let interval = std::time::Duration::from_secs_f64(1.0 / cfg.fps.max(1) as f64);
                let mut last = std::time::Instant::now() - interval;
                while !flag.load(Ordering::Relaxed) && !tx.is_closed() {
                    let Ok(buf) = cam.frame() else { continue };
                    if last.elapsed() < interval {
                        continue;
                    }
                    last = std::time::Instant::now();
                    let Ok(image) = buf.decode_image::<RgbAFormat>() else { continue };
                    let (w, h) = (image.width(), image.height());
                    if let Ok(au) = enc.encode_rgba(image.as_raw(), w, h) {
                        if !au.is_empty() {
                            let _ = tx.send(au);
                        }
                    }
                }
                let _ = cam.stop_stream();
            })
            .map_err(|e| e.to_string())?;
        ready_rx.recv().map_err(|e| e.to_string())??;
        return Ok(Capture { control: None, stop: Some(stop) });
    }
    #[cfg(not(windows))]
    {
        let _ = (index, cfg, tx, stop);
        Err("Camera is only available on Windows.".into())
    }
}

/// Screens and windows that can be shared.
pub fn sources() -> Vec<Source> {
    #[cfg(windows)]
    {
        win::sources()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Start capturing `source`. Encoded access units are sent on `tx`.
pub fn start(source: &Source, cfg: StreamConfig, tx: UnboundedSender<Vec<u8>>) -> Result<Capture, String> {
    #[cfg(windows)]
    {
        win::start(source, cfg, tx)
    }
    #[cfg(not(windows))]
    {
        let _ = (source, cfg, tx);
        Err("Screen sharing is only available on Windows.".into())
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::time::{Duration, Instant};
    use windows_capture::capture::{Context, GraphicsCaptureApiHandler};
    use windows_capture::frame::Frame;
    use windows_capture::graphics_capture_api::InternalCaptureControl;
    use windows_capture::monitor::Monitor;
    use windows_capture::settings::{
        ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings, MinimumUpdateIntervalSettings,
        SecondaryWindowSettings, Settings,
    };
    use windows_capture::window::Window;

    type BoxErr = Box<dyn std::error::Error + Send + Sync>;

    pub fn sources() -> Vec<Source> {
        let mut out = Vec::new();
        if let Ok(monitors) = Monitor::enumerate() {
            for (i, m) in monitors.iter().enumerate() {
                let name = m.name().unwrap_or_else(|_| format!("Screen {}", i + 1));
                out.push(Source { id: format!("monitor:{}", i + 1), name: format!("Screen {} ({name})", i + 1), is_window: false });
            }
        }
        if let Ok(windows) = Window::enumerate() {
            for w in windows {
                if !w.is_valid() {
                    continue;
                }
                let Ok(title) = w.title() else { continue };
                if title.trim().is_empty() || title == "Driftcord" {
                    continue;
                }
                out.push(Source { id: format!("window:{title}"), name: title, is_window: true });
            }
        }
        out
    }

    pub struct Handler {
        tx: UnboundedSender<Vec<u8>>,
        enc: H264Encoder,
        interval: Duration,
        last: Option<Instant>,
        buf: Vec<u8>,
    }

    impl GraphicsCaptureApiHandler for Handler {
        type Flags = (UnboundedSender<Vec<u8>>, StreamConfig);
        type Error = BoxErr;

        fn new(ctx: Context<Self::Flags>) -> Result<Self, Self::Error> {
            let (tx, cfg) = ctx.flags;
            let enc = H264Encoder::new(cfg)?;
            Ok(Self { tx, enc, interval: Duration::from_secs_f64(1.0 / cfg.fps.max(1) as f64), last: None, buf: Vec::new() })
        }

        fn on_frame_arrived(&mut self, frame: &mut Frame, control: InternalCaptureControl) -> Result<(), Self::Error> {
            if self.tx.is_closed() {
                control.stop();
                return Ok(());
            }
            if self.last.is_some_and(|t| t.elapsed() < self.interval) {
                return Ok(());
            }
            self.last = Some(Instant::now());
            let (w, h) = (frame.width(), frame.height());
            let fb = frame.buffer()?;
            let mut scratch = std::mem::take(&mut self.buf);
            let rgba = fb.as_nopadding_buffer(&mut scratch).to_vec();
            self.buf = scratch;
            let au = self.enc.encode_rgba(&rgba, w, h)?;
            if !au.is_empty() {
                let _ = self.tx.send(au);
            }
            Ok(())
        }

        fn on_closed(&mut self) -> Result<(), Self::Error> {
            Ok(())
        }
    }

    pub fn start(source: &Source, cfg: StreamConfig, tx: UnboundedSender<Vec<u8>>) -> Result<Capture, String> {
        let interval = MinimumUpdateIntervalSettings::Custom(Duration::from_secs_f64(1.0 / cfg.fps.max(1) as f64));
        let control = if let Some(idx) = source.id.strip_prefix("monitor:") {
            let idx: usize = idx.parse().map_err(|_| "bad screen")?;
            let monitor = Monitor::from_index(idx).map_err(|e| e.to_string())?;
            let settings = Settings::new(
                monitor,
                CursorCaptureSettings::WithCursor,
                DrawBorderSettings::WithoutBorder,
                SecondaryWindowSettings::Default,
                interval,
                DirtyRegionSettings::Default,
                ColorFormat::Rgba8,
                (tx, cfg),
            );
            Handler::start_free_threaded(settings).map_err(|e| e.to_string())?
        } else {
            let title = source.id.strip_prefix("window:").unwrap_or(&source.id);
            let window = Window::from_name(title).map_err(|e| e.to_string())?;
            let settings = Settings::new(
                window,
                CursorCaptureSettings::WithCursor,
                DrawBorderSettings::WithoutBorder,
                SecondaryWindowSettings::Default,
                interval,
                DirtyRegionSettings::Default,
                ColorFormat::Rgba8,
                (tx, cfg),
            );
            Handler::start_free_threaded(settings).map_err(|e| e.to_string())?
        };
        Ok(Capture { control: Some(control), stop: None })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_keeps_aspect_and_even() {
        let c = StreamConfig::default();
        assert_eq!(c.fit(2560, 1440), (1280, 720));
        assert_eq!(c.fit(1001, 501), (1000, 500));
        assert_eq!(c.fit(3440, 1440), (1280, 536));
    }

    #[test]
    fn encode_decode_roundtrip() {
        let (w, h) = (320u32, 240u32);
        let mut enc = H264Encoder::new(StreamConfig { max_width: 320, max_height: 240, fps: 30, bitrate: 1_000_000 }).unwrap();
        let mut dec = H264Decoder::new().unwrap();
        let mut decoded = None;
        for n in 0..5u32 {
            let rgba: Vec<u8> = (0..w * h).flat_map(|i| [((i + n) % 255) as u8, 80, 160, 255]).collect();
            let au = enc.encode_rgba(&rgba, w, h).unwrap();
            if au.is_empty() {
                continue;
            }
            // Through RTP and back.
            let pkts = crate::video::packetize(&au);
            let mut d = crate::video::Depacketizer::default();
            let mut whole = None;
            for (i, (p, m)) in pkts.iter().enumerate() {
                whole = d.push(1, i as u16, n, *m, p);
            }
            if let Some(f) = dec.decode(&whole.unwrap()) {
                decoded = Some(f);
            }
        }
        let f = decoded.expect("decoded a frame");
        assert_eq!((f.width, f.height), (w, h));
        assert_eq!(f.bgra.len(), (w * h * 4) as usize);
    }
}
