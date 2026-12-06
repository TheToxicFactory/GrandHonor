#!/usr/bin/env python3
"""Run the real GrandHonor.Panel.exe with clearly marked synthetic state.

No GrandHonor host, drivers, firmware, network or installation is used.
All six sections contain representative controls; the fixture renumbers action
IDs on every snapshot, simulates a delayed job, external state changes and errors.

Windows: python tools/qa/panel_fixture.py --panel dist/GrandHonor/GrandHonor.Panel.exe
Linux:   same command plus --wine /path/to/wine (a working Wine GUI is required)
Protocol: --respond reads numeric/JSON requests and writes one JSON reply per line.
Inspection: --dump outputs a snapshot; --self-test checks the fixture protocol.
Use --response-delay-ms 800 while exercising fast clicks and slider changes.
This verifies UI/protocol behavior only; it is not hardware evidence.
"""

import argparse
import errno
import json
import os
from pathlib import Path
import subprocess
import sys
import time
import traceback

TELEMETRY = 4294967295
UPDATE = TELEMETRY - 1
FIXTURE_NOTICE = 'UI FIXTURE · Тестовые данные. Работа оборудования не проверяется.'
revision = 1
generation = 0
cached = None
notice = None
external_at = None
external_done = False
request_count = 0
response_delay = 0
last_response = ''
state = {
    'mode': 1, 'charge': 0, 'smart': True, 'once': False, 'notifications': True,
    'osd': True, 'startup': False, 'automatic': True, 'refresh': 1,
    'hdr': False, 'gamma': False, 'filter': 0, 'clarity': 0, 'warmth': 4,
    'brightness': 65, 'backlight': 1, 'schedule': False, 'haptic': 1,
    'edge_brightness': True, 'edge_volume': True, 'scrub': False,
    'pin_cpu_temp': False, 'pin_battery_temp': False, 'pin_fans': False,
    'pin_cpu_load': False, 'pin_gpu_load': False, 'pin_ram_load': False,
    'sdr_white': 200,
    'ac': False, 'percent': 72,
}
commands = {}
command_ids = {}
job_until = 0.0
job_result = ''
action_count = 0
slider_events = []
diagnostic_log = None


def write_json_atomic(path, payload):
    """Publish a whole status, tolerating a short Windows reader/antivirus share lock."""
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_suffix(path.suffix + '.tmp')
    temporary.write_text(json.dumps(payload, ensure_ascii=False), encoding='utf-8')
    for attempt in range(10):
        try:
            temporary.replace(path)
            return
        except OSError as error:
            sharing = getattr(error, 'winerror', None) in (5, 32, 33) or error.errno in (errno.EACCES, errno.EPERM)
            if not sharing or attempt == 9:
                raise
            time.sleep(0.02)


def command(key, action):
    if key not in command_ids:
        command_ids[key] = generation * 1000 + len(command_ids) + 1
    result = command_ids[key]
    commands[result] = action
    return result


def item(text, kind=None, children=None, command_id=None, help=None, selected=False, badge=None, disabled=False):
    return {'key': next((f'fixture:{key}' for key, value in command_ids.items() if value == command_id), ''),
            'text': text, 'help': help, 'badge': badge, 'command': command_id,
            'selected': selected, 'children': children, 'kind': kind, 'disabled': disabled}


def heading(text, help=None):
    return item(text, help=help)


def switch(key, text, help=None, disabled=False):
    return item(text, 'switch', command_id=None if disabled else command(key, lambda: state.update({key: not state[key]})),
                selected=state[key], help=help, disabled=disabled)


def segment(key, labels):
    return item('', 'segment', children=[
        item(label, 'pill', command_id=command(f'{key}/{index}', lambda value=index: state.update({key: value})), selected=state[key] == index)
        for index, label in enumerate(labels)
    ])


