use nexusdm_core::native_messaging::{read_frame, write_frame, NATIVE_HOST_NAME};
use serde_json::json;
use std::io::{Cursor, Write};
use std::process::{Command, Stdio};

#[test]
fn version_flag_reports_nexusdm_3() {
    let output = Command::new(env!("CARGO_BIN_EXE_nexusdm"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("nexusdm 3.0.0"), "stdout: {stdout}");
}

#[test]
fn hardware_and_sidecars_json_are_valid() {
    for subcommand in ["hardware", "sidecars"] {
        let output = Command::new(env!("CARGO_BIN_EXE_nexusdm"))
            .args(["--json", subcommand])
            .output()
            .unwrap();
        assert!(output.status.success(), "{subcommand} failed");
        let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(value["version"], "3.0.0");
    }
}

#[test]
fn bridge_writes_only_framed_json_to_stdout() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let download_dir = tmp.path().join("Downloads");
    std::fs::create_dir_all(&download_dir).unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_nexusdm"))
        .arg("bridge")
        .env("NEXUSDM_DATA_DIR", &data_dir)
        .env("NEXUSDM_DOWNLOAD_DIR", &download_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    {
        let stdin = child.stdin.as_mut().unwrap();
        write_frame(stdin, &json!({"type": "ping"})).unwrap();
        write_frame(
            stdin,
            &json!({
                "url": "https://example.com/files/setup.exe?token=1",
                "suggested_filename": "..\\..\\setup.exe",
                "host": NATIVE_HOST_NAME
            }),
        )
        .unwrap();
        stdin.flush().unwrap();
    }

    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let mut cursor = Cursor::new(output.stdout.clone());
    let ping = read_frame(&mut cursor).unwrap().expect("ping response");
    assert_eq!(ping["ok"], true);
    assert_eq!(ping["host_name"], NATIVE_HOST_NAME);
    assert_eq!(ping["version"], "3.0.0");

    let download = read_frame(&mut cursor).unwrap().expect("download response");
    assert_eq!(download["ok"], true);
    assert_eq!(download["queued"], true);
    assert_eq!(download["filename"], "setup.exe");
    assert_eq!(
        download["dest_dir"],
        download_dir.join("Programas").to_string_lossy().to_string()
    );

    assert!(read_frame(&mut cursor).unwrap().is_none());
    assert!(
        data_dir.join("nexusdm.db").exists(),
        "bridge must persist the task in nexusdm.db"
    );
}
