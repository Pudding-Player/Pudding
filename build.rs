fn main() {
    for path in [
        ".git/HEAD",
        ".git/index",
        ".git/refs/heads",
        ".git/packed-refs",
        "src",
        "web",
        "plugins",
        "scripts/bridges.lock.json",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
    };
    let revision = git(&["rev-parse", "HEAD"]).unwrap_or_else(|| "unknown".into());
    let dirty = git(&["status", "--porcelain", "--untracked-files=no"]).map(|s| !s.is_empty());
    println!("cargo:rustc-env=PUDDING_SOURCE_REVISION={revision}");
    println!(
        "cargo:rustc-env=PUDDING_SOURCE_DIRTY={}",
        dirty
            .map(|v| v.to_string())
            .unwrap_or_else(|| "unknown".into())
    );
    println!("cargo:rerun-if-changed=release-channel.json");
    let channel_config: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("release-channel.json").expect("reading release-channel.json"),
    )
    .expect("parsing release-channel.json");
    let channel = channel_config["channel"]
        .as_str()
        .expect("release channel is required");
    assert!(
        matches!(channel, "stable" | "test"),
        "release channel must be stable or test"
    );
    assert!(
        channel != "stable"
            || std::env::var("CARGO_PKG_VERSION_PRE")
                .unwrap_or_default()
                .is_empty(),
        "prerelease versions cannot be built for the stable channel"
    );
    println!("cargo:rustc-env=PUDDING_RELEASE_CHANNEL={channel}");
    println!("cargo:rerun-if-changed=assets/pudding.manifest");
    println!("cargo:rerun-if-changed=assets/pudding.rc");
    println!("cargo:rerun-if-changed=assets/pudding.ico");
    println!("cargo:rerun-if-changed=assets/pudding-tray.ico");
    println!("cargo:rerun-if-changed=assets/pudding-version.rc");
    if windows_msvc_desktop() {
        let root = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
        let manifest = root.join("assets/pudding.manifest");
        println!("cargo:rustc-link-arg-bin=pudding=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=pudding=/MANIFESTINPUT:{}",
            manifest.display()
        );
        println!("cargo:rustc-link-arg-bin=pudding=/MANIFESTUAC:NO");

        // 图标和版本信息只链接到产品程序。rc.exe 沿用现有 Windows Build Tools。
        embed_resource::compile_for(
            root.join("assets/pudding.rc"),
            ["pudding"],
            windows_version_macros(),
        )
        .manifest_required()
        .expect("compiling assets/pudding.rc");
    }
    #[cfg(feature = "setup")]
    build_setup();
    #[cfg(feature = "desktop")]
    println!("cargo:rerun-if-changed=target/ui");
}

