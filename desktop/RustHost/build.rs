use std::{env, path::PathBuf, process::Command};

fn main() {
    if env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    println!("cargo:rerun-if-changed=../../launcher/Assets/app.ico");
    println!("cargo:rerun-if-changed=app.rc");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    embed(&out);
    let msvc = env::var("CARGO_CFG_TARGET_ENV").unwrap() == "msvc";
    let resource = out.join(if msvc { "app.res" } else { "app.o" });
    let mut tool = if msvc {
        let mut cmd = Command::new("rc.exe");
        cmd.arg("/nologo").arg("/fo").arg(&resource).arg("app.rc");
        cmd
    } else {
        let mut cmd = Command::new("windres");
        cmd.args(["-i", "app.rc", "-O", "coff", "-o"])
            .arg(&resource);
        cmd
    };
    assert!(
        tool.status()
            .expect("Windows resource compiler required")
            .success()
    );
    println!("cargo:rustc-link-arg={}", resource.display());
}

fn embed(out: &std::path::Path) {
    let root = PathBuf::from("../EasyUi.Web/dist");
    println!("cargo:rerun-if-changed=../EasyUi.Web/dist");
    let mut files = vec![root.join("index.html")];
    let mut table = String::from(
        "fn resource(url: &str) -> Option<(&'static str, &'static [u8])> { match url {\n",
    );
    if root.join("index.html").is_file() {
        files.extend(
            std::fs::read_dir(root.join("assets"))
                .unwrap()
                .map(|v| v.unwrap().path()),
        );
        files.sort();
        for file in files {
            assert!(file.is_file() && !file.is_symlink());
            let mime = match file.extension().and_then(|s| s.to_str()).unwrap() {
                "html" => "text/html; charset=utf-8",
                "css" => "text/css",
                "js" => "text/javascript",
                "png" => "image/png",
                "svg" => "image/svg+xml",
                "woff2" => "font/woff2",
                _ => panic!("unexpected EasyUI asset {file:?}"),
            };
            let path = file
                .strip_prefix(&root)
                .unwrap()
                .to_str()
                .unwrap()
                .replace('\\', "/");
            // Vite may replace hashed assets during a parallel test build.
            // Compile the snapshot selected by this build script, not a mutable dist path.
            let embedded = out.join(file.file_name().unwrap());
            std::fs::copy(&file, &embedded).expect("Failed to snapshot EasyUI asset");
            table.push_str(&format!(
                "\"https://pdfmathtranslate.local/{path}\" => Some(({mime:?}, include_bytes!({embedded:?}))),\n"
            ));
        }
    } else if env::var("PROFILE").unwrap() == "release" {
        panic!("Build desktop/EasyUi.Web before the release host");
    }
    table.push_str("_=>None, } }");
    std::fs::write(out.join("easyui.rs"), table).unwrap();
}
