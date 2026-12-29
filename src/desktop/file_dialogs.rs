//! The native file dialogs. On Linux they need a desktop portal or zenity. With
//! neither, rfd answers "nothing chosen" at once, which looks like a dead button,
//! so that case is noticed here and the window says what is missing.
//! rfd also gives zenity the file name only, never the start folder. zenity takes
//! both in one path, so the two are kept here and put together.
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

pub(crate) const NO_DIALOG: &str = "No file dialog is available on this system. Install zenity or an \
xdg-desktop-portal, or use the Command Window: edit name.m, load name.mat, save name.mat, cd folder.";

/// Nobody closes a dialog this fast; without a dialog the answer is immediate.
const AT_ONCE: Duration = Duration::from_millis(250);

static MISSING: AtomicBool = AtomicBool::new(false);

/// True once after a dialog could not be shown.
pub(crate) fn take_missing() -> bool {
    MISSING.swap(false, Ordering::Relaxed)
}

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

fn could_not_open(answered: bool, elapsed: Duration, fallback: impl FnOnce() -> bool) -> bool {
    cfg!(all(unix, not(target_os = "macos"))) && !answered && elapsed < AT_ONCE && !fallback()
}

fn ask<T>(dialog: impl FnOnce() -> Option<T>) -> Option<T> {
    let start = Instant::now();
    let answer = dialog();
    if could_not_open(answer.is_some(), start.elapsed(), || on_path("zenity")) {
        MISSING.store(true, Ordering::Relaxed);
    }
    answer
}

/// Whether a session bus is there. Without one rfd cannot ask the portal, and
/// zenity shows the dialog.
fn session_bus(address: Option<&OsStr>, runtime: Option<&OsStr>) -> bool {
    match address.filter(|address| !address.is_empty()) {
        Some(address) => address
            .to_str()
            .and_then(|address| address.strip_prefix("unix:path="))
            .map(|path| path.split([',', ';']).next().unwrap_or(path))
            .is_none_or(|path| Path::new(path).exists()),
        None => runtime.is_some_and(|dir| Path::new(dir).join("bus").exists()),
    }
}

/// Whether a desktop portal can be started; it takes the start folder itself.
fn portal_installed() -> bool {
    if !session_bus(
        std::env::var_os("DBUS_SESSION_BUS_ADDRESS").as_deref(),
        std::env::var_os("XDG_RUNTIME_DIR").as_deref(),
    ) {
        return false;
    }
    let folders = std::env::var_os("XDG_DATA_DIRS")
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    std::env::split_paths(&folders).any(|dir| {
        dir.join("dbus-1/services/org.freedesktop.portal.Desktop.service")
            .is_file()
    })
}

/// Stands for "some file in here". zenity opens the folder of the path it gets
/// and marks the file; given the folder itself it would show the one above.
const ANY: &str = "*";
/// The same for a file to save. Some versions propose it as the name.
const UNTITLED: &str = "untitled";

/// The path zenity starts at.
fn start_path(folder: Option<&Path>, name: Option<&str>, saving: bool) -> Option<String> {
    let path = folder?.join(name.unwrap_or(if saving { UNTITLED } else { ANY }));
    Some(
        std::path::absolute(&path)
            .unwrap_or(path)
            .display()
            .to_string(),
    )
}

/// `rfd::FileDialog` with the check above. Use this one in the desktop.
pub(crate) struct FileDialog {
    dialog: rfd::FileDialog,
    folder: Option<PathBuf>,
    name: Option<String>,
}

impl FileDialog {
    pub(crate) fn new() -> Self {
        Self {
            dialog: rfd::FileDialog::new(),
            folder: None,
            name: None,
        }
    }
    pub(crate) fn add_filter(
        mut self,
        name: impl Into<String>,
        extensions: &[impl ToString],
    ) -> Self {
        self.dialog = self.dialog.add_filter(name, extensions);
        self
    }
    pub(crate) fn set_directory(mut self, path: impl AsRef<Path>) -> Self {
        self.folder = Some(path.as_ref().to_owned());
        self.dialog = self.dialog.set_directory(path);
        self
    }
    pub(crate) fn set_file_name(mut self, name: impl Into<String>) -> Self {
        let name = name.into();
        self.name = Some(name.clone());
        self.dialog = self.dialog.set_file_name(name);
        self
    }
    pub(crate) fn set_title(mut self, title: impl Into<String>) -> Self {
        self.dialog = self.dialog.set_title(title);
        self
    }
    /// The dialog with the start folder where zenity finds it. A portal reads the
    /// file name only when it saves, and then it must stay a plain name.
    fn ready(self, saving: bool) -> rfd::FileDialog {
        let zenity = cfg!(all(unix, not(target_os = "macos"))) && !(saving && portal_installed());
        match start_path(self.folder.as_deref(), self.name.as_deref(), saving) {
            Some(path) if zenity => self.dialog.set_file_name(path),
            _ => self.dialog,
        }
    }
    pub(crate) fn pick_file(self) -> Option<PathBuf> {
        ask(|| self.ready(false).pick_file())
    }
    pub(crate) fn pick_files(self) -> Option<Vec<PathBuf>> {
        ask(|| self.ready(false).pick_files())
    }
    pub(crate) fn pick_folder(self) -> Option<PathBuf> {
        ask(|| self.ready(false).pick_folder())
    }
    pub(crate) fn save_file(self) -> Option<PathBuf> {
        ask(|| self.ready(true).save_file())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dialog_that_never_opened_is_told_apart_from_cancel() {
        let linux = cfg!(all(unix, not(target_os = "macos")));
        let quick = Duration::from_millis(5);
        assert_eq!(could_not_open(false, quick, || false), linux);
        // A chosen file, a person who cancels, and a system with zenity.
        assert!(!could_not_open(true, quick, || false));
        assert!(!could_not_open(false, Duration::from_secs(1), || false));
        assert!(!could_not_open(false, quick, || true));
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn without_a_session_bus_the_portal_is_not_expected() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = Some(dir.path().as_os_str());
        let bus = dir.path().join("bus");
        let address = format!("unix:path={},guid=1", bus.display());
        assert!(!session_bus(None, None));
        assert!(!session_bus(None, runtime));
        // An address that leads nowhere, as in a container.
        assert!(!session_bus(Some(OsStr::new(&address)), runtime));
        std::fs::write(&bus, "").unwrap();
        assert!(session_bus(None, runtime));
        assert!(session_bus(Some(OsStr::new("")), runtime));
        assert!(session_bus(Some(OsStr::new(&address)), None));
        assert!(session_bus(
            Some(OsStr::new("unix:abstract=/tmp/dbus-1")),
            None
        ));
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn a_dialog_starts_in_the_folder_it_is_given() {
        let folder = Path::new("/data/bike rides");
        // The folder itself would open the one above it.
        assert_eq!(
            start_path(Some(folder), None, false).as_deref(),
            Some("/data/bike rides/*")
        );
        assert_eq!(
            start_path(Some(folder), None, true).as_deref(),
            Some("/data/bike rides/untitled")
        );
        assert_eq!(
            start_path(Some(folder), Some("ride.csv"), true).as_deref(),
            Some("/data/bike rides/ride.csv")
        );
        assert_eq!(start_path(None, Some("ride.csv"), true), None);
        let open = FileDialog::new().set_directory(folder).ready(false);
        assert!(
            format!("{open:?}").contains("file_name: Some(\"/data/bike rides/*\")"),
            "{open:?}"
        );
    }
}