def slider(key, minimum, maximum, first, last, step=1, live=False):
    result = item('', 'slider-live' if live else 'slider', badge=f"{state[key]} нит" if live else None, children=[
        item(first if value == minimum else last if value == maximum else '',
             command_id=command(f'{key}/{value}', lambda value=value: state.update({key: value})), selected=state[key] == value,
             badge=f'{value} нит' if live else None)
        for value in range(minimum, maximum + 1, step)
    ])
    result['key'] = f'fixture:slider/{key}'
    return result


def page(text, children, help=None, badge=None, kind='collection'):
    result = item(text, kind, children=children, help=help, badge=badge)
    result['key'] = f'fixture:page/{text}'
    return result


def action(key, text, help=None, kind='card', disabled=False):
    return item(text, kind, command_id=None if disabled else command(key, lambda: None), help=help, disabled=disabled)


def begin_job():
    global job_until, job_result
    job_until = time.monotonic() + 2.5
    job_result = 'Тестовая проверка завершена. Реальные драйверы и устройства не проверялись.'


def telemetry():
    return {
        'sampledTicks': int((time.time() + 62135596800) * 10000000),
        'modeLabel': ['Экономия', 'Баланс', 'Производительность', 'Максимум'][state['mode']],
        'performanceActive': state['mode'] >= 2, 'hunterActive': False,
        'chargeLabel': 'До 70 %' if state['charge'] == 0 else 'До 100 %',
        'backlightLabel': ['Выкл.', 'Слабая', 'Сильная'][state['backlight']],
        'cpuTemp': 47, 'batteryTemp': 31, 'fan1Rpm': 1800, 'fan1Target': None,
        'fan2Rpm': 1760, 'fan2Target': None, 'powerLabel': 'Тестовые данные',
        'powerWatts': 18.5 if state['ac'] else -8.7, 'batteryPercent': state['percent'], 'acOnline': state['ac'],
        'cpuWatts': 4.2, 'chargerWatts': 65 if state['ac'] else None, 'cpuLoad': 14, 'gpuLoad': 5,
        'npuLoad': 0, 'ramLoad': 41, 'coresWatts': 2.1, 'gpuWatts': 0.5,
        'dramWatts': 0.8, 'cpuMhz': 1650, 'gpuMemoryMb': 1536, 'timeLeftMin': 315,
    }


