//! Compiles the Slint UI with the native style of each OS:
//! Windows -> fluent, macOS -> cupertino, Linux -> cosmic.
//!
//! Slint 1.16+ policy: Fluent is the default style on all platforms and the
//! other built-in styles are being deprecated by upstream. UDM 3.0 pins
//! Slint 1.19 and keeps the per-OS style while it is available; if a future
//! Slint removes cosmic/cupertino, switch the mapping to `fluent` here.

fn main() {
    println!("cargo:rerun-if-env-changed=SLINT_STYLE");
    println!("cargo:rerun-if-changed=ui/main.slint");
    println!("cargo:rerun-if-changed=ui/icons");

    let style = std::env::var("SLINT_STYLE").unwrap_or_else(|_| {
        if cfg!(target_os = "windows") {
            "fluent".to_string()
        } else if cfg!(target_os = "macos") {
            "cupertino".to_string()
        } else {
            "cosmic".to_string()
        }
    });
    std::env::set_var("SLINT_STYLE", &style);

    if let Err(err) = slint_build::compile("ui/main.slint") {
        panic!("no se pudo compilar la UI Slint con estilo {style}: {err}");
    }
}
