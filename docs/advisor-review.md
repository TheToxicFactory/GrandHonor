# Advisor: проверка реализации стабилизации GrandHonor

**Дата:** 6 декабря 2026 года. **Основа:** 2.8.2,
`0ff0d429927313a1283fc261f329621db7d90884`. **Проверенная интегрированная
контрольная точка:** `7aea859cd10a9dccaf494f7ecc8959cc2f923ab1`, кандидат 2.8.3.
Она включает follow-up `9c2e6452f9c669e6a433dce318e317867bb60634`
о восстановлении при запуске и неизвестном состоянии батареи Windows, а также
`906cb59685e19d1750211d772bef7c2a71fcb32d` о целостности settings cache
(интегрирован как `840f525`).

Это проверка конкретных изменений и их взаимодействия, а не утверждение, что
исчерпаны все дефекты проекта. Advisor независимо проверял изменения владельцев
hardware/state и delivery, а исправления идентичности и recovery UI вносил сам.
Для этих UI изменений независимыми следующими проверками остаются интеграционный
review, обязательная Windows сборка и desktop acceptance.

**Вывод по исходному коду:** перечисленные ниже замечания получили адресные
исправления. Отказы больше не должны превращаться в успех только потому, что
сохранён выбранный пункт интерфейса или завершился один из процессов установщика.
Окончательный Windows run, визуальная проверка и аппаратная приёмка на момент
этого checkpoint ещё не завершены. Этот документ не разрешает выпуск и не
заменяет точный статус в [трекере 43 задач](stabilization.ru.md).

## Замечания, закрытые в реализации

