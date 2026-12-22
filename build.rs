use std::{env, fs, path::PathBuf};

fn main() {
    for path in ["assets/app.rc", "assets/app.manifest", "assets/icon.ico"] {
        println!("cargo:rerun-if-changed={path}");
    }
    // 两个程序的资源和 CLI 版本都取自 Cargo，避免打包时版本漂移。
    let version = env!("CARGO_PKG_VERSION");
    let source = include_str!("assets/app.rc")
        .replace("@VERSION@", version)
        .replace("@NUMBERS@", &version.replace('.', ","));
    let rc = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("dir-lens.rc");
    fs::write(&rc, source).unwrap();
    embed_resource::compile(&rc, embed_resource::NONE)
        .manifest_required()
        .unwrap();
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // 独立发布时没有 Tauri 帮忙嵌入 Windows 清单。
        println!("cargo:rustc-link-arg-bin=dir-lens=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=dir-lens=/MANIFESTINPUT:{}/assets/app.manifest",
            env!("CARGO_MANIFEST_DIR")
        );
    }
}
