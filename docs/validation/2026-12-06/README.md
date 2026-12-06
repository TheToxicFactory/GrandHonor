# Протокол проверки GrandHonor 2.8.3

Дата: 6 декабря 2026 года. Это протокол кандидата в draft PR, а не публикация релиза.

## Первая полная контрольная точка

- Ветка: `codex/grandhonor-stabilization-20261206`.
- Опубликованный source head: `55e332df04e972b45337ca08141cd713325847ac`.
- Проверенный PR merge commit: `77ebb60438ed7c79534bb099b58ebec7f811672a`.
- Git tree обоих коммитов: `b755008e1ec67067cceab489f3477d7cd4830f60`.
- [Windows workflow 47635922380](https://github.com/TheToxicFactory/GrandHonor/actions/runs/47635922380).
- Runner: `windows-2025`. Физический HONOR и Windows 11 desktop — отдельная приёмка.

PR workflow собирает merge commit. Равенство tree проверено отдельно; в provenance
сохраняется фактический commit сборки, а не подставленный SHA ветки.

## Аудит зависимостей

[cargo-audit 0.23.0: полный результат политики](dependency-audit-initial.json).
Проверен весь Cargo.lock. База RustSec: `7720381ba9643c278c87f0a39c94c5e129d1522d`,
последнее обновление `2026-12-05T00:15:37+01:00`. Выполнено
`2026-12-06T10:01:05.572701+00:00`.

Результат: **0 совпадений с известными уязвимостями, 11 адресно рассмотренных
предупреждений о сопровождении, 0 блокирующих находок**. Исключения действуют
до 5 января 2027 года и не разрешают уязвимые или yanked версии. Это результат
проверки по указанной базе, а не доказательство отсутствия всех уязвимостей.

GitHub artifact с результатами аудита скачан и проверен по опубликованному digest:
`e5ec2a9b6922106816fa88b6e88d6508c65173bb7733c83a3c0a9033fcb5dcd5`.

## Сборка и выполнение на Windows

**91 host + 24 core + 9 panel tests: 124 passed, 0 failed.**
Дополнительно прошли Python release-policy tests, PowerShell contracts/AST,
fixture protocol и проверка сборщика ресурсов на собственном процессе.

Собраны host, Panel, portable ZIP и Setup для x86_64-pc-windows-msvc.
[Независимая сверка скачанного пакета](artifact-validation-initial.json) подтвердила
все пять [контрольных сумм](SHA256SUMS-initial.txt), четыре hash/size из
[provenance](release-provenance-initial.json) и все 806 файлов внутри ZIP
(805 payload + manifest). SBOM содержит 441 компонент. В поставке два EXE;
экспериментальный video crate не включён.

Два upstream-notice исключения, mac 0.1.1 и seahash 4.1.0, явно сохранены
в комплекте. Отсутствующие copyright notices не были заменены выдуманными
именами и годами. Signing в этом прогоне — `unsigned`.

## Установка и восстановление

[Полный результат lifecycle](lifecycle-initial.json).

| Сценарий | Наблюдавшийся результат |
|---|---|
| Чистая установка | 806 файлов совпали с общим payload; DisplayVersion 2.8.3, shortcut и предпочтения корректны |
| Repair после удаления Panel.exe | Панель восстановлена; повторно совпали все 806 файлов; настройки сохранены |
| Незавершённое legacy recovery | Настоящий helper вернул ошибку, Inno завершился с кодом 1 до удаления файлов; registration, shortcut, настройки и повторный запуск uninstaller сохранены |
| Обычное удаление после снятия только fixture key | Программа, регистрация и shortcut удалены; предпочтения сохранены; перезагрузка не потребовалась |

Негативный log содержит остановку `CurUninstallStepChanged` через `EAbort`;
операций удаления payload в нём нет. В окончательном удалении временный код
каталога 145 был разрешён повтором Inno; финальный результат — успешное удаление.
Это не является проверкой A/B update/rollback, cancel, disk-full, Explorer restart
или прошивки HONOR. Полный список незапущенного сохранён в JSON.

## Native UI и просмотр изображений

[Результат настоящего Panel.exe](panel-initial.json): шесть разделов, 860×680,
Windows light theme, русские подписи fixture. В каждом случае получены IPC ответы,
обновление внешнего состояния и небелый кадр. Процессы закрылись после WM_CLOSE;
отдельные provider status records подтвердили exit code 0 для всех шести окон.

PNG просмотрены: видны заголовки, навигация, pin/close, основные controls,
синтетическое уведомление, процент батареи и disabled state. Полноценная
доступность с Narrator, управление с клавиатуры на рабочем столе, mixed DPI,
языки English/中文 и реальные taskbar/monitor configurations этим просмотром
не подтверждены. Один кадр мощности попал в конечную анимацию цифр; это не
доказательство испорченного значения или бесконечной перерисовки.

## Ошибка первичного измерителя CPU

**CPU percentages из первого пятисекундного замера не используются.**
Проверка raw CSV обнаружила, что PowerShell выбирает целочисленный overload
`Math.Max(0, doubleDelta)` и округляет CPU time: например, 0.6 превращалось в 1.
Это отдельно воспроизведено в PowerShell 7.7. Исправление использует 0.0,
сохраняет дробные total/delta/interval и вычисляет среднее с учётом длительности.
Production math проверяется отдельным regression script.

В исходном коде панели не найден подтверждённый infinite redraw: GPUI animations
однократные, неизменившиеся switches рисуются без анимации, timestamp сам по себе
не вызывает notify. Power fixture меняет мощность с −8.7 до 18.5 Вт; smoothing
может продолжаться около девяти секунд. Поэтому новый замер увеличен до 15 секунд
с дополнительным прогревом, а PNG снимается после него. Финальные CSV и их выводы
приведены ниже по фактически завершённому повторному прогону.

## Повторная проверка с исправленным измерителем

- Source head: `1e11a17a307fc1be5cb55f2f3b8cab07baef1f12`.
- Фактический PR merge commit: `fda352e0240d9cbd982bb269d92c1025b3c56eae`.
- Git tree обоих коммитов: `f994c3c556dbfc0b6fb4b1205c48fc306c3a85f1`.
- [Windows workflow 47638150179](https://github.com/TheToxicFactory/GrandHonor/actions/runs/47638150179): все обязательные jobs успешны; release job пропущен.
- QA artifact ID `15983431738`, SHA256 ZIP: `d323a80084bd26fb3f9cacc8aefab7b7bc41bbc36bee75db82182dc2cc63a4d6`.
- Candidate artifact ID `15982983129`, SHA256 ZIP: `6a92859469687026c7d7ae0db21217d01bdb25d5b311bd7d7111a204cfb609e5`.

Снова прошли **91 host + 24 core + 9 panel tests**, release contracts,
focused regression дробного CPU-времени, collector selfcheck, общий payload,
Setup, четыре lifecycle cases и finalization. Исходники приложения относительно
первой полной контрольной точки не менялись; изменены QA scripts и их CI gate.
Повторная сборка имеет собственные хеши, они не приравниваются к предыдущим.

Исходные результаты: [Panel](panel-result.json), [lifecycle](lifecycle-result.json),
[audit](dependency-audit.json), [provenance](release-provenance.json),
[SHA256SUMS](SHA256SUMS.txt), [независимая сверка артефактов](artifact-validation.json).
В повторном audit — та же база RustSec, 0 vulnerability matches,
11 точных временных informational exceptions, 0 блокирующих находок.

### Настоящие окна и завершение процессов

Panel SHA256: `0a5d1fa8017010892dbf54e966b83afb9ba689fcc107c7b7b9d0197b28ef58da`.
Новый протокол требует фактический `panelExitCode: 0`, полученный от создавшего
процесс provider; все шесть окон удовлетворили этому условию. Кадры сняты после
15-секундного сбора, просмотрены и перенесены в README/guide:
[питание](../../images/fixture-battery.png), [экран](../../images/fixture-display.png),
[клавиатура](../../images/fixture-keyboard.png), [тачпад](../../images/fixture-touchpad.png),
[драйверы](../../images/fixture-drivers.png), [система](../../images/fixture-settings.png).
В кадре питания значение завершило переход до синтетических 18.5 Вт.

### CPU и память: короткое наблюдение в CI

Среда: Windows NT 10.0.26100.0, четыре logical processors, PowerShell 7.6.10.
Для каждого окна после дополнительного двухсекундного прогрева выполнено
примерно 15 секунд измерений. CPU ниже — доля всей четырёхпроцессорной VM;
100% означало бы занятость всех её logical processors.

| Раздел | CPU, весь интервал | CPU, поздняя часть | Максимум working set, MiB | Максимум private bytes, MiB |
|---|---:|---:|---:|---:|
| Питание | 5.7343% | 0.1932% | 45.56 | 39.20 |
| Экран | 0.1033% | 0.1292% | 41.88 | 29.41 |
| Клавиатура | 0.0777% | 0.0648% | 42.11 | 30.42 |
| Тачпад | 0.0000% | 0.0000% | 41.69 | 30.53 |
| Драйверы | 0.0776% | 0.0646% | 41.12 | 29.28 |
| Система | 0.0259% | 0.0647% | 42.34 | 29.56 |

Средние взвешены по фактическим интервалам. «Поздняя часть» — строки CSV
с `Seconds >= 10`, примерно последние 5–6 секунд, включая интервал перед
первой такой строкой. Формула и машиночитаемые результаты сохранены в
[resource-comparison.json](resource-comparison.json). Исходные CSV и summary:
[питание](resources-battery/samples.csv), [экран](resources-display/samples.csv),
[клавиатура](resources-keyboard/samples.csv), [тачпад](resources-touchpad/samples.csv),
[драйверы](resources-drivers/samples.csv), [система](resources-settings/samples.csv).

Высокая первая часть окна питания совпадает с конечным изменением данных и
анимацией; поздняя часть значительно ниже. Это наблюдение не доказывает
конкретную долю затрат GPUI, GPU или software rendering: отдельного профиля
backend не получено. Нулевая измеренная CPU-дельта также не означает абсолютного
отсутствия работы. Изменения handles 0…4 и threads 0…2 на столь коротком отрезке
не позволяют ни установить, ни исключить утечку.

Эти результаты относятся только к настоящему процессу Panel с synthetic
provider на CI VM. Они не являются измерением host, расхода батареи, GPU,
Modern Standby или длительной работы на HONOR. Для них сохранена отдельная
[матрица приёмки](../../testing.md).

## Проверка запуска сборки из внешнего каталога

После этих двух прогонов общий payload builder получил scoped working directory:
Cargo и rustup выполняются из корня checkout, исходный CWD восстанавливается
через `finally`. Локальные PowerShell contracts проверили успех и исключение.
Workflow теперь вызывает `build.ps1` абсолютным путём из `RUNNER_TEMP`.
Нативная сборка из внешнего CWD прошла в
[run 47640172943](https://github.com/TheToxicFactory/GrandHonor/actions/runs/47640172943),
source head `2f38c49967d5713bbb816bb241b3445c0694422d`, PR merge
`76c60d9b389c1d208b19f675ac084fef63d6785a`, общий tree
`74a2146ed416770d33c29c6ac0aa3b9f3a890774`. В том же run прошли native tests,
six-tab panel smoke и lifecycle. Результаты скачанных пакетов выше остаются
привязаны к собственным предыдущим commits/digests.

Последующий независимый UI review выявил коллизию одноимённых страниц устройств
и смену focus identity при подтверждении удаления app profile. Исправление
переводит navigation paths на semantic keys, сохраняет ID ресурса до построения
дочерних команд и обрезает устаревшие пути до существующего родителя.
Три новые core regressions и два host builder tests проверяют реальные helpers.
Локально прошли core 27/27 и host Windows-target `--tests` type-check.
Полная нативная проверка этого последующего UI diff относится к отдельному run,
точный результат которого сохраняется в PR; прежние run IDs её не подменяют.