| Область | Подтверждённый сбой до исправления | Что проверено в текущем коде |
|---|---|---|
| Старый render и новая таблица команд | Callback сохранял числовой command, но при отправке брал generation/revision уже новой snapshot. Вставленный пункт мог перенаправить старое нажатие. | Callback сохраняет semantic key; непосредственно перед отправкой он разрешается в текущую единственную доступную команду. Отсутствующий, неоднозначный или disabled control отклоняется. Сам host дополнительно проверяет generation и revision. |
| Отложенный slider | Очередь хранила индекс шага; изменение списка значений могло изменить смысл ожидающего движения. | Slider хранит ключ значения и владельца. Соседние движения одного slider объединяются, остальные команды сохраняют порядок. Test покрывает вставку нового значения и перенумерацию команд. |
| Фокус и подтверждение | Индексы элементов менялись после live insert; подпись rollback менялась после первого нажатия. Удерживаемый Enter/Space мог дать несколько активаций. | IDs основных controls основаны на semantic keys. Rollback key включает версию, но не стадию подтверждения. Повтор клавиши не считается новым нажатием кнопки; arrow repeat slider сохранён. Confirmation lock при ошибке не разрешает действие. |
| Недостоверная charge UI | Restore-pending отображался как активная подтверждённая зарядка до 100%. | Pending имеет отдельную подпись и адресный retry. Запрошенный профиль подписан как запрос, а Windows/CPU/HONOR результаты и recovery ошибки показаны отдельно. |
| Начало разовой зарядки | При частичном EC отказе намерение восстановить лимит сохранялось только после эффекта; отказ этой записи оставлял неверное состояние. | Сначала durable restore-pending, затем firmware write и fresh threshold readback, затем charging. Ошибка prepare не допускает эффекта; ошибка эффекта/commit сохраняет pending. |
| Микрофонный LED | Старый асинхронный callback мог прочитать mute раньше нового события, а записать LED позже него. | Общий gate сериализует aggregate read и LED write для callback, toggle и sync. Частичный mute/unmute сохраняет направление повтора. Unknown не приравнивается к «все микрофоны заглушены». |
| CPU retry | Неудачный initial apply мог больше не повторяться при прохладном CPU. Неудачный cap с неподтверждённым эффектом терял cleanup при смене источника. | Worker хранит отдельные applied/cap-pending состояния. Initial apply повторяется через существующий двухсекундный worker; pending cap учитывается при source switch. APPLIED.cpu обновляется только для совпадающих profile/source/scheme. |
| CPU ownership | Baseline сам по себе разрешал восстановление поверх более поздней внешней настройки; legacy cap вообще не хранил GUID схемы. | Новые записи содержат scheme/setting/AC-DC и applied/previous. Restore проверяет ownership. Thermal меняет только MAX_STATE/BOOST, а не весь набор строк. Неидентифицируемый legacy сохраняется для явного решения. |
| Очистка recovery metadata | Очистка ownership раньше отдельной записи originals могла превратить уже обработанное внешнее изменение в неизвестный legacy после отказа второго commit. | Released marker сохраняется до очистки originals и удаляется последним. Prepared/active orphan records не выбрасываются как завершённые. Pure finish-release tests покрывают отказ на каждой стадии. |
| Повтор при запуске | В legacy режиме Keep/Keep не запускал CPU restore даже при оставшемся failed owned journal. Неизвестный процент батареи мог пропустить сохранённый charge restore. | Follow-up `9c2e645` вызывает current-intent CPU apply и при Keep/Keep; пустой журнал не вызывает аппаратных записей. Pending charge восстанавливается независимо от наличия процента Windows. |
| Удаление приложения | Nonzero cleanup helper лишь записывался в log; uninstaller продолжал удалять executable, а optional wipe мог удалить retained journal. | Проверенный helper обязан завершиться успешно до удаления payload. Ошибка останавливает uninstall; wipe дополнительно закрыт флагом успешного recovery. Добавлен отдельный negative lifecycle case с искусственным legacy record. |
| Публикация rollback backup | Между переименованиями rollback → previous и preparing → rollback канонический backup отсутствовал. | Startup/lookup восстанавливает complete protected previous/preparing при отсутствии canonical directory. Prepared metadata и version записываются до публикации каталога. |
| Rollback metadata | Некорректный snapshot мог быть выявлен уже после начала замены executable. | Размер JSON ограничен; version, registry names/types/data, duplicates и shortcut header/size проверяются до копирования. Restore получает уже разобранный snapshot и не перечитывает его после изменения файлов. |
| Runtime preferences | Case-sensitive исключение runtime names не соответствовало case-insensitive Windows registry mirror. | `83e1e0f` исключает aliases без учёта регистра. Negative import case включает lowercase и uppercase варианты recovery keys. |
| Settings cache и migration | Чтение отсутствующего файла могло публиковать registry snapshot вне writer lock; старый cache мог затереть journal другого процесса. Повреждённый файл восстанавливался из потенциально устаревшей registry копии. | `906cb59` делает load read-only, блокирует writes при существующем unreadable файле и разрешает migration только для NotFound. Каждый setter перечитывает состояние под process mutex; mutex удерживается до завершения mirror. Два regressions проверяют сохранение invalid файла и отсутствие публикации при read. |

Основные реализации и regressions:
[UI state](../crates/core/src/ui_state.rs),
[panel callbacks](../ui/src/main.rs),
[menu and identity tests](../crates/host/src/menu_builder.rs),
[thermal worker](../crates/host/src/hw/thermal_worker.rs),
[CPU ownership](../crates/host/src/hw/cpu_ownership.rs),
[CPU adapter](../crates/host/src/hw/cpu_profile.rs),
[charge policy](../crates/host/src/hw/charge_policy.rs),
[audio](../crates/host/src/hw/audio.rs),
[updater](../crates/host/src/updater.rs),
[registration](../crates/host/src/updater/registration.rs),
[installer](../installer/GrandHonor.iss).

**Завершающая проверка malformed settings:** follow-up `297855b`
(интегрирован как `0d9a7c6`) заменил `filter_map` на разбор всего набора с отказом
при любом неподдерживаемом типе значения. Regression включает array/object/null,
bool, отрицательное и выходящее за u32 число. Journal loaders используют
`get_checked`, который отличает отсутствие записи от ошибки в одном cache snapshot;
uninstall проверяет читаемость settings до cleanup. Интеграционный review этого
patch выполнен; Windows выполнение новых tests учитывается отдельно в трекере.

