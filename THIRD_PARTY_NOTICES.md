# Лицензии встроенного набора

Код Addon Manager, Addon Center, Who Filter и Inventory распространяется по MIT; тексты лицензий находятся в соответствующих проектах.

Отдельная программа **Kikita WoW Voice Input**, вложенная в менеджер как установочный файл и запускаемая отдельным процессом, распространяется по **GPL-3.0-or-later**. Её [исходники](https://github.com/kikita-wow/kikita-wow-voice-input/tree/238df69) и [лицензия](https://github.com/kikita-wow/kikita-wow-voice-input/blob/238df69/LICENSE) доступны в репозитории с сохранённой историей. С бинарной сборкой менеджера поставляются `KikitaWoWVoiceInput-source.zip` с соответствующими исходниками и `Voice-LICENSE.txt`. Установка менеджера не меняет лицензию Voice Input.

В Voice Input используется tinyasr с закреплённым revision `39021c5372df3d311c9968583c60331e03ab097b`: https://github.com/dkaraush/tinyasr . Остальные зависимости закреплены в Cargo.lock каждого Rust-проекта. Инструкции воспроизводимой сборки приведены в README.

Логотип Kikita Labs принадлежит владельцу проекта. Названия Blizzard, Warcraft и игровые материалы принадлежат их правообладателям; экосистема Kikita не является официальным продуктом Blizzard.
