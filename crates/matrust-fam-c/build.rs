// Windows-GNU link fixes shared with the root crate (shlwapi import library, MinGW __timezone accessor).
#[allow(dead_code)]
#[path = "../../build.rs"]
mod root_build;

fn main() {
    root_build::windows_gnu_link(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
        false,
    );
}