## Recovery: что подтверждено и где проходит граница

В [Saver journal](../crates/host/src/hw/saver_journal.rs) проверены persist-before-effect,
оригинал на конкретный ресурс, failed/missing-device retention и сравнение с
собственным applied value. При повторном входе baseline не переснимается с уже
изменённого значения. Wi-Fi с первоначально отсутствовавшим optional value
восстанавливается удалением этого value. Ошибка сохранения clear не выдаётся за
полное завершение восстановления.

В [HDR policy](../crates/host/src/hw/hdr_policy.rs) и
[Windows adapter](../crates/host/src/hw/display_hdr.rs) отдельно проверены ручной
запрос, автоматический сценарий, Saver, original monitor identity и промежуточный
previous value. Непригодный recovery record не превращается в пустой исправный
журнал. Отсутствующий исходный монитор сохраняет ожидающее восстановление.

Общий retry в UI повторяет **актуальное намерение** через существующий worker.
Он не вызывает startup/uninstall `recover_pending` прямо из кнопки и не выполняет
безусловный сброс всех текущих Saver ресурсов. Charge retry использует свой уже
ограниченный worker. Статус строится из дешёвых сохранённых результатов;
открытие recovery строки не запускает firmware I/O.

Legacy acknowledgement — отдельное подтверждаемое решение. До удаления только
старых unowned записей создаётся durable diagnostic copy в
`%APPDATA%\GrandHonor Recovery`. Текущие аппаратные значения не меняются,
новые prepared/active/released ownership records сохраняются. Startup metadata
scan делает это действие видимым и для неактивной схемы или Keep/Keep.
Ошибка backup/clear остаётся ошибкой. Это безопасное завершение миграции по
решению пользователя, а не доказательство восстановления неизвестного baseline.

В финальном settings follow-up отдельно проверены различие missing/corrupt,
отсутствие записи из read path и последовательность process lock → fresh load →
file commit → registry mirror. Ошибка чтения видна через cached recovery status;
она не превращается в разрешение записать default journal поверх неизвестного.

Последовательность shutdown проверена как остановка новых запросов, завершение
единственного writer и его final restore, затем завершение join. Final restore
внутри worker нельзя описывать как действие, которое начинается после возврата
успешного join. Watchdog не отменяет необходимость durable recovery при зависшей
Windows операции.

## Проверка доставки

Повторно просмотрены protected staging/lease и installer Job Object. В этих
проверенных изменениях не найдено нового пути, удаляющего payload у живого
отслеживаемого child process. Timeout не является завершением установки;
безопасный bootstrapper-child test не подтверждает успешную прошивку BIOS.

В [общем release builder](../tools/release/common.ps1) соблюдён порядок
Panel signing → final Panel hash → host build/sign → Setup/sign → final hashes.
Один payload используется ZIP и Setup. Версия PE генерируется из workspace
version. В [finalize](../tools/release/finalize.py) сверяются payload/ZIP,
required components и audit, связанный с commit, lockfile, policy и сроком
действия. [Publication](../tools/release/publish.ps1) проверяет полный набор
checksums и не заменяет уже опубликованные assets другими байтами.

Сам finalize не распаковывает Setup. Фактическое соответствие установленного
Setup payload обеспечивается обязательным
[lifecycle Assert-Installed](../tools/qa/lifecycle_smoke.ps1). Это разные уровни
доказательства; hash Setup не следует называть проверкой всех его содержимых.

Для SeaHash 4.1.0 [license provenance](../tools/release/upstream-licenses/manifest.json)
явно отмечает отсутствие найденного upstream notice: включены исходная декларация
лицензии/авторы и canonical SPDX text с указанием его происхождения. Copyright
holder и год не выдуманы. Поэтому комплект не следует описывать как содержащий
все оригинальные upstream notices без исключений.

## Фактически выполненные проверки

