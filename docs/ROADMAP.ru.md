# GrandHonor — дорожная карта после 2.8.3

**Дата:** 2026-12-06. Основание: [CI 47653674186](https://github.com/TheToxicFactory/GrandHonor/actions/runs/47653674186), [ревью](deep-review-2026-12-06.ru.md). Статусы: DONE (изменение + указанная проверка), BLOCKED (нужен физический HONOR), RESEARCH (контракт ещё не установлен). **DONE в CI не равен физической приёмке.**

| Приоритет | Этап / статус | Критерий окончания |
|---|---|---|
| P0 | База 2.8.3 — DONE (Windows CI) | 160 tests; native UI mouse interactions, resident host, install/repair/uninstall, hash verification |
| P0 | Приёмка на HONOR — BLOCKED | AC/DC, Saver/Balanced/Performance/Maximum, reset, game FPS/frame time, OEM-mode and Windows readbacks, temperature/RPM, wake and rollback |
| P0 | Настоящие PL1/PL2/Tau — RESEARCH/BLOCKED | Сначала только capability/readback и lock bits, затем безопасная, ограниченная, журналируемая запись; DTT conflict check; восстановление на sleep/crash/uninstall |
| P0 | Точность power/temps — BLOCKED | Разделить CPU Package, GPU/DRAM, battery flow, USB-C and verified whole-system AC; сравнить эталон/прибор; неверифицированное не суммировать |
| P1 | SDR/HDR/ICC OLED — BLOCKED | Реальный drag/release без flicker, HDR on/off, 60/120 Hz, внешний монитор и внешняя ICC, полное восстановление при ошибках |
| P1 | Улучшение видео — RESEARCH | Стабильный bridge браузера для разрешённых декодированных кадров + media PTS/audio; сравнение 1× compression restoration, VPL AI artifact removal, then upscaling and VFI |
| P1 | Intel inference — BLOCKED | На B390/NPU измерить 360/480/720/1080, 24/25/29.97/30/60, задержку/энергию и визуальную сохранность; зафиксировать лицензию, вес, хеш |
| P1 | NFC — RESEARCH/BLOCKED | Обнаружение драйвера NTAG0001, только чтение NDEF, backup, проверка RW/lock, запись URL+readback, отдельный Windows touch trigger; без записи до проверки |
| P1 | Долгие ресурсы — BLOCKED | Открыто/скрыто/трей, 100+ циклов, sleep/wake, handles/threads/private RAM, CPU/GPU/energy, A/B |
| P2 | Полная desktop UX — BLOCKED | Win11, несколько DPI/мониторов, верхняя taskbar, RU/EN/ZH, keyboard/Narrator/reduced motion |
| P2 | Release hardening — RESEARCH | Доверенная подпись panel/host/Setup и uninstaller, A→B→A rollback/cancel/fault matrix, полный final provenance |

## Режимы работы без ложных обещаний
- **Экономия/Баланс/Производительность/Максимум** сейчас основаны на Windows power policies + HONOR modes; не выдавать проценты CPU за ватты.
- 358H — 16C/16T; Hyper-Threading отключать нечего. Core parking, EPP и ограничения частот требуют отдельных замеров.
- У CPU/iGPU/NPU есть общий платформенный бюджет; не показывать независимые лимиты ватт без подтверждённых доменов.
- AI видео-эксперимент исключён из релиза; недоступный контент должен воспроизводиться без обхода защиты или ложного статуса VSR.

## Порядок приёмки
1. Зафиксировать модель BIOS/EC, версию ОС, драйверы, AC/DC, brightness/HDR/refresh, ambient и нагрузку.
2. Записать **до → запрос → readback → эффект → восстановление** для каждой настройки. Любую ошибку явно сохранять.
3. Только после этого включать новую запись в firmware/драйвер; никогда не бороться циклом с OEM DTT.
4. На каждом крупном изменении запускать Windows CI, делать независимое source/UI review, обновлять [handoff](CONTINUITY.ru.md) и [changelog](../CHANGELOG.md).