#[cfg(feature = "setup")]
fn build_setup() {
    let root = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    println!("cargo:rerun-if-changed=src/setup/ui.slint");
    println!("cargo:rerun-if-changed=src/setup/brand-avatar.png");
    println!("cargo:rerun-if-changed=assets/pudding-setup.rc");
    let generated = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    println!("cargo:rerun-if-changed=scripts/setup-font.mjs");
    println!("cargo:rerun-if-changed=packages/ui/assets/fonts");
    println!("cargo:rerun-if-changed=src/setup");
    println!("cargo:rerun-if-changed=src/setup_app.rs");
    println!("cargo:rerun-if-changed=src/webview_runtime.rs");
    let mut sources = vec![
        root.join("src/setup_app.rs"),
        root.join("src/webview_runtime.rs"),
    ];
    for file in std::fs::read_dir(root.join("src/setup")).expect("安装模块目录") {
        let path = file.expect("读取安装模块").path();
        if matches!(
            path.extension().and_then(|s| s.to_str()),
            Some("rs" | "slint")
        ) {
            sources.push(path);
        }
    }
    let status = std::process::Command::new(if cfg!(windows) { "pnpm.cmd" } else { "pnpm" })
        .current_dir(&root)
        .args(["exec", "node", "scripts/setup-font.mjs"])
        .args(sources)
        .status()
        .expect("运行 Pudding UI 安装字体构建");
    assert!(status.success(), "生成安装字体失败");
    println!("cargo:rerun-if-changed=packages/ui/src/styles.css");
    let css = std::fs::read_to_string(root.join("packages/ui/src/styles.css"))
        .expect("Pudding UI 的主题变量不可用");
    std::fs::write(generated.join("pudding-theme.slint"), setup_theme(&css))
        .expect("生成安装器主题");
    slint_build::compile_with_config(
        root.join("src/setup/ui.slint"),
        slint_build::CompilerConfiguration::new()
            .with_include_paths(vec![generated])
            .embed_resources(slint_build::EmbedResourcesKind::EmbedFiles),
    )
    .expect("compiling native installer UI");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rustc-link-arg-bin=pudding-setup=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=pudding-setup=/MANIFESTINPUT:{}",
            root.join("assets/pudding.manifest").display()
        );
        println!("cargo:rustc-link-arg-bin=pudding-setup=/MANIFESTUAC:NO");
        embed_resource::compile_for(
            root.join("assets/pudding-setup.rc"),
            ["pudding-setup"],
            windows_version_macros(),
        )
        .manifest_required()
        .expect("compiling installer resources");
    }
}

/// 原生窗口只读取共用 UI 的常量，不需要浏览器或运行时 CSS 解析。
#[cfg(feature = "setup")]
fn setup_theme(css: &str) -> String {
    fn rule<'a>(css: &'a str, selector: &str) -> &'a str {
        css.split_once(selector)
            .and_then(|(_, s)| s.split_once('}'))
            .map(|(body, _)| body)
            .unwrap_or_else(|| panic!("缺少 UI 选择器 {selector}"))
    }
    fn token<'a>(body: &'a str, name: &str) -> &'a str {
        body.lines()
            .find_map(|line| {
                line.trim()
                    .strip_prefix(name)
                    .and_then(|rest| rest.strip_prefix(':'))
                    .map(|s| s.trim().trim_end_matches(';'))
            })
            .unwrap_or_else(|| panic!("缺少 UI 变量 {name}"))
    }
    let light = rule(css, ":root {");
    let dark = rule(css, r#":root[data-theme="dark"] {"#);
    let mut source =
        String::from("export global PuddingTheme {\n in-out property <bool> dark: false;\n");
    for name in [
        "surface",
        "text",
        "secondary",
        "muted",
        "border",
        "border-strong",
        "subtle",
        "hover",
        "selected",
        "sidebar",
        "accent",
        "inverse",
    ] {
        let key = format!("--{name}");
        source.push_str(&format!(
            "out property <color> {name}: dark ? {} : {};\n",
            token(dark, &key),
            token(light, &key)
        ));
    }
    for name in [
        "control-height",
        "layout-radius",
        "font-body",
        "font-meta",
        "font-section",
        "font-page",
        "motion-fast",
        "motion-base",
    ] {
        let ty = if name.starts_with("motion-") {
            "duration"
        } else {
            "length"
        };
        source.push_str(&format!(
            "out property <{ty}> {name}: {};\n",
            token(light, &format!("--{name}"))
        ));
    }
    source.push_str("}\n");
    source
}

fn windows_version_macros() -> [String; 2] {
    [
        format!(
            "PUDDING_VERSION_NUMBER={},{},{},0",
            env!("CARGO_PKG_VERSION_MAJOR"),
            env!("CARGO_PKG_VERSION_MINOR"),
            env!("CARGO_PKG_VERSION_PATCH"),
        ),
        format!(r#"PUDDING_VERSION_TEXT="{}""#, env!("CARGO_PKG_VERSION")),
    ]
}

fn windows_msvc_desktop() -> bool {
    std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
        && std::env::var_os("CARGO_FEATURE_DESKTOP").is_some()
}
