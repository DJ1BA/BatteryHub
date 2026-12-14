# BatteryHub — SmartScreen

[English](#english) · [Русский](#русский)

## English

### When Windows cannot reach SmartScreen

**SmartScreen can’t be reached right now** means Windows could not complete its online reputation check. Check your internet connection and try again. On a work or school network, contact the administrator if the error persists. [How Microsoft Defender SmartScreen works](https://learn.microsoft.com/windows/security/operating-system-security/virus-and-threat-protection/microsoft-defender-smartscreen/)

Windows displays **Unknown Publisher** for the 1.1.14 installer because it has no Authenticode signature. Download files from [BatteryHub Releases](https://github.com/DJ1BA/BatteryHub/releases/latest). To verify the download, compare the output of `Get-FileHash .\BatteryHub-Taskbar-Setup-v1.1.14.exe -Algorithm SHA256` with the value in **SHA256SUMS.txt** from that release. A match verifies that the file is identical to the published asset.

### Distribution options for the developer

For GitHub Releases, the application and installer EXEs can be signed with a trusted Authenticode certificate so Windows can display a verified publisher. SmartScreen can still warn about new files while they build reputation. The other distribution option is to package the app as MSIX and publish it through the Microsoft Store after certification. [Windows code-signing options](https://learn.microsoft.com/windows/apps/package-and-deploy/code-signing-options) · [SmartScreen reputation](https://learn.microsoft.com/windows/apps/package-and-deploy/smartscreen-reputation)

## Русский

### Если Windows не может связаться со SmartScreen

Сообщение **SmartScreen can’t be reached right now** означает, что Windows не смогла выполнить онлайн-проверку репутации. Проверьте подключение к интернету и повторите попытку. Если ошибка повторяется в рабочей или учебной сети, попросите администратора проверить доступ к сервису Microsoft Defender SmartScreen. [Как работает Microsoft Defender SmartScreen](https://learn.microsoft.com/windows/security/operating-system-security/virus-and-threat-protection/microsoft-defender-smartscreen/)

Windows показывает **Unknown Publisher** для установщика 1.1.14, поскольку у него нет подписи Authenticode. Скачивайте файлы со [страницы релизов BatteryHub](https://github.com/DJ1BA/BatteryHub/releases/latest). Для проверки скачанного файла сравните результат `Get-FileHash .\BatteryHub-Taskbar-Setup-v1.1.14.exe -Algorithm SHA256` со значением из **SHA256SUMS.txt** в релизе. Совпадение подтверждает, что скачанный файл совпадает с опубликованным.

### Что может сделать разработчик

Для распространения через GitHub Releases можно подписывать EXE приложения и установщик доверенной подписью Authenticode. Подпись показывает проверенное имя издателя. SmartScreen по-прежнему может предупреждать о новых файлах, пока накапливается репутация. Другой вариант распространения — подготовить пакет MSIX и опубликовать его в Microsoft Store после сертификации. [Варианты подписи для Windows](https://learn.microsoft.com/windows/apps/package-and-deploy/code-signing-options) · [Репутация SmartScreen](https://learn.microsoft.com/windows/apps/package-and-deploy/smartscreen-reputation)
