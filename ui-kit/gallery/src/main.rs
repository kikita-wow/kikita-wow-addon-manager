//! Все компоненты кита в двух темах.
//! `--theme light|dark`, `--page 0..3`, `--size ШxВ`, `--shot файл.png`.
#![windows_subsystem = "windows"]

slint::include_modules!();

#[path = "../../../app/src/png.rs"]
mod png;

use slint::ComponentHandle;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (mut light, mut page, mut size, mut shot) = (false, 0, (1000.0, 760.0), None);
    let mut args = std::env::args().skip(1);
    while let Some(key) = args.next() {
        let value = args.next().ok_or_else(|| format!("{key}: нет значения"))?;
        match key.as_str() {
            "--theme" => light = value == "light",
            "--page" => page = value.parse()?,
            "--size" => {
                let (w, h) = value.split_once('x').ok_or("--size ШxВ")?;
                size = (w.parse()?, h.parse()?);
            }
            "--shot" => shot = Some(std::path::PathBuf::from(value)),
            _ => return Err(format!("неизвестный ключ {key}").into()),
        }
    }
    let ui = Gallery::new()?;
    let theme = ui.global::<Theme>();
    theme.set_light(light);
    theme.set_t(if light { 1.0 } else { 0.0 });
    // снимок без анимаций: крутилки и бегущая полоса стоят
    theme.set_motion(shot.is_none());
    ui.set_page(page);
    ui.window()
        .set_size(slint::LogicalSize::new(size.0, size.1));
    ui.show()?;
    if let Some(path) = shot {
        let weak = ui.as_weak();
        slint::Timer::single_shot(std::time::Duration::from_millis(1200), move || {
            if let Some(ui) = weak.upgrade()
                && let Err(e) = save(ui.window(), &path)
            {
                eprintln!("Снимок не сохранён: {e}");
            }
            let _ = slint::quit_event_loop();
        });
    }
    slint::run_event_loop()?;
    Ok(())
}

fn save(window: &slint::Window, path: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    let buffer = window.take_snapshot()?;
    let data = png::encode(buffer.width(), buffer.height(), buffer.as_bytes());
    std::fs::write(path, data)?;
    Ok(())
}
