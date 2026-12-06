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
| Интегрированное дерево после `5aa4517`, Linux | 24 core tests и protocol self-test fixture успешно; host `--tests` проверен для настоящей Windows MSVC target с компиляцией ресурсов | Это type-check host, а не выполнение Windows-кода |
| Документы и стенды | Повторяемые команды, 48 явно незапущенных acceptance cases, синтетический UI и сборщик ресурсов | Шаблон не является результатом тестирования |

Финальный Windows run должен проверять точный итоговый commit. Старый зелёный run
не переносится автоматически на более поздние изменения. Полные области проверки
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
| GH-10 | Dirty revision + generation, полные изменения отдельно от telemetry, semantic identity для render и queue, сохранение страницы/прокрутки | Tests renumbering/ambiguous/disabled/stale/missing revision; настоящий UI smoke ещё требует финального run |
| GH-11 | Saver journal сохраняется до write, подтверждает readback, удерживает failed restore; startup/uninstall hooks и stop/join | Pure journal failures/crash/external edits; восстановление на устройстве — QA-03 |
| GH-12 | Все active microphones получают SetMute/GetMute; partial result и направление повтора; unknown не выдаётся за mute | Aggregation/intent tests; USB/Bluetooth/hotplug/LED — QA-03 |
| GH-13 | Host tests обязательны в Windows CI; проверочные tools отслеживаются Git | 61 host tests уже исполнены на Windows; новые tests требуют итогового run |
| GH-14 | Математика цветовой матрицы отделена от SMBIOS capability gate | Математические tests проходят без HONOR; точность экрана — QA-06 |
| GH-15 | Tab/Enter/Space для всех датчиков, pin и help; Menu/Shift+F10 и стабильный focus identity | Логика/сборка + desktop keyboard/Narrator matrix; Narrator не объявлен проверенным |
| GH-16 | Размер окна ограничен реальной work area, прежний безусловный минимум удалён | DPI 100–300%/края/отрицательные координаты в core; mixed DPI/RDP — desktop acceptance |
| GH-17 | PDH счётчики независимы, учитывают CStatus; временное отсутствие повторяется с паузой | Combinations без RAPL tests; физические значения — QA-06 |
| GH-18 | Общий builder использует собственное расположение и явную x64 target | PowerShell contracts/запуск из другого CWD; итоговая Windows упаковка |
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
| REL-01 | Один x64 payload, версия из workspace, генерация ресурсов, ZIP и Setup из одних файлов | Финальная Windows сборка/побайтовая сверка установленного payload |
| REL-02 | SHA256SUMS + provenance; повторная публикация сверяет байты существующих assets | Python contracts; публикация нового релиза не выполнялась |
| REL-03 | cargo-audit 0.23.0, DB revision/raw JSON, точные временные exceptions; pin-project-lite 0.2.19 вместо yanked patch | Аудит: 0 vulnerability matches, 11 unmaintained, не 11 уязвимостей; финальный CI gate |
| REL-04 | Target-aware SBOM, license inventory/texts и явные pinned upstream exceptions | License/provenance checks; комплект проверяется в ZIP/Setup |
| REL-05 | Optional signing: panel→hash→host→Setup→digests; ошибка настроенного signer блокирует сборку | **Внешнее условие:** реальный certificate/timestamp service; подписанный выпуск не создан |
| DOC-01 | README/guide/FAQ en/ru/zh синхронизированы; lifecycle/ресурсы/SAC/sensors/ручные профили уточнены | Старые PNG явно названы историческими; заменить на просмотренные снимки точного candidate после UI run |
| DOC-02 | Build/architecture/testing/release/trust docs и воспроизводимые tools | Проверка команд/локальных ссылок и финальная сверка workflow |
| DOC-03 | Модель/BIOS/OS и историческая заявленная платформа отделены от новой приёмки; описаны drivers, Share, HDR, proxy и данные запросов | Реальная compatibility row требует физического устройства |

## Проверки и отдельный эксперимент

| ID | Сделано в этой работе | Что ещё не доказано |
|---|---|---|
| QA-01 | Required Windows host tests; installer descendant/pipe/filesystem tests; disposable clean install/repair/uninstall harness с hashes/registry/shortcut/settings и отказом удаления при unresolved legacy recovery | Полный A/B update/auto/manual rollback, cancel/disk-full/partial copy, Explorer/autostart в Windows 11 VM |
| QA-02 | Real Panel.exe + явно synthetic provider, six-tab capture/IPC/close runner | Финальный GUI run, визуальный просмотр; Narrator/high contrast/языки/DPI на Windows 11 |
| QA-03 | Полная матрица оборудования, before/applied/restored record | **Внешнее условие:** физический HONOR с EC, дисплеем, аудио и периферией |
| QA-04 | Read-only PID-bound CPU/RAM/handles/threads collector, CSV/JSON; методика open/hidden/exited/cycles | Реальные числа exact candidate, GPU allocation и Modern Standby/energy на ноутбуке |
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

После финального run этот файл обновляется точным commit, числами тестов, результатом
UI/lifecycle и замечаниями независимого Advisor. Закрывать аппаратные строки без
протокола и исходных измерений нельзя.