def snapshot():
    global generation, notice
    generation += 1
    snapshot_notice = notice or (FIXTURE_NOTICE if generation == 1 else None)
    notice = None
    commands.clear()
    command_ids.clear()
    running = time.monotonic() < job_until
    power = [item('', 'metric-pins', children=[
        item(key, 'pin', command_id=command(f'pin_{key}', lambda key=key: state.update({f'pin_{key}': not state[f'pin_{key}']})), selected=state[f'pin_{key}'])
        for key in ['cpu_temp', 'battery_temp', 'fans', 'cpu_load', 'gpu_load', 'ram_load']
    ]), heading('Выбран профиль', ['Экономия', 'Баланс', 'Производительность', 'Максимум'][state['mode']]),
        page('Профиль производительности', [
            item(label, 'profile-choice', command_id=command(f'mode/{index}', lambda value=index: state.update(mode=value)),
                 selected=state['mode'] == index, help=help)
            for index, (label, help) in enumerate([
                ('Экономия', 'Меньше производительность и расход устройств; тестовый профиль.'),
                ('Баланс', 'Повседневная работа; тестовый профиль.'),
                ('Производительность', 'Больше производительность; тестовый профиль.'),
                ('Максимум', 'Максимальный запрос Windows/OEM; ограничения платформы остаются.')])
        ] + [page('Результат и восстановление', [heading('FIXTURE: результат применения'),
            page('Параметры процессора', [heading('Синтетические параметры', 'Не чтение оборудования')])])]),
        page('Заряд батареи', [heading('Лимит заряда', 'Здоровье: 97 % · 89.2 из 92.0 Вт·ч · 12 циклов — тестовые данные'),
        segment('charge', ['До 70 %', 'До 100 %']),
        switch('smart', 'Умная зарядка', 'После 3 ч на зарядке держать 70–90%, пока вы не отключите зарядку'),
        switch('once', 'Зарядить до 100% один раз', 'Перед поездкой: потом лимит вернётся сам')]),
        page('Расход за день', [action('energy', 'Посчитать', 'Тестовая кнопка, данные не собираются')]),
    ]
    display = [heading('Частота экрана'), segment('refresh', ['60 Гц', '120 Гц']),
        page('HDR', [switch('hdr', 'HDR'), switch('gamma', 'Более тёмные тени · гамма 2.2'),
                     heading('Яркость SDR при HDR', 'Тестовое опорное значение Windows; экран не изменяется'),
                     slider('sdr_white', 80, 480, '80 нит', '480 нит', 4, True),
                     action('hdr_settings', 'Открыть параметры HDR Windows', 'В fixture внешнее окно не открывается')], badge='Вкл.' if state['hdr'] else 'Откл.'),
        heading('Комфорт для глаз'), segment('filter', ['Выкл.', 'Тёплый', 'Книга', 'Мягкий']),
    ]
    if state['filter'] == 1:
        display.append(slider('warmth', 1, 10, 'Слабее', 'Теплее'))
    display += [heading('Контраст'), segment('clarity', ['Выкл.', 'Слабый', 'Средний', 'Сильный']),
        page('Защита экрана', [heading('Яркость встроенного экрана', f"{state['brightness']}%"),
             slider('brightness', 0, 100, '0%', '100%'), action('taskbar', 'Параметры панели задач')], 'Яркость, простой и панель задач')]
    keyboard = [heading('Яркость подсветки'), segment('backlight', ['Выкл.', 'Слабая', 'Сильная']),
        page('Отключать подсветку через', [action('timeout5', '5 с'), action('timeout60', '1 мин'), action('timeout0', 'Никогда')], badge='1 мин'),
        switch('schedule', 'Подсветка по расписанию', 'Включать и выключать подсветку в заданные часы'),
        heading('Клавиши'), page('Copilot', [action('copilot_default', 'Как в Windows'), action('copilot_panel', 'Открыть GrandHonor')], badge='Как в Windows'),
        page('YOYO (F11)', [action('yoyo_default', 'Как в Windows'), action('yoyo_panel', 'Открыть GrandHonor')], 'Назначение меняет и обычную F11', badge='Как в Windows')]
    touchpad = [heading('Тактильный отклик'), segment('haptic', ['Слабый', 'Средний', 'Сильный']),
        heading('Яркость и громкость по краям'), switch('edge_brightness', 'Яркость (левый край)'),
        switch('edge_volume', 'Громкость (правый край)'),
        page('Нажатия в углах', [action('corner', 'Левый верхний угол', 'Тестовое назначение')]),
        switch('scrub', 'Плавная перемотка', 'В совместимом проигрывателе проведите четырьмя пальцами')]
    check = item('Проверка…' if running else 'Проверить драйверы', 'cta',
                 command_id=None if running else command('driver_check', begin_job), disabled=running,
                 help='Синтетическая операция длительностью 2.5 с; сеть не используется')
    drivers = [check, heading('Резервная копия драйверов'), item('', 'row-2', children=[
        action('export_drivers', 'Экспорт', 'Тестовая кнопка'), action('import_drivers', 'Импорт', 'Тестовая кнопка')]),
        page('Проверка устройств', [action('device_check', 'Запустить проверку'),
             action('report', 'Отчёт о системе', 'Fixture не читает данные компьютера')],
             job_result if job_result and not running else 'Проверка ещё не запускалась')]
    settings = [heading('Уведомления и запуск'), switch('notifications', 'Уведомления Windows'),
        switch('osd', 'Экранные подсказки'), switch('startup', 'Запускать с Windows', 'В fixture недоступно', disabled=True),
        heading('Язык'), item('', 'segment', children=[item('Русский', 'pill', selected=True)]),
        heading('Обновления GrandHonor'), switch('automatic', 'Проверять автоматически', 'В fixture сетевые запросы не выполняются'),
        action('updates', 'Проверить обновление GrandHonor', 'Тестовые данные; сетевые запросы не выполняются'),
        item('Показать тестовую ошибку', 'card', command_id=command('fixture_error', fail_action),
             help='Ошибка сохраняется после обновления до её явного закрытия'),
        action('quit', 'Выход из GrandHonor', 'В fixture кнопка не закрывает процесс', kind='danger')]
    return {
        'revision': revision, 'generation': generation,
        'status': 'SYNTHETIC UI FIXTURE', 'title': 'GrandHonor · UI FIXTURE',
        'subtitle': 'UI FIXTURE · без оборудования', 'refresh': 'Обновить', 'back': 'Назад',
        'telemetry': telemetry(), 'language': 'ru', 'jobRunning': running,
        'notice': snapshot_notice, 'noticeIsError': snapshot_notice is not None and snapshot_notice != FIXTURE_NOTICE,
        'items': [page(name, rows, kind=kind) for name, kind, rows in [
            ('Питание', 'battery', power), ('Экран', 'display', display), ('Клавиатура', 'keyboard', keyboard),
            ('Тачпад', 'touchpad', touchpad), ('Драйверы', 'drivers', drivers), ('Система', 'settings', settings)]]
    }


