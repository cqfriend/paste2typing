use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=src/logo.ico");
    println!("cargo:rerun-if-changed=src/logo.png");
    println!("cargo:rerun-if-changed=Cargo.toml");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let icon_path = ["src/logo.ico", "logo.ico", "../logo.ico"]
        .iter()
        .map(|rel| manifest_dir.join(rel))
        .find(|p| p.exists());
    let Some(icon_path) = icon_path else {
        println!(
            "cargo:warning=Icon file not found under {:?}",
            manifest_dir
        );
        return;
    };

    let version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "1.0.0".to_string());
    let mut parts: Vec<u32> = version
        .split('.')
        .filter_map(|p| p.parse::<u32>().ok())
        .collect();
    while parts.len() < 4 {
        parts.push(0);
    }
    let ver_comma = format!("{},{},{},{}", parts[0], parts[1], parts[2], parts[3]);
    let ver_dot = format!("{}.{}.{}.{}", parts[0], parts[1], parts[2], parts[3]);

    let icon_escaped = icon_path
        .canonicalize()
        .unwrap_or(icon_path)
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .replace('\\', r"\\");

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let rc_path = out_dir.join("paste2typing.rc");
    let res_path = out_dir.join("paste2typing.res");

    let rc_content = format!(
        r#"
1 ICON "{icon_escaped}"

1 VERSIONINFO
FILEVERSION {ver_comma}
PRODUCTVERSION {ver_comma}
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "080404b0"
        BEGIN
            VALUE "CompanyName", "模拟输入助手"
            VALUE "FileDescription", "模拟输入助手 智能模拟键盘输入工具"
            VALUE "FileVersion", "{ver_dot}"
            VALUE "InternalName", "paste2typing.exe"
            VALUE "OriginalFilename", "paste2typing.exe"
            VALUE "ProductName", "模拟输入助手"
            VALUE "ProductVersion", "{version}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0804, 1200
    END
END
"#
    );

    // rc.exe / windres 均按 UTF-16LE 解析 .rc 资源脚本
    let mut rc_bytes = vec![0xFF, 0xFE];
    for unit in rc_content.encode_utf16() {
        rc_bytes.extend_from_slice(&unit.to_le_bytes());
    }
    if let Err(e) = fs::write(&rc_path, rc_bytes) {
        println!("cargo:warning=Failed to write rc file: {}", e);
        return;
    }

    if let Some(rc_exe) = find_rc_exe() {
        let status = Command::new(rc_exe)
            .args(["/nologo", "/c65001", "/fo"])
            .arg(&res_path)
            .arg(&rc_path)
            .status();

        match status {
            Ok(s) if s.success() => {
                println!("cargo:rustc-link-arg-bins={}", res_path.display());
                return;
            }
            Ok(s) => {
                println!("cargo:warning=rc.exe exited with status {}", s);
                return;
            }
            Err(e) => {
                println!("cargo:warning=Failed to run rc.exe: {}", e);
                return;
            }
        }
    }

    // 非 Windows 主机交叉编译时，退回到 mingw-w64 的 windres
    let Some(windres) = find_windres() else {
        println!("cargo:warning=rc.exe/windres not found; skipping Windows icon/version embedding");
        return;
    };

    let obj_path = out_dir.join("paste2typing_res.o");
    let status = Command::new(windres)
        .arg("-i")
        .arg(&rc_path)
        .args(["-O", "coff"])
        .arg("-o")
        .arg(&obj_path)
        .status();

    match status {
        Ok(s) if s.success() => {
            println!("cargo:rustc-link-arg-bins={}", obj_path.display());
        }
        Ok(s) => {
            println!("cargo:warning=windres exited with status {}", s);
        }
        Err(e) => {
            println!("cargo:warning=Failed to run windres: {}", e);
        }
    }
}

/// 查找 mingw-w64 的 windres（用于在 macOS / Linux 上交叉编译 Windows 资源）
fn find_windres() -> Option<PathBuf> {
    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let candidates = [
        format!("{}-w64-mingw32-windres", target_arch),
        "x86_64-w64-mingw32-windres".to_string(),
        "i686-w64-mingw32-windres".to_string(),
        "windres".to_string(),
    ];

    for candidate in candidates {
        if let Ok(output) = Command::new("which").arg(&candidate).output() {
            if output.status.success() {
                if let Some(first) = String::from_utf8_lossy(&output.stdout).lines().next() {
                    let p = PathBuf::from(first.trim());
                    if p.exists() {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

fn find_rc_exe() -> Option<PathBuf> {
    if let Ok(output) = Command::new("where").arg("rc.exe").output() {
        if output.status.success() {
            if let Some(first) = String::from_utf8_lossy(&output.stdout).lines().next() {
                let p = PathBuf::from(first.trim());
                if p.exists() {
                    return Some(p);
                }
            }
        }
    }

    let kits_bin = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if !kits_bin.exists() {
        return None;
    }

    let mut versions: Vec<PathBuf> = fs::read_dir(kits_bin)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    versions.sort();
    versions.reverse();

    for ver in versions {
        let candidate = ver.join("x64").join("rc.exe");
        if candidate.exists() {
            return Some(candidate);
        }
    }
    None
}
