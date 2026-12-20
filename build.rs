use std::{env, path::PathBuf, process::Command};
fn main() {
    for i in 1..=3 {
        println!("cargo:rerun-if-changed=Design{i}.ico");
    }
    println!("cargo:rerun-if-changed=studio.rc");
    println!("cargo:rerun-if-env-changed=RC_EXE");
    let res = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("studio.res");
    let rc = env::var_os("RC_EXE")
        .map(PathBuf::from)
        .or_else(|| {
            let root = PathBuf::from(env::var_os("ProgramFiles(x86)")?).join("Windows Kits/10/bin");
            std::fs::read_dir(root)
                .ok()?
                .flatten()
                .map(|e| e.path().join("x64/rc.exe"))
                .filter(|p| p.is_file())
                .max()
        })
        .unwrap_or_else(|| "rc.exe".into());
    let status = Command::new(rc)
        .args(["/nologo", "/fo"])
        .arg(&res)
        .arg("studio.rc")
        .status()
        .expect("Install the Windows SDK or set RC_EXE");
    assert!(status.success(), "rc.exe failed");
    println!("cargo:rustc-link-arg-bin=lx800-studio={}", res.display());
}