def fail_action():
    global notice
    notice = 'UI FIXTURE · Не удалось применить тестовую настройку. Оборудование не изменялось.'


def external_change():
    global revision, external_done
    state.update(mode=3, brightness=42, hdr=True, ac=True, percent=67)
    external_done = True
    revision += 1


def respond(line):
    global action_count, revision, cached, request_count, last_response
    request_count += 1
    request = json.loads(line)
    if isinstance(request, int):
        request = {'command': request}
    if external_at is not None and not external_done and time.monotonic() >= external_at:
        external_change()
    if response_delay:
        time.sleep(response_delay / 1000)
    code = request['command']
    if cached is None:
        cached = snapshot()
    if code == TELEMETRY:
        last_response = 'telemetry'
        return telemetry()
    if code == UPDATE:
        last_response = 'update'
        changed = cached['revision'] != revision or cached['jobRunning']
        if changed:
            cached = snapshot()
        return {'state': cached if changed else None,
                'telemetry': telemetry() if request.get('telemetry') and not changed else None}
    if code:
        matches = request.get('generation') == generation and request.get('revision') == revision
        key = next((key for key, value in command_ids.items() if value == code), '')
        phase = request.get('slider')
        valid_phase = phase is None or phase in ('preview', 'commit') and key.startswith('sdr_white/')
        if matches and code in commands and valid_phase:
            commands[code]()
            action_count += 1
            if phase:
                slider_events.append({'phase': phase, 'value': state['sdr_white'], 'time': time.monotonic()})
                del slider_events[:-2048]
            if phase == 'preview':
                def confirm(items):
                    for row in items:
                        if row['key'] == 'fixture:slider/sdr_white':
                            row['badge'] = f"{state['sdr_white']} нит"
                            for child in row['children']:
                                child['selected'] = child['command'] == code
                        if row['children']:
                            confirm(row['children'])
                confirm(cached['items'])
                last_response = 'preview'
                return cached
            revision += 1
        else:
            cached = snapshot()
            cached['notice'] = 'UI FIXTURE · Устаревший запрос отклонён, действие не выполнено.'
            cached['noticeIsError'] = True
            return cached
        cached = snapshot()
    last_response = 'snapshot'
    return cached


