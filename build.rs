fn main() {
    println!("cargo:rerun-if-changed=src/nux-run.c");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let compiler = std::env::var_os("CC").unwrap_or_else(|| "cc".into());
    let result = std::process::Command::new(compiler)
        .args(["-std=c11", "-O2", "-Wall", "-Wextra", "src/nux-run.c", "-lseccomp", "-o"])
        .arg(out.join("nux-run"))
        .status().expect("A C compiler is required");
    assert!(result.success(), "Install the libseccomp development headers");
}
