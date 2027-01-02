//! Запуск вместе с системой. Сам реестр — за границей `Startup`: тесты и проверки
//! с отдельной папкой данных его не трогают.

use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Autostart {
    pub on: bool,
    /// Открывать свёрнутой, в значке у часов. Имеет смысл только при `on`.
    pub minimized: bool,
}

impl Autostart {
    /// Переключение «Запускать вместе с Windows»: при включении окно по умолчанию не открывается.
    pub fn turned(on: bool) -> Autostart {
        Autostart { on, minimized: on }
    }

    /// Командная строка записи автозапуска.
    pub fn command(self, exe: &Path) -> String {
        let tail = if self.minimized { " --minimized" } else { "" };
        format!("\"{}\" --autostart{tail}", exe.display())
    }

    /// По записи в системе; `None` — записи нет.
    pub fn parse(command: Option<&str>) -> Autostart {
        command.map_or_else(Autostart::default, |c| Autostart {
            on: true,
            minimized: c.ends_with(" --minimized"),
        })
    }
}

pub trait Startup: Send + Sync {
    fn read(&self) -> Autostart;
    /// Записать или убрать; повтор ничего не меняет.
    fn write(&self, value: Autostart) -> io::Result<()>;
}

/// Замена реестра файлом: для проверок с отдельной папкой данных и тестов.
pub struct FileStartup {
    pub file: PathBuf,
    pub exe: PathBuf,
}

impl Startup for FileStartup {
    fn read(&self) -> Autostart {
        Autostart::parse(std::fs::read_to_string(&self.file).ok().as_deref())
    }

    fn write(&self, value: Autostart) -> io::Result<()> {
        if value.on {
            return std::fs::write(&self.file, value.command(&self.exe));
        }
        match std::fs::remove_file(&self.file) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_round_trip() {
        let exe = Path::new("C:\\Program Files\\Kikita\\m.exe");
        for value in [
            Autostart::turned(true),
            Autostart {
                on: true,
                minimized: false,
            },
        ] {
            let command = value.command(exe);
            assert!(command.starts_with("\"C:\\Program Files\\Kikita\\m.exe\" --autostart"));
            assert_eq!(Autostart::parse(Some(&command)), value);
        }
        /* записи прежних сборок читаются так же */
        let old = Autostart::parse(Some("\"m.exe\" --real --autostart --minimized"));
        assert_eq!(old, Autostart::turned(true));
        assert_eq!(Autostart::parse(None), Autostart::default());
        assert_eq!(Autostart::turned(false), Autostart::default());
    }
}
