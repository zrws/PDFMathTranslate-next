use serde_json::Value;
use std::{
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

pub type Cancel = Arc<AtomicBool>;

pub fn worker() -> io::Result<PathBuf> {
    Ok(std::env::current_exe()?
        .with_file_name(format!("pdfmath-brayer{}", std::env::consts::EXE_SUFFIX)))
}

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn invalid() -> io::Error {
    io::Error::other("翻译未通过检查，请核对模型、服务地址和字体资源")
}

fn verify(request: &Value, outputs: &Value) -> io::Result<()> {
    let result = Path::new(request["output"].as_str().ok_or_else(invalid)?).join("result");
    let mode = request["mode"].as_str().ok_or_else(invalid)?;
    if !matches!(mode, "both" | "dual" | "mono") {
        return Err(invalid());
    }
    if result.is_symlink()
        || outputs.as_object().map(|o| o.len()) != Some(if mode == "both" { 2 } else { 1 })
    {
        return Err(invalid());
    }
    for kind in ["mono", "dual"] {
        if mode == "both" || mode == kind {
            let path = result.join(format!("{kind}.pdf"));
            if outputs[kind].as_str() != path.to_str() || !path.is_file() || path.is_symlink() {
                return Err(invalid());
            }
            use std::io::{Read, Seek, SeekFrom};
            let mut file = std::fs::File::open(path)?;
            let mut magic = [0; 5];
            file.read_exact(&mut magic)?;
            let size = file.metadata()?.len();
            file.seek(SeekFrom::Start(size.saturating_sub(1024)))?;
            let mut tail = Vec::new();
            file.read_to_end(&mut tail)?;
            if &magic != b"%PDF-" || !tail.windows(5).any(|w| w == b"%%EOF") {
                return Err(invalid());
            }
        }
    }
    Ok(())
}

// Read stdout independently so cancellation also works during model loading.
pub fn run(
    request: &Value,
    cancel: &AtomicBool,
    mut progress: impl FnMut(f32),
) -> io::Result<Value> {
    if cancel.load(Ordering::Acquire) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let mut cmd = Command::new(worker()?);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = Process(
        cmd.arg("--native")
            .env("PDF2ZH_NO_BRIEF", "1")
            .env("PDF2ZH_TERMS", "0")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?,
    );
    {
        let mut input = child.0.stdin.take().ok_or_else(invalid)?;
        serde_json::to_writer(&mut input, request)?;
        input.write_all(b"\n")?;
    }
    let stdout = child.0.stdout.take().ok_or_else(invalid)?;
    let (tx, rx) = mpsc::sync_channel(32);
    let reader = thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Some(raw) = line.strip_prefix("PDF2ZH_EVENT native ")
                && let Ok(event) = serde_json::from_str::<Value>(raw)
                && tx.send(event).is_err()
            {
                break;
            }
        }
    });
    let mut finished = None;
    let mut fraction = 0.0_f32;
    let mut deadline = Instant::now() + Duration::from_secs(120);
    loop {
        if Instant::now() >= deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "工作进程响应超时"));
        }
        if cancel.load(Ordering::Acquire) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(event) => {
                if event["type"] == "error" {
                    return Err(io::Error::other(
                        event["error"].as_str().unwrap_or("翻译失败").to_owned(),
                    ));
                }
                if finished.is_some() {
                    return Err(invalid());
                }
                deadline = Instant::now()
                    + Duration::from_secs(if event["type"] == "finish" { 30 } else { 300 });
                if let Some(p) = event["overall_progress"].as_f64() {
                    fraction = fraction.max((p as f32 / 100.).clamp(0., 0.99));
                    progress(fraction);
                }
                if event["type"] == "finish" {
                    finished = Some(event["outputs"].clone())
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    reader.join().map_err(|_| invalid())?;
    let end = deadline.min(Instant::now() + Duration::from_secs(30));
    loop {
        if let Some(status) = child.0.try_wait()? {
            if !status.success() {
                return Err(invalid());
            }
            break;
        }
        if cancel.load(Ordering::Acquire) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if Instant::now() >= end {
            return Err(io::ErrorKind::TimedOut.into());
        }
        thread::sleep(Duration::from_millis(50));
    }
    let outputs = finished.ok_or_else(invalid)?;
    verify(request, &outputs)?;
    progress(1.);
    Ok(outputs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn refuses_missing_or_unexpected_results() {
        let req = json!({"output":"not-created","mode":"both"});
        assert!(verify(&req, &json!({"mono":"other.pdf"})).is_err());
        assert!(verify(&req, &json!({})).is_err());
    }
    #[test]
    fn rejects_truncated_files_and_extra_results() {
        let root = std::env::temp_dir().join(format!("native-verify-{}", std::process::id()));
        let folder = root.join("result");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join("mono.pdf");
        let req = json!({"output":root,"mode":"mono"});
        let files = json!({"mono":path});
        std::fs::write(&path, b"%PDF-1.7\ntruncated").unwrap();
        assert!(verify(&req, &files).is_err());
        std::fs::write(&path, b"%PDF-1.7\n%%EOF").unwrap();
        assert!(verify(&req, &files).is_ok());
        assert!(verify(&req, &json!({"mono":path,"dual":path})).is_err());
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(folder).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
    #[test]
    fn cancelled_before_spawn() {
        let e = run(&Value::Null, &AtomicBool::new(true), |_| panic!()).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::Interrupted);
    }
}
