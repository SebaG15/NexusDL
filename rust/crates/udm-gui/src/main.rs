slint::include_ui!("ui/main.slint");

fn main() {
    #[cfg(target_os = "windows")]
    std::env::set_var("SLINT_STYLE", "fluent");
    #[cfg(target_os = "macos")]
    std::env::set_var("SLINT_STYLE", "cupertino");
    #[cfg(target_os = "linux")]
    std::env::set_var("SLINT_STYLE", "cosmic");

    let ui = MainWindow::new().unwrap();
    ui.run().unwrap();
}
