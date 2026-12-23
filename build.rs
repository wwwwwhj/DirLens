use std::{env, fs, path::PathBuf};

fn main() {
    for path in ["assets/app.rc", "assets/app.manifest", "assets/icon.ico"] {
        println!("cargo:rerun-if-changed={path}");
    }
    // 两个程序的资源和 CLI 版本都取自 Cargo，避免打包时版本漂移。
    let version = env!("CARGO_PKG_VERSION");
    // Windows 的固定版本字段只能包含整数，显示版本保留完整的预览版后缀。
    let numbers = [
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH"),
    ]
    .join(",");
    let source = include_str!("assets/app.rc")
        .replace("@VERSION@", version)
        .replace("@NUMBERS@", &numbers);
    let rc = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("dir-lens.rc");
    fs::write(&rc, source).unwrap();
    embed_resource::compile(&rc, embed_resource::NONE)
        .manifest_required()
        .unwrap();
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bin=dir-lens-updater=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=dir-lens-updater=/MANIFESTUAC:level='asInvoker' uiAccess='false'"
        );
        // 独立发布时没有 Tauri 帮忙嵌入 Windows 清单。
        println!("cargo:rustc-link-arg-bin=dir-lens=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=dir-lens=/MANIFESTINPUT:{}/assets/app.manifest",
            env!("CARGO_MANIFEST_DIR")
        );
    }
}
