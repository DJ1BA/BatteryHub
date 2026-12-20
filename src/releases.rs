//! Release history of this BatteryHub project (the local build), shown in Help.
//! Only this project's own versions belong here. The upstream ferloom and krisgfx9 releases are
//! attribution (see README and RELEASE_NOTES.md), not versions of this build, and are never
//! fetched or installed. New local release: add an entry at the top and bump VERSION.

/// One release of this project. `notes` is shown in Help when the version is clicked.
pub struct LocalRelease {
    /// Matches the VERSION file at the time of the release ("1.9.1").
    pub version: &'static str,
    /// Release date, DD.MM.YYYY.
    pub date: &'static str,
    pub notes: &'static str,
}

/// Public BatteryHub releases since 1.0, newest first.
pub const HISTORY: &[LocalRelease] = &[
    LocalRelease {
        version: "1.2.1",
        date: "20.12.2026",
        notes: "Исправлены повторное чтение BLE сразу после загрузки Windows, обработка короткого HID-ответа Razer BlackShark V2 Pro (PS) и освобождение собственных значков после перезапуска Explorer. Добавлены WLmouse Beast X 4K (приёмник 36A7:A887 и кабель 36A7:A888, один ключ) и Thunderobot ML903 NearLink (369B:0024, только процент: признак зарядки не заявлен и не запускает быстрый сон). Прогноз времени работы учитывает свежесть сеансов разряда; ранняя оценка требует 2 процентных пункта за полчаса.",
    },
    LocalRelease {
        version: "1.2.0",
        date: "18.12.2026",
        notes: "Устройства Logitech по Bluetooth больше не двоятся при пропущенном чтении: уровень Windows показывается под прежним ключом, два одноимённых устройства остаются раздельными. Приёмник C534 получает один повторный запрос после таймаута. Добавлены Rapoo 24AE:1214, Logitech G325 LIGHTSPEED (046D:0B21) и GameSir G7 Pro 8K 3537:10B8. После входа, пробуждения и подключения устройств BatteryHub делает ограниченные повторные опросы, пока уровни не появятся; восстановление таймеров Windows идёт своим сроком. Во вкладке «Диагностика» появилась кнопка «Копировать сведения об устройстве» без серийных номеров и адресов.",
    },
    LocalRelease {
        version: "1.1.14",
        date: "14.12.2026",
        notes: "Правило быстрого сна теперь учитывает USB-питание ATK N9 Ultra и N9 Pro при отсутствии процента заряда. Подтверждённое отключение кабеля завершает этот сеанс зарядки.",
    },
    LocalRelease {
        version: "1.1.13",
        date: "14.12.2026",
        notes: "Изменения таймеров теперь применяются во время зарядки с сохранением исходных значений Windows. Исправлены переключение пресетов по фокусу, возврат предыдущего пресета и настройка предупреждения о заряде в правилах гарнитуры.",
    },
    LocalRelease {
        version: "1.1.12",
        date: "13.12.2026",
        notes: "При чистой установке список игровых правил пуст, автоматизация выключена. Пресеты Main и FPS Games доступны для ручного применения. Сохранённые правила и пресеты переносятся при обновлении.",
    },
    LocalRelease {
        version: "1.1.11",
        date: "13.12.2026",
        notes: "В правиле быстрого сна можно отметить несколько устройств. Один переключатель включает правило для всей группы. BatteryHub восстанавливает таймеры Windows, когда зарядка закончилась у всех отмеченных устройств.",
    },
    LocalRelease {
        version: "1.1.10",
        date: "13.12.2026",
        notes: "В «Настройки → Виджет» у размера значков и расстояния между устройствами появилось «Своё значение». Задайте размер от 60 до 150% и интервал от 0 до 40 пикселей при масштабе Windows 100%.",
    },
    LocalRelease {
        version: "1.1.9",
        date: "13.12.2026",
        notes: "В «Автоматизация → Зарядка» можно сократить время до сна Windows, пока выбранное устройство заряжается. Настройки сна и гибернации задаются отдельно. BatteryHub восстанавливает исходные таймеры, когда действие правила заканчивается.",
    },
    LocalRelease {
        version: "1.1.8",
        date: "12.12.2026",
        notes: "Язык приложения можно выбрать при первой установке. Размер значков и расстояние между устройствами настраиваются отдельно. При нехватке места уведомление открывает настройки виджета.",
    },
    LocalRelease {
        version: "1.1.7",
        date: "11.12.2026",
        notes: "Кнопки пресетов подстраиваются под подписи на выбранном языке. В приложении отображаются выпуски начиная с 1.0.0.",
    },
    LocalRelease {
        version: "1.1.6",
        date: "11.12.2026",
        notes: "«Применить» закреплено во вкладке «Гарнитура». В эквалайзере увеличены отступы. N9 Ultra остаётся в списке при подключении по USB, даже если кабель не возвращает уровень заряда.",
    },
    LocalRelease {
        version: "1.1.5",
        date: "11.12.2026",
        notes: "В эквалайзере кнопки «Сохранить» и «Применить пресет» закреплены в нижней панели и остаются видимыми при прокрутке уменьшенного окна.",
    },
    LocalRelease {
        version: "1.1.4",
        date: "11.12.2026",
        notes: "Кнопка «Сохранить» закреплена в нижней панели автоматизации и остаётся видимой при прокрутке расширенных параметров.",
    },
    LocalRelease {
        version: "1.1.3",
        date: "11.12.2026",
        notes: "Окно настроек стало уже по умолчанию. Эквалайзер и редактор автоматизации уплотнены, чтобы основные кнопки оставались видны при обычном размере окна.",
    },
    LocalRelease {
        version: "1.1.2",
        date: "11.12.2026",
        notes: "Полные названия устройств показываются при наведении на сокращённые. Ширина навигации зависит от языка, кнопки подстроены под подписи, страницы заряда, диагностики и параметров стали компактнее.",
    },
    LocalRelease {
        version: "1.1.1",
        date: "11.12.2026",
        notes: "Убраны обводки вокруг кнопок, вкладок и пунктов навигации. Выбранные элементы выделены заливкой, фокус отмечен коротким штрихом.",
    },
    LocalRelease {
        version: "1.1.0",
        date: "11.12.2026",
        notes: "В настройках сохраняется выбранное устройство. Заряд, история, звук, диагностика и параметры собраны в одном окне. Диагностика показывает следующий шаг, игровые правила вынесены в «Автоматизацию». Кнопки, типографика и обе темы обновлены.",
    },
    LocalRelease {
        version: "1.0.1",
        date: "11.12.2026",
        notes: "Диагностика, поддержка и дополнительные инструменты разделены на вкладки. Длинные подписи переносятся, поля и кнопки выравниваются при изменении ширины и масштаба. Обновлены страницы настроек, история заряда, статистика, эквалайзер и всплывающие меню.",
    },
    LocalRelease {
        version: "1.0.0",
        date: "07.12.2026",
        notes: "Обзор устройств, история заряда, диагностика и эквалайзер ATK N9 Ultra открываются внутри главного окна. Исправлен вылет эквалайзера при работе мышью. Быстрые действия остались в меню устройств, полный список доступен через «Управление устройством». Для мыши доступны параметры Windows, для контроллера — запуск DSX из Steam. Текст кнопок выровнен по вертикали.",
    },
];

/// The entry of the running version, if the history lists it.
pub fn current() -> Option<&'static LocalRelease> {
    HISTORY.iter().find(|r| r.version == crate::install::VERSION)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_lists_this_build() {
        assert!(!HISTORY.is_empty());
        assert!(current().is_some(), "VERSION must have an entry in releases::HISTORY");
        assert_eq!(current().unwrap().version, crate::install::VERSION);
    }

    #[test]
    fn history_is_newest_first_and_unique() {
        for w in HISTORY.windows(2) {
            // scheme_cmp: the own 0.x numbering follows the legacy local 1.9.1 (one-time renumbering).
            assert!(crate::install::scheme_cmp(w[0].version, w[1].version).is_gt(), "{} must be newer than {}", w[0].version, w[1].version);
        }
    }

    #[test]
    fn entries_are_complete() {
        for r in HISTORY {
            assert!(!r.version.is_empty() && !r.date.is_empty() && !r.notes.is_empty());
            assert!(r.version.chars().all(|c| c.is_ascii_digit() || c == '.'), "{}", r.version);
        }
    }
}
