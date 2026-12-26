#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]
#![recursion_limit = "512"]

#[cfg(windows)]
include!("main.rs");

#[cfg(not(windows))]
fn main() -> std::io::Result<()> {
    let program = std::env::current_exe()?.with_file_name("pdf2zh");
    let result = std::process::Command::new(program)
        .arg("--gui")
        .args(std::env::args_os().skip(1))
        .status()?;
    std::process::exit(result.code().unwrap_or(1));
}
