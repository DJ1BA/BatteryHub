# Совместимость BatteryHub | BatteryHub device compatibility

[English](#english) · [Русский](#русский) · [Список моделей / Model list](#драйверы--drivers)

## English

- **Проверено / Confirmed** means the listed feature and connection were checked on real hardware. The table identifies checks performed in this edition and reports from upstream contributors.
- **Драйвер доступен / Implemented** means BatteryHub 1.2.3 includes a driver for the named model or family. This edition has no separate confirmation for that model and revision.
- **Нужно подтвердить / Needs confirmation** identifies a specific scenario that still needs a hardware check. Battery percentage, charging state, and EQ are verified independently.

Match the model, revision, firmware, and connection. To report a result, include your BatteryHub version and a redacted connection report. [Suggest a device](https://github.com/DJ1BA/BatteryHub/issues/new/choose) · [Device support guide](DEVICE-SUPPORT.en.md)

## Русский

- **Проверено / Confirmed** — есть проверка на реальном устройстве для указанной функции и способа подключения. В таблице отмечено, где проверка выполнена в этой ветке, а где опубликована участниками исходного проекта.
- **Драйвер доступен / Implemented** — поддержка заложена в драйвере 1.2.3. Для этой модели и ревизии нет отдельного подтверждения в этой ветке.
- **Нужно подтвердить / Needs confirmation** — указан конкретный сценарий, для которого ещё нужна проверка. Статус зарядки, процент и EQ оцениваются отдельно.

Сверяйте модель, ревизию, прошивку и тип подключения. Чтобы добавить результат проверки, укажите версию BatteryHub и приложите обезличенный отчёт. [Предложить устройство](https://github.com/DJ1BA/BatteryHub/issues/new/choose) · [Руководство](DEVICE-SUPPORT.md)

## Проверено | Confirmed

| Устройство / Device | Подключение / Connection | Результат / Result |
| --- | --- | --- |
| ATK N9 Ultra, 1st generation | 2.4 GHz receiver `373B:1204` | Заряд и чтение/запись аппаратного 10-полосного EQ проверены в этой ветке / Battery and hardware 10-band EQ read and write checked in this edition |
| Rapoo VT3 Max Gen2 | 2.4 GHz receiver `24AE:1417` | Заряд проверен в этой ветке / Battery reading checked in this edition |
| Sony DualSense | Bluetooth via DSX or direct physical HID | Два разных процента сверены с DSX. На этом ПК также подтверждено прямое Bluetooth-чтение 85% с достоверным состоянием работы от батареи; DSX продолжал работать, строка одна / Two battery levels matched DSX. A direct physical Bluetooth reading of 85% with confirmed on-battery state was also verified here while DSX remained running, with one row |
| Hitscan Hyperlight X | 8K receiver `3770:0300` | Заряд подтверждён в исходном проекте / Battery reading reported by an upstream contributor |
| SteelSeries Arctis Nova Pro Omni; Corsair Scimitar Elite SE | For the latter, Slipstream `1B1C:2B00` | Поддержка заряда проверялась участником исходного проекта / Battery support was checked by an upstream contributor |
| WLmouse Beast X 4K (Gen.1) | Приёмник `36A7:A887` и кабель `36A7:A888` | Уровень 95–97 % и переключение признака зарядки с кабелем проверены автором исправления в исходном проекте (ferloom 17b1f95); в этой ветке перенос без аппаратной проверки / Level 95–97 % and the charging flag toggling with the cable checked by the fix's author upstream (ferloom 17b1f95); ported here without a hardware check |
| Rapoo MT760 | Приёмник 2,4 ГГц `24AE:1870` | Процент и признак зарядки проверены на реальном MT760 автором патча в исходном проекте (ferloom c98e6b0, Randsome-Arisa, #1196); в этой ветке перенос без аппаратной проверки / Percent and charging flag checked on a real MT760 by the patch author upstream (ferloom c98e6b0, Randsome-Arisa, #1196); ported here without a hardware check |
| Sony WH-1000XM5 (одиночная батарея / single battery) | Bluetooth RFCOMM, сервис `956c7b26-…` | Определение возможностей v2 перед чтением батареи проверено на WH-1000XM5 в исходном проекте (krisgfx9 2fab40de, Oleg Lozinski); в этой ветке без аппаратной проверки / The v2 capability query before the battery read checked on a WH-1000XM5 upstream (krisgfx9 2fab40de, Oleg Lozinski); no hardware check in this edition |
| Sony WF-C510 (L/R) | Bluetooth RFCOMM, VID `0001054C` | Раздельные уровни левого и правого наушников и определение Sony по VID проверены на WF-C510 в исходном проекте (krisgfx9 2e53b979, Afonso Ribeiro); в этой ветке без аппаратной проверки / Separate left/right levels and Sony VID detection checked on a WF-C510 upstream (krisgfx9 2e53b979, Afonso Ribeiro); no hardware check in this edition |
| IO Graphite 2 Pro Wireless | 2.4 GHz receiver `4C4A:4155` | Уровень и напряжение проверены на железе в исходном проекте для прошивки 0309 / USB-ревизии 0012 (ferloom 1908c81, Srenko, #1266); в этой ветке без аппаратной проверки / Level and voltage checked on hardware upstream for firmware 0309 / USB revision 0012 (ferloom 1908c81, Srenko, #1266); no hardware check in this edition |
| Bloody R72 Ultra | 2.4 GHz receiver `1956:3031` | Запросы firmware/link и status notify проверены на реальном R72 Ultra в исходном проекте (krisgfx9 5a01e36 + b86690d, Dmitriy); проводные PID и зарядка/док — из редактора, без аппаратной проверки / firmware/link and status-notify reads checked on a real R72 Ultra upstream (krisgfx9 5a01e36 + b86690d, Dmitriy); wired PIDs and charging/dock from the editor, not hardware-checked |
| Dark Project HS5 V2 (`DP-HS-1015`) | 2.4 GHz receiver `10D6:B011` | Чтение `55 65 01` с уровнем в байте 3 проверено на железе в исходном проекте (krisgfx9 fa42f07, dnstkrv); в этой ветке без аппаратной проверки / The `55 65 01` read with the level in byte 3 checked on hardware upstream (krisgfx9 fa42f07, dnstkrv); no hardware check in this edition |
| OPPO Enco Free4 (Melody) | Bluetooth RFCOMM, сервис `079A` | Уровни левого/правого по кадру `8106` проверены на Enco Free4 в исходном проекте (ferloom a74262b, Zhaoyi, #1280); в этой ветке без аппаратной проверки / Left/right levels from the `8106` frame checked on an Enco Free4 upstream (ferloom a74262b, Zhaoyi, #1280); no hardware check in this edition |
| HUAWEI FreeBuds 6 | Bluetooth RFCOMM SPP `1101` | Запрос батареи и формат ответа проверены на FreeBuds 6 в исходном проекте (krisgfx9 5b97b2f, qonty27); в этой ветке без аппаратной проверки / Battery query and response format checked on FreeBuds 6 upstream (krisgfx9 5b97b2f, qonty27); no hardware check in this edition |
| MOONDROP GM01 Pro | 2.4 GHz receiver `35D8:0133` | Чтения `80` уровня и связи проверены на железе в исходном C++-проекте; в этой ветке без аппаратной проверки / The `80` level and link reads checked on hardware in the original C++ project; no hardware check in this edition |
| Sony DualSense (зарядка через DSX / charging via DSX) | USB via DSX 3.2.0.14, физический HID скрыт HidHide / physical HID hidden by HidHide | На этом ПК подтверждено: `GetDSXStatus` передаёт уровень (90 %) и транспорт, но не признак зарядки — единственная read-only инструкция DSX (сверено с живым ответом и официальной документацией Paliverse/DSX Mod System). После отдельного разрешения тестовой копии BatteryHub в HidHide подтверждено прямое USB-чтение 100% и полный заряд при работающем DSX; активную зарядку ниже 100% ещё нужно проверить / Confirmed on this PC: `GetDSXStatus` reports the level (90 %) and transport but no charging flag — DSX's only read-only instruction (checked against the live reply and the official Paliverse/DSX Mod System docs). After allowing the BatteryHub test copy in HidHide, direct USB reported 100% and full while DSX remained running; active charging below 100% still needs a hardware check |

Источники сведений / Evidence. [Драйверы 1.2.3 / 1.2.3 drivers](https://github.com/DJ1BA/BatteryHub/tree/v1.2.3/src/drivers) · [Таблица исходного проекта / Upstream device list](https://github.com/ferloom/Wireless-Device-Battery-Monitor#supported-devices) · [Paliverse/DSX Mod System](https://github.com/Paliverse/DSX/tree/main/Mod%20System%20(DSX%20v3))

## Нужно подтвердить | Needs confirmation

| Устройство / Device | Что проверить / What to verify |
| --- | --- |
| ATK N9 Ultra over USB cable `373B:1203` | Автотесты покрывают видимость и правило быстрого сна при USB-питании без процента заряда. Нужна проверка на гарнитуре / Automated tests cover visibility and the quick sleep rule on USB power without a battery percentage. A hardware check is still needed |
| ATK N9 Pro receiver `373B:11CB`, cable `373B:11CA` | Чтение заряда по обоим каналам / Battery reads on both connections |
| DualSense over USB with DSX; DualSense Edge; DualShock 4 | Реальный заряд в указанных сценариях, корректное различение физических и виртуальных устройств / Actual charge and separation of physical and virtual controllers |
| Joy-Con L/R; Switch Pro Controller | Заряд и признак зарядки по Bluetooth / Battery percentage and charging flag over Bluetooth |
| SteelSeries Arctis Nova 7 | Команды EQ, мониторинга и таймера есть в драйвере. Нужна проверка на устройстве; эквалайзер BatteryHub предназначен для ATK N9 Ultra / Driver code has EQ, sidetone, and timer operations. Hardware validation is needed; the BatteryHub EQ editor is for the ATK N9 Ultra |
| Moto Buds / Buds+ / Bass | Заряд наушников и кейса, признак зарядки по BLE / Earbud and case battery levels and charging flags over BLE |
| Logitech ASTRO A50 X; HyperX Haste 2 Wireless; ATK/VXE ZERO | Чтение соответствующих аппаратных ревизий / Battery reads on the listed hardware revisions |
| Redragon Areson `25A7:FA4A`; Steam Controller `28DE:1305` | Новые идентификаторы приёмников / Battery reads from these receiver IDs |
| PMO Wave 75 Pro RGB with QMK/VIA `36B0:3002` | На проверенной прошивке процент не получен. Нужны данные по конкретной ревизии / The tested firmware returned no percentage. The exact revision needs investigation |
| JBL Go 3 and A2DP speakers | Процент зависит от наличия отдельного источника данных о батарее / A battery level depends on the device exposing a separate battery source |
| Rapoo receiver `24AE:1214` | 13-байтовый отчёт 07 перенесён из апстрима (0585d08) без проверки на железе. Нужны процент и признак зарядки / The 13-byte report 07 is ported from upstream (0585d08) without a hardware check. Percentage and charging flag need confirmation |
| Logitech G325 LIGHTSPEED `046D:0B21` | Протокол `50 23` из HeadsetControl #581 / HaloBattery; нужна проверка на гарнитуре / The `50 23` protocol from HeadsetControl #581 / HaloBattery needs a hardware check |
| GameSir G7 Pro 8K receiver `3537:10B8` | Тот же отчёт 12, что у 10C5/10C6 (6fb2572); ревизия не тестировалась / The same report 12 as 10C5/10C6 (6fb2572); the revision is untested |
| Logitech C534 receiver `046D:C534` | Повторный wake-ping после таймаута (cb1eb8d, #4116): проверить пробуждение клавиатуры / The wake retry after a timeout (cb1eb8d, #4116): verify a sleeping keyboard wakes |
| Logitech HID++ device over Bluetooth | Дедупликация по контейнеру Windows (ferloom #1047): одно устройство — одна запись при пропущенном чтении; два одноимённых устройства раздельны / Container-based dedup (ferloom #1047): one device keeps one entry on a missed read; two same-named devices stay apart |
| Thunderobot ML903 NearLink `369B:0024` | Процент подтверждён на реальном устройстве в исходном C++-проекте (krisgfx9 f12bb47, Axthyr; ключ и имя сохранены в d3bf472). Rust-порт ferloom d5e2867 перенесён без аппаратной проверки в этой ветке; признак зарядки не заявлен и не запускает быстрый сон / Percentage confirmed on real hardware in the original C++ project (krisgfx9 f12bb47, Axthyr; key and name kept in d3bf472). The ferloom d5e2867 Rust port is carried without a hardware check in this edition; no charging flag is claimed, so quick sleep is never started |
| Rapoo MT760 `24AE:1870` | Перенос ferloom c98e6b0 без проверки на железе в этой ветке. Проверить процент и признак зарядки при движении, удержание последнего значения в простое и фактическое время замера, а также завершение слушателя при отключении приёмника / Ported from ferloom c98e6b0 without a hardware check here. Verify percent and charging while moving, the held last value and real measurement time while idle, and listener teardown on unplug |
| Sony MDR по Bluetooth (WH/WF/LinkBuds) | Перенос ferloom 64b34d0 и krisgfx9 2fab40de / 2e53b979 / f9848661 без проверки на железе в этой ветке. Проверить одиночный уровень WH-1000XM5 без запроса L/R, раздельные уровни и кейс TWS, отсутствие стороны, резервное чтение Windows при ошибке RFCOMM и отсутствие дублей по контейнеру / Ported from ferloom 64b34d0 and krisgfx9 2fab40de / 2e53b979 / f9848661 without a hardware check here. Verify the WH-1000XM5 single level without an L/R query, TWS left/right and case, a missing side, the Windows fallback on RFCOMM error and container dedup |
| Rapoo VT3S Max `24AE:1421` | 19-байтовый отчёт 07 перенесён из ferloom 64b34d0 (захват #1288) без проверки на железе; состояние 0 на батарее, процент 35, PID 4621 внутри кадра. Отдельный USB-кабель 4621 не подтверждён / The 19-byte report 07 ported from ferloom 64b34d0 (capture #1288) without a hardware check; state 0 on battery, 35 %, pid 4621 inside the frame. The separate USB cable 4621 is unconfirmed |
| Lenovo Legion Go controllers `17EF:61EB–61EE` | Перенос ferloom c17bdb8 (#1274) без проверки на железе в этой ветке. Проверить раздельные стороны, спящую сторону, два набора (ключ по контейнеру) и что `04` (док) не считается подтверждённой зарядкой (`charge_reported` false) / Ported from ferloom c17bdb8 (#1274) without a hardware check here. Verify separate sides, a sleeping side, two sets (container key) and that `04` (docked) is not treated as confirmed charging (`charge_reported` false) |
| AULA F75 `3554:FA08` | Точная пара VID/PID добавлена к протоколу BY (krisgfx9 fb2c3663, без проверки на железе). FA08 других VID (мыши Areson `25A7`) не затрагивается / The exact VID/PID pair added to the BY protocol (krisgfx9 fb2c3663, no hardware check). FA08 under other VIDs (Areson `25A7` mice) is unaffected |
| VGN V98Pro V4 `391D:200B/200C/2A03/2A04` | Семейство ByKeyboard (krisgfx9 a89e079, mux1qaq-hub): output-отчёт 9 `87 00 00 01`, контрольная сумма, уровень в байте 6, зарядка в старшем ниббле байта 7. Реальный захват 30 % воспроизведён в тестах; нужна проверка на железе / The ByKeyboard family (krisgfx9 a89e079, mux1qaq-hub): output report 9 `87 00 00 01`, checksum, level at byte 6, charging in the high nibble of byte 7. The real 30 % capture is reproduced in tests; a hardware check is needed |
| Bloody R73/R76/R77 и проводные PID `1956` | Таблицы моделей перенесены из редактора (krisgfx9 5a01e36); на железе проверен только R72 Ultra `3031`. Остальные ревизии и проводные подключения требуют подтверждения; старые R36 `3001..3004` не сопоставляются / Model tables ported from the editor (krisgfx9 5a01e36); only the R72 Ultra `3031` was hardware-checked. Other revisions and wired connections need confirmation; the older R36 `3001..3004` are not matched |
| «Не мешать переходу ПК в сон» / "Prevent battery checks from delaying sleep" | Новая опциональная настройка (выключена по умолчанию). Автотесты покрывают различение собственных ответов и ввода пользователя, возобновление, переполнение tick count и гарантии правила быстрого сна. Нужна проверка на реальном ПК со сном / New opt-in setting (off by default). Automated tests cover telling own answers from user input, resume, tick-count overflow and the quick-sleep guarantees. A real-PC sleep check is needed |

## Драйверы | Drivers

Модели и семейства с реализацией чтения заряда в 1.2.3. Не все подключения и функции подтверждены на железе. / Models and families with a battery implementation in 1.2.3. Hardware confirmation varies by connection and feature.

| Категория / Category | Устройства и семейства / Models and families |
| --- | --- |
| Гарнитуры / Headsets | ATK N9 Ultra and N9 Pro, ATK Mercury I and M1 |
| Гарнитуры / Headsets | Logitech G321, G325, G435, G533, G735, G PRO X 2, G522; ASTRO A20 X, A50 Gen 4, A50 Gen 5, A50 X |
| Гарнитуры / Headsets | SteelSeries Arctis and Arctis Nova families, Nova Pro Wireless, Nova Pro Omni, Nova Elite, and GameBuds |
| Гарнитуры / Headsets | Razer BlackShark V3, V3 X and V2 Pro variants, Kraken V3 Pro, Barracuda X (2022), Barracuda X Chroma, Nari |
| Гарнитуры / Headsets | Corsair Void and Void v2, HS70 Pro, HS80 MAX, HS80 RGB, Virtuoso XT |
| Гарнитуры / Headsets | HyperX Cloud III S, Stinger 3, Cloud II Core, Cloud III, Cloud II, Flight, Stinger Core, Alpha |
| Гарнитуры / Headsets | ASUS ROG Pelta; Audeze Maxwell and Maxwell 2; Fractal Design Scape; Jabra headsets on Link 390; JBL Quantum 800; ROCCAT Syn Max Air; Sony INZONE H5 and PULSE 3D |
| Гарнитуры / Headsets | MCHOSE V9 Pro, V9 Pro 2, V9 Turbo+ and X9 |
| Гарнитуры / Headsets | IO Graphite 2 Pro Wireless (`4C4A:4155`); MOONDROP GM01 Pro (`35D8:0133`); Dark Project HS5 V2 (`10D6:B011`, `DP-HS-1015`) |
| Мыши / Mice | Logitech Unifying, Bolt and LIGHTSPEED; supported Razer, SteelSeries Aerox, Prime and Rival; ASUS ROG/TUF and OMNI; Corsair Slipstream, Scimitar Elite SE, M65 RGB Ultra |
| Мыши / Mice | ATK/VXE NK NANO, 8K and ZERO; Rapoo VT3 Max Gen2, VT3S Max (`24AE:1421`), VT9 PRO, MT760 (`24AE:1870`) and the 24AE:1214 receiver; Keychron M1–M7 and Nape Pro; HyperX Pulsefire Saga Pro and Haste 2 Wireless |
| Мыши / Mice | MCHOSE K7, K7 V2 Ultra+, L7, M7, A7 and G3 V2; AULA X9 Ultra, V9 and V9 Max+; AJAZZ AJ139 V2 MC, AJ159P, AJ159 APEX and AJ179-family receivers; AM Infinity 8K |
| Мыши / Mice | Pulsar, Kysona, LAMZU, VGN, Red Square, Ardor, Scyrox V6 and V8, Gravastar Mercury X, IO Aurora, Dark Project ME5 Pro and Force One Phantom PRO on supported CompX receivers |
| Мыши / Mice | Attack Shark, Delux and Inphic on supported Xenta receivers; Attack Shark R3, EWEADN GS01, AJAZZ and Akko Air 01 on supported Rongyuan receivers; EWEADN X23 Pro |
| Мыши / Mice | Smailwolf RS6, VGN Dragonfly 3 Pro, Darmoshark M3, M3S and M3 PRO, WLMOUSE Beast X family (incl. Beast X 4K Gen.1 on `36A7:A887` / `36A7:A888`), Thunderobot ML903 NearLink `369B:0024`, Ninjutso Sora V2, supported DriverCore receivers |
| Мыши / Mice | Endgame Gear OP1w / XM2w 4k, G-Wolves HTS / HTX / HSK / Fenrir, Hitscan Hyperlight X / Hyperlight N / Hyperlight, ZOWIE DW / U2, NZXT Lift Elite, FNATIC BOLT |
| Мыши / Mice | Bloody Wireless M-Esport R72 / R73 / R76 / R77 families (`1956`, receiver and wired PIDs; R36 `3001..3004` excluded) |
| Мыши / Mice | Redragon M913 / M915RGB-WL and supported SinoWealth receivers; DAREU EM901X, Fantech Helios Go XD5 and Raigor III, Niceboy MW400, Empire Gaming RF908, Machenike L7 Mix, IPI PIAO, Incott 8K and RAWM Leviathan V4 |
| Клавиатуры / Keyboards | Supported Logitech, Razer, ASUS ROG OMNI and Keychron receivers; AULA F75 (`3554:FA09` and `3554:FA08`) / F87 Pro / F87 Pro V2C / F99 / F99 Pro / F108 Pro, AJAZZ AK820 MAX / AK35I Pro V3 / AK980 V2, DAREU EK75 Pro, MCHOSE G75 V2 / G87 V2 / K99 V3 |
| Клавиатуры / Keyboards | Supported PMO, WOBKEY, Cidoo and EVO80 wireless receivers; VGN, VXE and ATK models using the supported Evision interface; VGN V98Pro V4 (`391D:200B/200C/2A03/2A04`, ByKeyboard) |
| Геймпады / Controllers | Sony DualShock 4, DualSense and DualSense Edge; Nintendo Joy-Con and Switch Pro; supported Xbox or XInput controllers; Steam Controller (2026) |
| Геймпады / Controllers | Flydigi Apex 6 / Apex 6 Pro / Vader 5 Pro, BEITONG KP70 / KP20, GameSir G7 Pro 8K PC (Aimlabs) in XInput mode and on the 3537:10B8 receiver |
| Геймпады / Controllers | Lenovo Legion Go detachable controllers (`17EF:61EB–61EE`, separate left/right; charging not yet confirmed) |
| Bluetooth and standard HID | Apple AirPods and supported Beats; Moto Buds / Buds+ / Bass; Sony Headphones Connect (MDR) headphones and earbuds over RFCOMM (WH / WF / LinkBuds, protocol v1 and v2); OPPO / OnePlus / realme (Melody) earbuds over RFCOMM service `079A`; HUAWEI FreeBuds 6 over RFCOMM SPP `1101`; Bluetooth Battery Service, Fast Pair, standard HID Battery Strength; phones with available Bluetooth battery data are experimental |
