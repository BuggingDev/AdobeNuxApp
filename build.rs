fn main() {
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let compiler = std::env::var_os("CC").unwrap_or_else(|| "cc".into());
    for (name, libraries, hint) in [("nux-run", &["-lseccomp"][..], "Install the libseccomp development headers"),
                                    ("nux-fonts", &[], "Cannot build nux-fonts")] {
        let source = format!("src/{name}.c");
        println!("cargo:rerun-if-changed={source}");
        let result = std::process::Command::new(&compiler)
            .args(["-std=c11", "-O2", "-Wall", "-Wextra", &source]).args(libraries).arg("-o").arg(out.join(name))
            .status().expect("A C compiler is required");
        assert!(result.success(), "{hint}");
    }

    // GNU ld on x86-64 can link a freestanding Windows helper directly.
    // Keep normal installs available on hosts without the PE linker.
    println!("cargo:rerun-if-changed=src/font-change.c");
    println!("cargo:rerun-if-changed=src/font-change.def");
    let object = out.join("font-change.o");
    let helper = out.join("font-change.exe");
    let built = std::process::Command::new(compiler)
        .args(["-Os", "-Wall", "-ffreestanding", "-fno-stack-protector", "-fno-ident",
               "-fno-asynchronous-unwind-tables", "-mno-red-zone", "-c", "src/font-change.c", "-o"])
        .arg(&object).status().is_ok_and(|s| s.success())
        && std::process::Command::new("ld")
            .args(["-mi386pep", "--no-insert-timestamp", "--subsystem", "windows", "--entry", "start",
                   "--strip-all", "-o"])
            .arg(&helper).arg(object).arg("src/font-change.def").status().is_ok_and(|s| s.success());
    println!("cargo:rerun-if-env-changed=NUXAPPS_RELEASE");
    assert!(built || std::env::var_os("NUXAPPS_RELEASE").is_none(), "A release needs the Windows font helper");
    if !built {
        println!("cargo:warning=Live font refresh needs GNU ld with i386pep support");
        std::fs::write(helper, []).expect("write empty helper marker");
    }
}
