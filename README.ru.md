# BatteryHub для Windows

[English](README.md) · Русский

BatteryHub показывает заряд беспроводных устройств на панели задач Windows. Поддерживаемые устройства могут передавать заряд по Bluetooth, через USB-приёмник 2,4 ГГц или по кабелю. Возможности зависят от модели и способа подключения.

**[Скачать для Windows](https://github.com/DJ1BA/BatteryHub/releases/latest)** · [Исходники 1.1.8](https://github.com/DJ1BA/BatteryHub/releases/download/v1.1.8/BatteryHub-Source-v1.1.8.zip) · [Сайт](https://dj1ba.github.io/BatteryHub/ru/) · [Совместимость](docs/COMPATIBILITY.md#русский)

## Установка

1. Откройте [последний релиз](https://github.com/DJ1BA/BatteryHub/releases/latest) и скачайте **BatteryHub-Taskbar-Setup** из раздела **Assets**. В релизе 1.1.8 рядом лежит **BatteryHub-Source-v1.1.8.zip** с исходниками этой сборки.
2. При желании сверьте хеш файла с **SHA256SUMS.txt** из того же релиза. В PowerShell выполните `Get-FileHash .\BatteryHub-Taskbar-Setup-v1.1.8.exe -Algorithm SHA256`.
3. Запустите установщик. При первой установке выберите **Язык приложения** или оставьте **Как в Windows**. BatteryHub устанавливается для текущего пользователя. При обновлении выбранный ранее язык сохраняется.
4. Подключите устройство и откройте BatteryHub с панели задач. Для ручного поиска откройте **Справка → Поиск устройств**. Удаление доступно через **Параметры Windows → Приложения → Установленные приложения**.

Сборка предназначена для Windows 10 и 11 на x64. В 1.1.8 обновление выполняется вручную через **Releases**. Установщик 1.1.8 не подписан Authenticode. См. [что означает предупреждение Microsoft Defender SmartScreen](docs/DOWNLOAD-AND-SIGNING.md#русский).

## Где что находится

| Задача | Путь |
| --- | --- |
| Заряд, история и параметры конкретного устройства | **Устройства → нужное устройство** |
| Устройство пропало или заряд не определяется | **Устройства → Диагностика** или **Справка → Отчёт о подключении** |
| Эквалайзер и параметры ATK N9 Ultra | **Устройства → ATK N9 Ultra → Звук**, при подключении по совместимому приёмнику |
| Переключение пресетов для игр | **Автоматизация** |
| Запуск DSX для DualSense | Действие **DSX** в меню контроллера. DSX устанавливается отдельно через Steam |
| Привязка виджета, тема, язык и автозапуск | **Настройки** |

Если виджет не помещается, нажмите на уведомление или откройте **Размер и интервалы виджета** в меню значка BatteryHub в трее. В **Настройки → Виджет** попробуйте **Расстояние между устройствами → Узкое**, затем **Размер значков → Мелкий (80%)**. В разделе **Расположение** можно выбрать другое место. Пока виджет не помещается, заряд доступен в области уведомлений.

Для неподдерживаемой модели полезны точное название, способ подключения и обезличенный отчёт. См. [как добавить устройство, в том числе с помощью ИИ](docs/DEVICE-SUPPORT.md), [историю версий с 1.0.0](CHANGELOG.md) и [замеры производительности](docs/PERFORMANCE.md).

<details>
<summary>Посмотреть эквалайзер ATK N9 Ultra</summary>

<img src="site/equalizer.png" alt="Десятиполосный эквалайзер ATK N9 Ultra в BatteryHub" width="520">

</details>

## Сборка

Установите Rust 1.99 или новее с целевой платформой `x86_64-pc-windows-msvc`, а также Visual Studio Build Tools с компонентами C++ и Windows SDK. В PowerShell из корня проекта выполните:

```powershell
$env:BH_LOCAL_BUILD = '1'
cargo test --locked --lib --bins
cargo build --release --locked --bin batteryhub-taskbar
$env:BH_PAYLOAD_DIR = (Resolve-Path .\target\release).Path
cargo build --release --locked --manifest-path installer/Cargo.toml --bin BatteryHub-Taskbar-Setup
```

Приложение появится в `target/release`, установщик — в `installer/target/release`. Запускайте команды из обычной пользовательской сессии Windows. Часть тестов использует локальный UDP и временные ключи реестра.

## Происхождение и лицензия

BatteryHub использует [Rust-рекод Wireless Device Battery Monitor от ferloom](https://github.com/ferloom/Wireless-Device-Battery-Monitor). Он основан на [оригинальном проекте на C++ от krisgfx9](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor). Поддержка многих устройств и часть кода чтения протоколов унаследованы из этих проектов. Эта редакция BatteryHub развивает собственный интерфейс, эквалайзер и автоматизацию.

Код распространяется по [GPL-3.0-or-later](LICENSE). Исходник скачиваемой сборки доступен по тегу GitHub соответствующего релиза.
