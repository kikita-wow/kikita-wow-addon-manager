//! Полное удаление самой программы: её ярлыки и EXE. Свои — только ярлыки, ведущие на
//! наш EXE. Файл удаляется после выхода программы, чужое в его папке не трогается.

use std::sync::atomic::AtomicBool;

use kikita_game::uninstall::{Outside, Reason, Step};

use super::*;

/// Что удалить у самой программы. Папки задаются снаружи: тесты подставляют временные.
pub struct OwnFiles {
    pub exe: PathBuf,
    /// Где искать ярлыки: рабочий стол и меню «Пуск».
    pub shortcuts: Vec<PathBuf>,
}

/// Файлы, которые самообновление и перезапуск кладут рядом с EXE.
fn side_files(exe: &Path) -> Vec<PathBuf> {
    let stem = exe.file_stem().unwrap_or_default().to_string_lossy();
    let ext = exe
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    [
        format!("{stem}.previous{ext}"),
        format!("{stem}.new{ext}"),
        format!("{stem}.update.json"),
        format!("{stem}.update.lock"),
        format!("{stem}.update.failed"),
        format!("{stem}.copy.tmp"),
        format!("{stem}.relaunch.json"),
    ]
    .iter()
    .map(|name| exe.with_file_name(name))
    .collect()
}

pub(super) struct Shortcuts {
    pub exe: PathBuf,
    pub dirs: Vec<PathBuf>,
}

impl Shortcuts {
    fn links(&self) -> Vec<PathBuf> {
        fn collect(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
            let Ok(entries) = fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_dir() {
                    if depth > 0 {
                        collect(&path, depth - 1, out);
                    }
                } else if kind.is_file()
                    && path
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
                {
                    out.push(path);
                }
            }
        }
        let mut links = Vec::new();
        for dir in &self.dirs {
            collect(dir, 3, &mut links);
        }
        /* один файл бывает записан коротким и полным путём: сравниваем полные */
        let key = |path: &Path| {
            let full = kikita_game::platform::canonical(path);
            kikita_game::platform::path_key(full.as_deref().unwrap_or(path))
        };
        let own = key(&self.exe);
        let targets = crate::platform::link_targets(&links);
        links
            .into_iter()
            .zip(targets)
            .filter(|(_, target)| target.as_deref().is_some_and(|t| key(t) == own))
            .map(|(link, _)| link)
            .collect()
    }
}

impl Outside for Shortcuts {
    fn step(&self) -> Step {
        Step::Shortcuts
    }

    fn found(&self) -> Vec<String> {
        self.links().iter().map(|p| text(p)).collect()
    }

    fn remove(&self) -> Result<(), Reason> {
        let mut result = Ok(());
        for link in self.links() {
            if let Err(e) = fs::remove_file(link) {
                result = Err(match e.kind() {
                    io::ErrorKind::PermissionDenied => Reason::Denied,
                    _ => Reason::Io,
                });
            }
        }
        result
    }
}

/// EXE нельзя удалить, пока он работает: здесь только отметка, удаление — при выходе.
pub(super) struct Program {
    pub exe: PathBuf,
    pub armed: Arc<AtomicBool>,
}

impl Outside for Program {
    fn step(&self) -> Step {
        Step::Program
    }

    fn found(&self) -> Vec<String> {
        vec![text(&self.exe)]
    }

    fn remove(&self) -> Result<(), Reason> {
        self.armed.store(true, Ordering::SeqCst);
        Ok(())
    }
}

/// Запускает системную оболочку, которая дождётся освобождения файлов и удалит их.
/// Имена передаются переменными окружения с отложенной подстановкой: любые знаки в
/// пути остаются знаками пути. Копий и временных файлов не остаётся.
#[cfg(windows)]
pub(super) fn delete_after_exit(exe: &Path) -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let system = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .ok_or(io::ErrorKind::NotFound)?
        .join("System32");
    let mut command = Command::new(system.join("cmd.exe"));
    let files: Vec<PathBuf> = std::iter::once(exe.to_path_buf())
        /* `del` с именем папки стёр бы всё внутри неё */
        .chain(side_files(exe).into_iter().filter(|f| f.is_file()))
        .collect();
    let mut script = String::new();
    for (i, file) in files.iter().enumerate() {
        command.env(format!("KK_F{i}"), file);
        script.push_str(&format!("del /f /q \"!KK_F{i}!\" 2>nul & "));
    }
    /* минута попыток: программа к этому времени уже закрыта */
    let left = (0..files.len())
        .map(|i| format!("if not exist \"!KK_F{i}!\" "))
        .collect::<String>();
    command.env("KK_PING", system.join("ping.exe"));
    command
        .raw_arg(format!(
            "/d /v:on /c \"for /l %n in (1,1,60) do @({script}{left}exit) & \"!KK_PING!\" -n 2 127.0.0.1 >nul\""
        ))
        .current_dir(&system)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
}

#[cfg(not(windows))]
pub(super) fn delete_after_exit(exe: &Path) -> io::Result<()> {
    for file in side_files(exe) {
        let _ = fs::remove_file(file);
    }
    fs::remove_file(exe)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    #[test]
    fn only_our_shortcuts_and_the_released_copy_are_removed() {
        /* знаки, которые оболочка могла бы разобрать по-своему */
        let root =
            std::env::temp_dir().join(format!("kikita own {} & ^ ! ($)", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let links = root.join("links").join("Kikita");
        fs::create_dir_all(&links).unwrap();
        let exe = root.join("Kikita Менеджер.exe");
        let percent = root.join("%TEMP% app.exe");
        fs::write(&percent, "x").unwrap();
        let other = root.join("other.exe");
        for file in [&exe, &other, &root.join("Kikita Менеджер.previous.exe")] {
            fs::write(file, "x").unwrap();
        }
        /* папка с именем нашего файла — чужая */
        let foreign = root.join("Kikita Менеджер.new.exe").join("чужое.txt");
        fs::create_dir_all(foreign.parent().unwrap()).unwrap();
        fs::write(&foreign, "x").unwrap();
        crate::platform::write_link(&links.join("наш.lnk"), &exe).unwrap();
        crate::platform::write_link(&links.join("чужой.lnk"), &other).unwrap();

        let shortcuts = Shortcuts {
            exe: exe.clone(),
            dirs: vec![root.join("links")],
        };
        assert_eq!(shortcuts.found(), [text(&links.join("наш.lnk"))]);
        shortcuts.remove().unwrap();
        assert!(!links.join("наш.lnk").exists() && links.join("чужой.lnk").exists());

        /* пока файл занят, он на месте; освободили — удаляется */
        let held = fs::File::options()
            .read(true)
            .share_mode(1)
            .open(&exe)
            .unwrap();
        delete_after_exit(&exe).unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        assert!(exe.exists());
        drop(held);
        let deadline = Instant::now() + Duration::from_secs(20);
        while exe.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(!exe.exists() && !root.join("Kikita Менеджер.previous.exe").exists());
        assert!(other.exists() && foreign.exists());
        /* имя, похожее на переменную окружения, остаётся именем */
        let percent = root.join("%TEMP% app.exe");
        fs::write(&percent, "x").unwrap();
        delete_after_exit(&percent).unwrap();
        while percent.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(!percent.exists());
        delete_after_exit(&percent).unwrap();
        while percent.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(!percent.exists());
        /* оболочка выходит сразу после удаления */
        std::thread::sleep(Duration::from_millis(500));
        fs::remove_dir_all(root).unwrap();
    }
}
