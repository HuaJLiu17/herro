use std::{env, fs, path::PathBuf, process::Command};

fn resource_compiler() -> PathBuf {
    if let Some(path) = env::var_os("RC") {
        return path.into();
    }
    if let Some(path) = env::var_os("PATH").and_then(|path| {
        env::split_paths(&path)
            .map(|directory| directory.join("rc.exe"))
            .find(|path| path.is_file())
    }) {
        return path;
    }
    // Cargo's MSVC linker discovery does not always put SDK tools on PATH.
    // Use the newest installed Windows 10/11 SDK; RC emits target-neutral .res.
    let kits = env::var_os("WindowsSdkDir")
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("ProgramFiles(x86)").map(|path| PathBuf::from(path).join("Windows Kits/10"))
        })
        .expect("Windows SDK is required to compile Herro's icon resource")
        .join("bin");
    let mut versions: Vec<_> = fs::read_dir(&kits)
        .unwrap_or_else(|error| panic!("read Windows SDK {}: {error}", kits.display()))
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    versions.sort();
    for directory in versions.iter().rev() {
        for architecture in ["x64", "x86", "arm64"] {
            let path = directory.join(architecture).join("rc.exe");
            if path.is_file() {
                return path;
            }
        }
    }
    panic!(
        "rc.exe was not found in PATH or {}; set RC to the Windows SDK resource compiler",
        kits.display()
    );
}

fn embed_icon(directory: &std::path::Path) {
    let output = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo supplies output directory"));
    let icon = directory.join("../../herro.ico");
    let source = output.join("herro.rc");
    let resource = output.join("herro.res");
    let version = env::var("CARGO_PKG_VERSION").expect("Cargo supplies package version");
    let numbers = ["MAJOR", "MINOR", "PATCH"].map(|part| {
        env::var(format!("CARGO_PKG_VERSION_{part}")).expect("Cargo supplies version components")
    });
    // Forward slashes keep Windows resource strings independent of backslash escapes.
    let icon = icon.to_string_lossy().replace('\\', "/");
    fs::write(
        &source,
        format!(
            r#"1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {},{},{},0
PRODUCTVERSION {},{},{},0
FILEFLAGSMASK 0x3fL
FILEFLAGS 0
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "FileDescription", "Herro\0"
            VALUE "FileVersion", "{version}\0"
            VALUE "InternalName", "Herro\0"
            VALUE "OriginalFilename", "herro.exe\0"
            VALUE "ProductName", "Herro\0"
            VALUE "ProductVersion", "{version}\0"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x409, 1200
    END
END
"#,
            numbers[0], numbers[1], numbers[2], numbers[0], numbers[1], numbers[2]
        ),
    )
    .expect("write Herro Windows resource source");
    let compiler = resource_compiler();
    let status = Command::new(&compiler)
        .args(["/nologo", "/fo"])
        .arg(&resource)
        .arg(&source)
        .status()
        .unwrap_or_else(|error| panic!("run {}: {error}", compiler.display()));
    assert!(
        status.success(),
        "Herro icon resource compilation failed: {status}"
    );
    // Brand the user-facing executable. Helper binaries keep their own identity.
    println!("cargo:rustc-link-arg-bin=herro={}", resource.display());
}

/// Apple's speech model is a Swift-only API, so compile the one Swift file.
fn build_speech_bridge() {
    println!("cargo:rerun-if-changed=src/macos/speech.swift");
    let run = |arguments: &[&str]| {
        let output = Command::new("xcrun")
            .args(arguments)
            .output()
            .expect("run xcrun; Xcode is required to build Herro on macOS");
        assert!(
            output.status.success(),
            "xcrun {arguments:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    };
    let sdk = run(&["--sdk", "macosx", "--show-sdk-path"]);
    let compiler = run(&["--sdk", "macosx", "-f", "swiftc"]);
    let output = env::var("OUT_DIR").expect("Cargo supplies output directory");
    let architecture = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        _ => "x86_64",
    };
    let target = format!("{architecture}-apple-macosx26.0");
    let library = format!("{output}/libherro_speech.a");
    run(&[
        "--sdk",
        "macosx",
        "swiftc",
        "-emit-library",
        "-static",
        "-O",
        "-parse-as-library",
        "-swift-version",
        "5",
        "-module-name",
        "HerroSpeech",
        "-target",
        &target,
        "src/macos/speech.swift",
        "-o",
        &library,
    ]);
    let toolchain = PathBuf::from(compiler).join("../../lib/swift/macosx");
    println!("cargo:rustc-link-search=native={output}");
    println!("cargo:rustc-link-search=native={sdk}/usr/lib/swift");
    println!("cargo:rustc-link-search=native={}", toolchain.display());
    println!("cargo:rustc-link-lib=static=herro_speech");
    for framework in ["Speech", "AVFAudio", "CoreMedia", "Foundation", "CoreAudio"] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
}

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        build_speech_bridge();
        return;
    }
    println!("cargo:rerun-if-changed=herro.manifest");
    println!("cargo:rerun-if-changed=../../herro.ico");
    for variable in ["RC", "PATH", "WindowsSdkDir", "ProgramFiles(x86)"] {
        println!("cargo:rerun-if-env-changed={variable}");
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        let directory = std::path::PathBuf::from(
            std::env::var_os("CARGO_MANIFEST_DIR").expect("Cargo supplies manifest directory"),
        );
        embed_icon(&directory);
        let manifest = directory.join("herro.manifest");
        // Embed before process startup, including before native owner threads
        // create windows. MSVC receives each linker option as a structured arg.
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
            manifest.display()
        );
    }
}
