//! Clean-room video inspection. Public behavior reference:
//! https://www.mathworks.com/help/images/ref/videoviewer-app.html
//! One script builder serves workspace export and saved scripts; the private
//! reader makes the same calls, but opens a file only once.
use super::{App, AppKind, Host, Outputs, Snapshot, field};
use crate::egui;
use crate::toolkits::Action;
use matrust::{
    Array,
    engine::implay::{Launch, shape},
    typed_array::TypedData,
};
use std::{
    collections::{BTreeMap, VecDeque},
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

pub(crate) type OpenSlot = Arc<Mutex<Option<Launch>>>;
pub const CACHE_CAP: usize = 64 * 1024 * 1024;
/// Frames read from the wanted one on while the video stands still.
const PREFETCH: usize = 4;
/// The same while it plays, as far as the cache holds them.
const AHEAD: usize = 8;
const FRAME_OVERHEAD: usize = 16 * 1024;
/// A frame in the cache: four bytes per pixel for the screen.
fn frame_bytes(pixels: usize) -> Result<usize, String> {
    pixels
        .checked_mul(4)
        .and_then(|n| n.checked_add(FRAME_OVERHEAD))
        .ok_or_else(|| "Frame size overflow".into())
}

impl crate::Workspace {
    pub(crate) fn receive_video_viewer(&mut self) {
        let launch = self
            .worker
            .video_viewer
            .lock()
            .ok()
            .and_then(|mut s| s.take());
        if let Some(launch) = launch
            && !self
                .worker
                .cancel
                .load(std::sync::atomic::Ordering::Relaxed)
        {
            self.toolkits.apps.video.app.choose(launch);
            self.open_app(crate::toolkits::Tool::App(AppKind::VideoViewer));
        }
    }
}

#[derive(Clone)]
pub enum Source {
    File(String),
    Variable { name: String, array: Array },
}
impl Source {
    fn inputs(&self) -> Vec<(String, Array)> {
        match self {
            Self::File(_) => Vec::new(),
            Self::Variable { name, array } => vec![(name.clone(), array.clone())],
        }
    }
}

/// Statements that overwrite the synthetic sample and leave its path in `p`.
/// 90 frames of 160-by-120 RGB: a coloured ball crosses a dark field, and a
/// bar along the bottom grows with the frame index.
const SAMPLE_WRITE: &str = "\
p = fullfile(tempdir,'matrust-video-sample.avi');
warning('off','MATLAB:DELETE:FileNotFound');
delete(p);
warning('on','MATLAB:DELETE:FileNotFound');
w = VideoWriter(p,'Motion JPEG AVI');
w.FrameRate = 30;
open(w);
[xx,yy] = meshgrid(1:160,1:120);
for k = 1:90
t = (k-1)/89;
cx = 24+112*t;
cy = 40+24*sin(2*pi*t);
ball = (xx-cx).^2+(yy-cy).^2 <= 144;
bar = yy >= 112 & xx <= 8+144*t;
shade = double(ball);
grow = double(bar);
frame = cat(3,uint8(16+204*shade+24*grow),uint8(18+70*shade+182*grow),uint8(24+16*shade+40*grow));
writeVideo(w,frame);
end
close(w);
";

fn sample_program() -> String {
    format!(
        "vv_sample_path = matrust_video_sample();\nfunction p = matrust_video_sample()\n{SAMPLE_WRITE}end\n"
    )
}

fn sample_path(engine: &matrust::Engine) -> Result<String, String> {
    let Some(matrust::Array::Character(text)) = engine.array("vv_sample_path") else {
        return Err("Sample script did not report a path".into());
    };
    let path = String::from_utf16_lossy(text.units());
    if path.is_empty() {
        return Err("Sample script did not report a path".into());
    }
    super::comparison_tool::path_literal(&path)?;
    Ok(path)
}

/// The complete reproducing script. Reader state is local so Export never
/// overwrites an unrelated workspace reader or temporary variable.
/// A sample open repeats the writer, then opens that file.
pub fn frame_script(
    source: &Source,
    k: usize,
    output: &str,
    sample: bool,
) -> Result<String, String> {
    identifier(output)?;
    if k == 0 {
        return Err("Frame indices start at 1".into());
    }
    match source {
        Source::File(_) if sample => Ok(format!(
            "{output} = matrust_video_frame();\nfunction f = matrust_video_frame()\n{SAMPLE_WRITE}v = VideoReader(p);\nf = read(v, {k});\nend\n"
        )),
        Source::File(path) => {
            let path = super::comparison_tool::path_literal(path)?;
            Ok(format!(
                "{output} = matrust_video_frame();\nfunction f = matrust_video_frame()\nv = VideoReader({path});\nf = read(v, {k});\nend\n"
            ))
        }
        Source::Variable { name, array } => {
            identifier(name)?;
            let [_, _, _, frames] = shape(array)?;
            if k > frames {
                return Err("Frame index exceeds the sequence length".into());
            }
            let index = match array.dims().len() {
                2 => ":,:".into(),
                3 => format!(":,:,{k}"),
                _ => format!(":,:,:,{k}"),
            };
            Ok(format!("{output} = {name}({index});\n"))
        }
    }
}
fn identifier(name: &str) -> Result<(), String> {
    if name.len() > 63 || !matrust::files::valid_name(name) {
        return Err("Use a variable name of at most 63 characters".into());
    }
    super::check_export_name(name)?;
    matrust::syntax::parse(&format!("{name} = 1;")).map_err(|e| e.to_string())?;
    Ok(())
}

#[derive(Clone)]
pub struct Properties {
    pub height: usize,
    pub width: usize,
    pub frames: usize,
    pub fps: f64,
    pub format: String,
}
pub struct Frame {
    #[cfg(test)]
    pub array: Array,
    /// The frame as `imshow` draws it.
    pub picture: Arc<egui::ColorImage>,
    bytes: usize,
}
#[derive(Default)]
pub struct Cache {
    entries: BTreeMap<usize, Arc<Frame>>,
    order: VecDeque<usize>,
    pub bytes: usize,
}
impl Cache {
    fn insert(&mut self, k: usize, frame: Arc<Frame>) {
        if frame.bytes > CACHE_CAP {
            return;
        }
        if let Some(old) = self.entries.remove(&k) {
            self.bytes -= old.bytes;
            self.order.retain(|i| *i != k);
        }
        while self.bytes + frame.bytes > CACHE_CAP || self.entries.len() >= 128 {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(old) = self.entries.remove(&oldest) {
                self.bytes -= old.bytes;
            }
        }
        self.bytes += frame.bytes;
        self.entries.insert(k, frame);
        self.order.push_back(k);
    }
    pub fn get(&self, k: usize) -> Option<Arc<Frame>> {
        self.entries.get(&k).cloned()
    }
    /// Makes frame `k` the last one to go; false when it is not here.
    fn keep(&mut self, k: usize) -> bool {
        if !self.entries.contains_key(&k) {
            return false;
        }
        self.order.retain(|i| *i != k);
        self.order.push_back(k);
        true
    }
}
pub struct Video {
    pub source: Source,
    pub properties: Properties,
    pub cache: Cache,
    /// True when this file was produced by Use sample data, so Generate script
    /// repeats the writer before opening it.
    pub sample: bool,
}
struct Delivery {
    source: Source,
    properties: Properties,
    sample: bool,
    first: Arc<Frame>,
}

/// What the window and the running reader share. The window keeps the list up
/// to date, so the reader never works on frames nobody waits for any more.
#[derive(Default)]
struct Reading {
    /// The frames to read, the most urgent one first.
    wanted: VecDeque<usize>,
    /// The frame the window waits for: an error in it is shown.
    target: usize,
    /// The frame that is being read.
    now: Option<usize>,
    /// Frames that were read and not fetched yet.
    done: Vec<(usize, Arc<Frame>)>,
    /// A damaged frame further on; it is an error when its turn comes.
    damaged: Option<usize>,
}

pub struct VideoViewer {
    pub file_source: bool,
    pub path: String,
    pub variable: String,
    pub fps: f64,
    pub output_name: String,
    pub replace: bool,
    /// Names this app exported itself: exporting them again replaces nothing
    /// of the user's.
    own: Vec<String>,
    pub current: Option<Video>,
    pub shown: Option<Arc<Frame>>,
    pub index: usize,
    pub shown_index: usize,
    pub playing: bool,
    pub looping: bool,
    pub speed: f64,
    pub fit: bool,
    pub achieved_fps: f64,
    pub error: Option<String>,
    pub open_requested: bool,
    sample_requested: bool,
    cancel_requested: bool,
    browse_requested: bool,
    opening: bool,
    running: bool,
    serial: u64,
    delivered: Option<u64>,
    payload: Arc<Mutex<Option<Delivery>>>,
    reading: Arc<Mutex<Reading>>,
    damaged: Option<usize>,
    /// The name of the last export.
    exported: String,
    launch_source: Option<Source>,
    anchor: Option<(f64, usize)>,
    measured: Option<(f64, usize)>,
    /// The texture on the screen, and the frame that is in it.
    texture: Option<(Arc<Frame>, egui::TextureHandle)>,
    /// How many more frames a test lets the reader read.
    #[cfg(test)]
    pub task_gate: Option<Arc<std::sync::atomic::AtomicUsize>>,
    #[cfg(test)]
    pub controls: BTreeMap<&'static str, egui::Rect>,
}
impl Default for VideoViewer {
    fn default() -> Self {
        Self {
            file_source: true,
            path: String::new(),
            variable: String::new(),
            fps: 20.,
            output_name: "video_frame".into(),
            replace: false,
            own: Vec::new(),
            current: None,
            shown: None,
            index: 1,
            shown_index: 0,
            playing: false,
            looping: false,
            speed: 1.,
            fit: true,
            achieved_fps: 0.,
            error: None,
            open_requested: false,
            sample_requested: false,
            cancel_requested: false,
            browse_requested: false,
            opening: false,
            running: false,
            serial: 0,
            delivered: None,
            payload: Default::default(),
            reading: Default::default(),
            damaged: None,
            exported: String::new(),
            launch_source: None,
            anchor: None,
            measured: None,
            texture: None,
            #[cfg(test)]
            controls: BTreeMap::new(),
            #[cfg(test)]
            task_gate: None,
        }
    }
}
impl VideoViewer {
    /// The frame that is being read at this moment.
    #[cfg(test)]
    pub fn reads(&self) -> Option<usize> {
        self.reading.lock().ok()?.now
    }
    pub fn choose(&mut self, launch: Launch) {
        match launch {
            Launch::Empty => return,
            Launch::File(path) => {
                self.file_source = true;
                self.path = path.to_string_lossy().into_owned();
            }
            Launch::Array { name, array, fps } => {
                self.file_source = false;
                self.variable = name.clone();
                self.fps = fps;
                self.launch_source = Some(Source::Variable { name, array });
            }
        }
        self.open_requested = true;
    }
    fn draft_source(&mut self, ws: &Snapshot) -> Result<Source, String> {
        if !self.file_source && (!self.fps.is_finite() || self.fps <= 0.) {
            return Err("Frame rate must be positive and finite".into());
        }
        if self.file_source {
            let path = Path::new(&self.path);
            let path = if path.is_relative() {
                ws.folder()
                    .map_or_else(|| path.to_owned(), |f| f.join(path))
            } else {
                path.to_owned()
            };
            let path = path.to_str().ok_or("Paths must be Unicode")?.to_owned();
            super::comparison_tool::path_literal(&path)?;
            self.launch_source = None;
            Ok(Source::File(path))
        } else {
            identifier(&self.variable)?;
            let array = ws
                .get(&self.variable)
                .cloned()
                .or_else(|| match self.launch_source.take() {
                    Some(Source::Variable { name, array }) if name == self.variable => Some(array),
                    _ => None,
                })
                .ok_or("Choose a workspace sequence")?;
            shape(&array)?;
            Ok(Source::Variable {
                name: self.variable.clone(),
                array,
            })
        }
    }
    fn output(&self, ws: &Snapshot) -> Result<String, String> {
        identifier(&self.output_name)?;
        if matches!(
            self.output_name.as_str(),
            "matrust_video_frame" | "VideoReader" | "read" | "implay"
        ) {
            return Err("That name is reserved by Video Viewer".into());
        }
        if ws.contains(&self.output_name) && !self.replace && !self.own.contains(&self.output_name)
        {
            return Err(format!(
                "{} exists; choose another name or enable Replace",
                self.output_name
            ));
        }
        if let Some(Video {
            source: Source::Variable { name, array },
            ..
        }) = &self.current
        {
            if *name == self.output_name {
                return Err("The export name must differ from the source variable".into());
            }
            if !ws.get(name).is_some_and(|a| a.same_snapshot(array)) {
                return Err("The source variable changed; Open it again before exporting".into());
            }
        }
        Ok(self.output_name.clone())
    }
    fn record(&mut self, name: &'static str, response: &egui::Response) {
        #[cfg(test)]
        self.controls.insert(name, response.rect);
        #[cfg(not(test))]
        let _ = (name, response);
    }
    fn button(&mut self, ui: &mut egui::Ui, label: &'static str) -> bool {
        let r = ui.button(label);
        self.record(label, &r);
        r.clicked()
    }
    pub fn seek(&mut self, index: usize) {
        if let Some(video) = &self.current {
            self.index = index.clamp(1, video.properties.frames);
            self.anchor = None;
        }
    }
    fn toggle_play(&mut self) {
        self.playing = !self.playing;
        self.anchor = None;
        self.measured = None;
        if !self.playing {
            self.index = self.shown_index.max(1);
            return;
        }
        if self
            .current
            .as_ref()
            .is_some_and(|v| self.index == v.properties.frames)
        {
            self.index = 1;
        }
        self.achieved_fps = 0.;
    }
    pub fn tick(&mut self, now: f64, ctx: &egui::Context) {
        if !self.playing {
            self.anchor = None;
            return;
        }
        let Some(video) = &self.current else {
            self.playing = false;
            return;
        };
        let rate = (video.properties.fps * self.speed).min(f64::MAX);
        let (start, first) = *self.anchor.get_or_insert((now, self.index));
        let steps = (((now - start).max(0.) * rate) + 1e-9).floor() as usize;
        let wanted = first.saturating_sub(1).saturating_add(steps);
        self.index = if self.looping {
            wanted % video.properties.frames + 1
        } else {
            wanted.saturating_add(1).min(video.properties.frames)
        };
        if !self.looping && wanted >= video.properties.frames {
            self.playing = false;
        }
        let (since, count) = *self.measured.get_or_insert((now, 0));
        // The first pictures alone say nothing about the rate.
        if now - since >= 0.5 {
            self.achieved_fps = count as f64 / (now - since);
        }
        // Wake on the next frame boundary, with no accumulating decode queue.
        let delay = ((steps as f64 + 1.) / rate - (now - start)).clamp(0.001, 1.);
        ctx.request_repaint_after(Duration::from_secs_f64(delay));
    }
    fn display_cached(&mut self) {
        let Some(video) = &self.current else {
            return;
        };
        let frame = video
            .cache
            .get(self.index)
            .map(|f| (self.index, f))
            .or_else(|| {
                // A slow decode still presents its newest usable frame while the
                // clock advances. The next read jumps directly to the latest target.
                if self.playing {
                    video
                        .cache
                        .entries
                        .range(..=self.index)
                        .next_back()
                        // Behind the clock, but never back, unless the clock
                        // itself went back: a loop or the track.
                        .filter(|(k, _)| **k > self.shown_index || self.index < self.shown_index)
                        .map(|(k, frame)| (*k, frame.clone()))
                } else {
                    None
                }
            });
        if let Some((k, frame)) = frame
            && self.shown_index != k
        {
            self.shown = Some(frame);
            self.shown_index = k;
            if let Some((_, count)) = &mut self.measured {
                *count += 1;
            }
        }
    }
    /// The frames to read now, the most urgent one first: from the clock on as
    /// far as the cache holds them, without those that are there already.
    fn missing(&mut self) -> Vec<usize> {
        let ahead = if self.playing { AHEAD } else { PREFETCH };
        let (playing, looping) = (self.playing, self.looping);
        let Some(video) = &mut self.current else {
            return Vec::new();
        };
        let frames = video.properties.frames;
        // One place stays free for the frame that is replaced next.
        let room = self
            .shown
            .as_ref()
            .map_or(1, |f| (CACHE_CAP / f.bytes.max(1)).saturating_sub(1))
            .clamp(1, ahead);
        let mut missing = Vec::new();
        for k in self.index..self.index + room {
            let k = if k <= frames {
                k
            } else if playing && looping && k - frames < self.index {
                k - frames
            } else {
                break;
            };
            if self.damaged == Some(k) && k != self.index {
                break;
            }
            if !video.cache.keep(k) {
                missing.push(k);
            }
        }
        missing
    }
}

fn properties(
    engine: &mut matrust::Engine,
    source: &Source,
    fps: f64,
) -> Result<Properties, String> {
    match source {
        Source::Variable { array, .. } => {
            let [height, width, channels, frames] = shape(array)?;
            Ok(Properties {
                height,
                width,
                frames,
                fps,
                format: format!(
                    "{} {}",
                    if channels == 3 { "RGB" } else { "Gray" },
                    array.class()
                ),
            })
        }
        Source::File(_) => {
            engine.execute("vv_meta = [vv_reader.Height vv_reader.Width vv_reader.NumFrames vv_reader.FrameRate]; vv_format = vv_reader.VideoFormat;")?;
            let Some(Array::Numeric(meta)) = engine.array("vv_meta") else {
                return Err("Missing video properties".into());
            };
            let m = meta.data();
            Ok(Properties {
                height: m[0] as usize,
                width: m[1] as usize,
                frames: m[2] as usize,
                fps: m[3],
                format: match engine.array("vv_format") {
                    Some(Array::Character(text)) => String::from_utf16_lossy(text.units()),
                    _ => "AVI".into(),
                },
            })
        }
    }
}
/// Reads frame `k` of a source that `private` made ready.
fn decode(engine: &mut matrust::Engine, source: &Source, k: usize) -> Result<Arc<Frame>, String> {
    let script = match source {
        Source::File(_) => format!("vv_frame = read(vv_reader, {k});"),
        Source::Variable { .. } => frame_script(source, k, "vv_frame", false)?,
    };
    engine.execute(&script)?;
    let array = engine
        .array("vv_frame")
        .ok_or("Frame script did not produce an array")?;
    let picture = Arc::new(picture(engine, &array)?);
    let bytes = frame_bytes(picture.pixels.len())?;
    if bytes > CACHE_CAP {
        return Err("Frame exceeds the 64 MiB display cache limit".into());
    }
    Ok(Arc::new(Frame {
        #[cfg(test)]
        array,
        picture,
        bytes,
    }))
}
/// The pixels of `vv_frame`. Bytes, as every video file has them, are the
/// colours already; everything else is drawn by `imshow`.
fn picture(engine: &mut matrust::Engine, array: &Array) -> Result<egui::ColorImage, String> {
    if let Array::Typed(typed) = array
        && let TypedData::Uint8(data) = typed.data()
        && let Some((height, width, planes)) = match *array.dims() {
            [height, width] => Some((height, width, [0, 0, 0])),
            [height, width, 3] => Some((height, width, [0, 1, 2])),
            _ => None,
        }
    {
        let n = height * width;
        let [r, g, b] = planes.map(|plane| &data[plane * n..][..n]);
        let pixels = (0..height)
            .flat_map(|i| (0..width).map(move |j| i + j * height))
            .map(|at| egui::Color32::from_rgb(r[at], g[at], b[at]))
            .collect();
        return Ok(egui::ColorImage::new([width, height], pixels));
    }
    engine.execute("imshow(vv_frame);")?;
    let axes = &engine
        .figures()
        .next()
        .ok_or("Frame did not produce an image")?
        .1
        .axes;
    let image = axes
        .extras
        .images
        .first()
        .ok_or("Frame did not produce an image")?;
    Ok(crate::figure_images::pixels(axes, image))
}
/// Holds the job of a test until its gate lets one more frame through.
#[cfg(test)]
fn pass(
    gate: &Option<Arc<std::sync::atomic::AtomicUsize>>,
    engine: &matrust::Engine,
) -> Result<(), String> {
    use std::sync::atomic::Ordering::Relaxed;
    if let Some(gate) = gate {
        while gate.load(Relaxed) == 0 {
            matrust::dsp::check_cancel(&engine.cancellation())?;
            std::thread::sleep(Duration::from_millis(1));
        }
        // One job runs at a time: nobody else takes this frame.
        gate.fetch_sub(1, Relaxed);
    }
    Ok(())
}

/// Makes a source ready for `decode`: opens the file, or puts the array under
/// a private name, so that none named after a display function is in the way.
fn private(source: &Source, engine: &mut matrust::Engine) -> Result<Source, String> {
    let source = match source {
        Source::Variable { array, .. } => Source::Variable {
            name: "vv_source".into(),
            array: array.clone(),
        },
        Source::File(path) => Source::File(path.clone()),
    };
    for (name, array) in source.inputs() {
        engine.insert_array(&name, array)?;
    }
    if let Source::File(path) = &source {
        let path = super::comparison_tool::path_literal(path)?;
        engine.execute(&format!("vv_reader = VideoReader({path});"))?;
    }
    Ok(source)
}

/// Opens a source and reads its first frame; None writes the sample first.
fn submit_open(host: &mut Host<VideoViewer>, ctx: &egui::Context, source: Option<Source>) {
    host.app.serial += 1;
    host.app.opening = true;
    let serial = host.app.serial;
    let payload = host.app.payload.clone();
    let fps = host.app.fps;
    #[cfg(test)]
    let gate = host.app.task_gate.clone();
    host.runner.submit_task(
        ctx,
        serial,
        Box::new(move |engine| {
            #[cfg(test)]
            pass(&gate, engine)?;
            // None writes the sample in this same job, then opens that file.
            let (source, sample) = match source {
                None => {
                    engine.execute(&sample_program())?;
                    (Source::File(sample_path(engine)?), true)
                }
                Some(source) => (source, false),
            };
            let decode_source = private(&source, engine)?;
            let properties = properties(engine, &source, fps)?;
            let p = &properties;
            if p.frames == 0 || !p.fps.is_finite() || p.fps <= 0. {
                return Err("Video has no frames or valid frame rate".into());
            }
            let pixels = p.height.checked_mul(p.width).ok_or("Frame size overflow")?;
            if frame_bytes(pixels)? > CACHE_CAP {
                return Err("Frame exceeds the 64 MiB display cache limit".into());
            }
            let first = decode(engine, &decode_source, 1)?;
            matrust::dsp::check_cancel(&engine.cancellation())?;
            *payload.lock().map_err(|_| "Video delivery lock failed")? = Some(Delivery {
                source,
                properties,
                sample,
                first,
            });
            Ok(Outputs::new())
        }),
    );
}

/// Reads the frames of the shared list one after the other and hands over each
/// one at once, until the list is empty.
fn submit_read(host: &mut Host<VideoViewer>, ctx: &egui::Context, source: Source) {
    host.app.serial += 1;
    let serial = host.app.serial;
    let reading = host.app.reading.clone();
    let context = ctx.clone();
    #[cfg(test)]
    let gate = host.app.task_gate.clone();
    host.runner.submit_task(
        ctx,
        serial,
        Box::new(move |engine| {
            const LOCK: &str = "Video reading lock failed";
            let mut ready = None;
            loop {
                matrust::dsp::check_cancel(&engine.cancellation())?;
                let (k, urgent) = {
                    let mut shared = reading.lock().map_err(|_| LOCK)?;
                    shared.now = shared.wanted.pop_front();
                    let Some(k) = shared.now else {
                        return Ok(Outputs::new());
                    };
                    (k, k == shared.target)
                };
                #[cfg(test)]
                pass(&gate, engine)?;
                if ready.is_none() {
                    ready = Some(private(&source, engine));
                }
                let frame = match ready.as_ref().unwrap() {
                    Ok(source) => decode(engine, source, k),
                    Err(error) => Err(error.clone()),
                };
                let mut shared = reading.lock().map_err(|_| LOCK)?;
                shared.now = None;
                match frame {
                    Ok(frame) => shared.done.push((k, frame)),
                    Err(error) if urgent => return Err(error),
                    // A later damaged frame must not discard those before it.
                    Err(_) => {
                        shared.damaged = Some(k);
                        return Ok(Outputs::new());
                    }
                }
                // The clock wakes the window for the frames read ahead.
                let awaited = k <= shared.target;
                drop(shared);
                if awaited {
                    context.request_repaint();
                }
            }
        }),
    );
}

pub(crate) fn refresh(host: &mut Host<VideoViewer>, ctx: &egui::Context, ws: &Snapshot) {
    host.set_folder(ws.folder());
    host.tell_exports(ws);
    host.runner.poll(ctx);
    if host.app.delivered != host.runner.key()
        && let Some(result) = host.runner.result()
    {
        host.app.delivered = host.runner.key();
        match result {
            Ok(_) => {
                let delivery = host.app.payload.lock().ok().and_then(|mut s| s.take());
                if let Some(delivery) = delivery {
                    let Delivery {
                        source,
                        properties,
                        sample,
                        first,
                    } = delivery;
                    let app = &mut host.app;
                    if sample && let Source::File(path) = &source {
                        app.file_source = true;
                        app.path = path.clone();
                        app.launch_source = None;
                    }
                    let mut cache = Cache::default();
                    cache.insert(1, first);
                    app.current = Some(Video {
                        source,
                        properties,
                        cache,
                        sample,
                    });
                    app.reading = Default::default();
                    app.damaged = None;
                    app.index = 1;
                    app.shown_index = 0;
                    app.playing = false;
                    app.anchor = None;
                    app.measured = None;
                    app.achieved_fps = 0.;
                }
                host.app.error = None;
                host.run_error = None;
            }
            Err(error) => {
                host.app.error = Some(error.clone());
                host.run_error = Some(error.clone());
            }
        }
        host.app.opening = false;
    }
    let app = &mut host.app;
    if let Some(video) = &mut app.current
        && let Ok(mut shared) = app.reading.lock()
    {
        for (k, frame) in shared.done.drain(..) {
            video.cache.insert(k, frame);
        }
        app.damaged = shared.damaged;
    }
    let now = ctx.input(|i| i.time);
    host.app.tick(now, ctx);
    // While it plays the clock draws the window often enough.
    host.runner.rest = host.app.playing.then_some(Duration::from_secs(1));
    host.app.display_cached();
    let sample = std::mem::take(&mut host.app.sample_requested);
    let open = std::mem::take(&mut host.app.open_requested);
    if sample || open {
        host.runner.stop();
        host.app.delivered = None;
        host.app.reading = Default::default();
        *host.app.payload.lock().unwrap() = None;
        if sample {
            host.app.error = None;
            host.run_error = None;
            submit_open(host, ctx, None);
        } else {
            match host.app.draft_source(ws) {
                Ok(source) => {
                    host.app.error = None;
                    host.run_error = None;
                    submit_open(host, ctx, Some(source));
                }
                Err(error) => {
                    host.run_error = Some(error.clone());
                    host.app.error = Some(error);
                }
            }
        }
    } else if !host.app.opening {
        read_ahead(host, ctx);
    }
    host.app.running = host.runner.running();
}

/// Tells the reader what is wanted now, and starts one when there is enough to
/// read. Time goes on while it reads: a reader that is too slow leaves frames
/// out, and every picture it finishes is shown.
fn read_ahead(host: &mut Host<VideoViewer>, ctx: &egui::Context) {
    let mut missing = host.app.missing();
    let app = &mut host.app;
    let target = app.index;
    let running = host.runner.running();
    if let Ok(mut shared) = app.reading.lock() {
        if !running {
            shared.now = None;
        }
        missing.retain(|k| Some(*k) != shared.now && shared.done.iter().all(|(d, _)| d != k));
        shared.target = target;
        shared.wanted.clear();
        shared.wanted.extend(&missing);
    }
    // A reader starts with an engine of its own: not for every single frame.
    let enough = if app.playing { AHEAD / 2 } else { 1 };
    // A failed target is retried by another transport action, not every UI frame.
    if (missing.len() >= enough || missing.first() == Some(&target))
        && app.error.is_none()
        && !running
        && let Some(video) = &app.current
    {
        let source = video.source.clone();
        submit_read(host, ctx, source);
    }
}

pub(crate) fn stop(host: &mut Host<VideoViewer>) {
    host.runner.stop();
    host.app.delivered = None;
    host.app.opening = false;
    host.app.playing = false;
    host.app.index = host.app.shown_index.max(1);
    host.app.open_requested = false;
    host.app.sample_requested = false;
    host.app.anchor = None;
    host.app.reading = Default::default();
    *host.app.payload.lock().unwrap() = None;
    host.message = "Cancelled; previous video retained".into();
}

impl App for VideoViewer {
    fn kind(&self) -> AppKind {
        AppKind::VideoViewer
    }
    fn own_exports(&mut self, names: Vec<String>) {
        self.own = names;
    }
    fn script(&self, ws: &Snapshot) -> Result<String, String> {
        let name = self.output(ws)?;
        let video = self.current.as_ref().ok_or("Open a video first")?;
        if self.shown_index == 0 {
            return Err("Read a frame first".into());
        }
        frame_script(&video.source, self.shown_index, &name, video.sample)
    }
    fn inputs(&self) -> Vec<String> {
        self.current.as_ref().map_or_else(Vec::new, |v| {
            v.source.inputs().into_iter().map(|(n, _)| n).collect()
        })
    }
    fn probe(&self, _: &Snapshot) -> (String, Vec<String>) {
        (String::new(), Vec::new())
    }
    fn receive(&mut self, _: &Outputs) -> Result<(), String> {
        Ok(())
    }
    fn inputs_ui(&mut self, ui: &mut egui::Ui, ws: &Snapshot) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.file_source, true, "File");
            ui.selectable_value(&mut self.file_source, false, "Workspace");
        });
        ui.add_space(8.);
        if self.file_source {
            field(ui, "Video file", |ui| {
                ui.add(
                    crate::tokens::input(
                        egui::TextEdit::singleline(&mut self.path).char_limit(4096),
                    )
                    .desired_width(ui.available_width()),
                );
            });
            if self.button(ui, "Browse…") {
                self.browse_requested = true;
            }
        } else {
            field(ui, "Sequence", |ui| {
                egui::ComboBox::from_id_salt("video_variable")
                    .width(ui.available_width())
                    .selected_text(if self.variable.is_empty() {
                        "Choose a variable"
                    } else {
                        &self.variable
                    })
                    .show_ui(ui, |ui| {
                        for (name, array) in ws.variables().filter(|(_, a)| shape(a).is_ok()) {
                            let _ = array;
                            ui.selectable_value(&mut self.variable, name.into(), name);
                        }
                    });
            });
            field(ui, "Frame rate (fps)", |ui| {
                ui.add(egui::DragValue::new(&mut self.fps).speed(1.));
            });
        }
        ui.add_space(8.);
        ui.horizontal_wrapped(|ui| {
            if self.button(ui, "Open") {
                self.open_requested = true;
            }
            if self.button(ui, "Use sample data") {
                self.sample_requested = true;
            }
            let r = ui.add_enabled(self.running, egui::Button::new("Cancel"));
            self.record("Cancel", &r);
            if r.clicked() {
                self.cancel_requested = true;
            }
        });
        if let Some(v) = &self.current {
            let p = &v.properties;
            ui.add_space(16.);
            ui.label("Properties");
            super::result_block(
                ui,
                &[
                    ("Size", format!("{} × {}", p.width, p.height)),
                    ("Frames", p.frames.to_string()),
                    ("Frame rate", format!("{} fps", super::short(p.fps))),
                    (
                        "Duration",
                        format!("{} s", super::short(p.frames as f64 / p.fps)),
                    ),
                    ("Format", p.format.clone()),
                ],
            );
        }
    }
    fn main_caption(&self) -> &'static str {
        "VIDEO"
    }
    fn main_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.fit, true, "Fit");
            ui.selectable_value(&mut self.fit, false, "100%");
        });
        ui.add_space(8.);
        if let Some(error) = &self.error {
            ui.colored_label(crate::tokens::palette(ui.ctx()).error, error);
        }
        let width = ui.available_width().max(64.);
        let height = (ui.available_height() - 128.).max(240.);
        if let Some(frame) = &self.shown {
            let [w, h] = frame.picture.size.map(|n| n as f32);
            let options = egui::TextureOptions::NEAREST;
            let texture = match self.texture.take() {
                Some((drawn, texture)) if Arc::ptr_eq(&drawn, frame) => texture,
                Some((_, mut texture)) => {
                    texture.set(frame.picture.clone(), options);
                    texture
                }
                None => ui
                    .ctx()
                    .load_texture("matrust-video", frame.picture.clone(), options),
            };
            let id = texture.id();
            self.texture = Some((frame.clone(), texture));
            let scale = if self.fit {
                (width / w).min(height / h).max(0.001)
            } else {
                1.
            };
            let size = egui::vec2(w * scale, h * scale);
            egui::ScrollArea::both()
                .id_salt("video_image_scroll")
                .max_height(height)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    crate::response_plot::new_picture("video_frame_image")
                        .width(size.x)
                        .height(size.y)
                        .show_axes([false, false])
                        .show_grid([false, false])
                        .show_background(false)
                        .allow_zoom(false)
                        .allow_scroll(false)
                        .allow_drag(false)
                        .allow_boxed_zoom(false)
                        .allow_double_click_reset(false)
                        .show(ui, |plot| {
                            plot.set_plot_bounds(egui_plot::PlotBounds::from_min_max(
                                [0.5, 0.5],
                                [w as f64 + 0.5, h as f64 + 0.5],
                            ));
                            let center = egui_plot::PlotPoint::new(
                                (w as f64 + 1.) / 2.,
                                (h as f64 + 1.) / 2.,
                            );
                            plot.image(
                                egui_plot::PlotImage::new("", id, center, egui::vec2(w, h))
                                    .allow_hover(false),
                            );
                        });
                });
        } else {
            ui.allocate_ui(egui::vec2(width, height), |ui| {
                ui.centered_and_justified(|ui| {
                    ui.label("Open a video file or workspace sequence");
                });
            });
        }
        ui.add_space(8.);
        let Some(video) = &self.current else {
            return;
        };
        let frames = video.properties.frames;
        let fps = video.properties.fps;
        ui.add_enabled_ui(!self.opening, |ui| {
            ui.horizontal_wrapped(|ui| {
                if self.button(ui, "First") {
                    self.seek(1);
                    self.error = None;
                }
                if self.button(ui, "Back") {
                    self.seek(self.index.saturating_sub(1));
                    self.error = None;
                }
                if self.button(ui, if self.playing { "Pause" } else { "Play" }) {
                    self.toggle_play();
                    self.error = None;
                }
                if self.button(ui, "Step") {
                    self.seek(self.index + 1);
                    self.error = None;
                }
                if self.button(ui, "Last") {
                    self.seek(frames);
                    self.error = None;
                }
                ui.checkbox(&mut self.looping, "Loop");
                let old = self.speed;
                egui::ComboBox::from_id_salt("video_speed")
                    .selected_text(format!("{}x", self.speed))
                    .show_ui(ui, |ui| {
                        for speed in [0.25, 0.5, 1., 2., 4.] {
                            ui.selectable_value(&mut self.speed, speed, format!("{speed}x"));
                        }
                    });
                if old != self.speed {
                    self.anchor = None;
                    self.measured = None;
                }
            });
            // A focusable track with explicit key handling and a visible focus ring.
            let (rect, r) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), 24.),
                egui::Sense::click_and_drag(),
            );
            // The place of the picture on the screen; a stopped video follows
            // the hand, and says which frame it still reads.
            let at = if self.playing {
                self.shown_index.max(1)
            } else {
                self.index
            };
            r.widget_info(|| egui::WidgetInfo::slider(ui.is_enabled(), at as f64, "Frame track"));
            self.record("Track", &r);
            let rail = rect.shrink2(egui::vec2(8., 8.));
            let palette = crate::tokens::palette(ui.ctx());
            ui.painter().rect_filled(rail, 4., palette.surface);
            let fraction = (at - 1) as f32 / frames.saturating_sub(1).max(1) as f32;
            let x = rail.left() + fraction * rail.width();
            ui.painter()
                .circle_filled(egui::pos2(x, rect.center().y), 6., palette.accent);
            if r.clicked() || r.dragged() {
                r.request_focus();
                if let Some(pos) = r.interact_pointer_pos() {
                    let fraction = ((pos.x - rail.left()) / rail.width()).clamp(0., 1.);
                    self.seek(1 + (fraction * frames.saturating_sub(1) as f32).round() as usize);
                    self.error = None;
                }
            }
            if r.has_focus() {
                ui.memory_mut(|memory| {
                    memory.set_focus_lock_filter(
                        r.id,
                        egui::EventFilter {
                            horizontal_arrows: true,
                            ..Default::default()
                        },
                    )
                });
                ui.painter().rect_stroke(
                    r.rect.expand(4.),
                    4.,
                    egui::Stroke::new(1., crate::tokens::palette(ui.ctx()).accent),
                    egui::StrokeKind::Outside,
                );
                let key = ui.input(|i| {
                    [
                        egui::Key::ArrowLeft,
                        egui::Key::ArrowRight,
                        egui::Key::Home,
                        egui::Key::End,
                        egui::Key::Space,
                    ]
                    .into_iter()
                    .find(|k| i.key_pressed(*k))
                });
                if let Some(key) = key {
                    match key {
                        egui::Key::ArrowLeft => self.seek(self.index.saturating_sub(1)),
                        egui::Key::ArrowRight => self.seek(self.index + 1),
                        egui::Key::Home => self.seek(1),
                        egui::Key::End => self.seek(frames),
                        _ => self.toggle_play(),
                    }
                    self.error = None;
                }
            }
            // The number always belongs to the picture above it.
            let shown = self.shown_index.max(1);
            let mut counter = format!("{shown} / {frames}    {:.3} s", (shown - 1) as f64 / fps);
            if self.achieved_fps > 0. {
                counter += &format!("    {:.1} fps achieved", self.achieved_fps);
            }
            ui.label(counter);
            if !self.playing && self.shown_index != self.index && self.error.is_none() {
                crate::tokens::helper(ui, format!("Reading frame {}…", self.index));
            }
        });
    }
    fn results(&self) -> Vec<(&'static str, String)> {
        vec![("Current frame", self.shown_index.to_string())]
    }
    fn names_ui(&mut self, ui: &mut egui::Ui, _: &Snapshot) {
        field(ui, "Frame variable", |ui| {
            ui.add(
                crate::tokens::input(
                    egui::TextEdit::singleline(&mut self.output_name).char_limit(63),
                )
                .desired_width(ui.available_width()),
            );
        });
        ui.checkbox(&mut self.replace, "Replace existing variable");
    }
    fn exported(&self, _: &Snapshot) -> Vec<String> {
        vec![self.output_name.clone()]
    }
    fn summary(&self) -> Option<String> {
        self.current.as_ref().map(|v| {
            format!(
                "Video Viewer: frame {} of {}",
                self.shown_index, v.properties.frames
            )
        })
    }
    fn export_label(&self) -> &'static str {
        "Export current frame"
    }
}

