//! Compiles the Slint UI with a clean native desktop style per OS:
//! Windows -> fluent, Linux -> fluent (crisp controls, no cosmic pills),
//! macOS -> cupertino.

fn main() {
    println!("cargo:rerun-if-env-changed=SLINT_STYLE");
    for file in [
        "ui/main.slint",
        "ui/types.slint",
        "ui/theme.slint",
        "ui/widgets.slint",
        "ui/confirm_download.slint",
        "ui/progress_dialog.slint",
        "ui/settings_dialog.slint",
        "ui/sidecars_dialog.slint",
        "ui/refresh_link_dialog.slint",
        "ui/shutdown_dialog.slint",
    ] {
        println!("cargo:rerun-if-changed={file}");
    }
    println!("cargo:rerun-if-changed=ui/icons");

    let style = std::env::var("SLINT_STYLE").unwrap_or_else(|_| {
        if cfg!(target_os = "macos") {
            "cupertino".to_string()
        } else {
            // Linux and Windows both use fluent for clean, compact commercial controls.
            "fluent".to_string()
        }
    });
    std::env::set_var("SLINT_STYLE", &style);

    if let Err(err) = slint_build::compile("ui/main.slint") {
        panic!("no se pudo compilar la UI Slint con estilo {style}: {err}");
    }
}
