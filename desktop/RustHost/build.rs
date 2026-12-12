use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=../../launcher/Assets/app.ico");
    println!("cargo:rerun-if-changed=app.rc");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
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
