//! Имитация ничего не оставляет на диске: ни рядом с EXE, ни в папке пользователя.
#![cfg(windows)]

use std::fs;
use std::process::Command;

#[test]
fn mock_run_writes_nothing() {
    let root = std::env::temp_dir().join(format!("kikita-mock-{}", std::process::id()));
    let (app, user) = (root.join("app"), root.join("user"));
    fs::create_dir_all(&app).unwrap();
    fs::create_dir_all(&user).unwrap();
    let exe = app.join("m.exe");
    fs::copy(env!("CARGO_BIN_EXE_KikitaWoWAddonManager"), &exe).unwrap();
    /* сценарий среди прочего дважды меняет тему */
    let status = Command::new(&exe)
        .args(["--mock", "--autostart", "--minimized", "--demo", "tour"])
        .args(["--exit-after", "11000"])
        .env("LOCALAPPDATA", &user)
        .status()
        .unwrap();
    assert!(status.success());
    let names = |dir| {
        fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&app), ["m.exe"]);
    assert!(names(&user).is_empty());
    let _ = fs::remove_dir_all(root);
}
