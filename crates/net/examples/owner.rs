//! Для владельца:
//! `keygen <файл>` · `build <папка> <каталог> <ключ>...` · `check <каталог> <открытый ключ>...`

use std::{error::Error, path::Path};

use kikita_net::{http::unix_now, publish};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["keygen", file] => {
            let public = publish::keygen(Path::new(file))?;
            println!("Закрытый ключ: {file}\nОткрытый ключ: {public}");
        }
        ["build", folder, out, ref keys @ ..] if !keys.is_empty() => {
            let keys: Vec<&Path> = keys.iter().map(Path::new).collect();
            let serial = publish::build(Path::new(folder), Path::new(out), &keys, unix_now())?;
            println!("Каталог {out}, номер {serial}");
        }
        ["check", file, _, ..] => {
            let verified = publish::check(Path::new(file), &args[2..])?;
            let catalog = verified.catalog();
            println!("Подпись верна. Номер {}", catalog.serial);
            for p in &catalog.products {
                println!("{} {}", p.id, p.version);
            }
        }
        _ => return Err("keygen | build | check (см. README)".into()),
    }
    Ok(())
}