def self_test():
    global cached
    first = respond('0')
    assert len(first['items']) == 6 and first['generation'] > 0
    before = first['generation']
    unchanged = respond(json.dumps({'command': UPDATE, 'telemetry': True}))
    assert unchanged['state'] is None and unchanged['telemetry']['batteryPercent'] == 72
    assert generation == before
    old_command = command_ids['mode/2']
    external_change()
    changed = respond(json.dumps({'command': UPDATE, 'telemetry': True}))
    assert changed['state']['revision'] == 2 and state['mode'] == 3
    assert command_ids['mode/2'] != old_command
    stale = respond(json.dumps({'command': old_command, 'generation': before, 'revision': 1}))
    assert stale['noticeIsError'] and action_count == 0
    valid = respond(json.dumps({'command': command_ids['mode/2'], 'generation': generation, 'revision': revision}))
    assert state['mode'] == 2 and action_count == 1 and valid['revision'] == 3
    before = (generation, revision)
    preview = respond(json.dumps({'command': command_ids['sdr_white/320'], 'generation': generation,
                                'revision': revision, 'slider': 'preview'}))
    assert (generation, revision) == before and state['sdr_white'] == 320
    assert preview['generation'] == generation and slider_events[-1]['phase'] == 'preview'
    invalid = respond(json.dumps({'command': command_ids['mode/0'], 'generation': generation,
                                'revision': revision, 'slider': 'preview'}))
    assert invalid['noticeIsError'] and state['mode'] == 2
    respond(json.dumps({'command': command_ids['sdr_white/480'], 'generation': generation,
                       'revision': revision, 'slider': 'commit'}))
    assert state['sdr_white'] == 480 and revision == before[1] + 1
    assert [event['phase'] for event in slider_events] == ['preview', 'commit']
    # A Get-Content reader without FILE_SHARE_DELETE previously made the fourth
    # battery status replace fail on Windows, killing the otherwise healthy fixture.
    import tempfile
    from unittest.mock import patch
    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder) / 'status.json'
        write_json_atomic(path, {'requests': 3})
        replace = Path.replace
        attempts = 0
        def temporarily_locked(source, destination):
            nonlocal attempts
            attempts += 1
            if attempts <= 2:
                assert json.loads(path.read_text(encoding='utf-8')) == {'requests': 3}
                raise PermissionError(errno.EACCES, 'simulated Windows sharing violation')
            return replace(source, destination)
        with patch.object(Path, 'replace', temporarily_locked), patch('time.sleep') as sleep:
            write_json_atomic(path, {'requests': 4})
            assert attempts == 3 and sleep.call_count == 2
        assert json.loads(path.read_text(encoding='utf-8')) == {'requests': 4}
        with patch.object(Path, 'replace', side_effect=PermissionError(errno.EACCES, 'permanent denial')) as blocked, patch('time.sleep') as sleep:
            try:
                write_json_atomic(path, {'requests': 5})
                raise AssertionError('Permanent publication errors must fail the fixture')
            except PermissionError:
                pass
            assert blocked.call_count == 10 and sleep.call_count == 9
        assert json.loads(path.read_text(encoding='utf-8')) == {'requests': 4}
        with patch.object(Path, 'replace', side_effect=OSError(errno.ENOSPC, 'full disk')) as blocked, patch('time.sleep') as sleep:
            try:
                write_json_atomic(path, {'requests': 6})
                raise AssertionError('Non-sharing errors must fail immediately')
            except OSError as error:
                assert error.errno == errno.ENOSPC
            assert blocked.call_count == 1 and sleep.call_count == 0
    print('Fixture protocol and status publication checks passed (no GUI or hardware was run).')


