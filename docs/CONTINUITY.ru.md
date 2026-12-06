# GrandHonor — журнал истории и передача контекста

**Дата:** 2026-12-06. **Репозиторий:** https://github.com/TheToxicFactory/GrandHonor. **Базовый публичный выпуск:** v2.8.2 от 30 ноября 2026 года. **Кандидат:** 2.8.3. Главная ветка проекта — `main`; рабочий PR — [#1](https://github.com/TheToxicFactory/GrandHonor/pull/1).

## Назначение и архитектура
GrandHonor — Windows 11 x64 утилита на Rust, с постоянно работающим host/tray и отдельным GPUI `Panel.exe`. Управляет поддерживаемыми HONOR Fn/OSD/EC-функциями, Windows-политиками питания, зарядкой, OLED/HDR, тачпадом, драйверами и телеметрией. Состав поставки — единый x64 payload, portable ZIP и Inno Setup; отдельный эксперимент AI video в обычный пакет не включён. Не заменяет драйверы HONOR, HONOR Share и весь OEM стек.

## Хронология проверок
| Дата / checkpoint | Событие | Доказательство |
|---|---|---|
| 2026-11-30, v2.8.2 | Последняя предшествующая публичная версия | [Release](https://github.com/TheToxicFactory/GrandHonor/releases/tag/v2.8.2) |
| 2026-12-06, база 0ff0d429 | Начало плана из 43 пунктов по восстановлению и стабилизации | [План](stabilization.ru.md) |
| 2026-12-06, e2f946d | Стабилизация recovery, UI identity, ZIP/Setup, 129 native tests + lifecycle | [Windows 47641624206](https://github.com/TheToxicFactory/GrandHonor/actions/runs/47641624206) |
| 2026-12-06, a095c1b | Расширенное ревью power/UI/video/NFC; 160 unit tests | [Первый прогон 47651818008](https://github.com/TheToxicFactory/GrandHonor/actions/runs/47651818008) — FAIL на блокировке JSON-файла тестового стенда; **не считать прошедшим** |
| 2026-12-06, 999178d, aa6d15e | Исправление sharing/atomic fixture и ожидания свежей геометрии, повторная приёмка | [Windows 47653674186](https://github.com/TheToxicFactory/GrandHonor/actions/runs/47653674186) — PASS, 160 native tests, GUI, host, lifecycle, audit, finalization |

**Зафиксированный исходный head успешно проверенного кандидата:** `aa6d15e140fa4a1c3aac058abe650ee161c9ad3c`; Git tree `1472bb110b1fb1b1b33c1c5d44f0553ebe87d380`. PR merge checkout `0acc25461756b052283f1bdd5f84908ba24b8e9c` имеет то же дерево. Публикация новых коммитов документации, merge или tag требует новой привязки CI к новому SHA, а не приписывания предыдущей сборки.

## Проверенное в 2.8.3
- Обнаружен и устранён программный 80°C cap Maximum. Добавлены CPU classes 0/1/2 и сверка требуемого/фактического режима.
- В трее закрепляются CPU/GPU/RAM %; сохранены действительные fan RPM, исключены фиктивные target. Исправлено устаревшее направление ватт заряд/разряд и независимая обработка missing counters.
- Упрощена вложенная навигация профилей. Для SDR white разделены preview/commit и ICC finalization. Скрытый Panel не опрашивает host и через 15 секунд завершает работу. Отказ от EmptyWorkingSet и непрерывных анимаций телеметрии.
- Защищены recovery journal/восстановление HDR/CPU/зарядки, установщик и rollback, внешние изменения не перезаписываются.
- Видеотракт: исправлена lifetime синхронизация GPU и FFI, но эксперимент не поставляется; Remaster ONNX/OpenVINO проверен на CPU 64×64, FPS на Intel нет.
- NFC: обнаружен официальный HONOR driver/NTAG path, добавлена только read-only диагностика.

## Финальные измерения и поставка
[Windows 47653674186](https://github.com/TheToxicFactory/GrandHonor/actions/runs/47653674186): 118 host + 29 core + 13 panel = **160 tests PASS**; шесть окон UI, мышиные сценарии, native resident host с 0 и 6 tray metrics, lifecycle, **806 payload files**, 441 SBOM components, 0 known vulnerability matches / 11 reviewed maintenance exceptions / 0 blocking. Ресурсы 15-секундных VM samples: host 18.87 МиБ без метрик (CPU below resolution), 19.24 МиБ с 6 (средний 0.103% VM); Power panel 43.94 МиБ / 0.1802% VM. Это **не** замер ноутбука, TDP или длительных утечек.

[Candidate binary artifact](https://github.com/TheToxicFactory/GrandHonor/actions/runs/47653674186/artifacts/15989064753); [QA raw evidence](https://github.com/TheToxicFactory/GrandHonor/actions/runs/47653674186/artifacts/15990211231). Setup SHA256 `4ec69f4e15a4321adcccb1ec00bcfdd6b8bdf1e7707335d18565a8f724c1d1b1`; portable ZIP SHA256 `48dc366b5b8c32761fcbec2590b484ec6aaa0ef6b253e2bd81ce67d4ebd04590`. Оба **unsigned**.

## Реальные блокеры / не обманывать пользователя
- НЕТ прямой записываемой PL1/PL2/Tau в ваттах; только Windows policies/HONOR OEM режим. Нет подтверждённого AC whole-laptop watt sensor. 358H имеет 16C/16T, HT переключатель не нужен.
- НЕТ проверенной на физическом HONOR калибровки CPU/EC temp/RPM/charge, игрового FPS, OLED flicker/HDR и сна.
- НЕТ программируемого NFC URL/события касания. Наличие драйвера НЕ равняется возможности записи.
- НЕТ подтверждённого полноценного браузерного frame bridge/PTS/audio или 30–60/120 fps video restoration на Arc B390; модельный CPU smoke не доказательство.
- НЕТ code-signing certificate и полной A/B rollback/fault acceptance на реальном ноутбуке.

## Как продолжать работу следующему агенту
1. Открыть [PR #1](https://github.com/TheToxicFactory/GrandHonor/pull/1), проверить актуальный HEAD/main/tags/releases и CI. Сначала прочитать [deep-review](deep-review-2026-12-06.ru.md), [power-metrics](power-metrics-review-2026-12-06.md), [UI review](ui-review-2026-12-06.md), [roadmap](ROADMAP.ru.md) и [release procedure](release.md).
2. Перед изменениями сохранить baseline commit, diff, исходные значения firmware/Windows, raw logs. Один владелец изменений hardware; journal before effect, readback after, rollback on failure.
3. Для прямого watt control реализовать только read-only discovery MSR/IGCL/Level Zero/DTT/OEM; не писать неподтверждённые SMI/EC регистры. UI не должен ложно подтверждать PL1/PL2.
4. Для видео сначала доказать декодированный поток + PTS + audio sync, затем сравнить 1× deblocking/deringing/denoise и лишь потом масштаб/VFI на реальном B390; не выдавать OpenVINO CPU smoke за benchmark GPU.
5. NFC: read-only inventory драйвера/ACPI; сохранить NDEF до любых write tests; отдельно установить наличие touch interrupt.
6. Каждая крупная правка: unit + actual Windows CI + UI smoke + ресурсные серии + самостоятельное ревью + обновление HISTORY/ROADMAP/CHANGELOG. Не удалять неудачные checkpoint logs. Релиз и физическая приемка — отдельные состояния.

## Связанные документы
[Версия 2.8.3](releases/v2.8.3.md) · [Тесты](testing.md) · [Стабилизация 43 задач](stabilization.ru.md) · [Видео](research/video-restoration-2026-12-06.ru.md) · [NFC](research/nfc-2026-12-06.ru.md) · [Сборка/выпуск](release.md).
