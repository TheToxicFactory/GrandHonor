# GrandHonor: реализация плана стабилизации

**Дата:** 6 декабря 2026 года. **Основа:** версия 2.8.2, commit
`0ff0d429927313a1283fc261f329621db7d90884`. **Кандидат:** 2.8.3, без публикации
нового тега или выпуска. [Черновик PR №1](https://github.com/TheToxicFactory/GrandHonor/pull/1).

Пользователь поручил выполнить весь план из 43 задач. Здесь учитываются отдельно
изменение кода, реально выполненная проверка и оставшаяся приёмка. «Реализовано»
не означает «проверено на физическом ноутбуке». Установка сертификата, измерения
колориметром и работа с EC/HDR реального HONOR требуют соответствующего стенда.
Неизвестный результат не отмечается успешным.

## Подтверждённые контрольные точки

| Кандидат / среда | Результат | Ограничение |
|---|---|---|
| `9797993c7de42f775964cc9273a24fcaa5c1af0a`, [Windows run 47630717734](https://github.com/TheToxicFactory/GrandHonor/actions/runs/47630717734) | Сборка приложения и Setup; 15 core + 9 panel tests успешно | Первый блок; host tests ещё не входили в этот run |
| `2892d170163b1c140134475fb28e5d203297dfc2`, [Windows run 47631815456](https://github.com/TheToxicFactory/GrandHonor/actions/runs/47631815456) | Сборка приложения и Setup; 61 host + 20 core + 9 panel tests успешно | Не включает последующие Saver/CPU/доставку и окончательные UI fixes |
| `55e332df04e972b45337ca08141cd713325847ac`, [Windows run 47635922380](https://github.com/TheToxicFactory/GrandHonor/actions/runs/47635922380) | **91 host + 24 core + 9 panel: PASS**; общий ZIP/Setup, шесть настоящих окон панели, четыре lifecycle cases, audit и finalization: PASS | Полный [протокол с исходными JSON и хешами](validation/2026-12-06/README.md); первая CPU-серия отвергнута из-за дефекта измерителя |
| `1e11a17a307fc1be5cb55f2f3b8cab07baef1f12`, [Windows run 47638150179](https://github.com/TheToxicFactory/GrandHonor/actions/runs/47638150179) | Повторно **124 tests + build/UI/lifecycle/audit/finalization: PASS**; исправленный CPU collector, 15-секундные CSV, actual panel exit code 0 и просмотр новых шести PNG | Приложение с теми же исходниками; это короткий Panel-only sample на VM, без hardware/energy выводов |
| Интегрированный кандидат, Linux | 24 core tests и fixture self-test; host `--tests` для настоящей Windows MSVC target с компиляцией ресурсов; 28 pure state regressions | Отдельная дополнительная проверка; Windows execution указан выше |
| Документы и стенды | Повторяемые команды, 48 явно незапущенных acceptance cases, синтетический UI и сборщик ресурсов | Шаблон не является результатом тестирования |

Для head `55e332d` CI использовал PR merge `77ebb60438ed7c79534bb099b58ebec7f811672a`
с тем же Git tree. Последующие проверки привязываются к собственному commit и digest.
Изменения scripts измерения проверены повторным прогоном `1e11a17`, старые CPU
percentages не считаются baseline. Последняя CWD правка сборки проверена в run
[47640172943](https://github.com/TheToxicFactory/GrandHonor/actions/runs/47640172943)
с запуском из `RUNNER_TEMP`. Последующий адресный UI follow-up получает
собственную Windows проверку; точный результат сохраняется в PR.
Полные области проверки
описаны в [Testing](testing.md), архитектура — в [Architecture](architecture.md).

## Все 19 исходных исправлений

| ID | Выполненное изменение | Проверка и оставшаяся граница |
|---|---|---|
| GH-01 | EOCD/ZIP64 проверяет минимальную длину, комментарий, диапазоны, переполнения, число дисков и бюджет записей | Core regressions: короткие/усечённые архивы, ложный footer, ZIP64 sentinel/overflow, traversal; реальный import включён в Windows acceptance |
| GH-02 | Один владелец thermal worker, ревизия цели, сериализация с профилем; final restore внутри worker до завершения join | Детерминированные гонки в production worker; аппаратный stop/apply/restore — QA-03 |
| GH-03 | Saver HDR отделён от ручного выбора; baseline и промежуточное состояние сохраняются до эффекта | Переходы Manual/AC/Programs/Saver, отказ/повтор и смена monitor identity; реальный HDR — QA-03 |
| GH-04 | Saver хранит GUID схемы, AC/DC и идентификаторы устройств | Pure journal сценарии разных ресурсов и схем; реальная смена схем — QA-03 |
| GH-05 | Разовая зарядка: idle/charging/restore pending; предпочитаемый лимит без one-off override; ограниченные повторы | Отказ EC и persistence не теряют намерение; реальная прошивка — QA-03 |
| GH-06 | Job Object отслеживает bootstrapper и потомков; тайм-аут сохраняет staging и busy; нет kill-on-close | Настоящий безопасный Windows child-process test прошёл; BIOS не использовался как тестовый пакет |
| GH-07 | Rollback возвращает metadata uninstall/shortcuts; backup swap восстанавливается после прерывания; вход проверяется до копирования | Metadata negative tests и swap crash windows; полный A→B→A→repair — отдельная приёмка |
| GH-08 | Полные/частичные/ошибочные проверки различимы; успешные данные сохраняются; повторяется только отказавший HTTP-запрос | Partial/empty/malformed tests; ручная новая проверка намеренно выполняет новый полный scan |
| GH-09 | Профиль выбирается общим `Profile::from_code`, включая «Максимум» | Проверки enum/routing; реальные Fn/AC/DC — QA-03 |
| GH-10 | Dirty revision + generation, полные изменения отдельно от telemetry; semantic keys для render, queue и navigation; problem devices различаются instance_id | Tests renumbering/ambiguous/disabled/stale/missing revision и настоящий six-tab UI smoke прошли; дополнительные rename/reorder/remove/duplicate-caption regressions относятся к последующему UI follow-up; полное desktop interaction — QA-02 |
| GH-11 | Saver journal сохраняется до write, подтверждает readback, удерживает failed restore; startup/uninstall hooks и stop/join | Pure journal failures/crash/external edits; восстановление на устройстве — QA-03 |
| GH-12 | Все active microphones получают SetMute/GetMute; partial result и направление повтора; unknown не выдаётся за mute | Aggregation/intent tests; USB/Bluetooth/hotplug/LED — QA-03 |
| GH-13 | Host tests обязательны в Windows CI; проверочные tools отслеживаются Git | 91 host tests исполнены на Windows в итоговом code checkpoint |
| GH-14 | Математика цветовой матрицы отделена от SMBIOS capability gate | Математические tests проходят без HONOR; точность экрана — QA-06 |
| GH-15 | Tab/Enter/Space для всех датчиков, pin и help; Menu/Shift+F10; stable focus identity сохраняется при confirmation, включая удаление app profile | Логика/сборка + desktop keyboard/Narrator matrix; Narrator не объявлен проверенным |
| GH-16 | Размер окна ограничен реальной work area, прежний безусловный минимум удалён | DPI 100–300%/края/отрицательные координаты в core; mixed DPI/RDP — desktop acceptance |
| GH-17 | PDH счётчики независимы, учитывают CStatus; временное отсутствие повторяется с паузой | Combinations без RAPL tests; физические значения — QA-06 |
| GH-18 | Общий builder использует собственное расположение и явную x64 target; scoped CWD сохраняет выбор rustup/config | PASS: настоящая Windows сборка из RUNNER_TEMP в run 47640172943, затем native tests/UI/lifecycle |
| GH-19 | Protected staging с shared lease/claim; удаление только завершённой операции, повтор locked cleanup | Lease/locked marker tests; unclaimed handoff и старые немаркированные папки намеренно не удаляются по возрасту |

## Архитектура и удобство

| ID | Реализация / решение | Приёмка |
|---|---|---|
| AR-01 | Контракт resource→baseline→own applied/previous→confirmation→pending restore; durable writes до effects | Saver/HDR/charge/CPU реализованы; last-applied, interrupted-write и released markers проверены pure tests; legacy требует явного решения |
| AR-02 | Ручной профиль внутри app/night — временный override до окончания сценария/смены питания; baseline сохраняется | Код и en/ru/zh guide согласованы; пользовательский переход на устройстве |
| AR-03 | Screen-off продолжает thermal; suspend ставит паузу; пользовательское пробуждение возобновляет, automatic wake — нет | Lifecycle tests; расход Modern Standby ещё не измерен |
| AR-04 | Выделены pure thermal/HDR/charge/Saver policy, UI identity/geometry, registration/staging/installer ownership | Адресное разделение по затронутым обязанностям; без массового несвязанного переезда |
| UX-01 | Процент батареи, питание и режим заряда не вытесняются мощностью адаптера | Synthetic UI + реальная charge policy acceptance |
| UX-02 | Закрепляемая панель, обнаруживаемое действие, фокус существующего окна | Windows focus/close/warm lifecycle matrix |
| UX-03 | «Применённые параметры»: запрос, подтверждение, ошибки/ожидание и безопасный повтор | UI подключён к безопасному current-intent retry; legacy acknowledgement сохраняет копию; реальные отказы — QA-03 |
| UX-04 | Компактная навигация с названиями/подсказками; узкие controls перестраиваются | Языки/темы/keyboard в QA-02 |
| UX-05 | OSD учитывает верхний/нижний/боковой край taskbar и work area | Geometry tests; внешний монитор и реальная верхняя taskbar — QA-02/03 |

## Доставка и документация

| ID | Реализация / решение | Необходимое подтверждение |
|---|---|---|
| REL-01 | Один x64 payload, версия из workspace, генерация ресурсов, ZIP и Setup из одних файлов | PASS: Windows build, ZIP и установленный Setup; 806 файлов сверены после install/repair/refused uninstall |
| REL-02 | SHA256SUMS + provenance; повторная публикация сверяет байты существующих assets | Python contracts; публикация нового релиза не выполнялась |
| REL-03 | cargo-audit 0.23.0, DB revision/raw JSON, точные временные exceptions; pin-project-lite 0.2.19 вместо yanked patch | PASS: 0 vulnerable matches, 11 exact unmaintained exceptions, 0 blockers; срок исключений 2027-01-05 |
| REL-04 | Target-aware SBOM, license inventory/texts и явные pinned upstream exceptions | PASS: 441 компонента, 0 неизвестных missing runtime texts; mac/seahash notices остаются двумя явными upstream follow-ups |
| REL-05 | Optional signing: panel→hash→host→Setup→digests; ошибка настроенного signer блокирует сборку | **Внешнее условие:** реальный certificate/timestamp service; подписанный выпуск не создан |
| DOC-01 | README/guide/FAQ en/ru/zh синхронизированы; lifecycle/ресурсы/SAC/sensors/ручные профили уточнены | Шесть актуальных PNG просмотрены и помечены UI FIXTURE; в guide только OSD image остаётся явно историческим |
| DOC-02 | Build/architecture/testing/release/trust docs и воспроизводимые tools | Проверка команд/локальных ссылок и финальная сверка workflow |
| DOC-03 | Модель/BIOS/OS и историческая заявленная платформа отделены от новой приёмки; описаны drivers, Share, HDR, proxy и данные запросов | Реальная compatibility row требует физического устройства |

## Проверки и отдельный эксперимент

| ID | Сделано в этой работе | Что ещё не доказано |
|---|---|---|
| QA-01 | Required Windows host tests; installer descendant/pipe/filesystem tests; disposable clean install/repair/uninstall harness с hashes/registry/shortcut/settings и отказом удаления при unresolved legacy recovery | Полный A/B update/auto/manual rollback, cancel/disk-full/partial copy, Explorer/autostart в Windows 11 VM |
| QA-02 | Real Panel.exe + явно synthetic provider, six-tab capture/IPC/close runner | PASS: native run и просмотр шести PNG; Narrator/high contrast/все языки/DPI на Windows 11 ещё требуют отдельной приёмки |
| QA-03 | Полная матрица оборудования, before/applied/restored record | **Внешнее условие:** физический HONOR с EC, дисплеем, аудио и периферией |
| QA-04 | Read-only PID-bound CPU/RAM/handles/threads collector, CSV/JSON; методика open/hidden/exited/cycles | PASS: исправленный CPU regression и 15-секундные Panel samples, raw CSV сохранены; первичная CPU-серия отвергнута; host/GPU/длительные cycles и Modern Standby/energy требуют отдельного стенда |
| QA-05 | Целевой review IPC, paths/downloads/staging/rollback; bounded frames/import, negative tests | Не является полным pentest; дополнительные Windows reparse/TOCTOU cases перечислены |
| QA-06 | Разделены физические величины/доступность; математика цветового преобразования тестируется отдельно | **Внешнее условие:** реальные sensors/driver и колориметр для заявлений о точности |
| EXP-01 | Старый video crate исключён из default build/payload; RAII закрывает VPL initialization failures | Windows-target compile-check успешно выполнен; глобальные VSR/VFI/NPU не объявляются новой функцией |

## Решения, которые нельзя скрыть отметкой «готово»

1. Новый журнал не может восстановить идентификатор ресурса, которого не было в
   старом формате. Такие legacy записи сохраняются; явное решение пользователя
   «оставить текущие настройки» должно быть отдельно от автоматического восстановления.
2. Установка реального BIOS не выполнялась. Тест дочернего процесса подтверждает
   только сохранение файлов и времени жизни безопасного тестового установщика.
3. Неподписанный кандидат не становится подписанным от наличия signing script.
4. Локальные type-checks, synthetic screenshots и green CI не заменяют измерений
   экрана, зарядки, сна и firmware на HONOR.
5. Ни новый тег, ни release, ни merge этого PR в ходе стабилизации не выполнялись.

Исправления и дополнительные замечания описаны в [Advisor review](advisor-review.md),
выполненные Windows сценарии — в [протоколе](validation/2026-12-06/README.md).
Аппаратные строки остаются открытыми до получения протокола и исходных измерений.

## Итог глубокого ревью 6 декабря 2026 года

На следующем этапе после исходных 43 задач проведены три независимых направления ревью: Windows/питание/телеметрия, UI/HDR/жизненный цикл, видео/NFC/исследование. Подробные результаты: [deep-review](deep-review-2026-12-06.ru.md), [power-metrics](power-metrics-review-2026-12-06.md), [UI inventory](ui-review-2026-12-06.md).

Контрольная точка `aa6d15e140fa4a1c3aac058abe650ee161c9ad3c`: [Windows CI 47653674186](https://github.com/TheToxicFactory/GrandHonor/actions/runs/47653674186) — **PASS**, 160 нативных тестов (118 host + 29 core + 13 panel). Проверены реальные процессы панели и хоста с синтетическими UI-данными, мышиные сценарии, установка/repair/отказ удаления при долге восстановления/удаление, 806 файлов поставки и аудит зависимостей. Предыдущий ошибочный smoke [47651818008](https://github.com/TheToxicFactory/GrandHonor/actions/runs/47651818008) сохранён как FAIL; ошибка гонки файла стенда исправлена и повтор проверен успешно.

Выполнены: убран дополнительный 80°C cap «Максимума», расширены Windows CPU class 0/1/2, разграничены подтверждённые состояния, добавлены CPU/GPU/RAM в трей, убраны неподтверждённые target RPM, исправлены знак текущих ватт и фильтрация некорректных метрик, оптимизирован скрытый UI и жест SDR, исправлены жизненный цикл ICC и GPU кадров эксперимента. NFC — только безопасная диагностика.

**НЕ ЗАКРЫТО:** физическая приёмка HONOR, честный PL1/PL2/Tau в ваттах, измеритель полной мощности ноутбука на AC, NDEF запись/событие NFC, реальный браузерный VSR/VFI, длительные энерготесты и подпись бинарников. Продолжение/приоритеты — [ROADMAP](ROADMAP.ru.md); подробный handoff — [CONTINUITY](CONTINUITY.ru.md). Версия 2.8.3 может быть опубликована только с явными ограничениями; завершение CI не означает завершения аппаратной приёмки.