def main():
    global external_at, response_delay, diagnostic_log
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--dump', action='store_true')
    parser.add_argument('--respond', action='store_true')
    parser.add_argument('--self-test', action='store_true')
    parser.add_argument('--wine', help='Explicit Wine launcher on Linux; omitted for native Windows')
    parser.add_argument('--panel', default='dist/GrandHonor/GrandHonor.Panel.exe')
    parser.add_argument('--tab', default='battery', choices=['battery', 'display', 'keyboard', 'touchpad', 'drivers', 'settings'])
    parser.add_argument('--log', default='obj/qa/panel/fixture.log')
    parser.add_argument('--status', help='Atomic JSON health record for the smoke runner')
    parser.add_argument('--external-after', type=float, default=None, help='Simulate Fn/AC state change after these seconds')
    parser.add_argument('--response-delay-ms', type=int, default=0)
    parser.add_argument('--layout', help='Opt-in actual GPUI control geometry for native interaction tests')
    parser.add_argument('--allow-dismiss', action='store_true', help='Exercise normal unpinned focus behavior')
    args = parser.parse_args()
    if args.self_test:
        self_test()
        return
    response_delay = max(0, args.response_delay_ms)
    if args.external_after is not None:
        external_at = time.monotonic() + args.external_after
    if args.dump:
        print(json.dumps(snapshot(), ensure_ascii=False))
        return
    if args.respond:
        for line in sys.stdin:
            print(json.dumps(respond(line), ensure_ascii=False), flush=True)
        return
    if os.name != 'nt' and not args.wine:
        parser.error('Native panel requires Windows. On Linux supply a working --wine launcher explicitly.')
    panel_path = Path(args.panel).resolve(strict=True)
    env = os.environ.copy()
    env['GRANDHONOR_OPEN_TAB'] = args.tab
    # The panel deliberately recognizes presence, not the string's boolean value.
    # An interaction run must remove it to exercise the normal activation observer.
    if args.allow_dismiss:
        env.pop('GRANDHONOR_KEEP_OPEN', None)
    else:
        env['GRANDHONOR_KEEP_OPEN'] = '1'
    if args.layout:
        env['GRANDHONOR_UI_LAYOUT'] = str(Path(args.layout).resolve())
    else:
        env.pop('GRANDHONOR_UI_LAYOUT', None)
    diagnostic_log = Path(args.log)
    diagnostic_log.parent.mkdir(parents=True, exist_ok=True)
    def write_status(process, phase, exit_code=None):
        if not args.status:
            return
        write_json_atomic(args.status, {
            'fixture': True, 'phase': phase, 'panelPid': process.pid,
            'tab': args.tab, 'requests': request_count, 'actions': action_count,
            'revision': revision, 'generation': generation,
            'externalChange': external_done, 'lastResponse': last_response, 'exitCode': exit_code,
            'state': state, 'sliderEvents': slider_events,
        })
    with open(args.log, 'w', encoding='utf-8') as log:
        log.write('SYNTHETIC UI FIXTURE — real panel, no host/firmware.\n')
        log.flush()
        argv = ([args.wine] if args.wine else []) + [str(panel_path)]
        process = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log,
            env=env, text=True, encoding='utf-8', errors='replace', bufsize=1)
        write_status(process, 'started')
        try:
            for line in process.stdout:
                try:
                    request = json.loads(line)
                    valid = isinstance(request, int) or isinstance(request, dict) and 'command' in request
                except json.JSONDecodeError:
                    valid = False
                if not valid:
                    log.write('stdout: ' + line)
                    log.flush()
                    continue
                answer = respond(line)
                log.write(f'request={line.strip()} actions={action_count} revision={revision} generation={generation}\n')
                log.flush()
                process.stdin.write(json.dumps(answer, ensure_ascii=False) + '\n')
                process.stdin.flush()
                write_status(process, 'responded')
            code = process.wait()
            write_status(process, 'exited', code)
            raise SystemExit(code)
        except BrokenPipeError:
            # A normal WM_CLOSE may race the final response write. Only a genuine
            # zero child exit is successful; crashes retain their nonzero status.
            code = process.wait(timeout=10)
            write_status(process, 'exited', code)
            raise SystemExit(code)
        except KeyboardInterrupt:
            process.terminate()
            process.wait(timeout=10)
            write_status(process, 'interrupted', process.returncode)
        finally:
            try:
                process.stdin.close()
            except BrokenPipeError:
                pass
            process.stdout.close()


if __name__ == '__main__':
    try:
        main()
    except Exception:
        # CreateNoWindow can discard Python's inherited stderr. Preserve unexpected
        # provider failures (including initial/final status publication) in the artifact.
        if diagnostic_log is not None:
            try:
                with diagnostic_log.open('a', encoding='utf-8') as log:
                    traceback.print_exc(file=log)
            except OSError:
                pass
        raise