| Проверка | Наблюдавшийся результат | Что этим не доказано |
|---|---|---|
| `cargo test -p grandhonor-core --locked` в Linux | 24 tests прошли, включая semantic identity и framing; повторный запуск для этого review также успешен | Windows APIs, runtime GUI, firmware |
| Windows MSVC target host check из Linux с настоящим resource compiler | Advisor checkpoints `7b06f8d`, `b35ea44`, `71ed61c` проверены; последний `cargo check -p grandhonor --tests --locked --target x86_64-pc-windows-msvc` успешен с state API `2782456` | Исполнение host tests и окончательная упаковка 2.8.3 |
| Изолированные production pure state modules | В сохранённом логе 28 tests прошли: HDR, charge, Saver, CPU ownership и worker interleavings | Win32 adapters, реальные задержки и подтверждение firmware |
| Поздние изменения Panel | Rust parser успешен; типы GPUI event fields сверены с закреплённым исходным кодом зависимости | Parser не является Windows UI type-check или keyboard/Narrator acceptance |
| Ранний Windows run `47631815456` | На `2892d170163b1c140134475fb28e5d203297dfc2` прошли 61 host + 20 core + 9 panel tests и сборка Setup | Этот run не содержит последующие CPU/Saver/recovery UI/delivery изменения |
| Финальная интегрированная Windows проверка | **На момент документа pending**; точный commit/run записывается в трекере | Нельзя переносить зелёный статус старого run на новый commit |

Cargo target directories для разных worktrees должны быть раздельными. Во время
работы общий target directory дал устаревшие артефакты одноимённого package:
проверка ссылалась на core другой worktree. После обнаружения проверки Advisor
повторены с изолированным target. Такой cache mismatch не учитывался ни как
исправленная ошибка проекта, ни как успешная верификация.

Ссылка на раннюю выполненную Windows проверку:
[run 47631815456](https://github.com/TheToxicFactory/GrandHonor/actions/runs/47631815456).
Последующие результаты должны быть привязаны к собственному commit и digest.

## Сверка документации и незакрытая приёмка

[Architecture](architecture.md), [Testing](testing.md) и
[stabilization tracker](stabilization.ru.md) правильно отделяют source changes,
платформенные tests и физические измерения. В review уточнены CPU final-restore
ordering, фактическое количество повторов, завершение AR-01/UX-03 wiring,
legacy acknowledgement и case-insensitive runtime exclusion. Числа старых
Windows runs относятся только к их контрольным точкам.

Следующие результаты пока нельзя считать полученными:

1. **Финальный Windows gate:** полный host/panel test и build, synthetic native
   Panel smoke, просмотр снимков, clean/repair/refused-uninstall/uninstall для
   точного итогового candidate. Refused-uninstall fixture не выполняет старую
   CPU cap запись; он проверяет сохранение файлов, журнала и пути повтора.
2. **Полная Windows lifecycle matrix:** реальный A→B→rollback→repair, cancel,
   disk-full/partial copy, autostart, Explorer restart и Windows 11 desktop cases.
   Наличие harness и успешная компиляция Inno не закрывают эти строки.
3. **Физический HONOR:** EC thresholds, разные схемы/AC-DC, HDR/внешний монитор,
   микрофоны и LED, disconnect/hotplug, suspend/automatic wake/user wake,
   crash/restart и final restore на записанной модели/BIOS/OS.
4. **Измерения:** exact-candidate CPU/RAM/handles/GPU, Modern Standby/energy,
   sensor comparison и колориметр. CI self-check resource collector не является
   измерением GrandHonor, а математика цветовой матрицы — измерением экрана.
5. **Release credential:** настоящий signing certificate и timestamp service.
   Добавленный signing path не превращает неподписанный candidate в подписанный.

На просмотренной контрольной точке эти ограничения описаны как незавершённые,
а не замаскированы skip или общей отметкой «43 задачи выполнены». Для решения
о выпуске нужны актуальные результаты обязательных gates и явное решение по
оставшимся областям [матрицы приёмки](testing.md). Новые изменения после
указанного checkpoint требуют проверки своего diff; данный review не
распространяет доказательства автоматически на ещё не просмотренный код.
