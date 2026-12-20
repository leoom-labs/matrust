use matrust::{Engine, HostIo};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

#[derive(Default)]
pub struct Capture {
    pub lines: Vec<String>,
    pub prompts: Vec<String>,
}

struct Scripted {
    commands: VecDeque<String>,
    capture: Arc<Mutex<Capture>>,
}

impl HostIo for Scripted {
    fn read_line(&mut self, _: &str) -> Option<String> {
        panic!("debugger must use debug_read, not read_line")
    }
    fn show_output(&mut self, lines: &[String], _: bool) -> bool {
        self.capture.lock().unwrap().lines.extend_from_slice(lines);
        true
    }
    fn supports_debug_pause(&self) -> bool {
        true
    }
    fn debug_read(&mut self, prompt: &str) -> Option<String> {
        self.capture.lock().unwrap().prompts.push(prompt.into());
        self.commands.pop_front()
    }
}

pub struct Fixture {
    pub directory: tempfile::TempDir,
    pub engine: Engine,
    pub capture: Arc<Mutex<Capture>>,
}

impl Fixture {
    pub fn new(files: &[(&str, &str)], commands: &[&str]) -> Self {
        let directory = tempfile::Builder::new()
            .prefix(".debugger-core-")
            .tempdir_in(env!("CARGO_MANIFEST_DIR"))
            .unwrap();
        for (file, source) in files {
            std::fs::write(directory.path().join(file), source).unwrap();
        }
        let mut engine = Engine::default();
        engine.set_current_folder(directory.path()).unwrap();
        let capture = Arc::new(Mutex::new(Capture::default()));
        engine.set_host_io(Some(Box::new(Scripted {
            commands: commands.iter().map(|s| s.to_string()).collect(),
            capture: capture.clone(),
        })));
        Self {
            directory,
            engine,
            capture,
        }
    }
    pub fn run(&mut self, code: &str) {
        let result = self
            .engine
            .execute(code)
            .unwrap_or_else(|e| panic!("{code}: {e}"));
        self.capture.lock().unwrap().lines.extend(result.output);
    }
    pub fn text(&self) -> String {
        self.capture.lock().unwrap().lines.join("\n")
    }
    pub fn prompts(&self) -> usize {
        let capture = self.capture.lock().unwrap();
        assert!(capture.prompts.iter().all(|p| p == "K>> "));
        capture.prompts.len()
    }
    pub fn stops(&self) -> Vec<String> {
        self.capture
            .lock()
            .unwrap()
            .lines
            .iter()
            .filter(|line| line.starts_with("In "))
            .cloned()
            .collect()
    }
}

pub fn scalar(engine: &Engine, name: &str) -> f64 {
    engine.variables[name].as_scalar().unwrap()
}