pub(crate) fn show(
    host: &mut Host<VideoViewer>,
    ui: &mut egui::Ui,
    ws: &Snapshot,
    busy: bool,
    action: &mut Option<Action>,
) {
    host.publish(ui, ws, busy);
    refresh(host, ui.ctx(), ws);
    let mut export = false;
    let mut generate = false;
    super::three_areas(ui, AppKind::VideoViewer, "VIDEO", |ui, area| match area {
        super::Area::Inputs => host.app.inputs_ui(ui, ws),
        super::Area::Main => host.app.main_ui(ui),
        super::Area::Output => {
            super::result_block(ui, &host.app.results());
            ui.add_space(16.);
            host.app.names_ui(ui, ws);
            ui.add_space(8.);
            let result = host.app.script(ws);
            let ready = !busy
                && !host.saving
                && !host.app.opening
                && host.app.shown.is_some()
                && result.is_ok();
            let r = ui.add_enabled(ready, egui::Button::new("Export current frame"));
            host.app.record("Export", &r);
            export = r.clicked();
            let r = ui.add_enabled(ready, egui::Button::new("Generate script"));
            host.app.record("Generate script", &r);
            generate = r.clicked();
            if !host.message.is_empty() {
                crate::tokens::helper(ui, &host.message);
            }
            if let Err(error) = result {
                // After an export its name exists: the result, not a mistake.
                let name = &host.app.output_name;
                let own = !host.app.replace && host.app.exported == *name && ws.contains(name);
                let next = "Another export needs a new name or Replace";
                crate::tokens::helper(ui, if own { next } else { error.as_str() });
            }
        }
    });
    if export {
        *action = host.export(ws);
        host.app.exported.clone_from(&host.app.output_name);
    }
    if generate {
        *action = host.generate(ws, super::now());
    }
    if std::mem::take(&mut host.app.cancel_requested) {
        stop(host);
    }
    if !ui.ctx().will_discard()
        && std::mem::take(&mut host.app.browse_requested)
        && let Some(path) = pick_path(ws)
    {
        host.app.path = path;
    }
    // Process clicks in this frame; tick only advances on a later timestamp.
    refresh(host, ui.ctx(), ws);
    host.script_error = None;
    host.run_error = host.app.error.clone();
}
fn pick_path(ws: &Snapshot) -> Option<String> {
    #[cfg(test)]
    {
        let _ = ws;
        None
    }
    #[cfg(not(test))]
    {
        let mut dialog = crate::file_dialogs::FileDialog::new()
            .add_filter("AVI video", &["avi"])
            .add_filter("All files", &["*"]);
        if let Some(folder) = ws.folder() {
            dialog = dialog.set_directory(folder);
        }
        dialog.pick_file().map(|p| p.to_string_lossy().into_owned())
    }
}
