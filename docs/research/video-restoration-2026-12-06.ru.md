# Локальное восстановление сжатого видео: исследование и проверяемый следующий шаг

**Дата проверки первичных источников: 6 декабря 2026 года.**

Исходная контрольная точка: публичный commit
[`e2f946d4c49726f9b606f4ec48d2a8a04053c9a5`](https://github.com/TheToxicFactory/GrandHonor/tree/e2f946d4c49726f9b606f4ec48d2a8a04053c9a5),
tree `1222d06baf055456d49a72b43597febab00dc46d`; локальный эквивалент `cbc4c926`.
Изменения исследования находятся в отдельной ветке. Производственный payload по-прежнему
не включает `grandhonor-video.exe`, модели или новое расширение.

## 1. Решение

Для первого испытания на **Core Ultra X7 358H / Arc B390 под Windows** наиболее прямой
путь — проверить **Intel VPL AI artifact removal** как локальный нейросетевой GPU backend,
сначала при неизменном разрешении, затем при небольшом увеличении. Интерполяцию следует
проверять отдельно, начиная с режима speed. Это реальные API, однако их наличие не
подтверждает поддержку конкретной комбинации 4K/1x/формата/частоты текущим драйвером.
Поэтому первым результатом должен быть журнал `Query → Init → GetVideoParam`, а следующим —
обработанные кадры, качество и полное время тракта. [S02–S05]

Если VPL не поддержит нужное восстановление 1x либо качество окажется неудовлетворительным,
альтернатива — **небольшая CNN, обученная именно на codec artifacts**, через OpenVINO GPU.
Конкретный native1x shortlist: TNTwise DeH264 RTMoSR_L/RTMoSR/SPAN, затем Remaster DRUNet
student как отдельный проверяемый enhancement reference. RealPLKSR DeH264 полезен как более
тяжёлый quality baseline с уточнением противоречивой записи лицензии. Эти модели ближе к
поставленной задаче, чем SR-only checkpoints, но не имеют проверенного здесь Windows358H
benchmark. [S38–S40]
NPU проверяется на том же графе и входах; выбирать его следует по измеренным задержке,
качеству и энергии. Опубликованные QuickSRNet/NanoVSR не являются готовой заменой такой
модели. Не найдено первичного доказательства, что какая-либо из рассмотренных готовых
моделей уже выполняет требуемое восстановление 4K/1x при 30–36 FPS именно на 358H. Это
граница проведённой проверки, а не утверждение, что подходящей модели нигде не существует.
[S10–S17, S21–S24]

**Архитектура браузера имеет две разные возможности:**

1. Обработка исходных декодированных кадров внутри страницы через WebGPU — там, где
   браузер разрешает доступ к пикселям. Это предпочтительный путь к ограниченному числу копий.
2. Отдельно обозначенный Windows Graphics Capture fallback — обработка уже скомпонованного
   окна/плеера. Он захватывает также надписи и controls, зависит от размера окна и не даёт
   исходные 4K-пиксели, если плеер отображается в меньшем окне.

Native messaging подходит для настроек, состояния и диагностики. Он не предоставляет
расширению прямой доступ к D3D11-текстуре браузерного декодера. Утверждения «любой браузер»,
«любое видео», «NPU работает» и «нулевые копии» пока не обоснованы. Защищённое видео не
поддерживается этим проектом; обход DRM не предлагается. [S25–S32]

## 2. Требования, которые нельзя смешивать

| Операция | Что требуется пользователю | Что считается доказательством |
|---|---|---|
| Восстановление 1x | Уменьшить блоки, ringing, mosquito noise, потерю деталей при низком bitrate | Обученная на соответствующих деградациях модель, сравнение с clean reference и проверка temporal artifacts |
| Необязательный upscale | Примерно 360→720, 480→720, 720→1080 | Отдельный масштаб/профиль модели и измеренная дополнительная стоимость |
| Сжатое 4K | Восстановить при исходном разрешении | Реальный вход 3840×2160 и выход 3840×2160; не 4× inference с последующим уменьшением |
| VFI | 24/25/30→60/120, ручной или связанный с refresh выбор | Новые промежуточные кадры с правильными PTS, scene-cut policy, bounded latency и A/V sync |
| Adaptive budget | Снижать нагрузку при перегреве, ограничении питания, пропусках | Измерения всего тракта и проверенный controller с hysteresis; первыми отключаются дополнительные операции |

В переносимом контракте закреплены 640×360→1280×720, 854×480→1280×720,
1280×720→1920×1080; >=1080p сохраняется без дополнительного upscale. Масштаб ограничен2×:
320×180→640×360, 426×240→852×480, без скрытого3×/4× при малом входе. Размеры NV12 чётные;
округление до двух пикселей допускает минимальное отклонение от точного aspect ratio.
Для портретного видео предел поворачивается. Слишком широкое исходное изображение не
уменьшается скрыто ради формального ограничения. Это **политика запроса**, а не доказательство
возможности конкретного backend. 4K не превращается автоматически в рабочий профиль.

Уменьшение шума камер, резкость, контраст и изменение оттенка кожи не заменяют восстановление
артефактов кодирования. Существующие обычные IGCL-фильтры и их интерфейс рассматриваются
отдельно от нейросетевого browser pipeline.

## 3. Что действительно имеется в GrandHonor

Проверены `crates/video/**`, `crates/host/src/browser_vsr.rs`, `ui/src/browser_link.rs`,
`crates/host/src/hw/video.rs`, настройки и release scripts. Репозиторий не shallow;
по доступным refs/истории объектов не обнаружены файлы расширения `BrowserVsr`, его JS,
manifest или веса `liveaction-webnn.bin`. В доступном scratch копия также не найдена.
Это не исключает существование отдельной пользовательской копии вне доступного окружения.

| Функция | Состояние исходной контрольной точки |
|---|---|
| Browser native settings link | Есть код регистрации Chrome/Edge и фиксированного extension origin; host manifest указывает на Panel |
| Расширение | В доступном repo/history отсутствует; рабочую реализацию нельзя восстановить из названия каталога |
| NPU processing | Не реализован доступным Rust-кодом. Проверка наличия `.bin` и setting bit не обнаруживает NPU, не компилирует граф и не выполняет inference |
| Global browser VSR/VFI | Не входит в выпущенный payload; Windows compile-check экспериментального crate не означает работоспособность |
| Экспериментальный overlay | WGC окна → crop/scale → NV12 → VPL → D3D11/DComp overlay |
| Исходные media PTS / audio clock | Bridge отсутствует; старый код использовал локальный clock и оценку `fps` |
| 4K 1x neural restoration | Подтверждённой реализации и measurements нет |
| Temporal quality / battery controller | Нет проверенного качества на последовательностях и автоматического video budget controller |
| Firefox | Нет соответствующей регистрации native manifest/browser adapter |

### Конкретные найденные ошибки экспериментального кода

| Найдено | Изменение в исследовательской ветке | Граница проверки |
|---|---|---|
| `Capture::latest` закрывал capture frame, затем возвращал его pool texture | Объект capture frame удерживается до завершения GPU copy fence; на error/timeout эксперимент завершается, один owner сохраняется до выхода процесса | Windows-target type-check; требуется WGC stress на Windows |
| VPL вызывался без `Query`; положительные Init warnings считались успехом | Проверяется exact request, Query/Init/GetVideoParam; изменённые параметры и warnings не принимаются за AI support | Driver runtime ещё не исполнялся |
| Не проверялись null loader/config и результаты dispatcher filters | Добавлены явные ошибки и cleanup неудачной конфигурации | Type-check; аппаратные отрицательные случаи нужны |
| Дробный FPS округлялся до целого | `fpsNum/fpsDen`; legacy decimal распознаёт 24000/1001 и 30000/1001; переносимые regression tests | Это не создаёт отсутствующие media timestamps |
| После FI всем выходам передавался один input timestamp | Следующий VPL stage получает PTS соответствующего output; presentation использует output PTS | Реальная PTS-семантика драйвера ещё требует измерения |
| Выходы распределялись по длине полученного `Vec` | Добавлены rational cadence reference и timeline с duplicate/discontinuity handling | Reference schedule не является нейросетевой интерполяцией |
| Безусловное предположение «SR требует >=1.5x» | Желаемый размер задаёт policy; поддержку 1x/1.5x/2x решает Query | Универсальный минимум1.5x не найден в проверенных первичных API contracts |
| 4K native dimensions можно было получить из меньшего capture растяжением | Такой режим отказан: требуется decoded-frame bridge | WGC в большом окне всё равно остаётся composed capture |
| FI default был BEST_QUALITY, без измерений | Для лабораторной проверки выбран BEST_SPEED; автоматический FI по capture clock выключен | Нет утверждения, что speed mode удовлетворит качеству или FPS |
| Device busy/очереди могли удерживать обработку без подходящего общего предела | Добавлены bounded processing guard, очередь <=8 и ограничение возраста100ms | Это защитные пределы эксперимента, не обещание realtime27.8ms |

Microsoft прямо требует не использовать pool surface после возврата capture frame в pool.
Сохранение лишь COM-ссылки на текстуру не сохраняет неизменность пикселей. Новый синхронный
copy fence выбран для корректности; его overhead ещё предстоит измерить и, возможно,
заменить на корректную асинхронную схему владения. [S25]

Независимое повторное review выявило ещё две связанные границы: внешняя GPU-запись должна
завершиться **до** VPL import, а внешнее чтение VPL pool surface — до её Release. Поэтому
добавлены completion fences после VideoProcessorBlt, между FI и следующим stage, и после
передачи кадра отрисовщику. Import теперь требует **COPY only** и проверяет подтверждённый
runtime flag: shared import не разрешает немедленно перезаписывать один `nv12/between` buffer,
даже если вызывающий уже сделал Release и получил MORE_DATA. Зависимость от исходной
текстуры отсутствует именно у COPY contract; это не zero-copy режим. [S41]

В двух VPL extension structs padding сделан явными целочисленными полями; их offsets/sizes
проверяются при компиляции. Это исключает чтение неинициализированного Rust padding при
строгом сравнении сохранённых extension words. На timeout/error источник не возвращается
в reusable pool до abort процесса. Эти консервативные границы требуют hardware stress test
и не доказывают достижение realtime бюджета.

VFI по composed-window clock теперь доступен только при явном лабораторном opt-in
`GRANDHONOR_VIDEO_ALLOW_CAPTURE_CADENCE=1` и точной рациональной частоте. Он всё ещё не
синхронизирован с аудио и не считается готовой функцией. Остаются вопросы source-generation,
seek/EOS, HDR, адаптеров, выбора окна, obsolete worker cancellation и независимой проверки
жизненного цикла всего pipeline. Изолированные исправления не превращают весь старый overlay
в завершённый продукт.

## 4. Intel VPL: что реально, а что пока только гипотеза

AI super resolution и AI frame interpolation вошли в production API2.13. Режимы SR
`SHARPEN=2`, `ARTIFACTREMOVAL=3`, выбор SR algorithm и FI `BEST_SPEED=2`/`BEST_QUALITY=3`
обозначены экспериментальными дополнениями API2.14. ARTIFACTREMOVAL описан Intel как режим,
оптимизированный для артефактов кодирования, а не обычный sharpen. [S02–S04]

Заголовок API — лишь словарь возможных запросов. Нужны конкретный Windows graphics driver,
совместимый dispatcher/runtime, выбранный D3D11 adapter, format, dimensions, rational rates
и корректные extension buffers. `Query` с изменением параметров/пропуском фильтра нельзя
показывать пользователю как успешный нейросетевой режим. Аналогично успешная инициализация
ещё не доказывает inference, качество, FPS, power или возможность 1x4K. [S04–S06]

Обработка FI должна повторно подавать нужный вход при `MORE_SURFACE`, различать `MORE_DATA`,
синхронизировать результаты и использовать их timestamps. Нужны scene-cut и flush/EOS tests.
Для сложных переходов исходной частоты одной проверки «outFPS больше inputFPS» недостаточно.
Документированный пример с промежуточным кадром подтверждает semantics API, но не скорость
на B390. Пример CyberLink с AI frame interpolation относится к экспорту видео, а не доказывает
realtime playback. [S05, S07]

На дату проверки GitHub release API указывал `intel/libvpl v2.17.0` от25.06.2026.
Проверены реальные байты `mfxstructures.h`: blob `0b189c1bb4e9fb0f638fbc487e17ca54349fce29`,
SHA256 `1a1fd6c0bc3a406cb41ffb1f079cad1304bdbd4c8ed43127a3f9d9be8308c305`.
Поисковые snippets упоминали дополнительные NPU algorithm enums, но в непосредственно
полученных заголовках `intel/libvpl` и `intel/vpl-gpu-rt` они не подтвердились. Поэтому такие
значения не добавлены в FFI и VPL не объявлен NPU backend. [S03, S06]

Открытая лицензия dispatcher/Linux runtime не означает автоматически право перепаковать
любую Windows driver DLL. Первый PoC использует установленный официальный runtime; его
версия/путь/хеш фиксируются. Распространение выбирается отдельным проверяемым решением.

## 5. Windows VideoScaler: существенное обновление документации

Речь о `Microsoft.Windows.AI.Video.VideoScaler`, а не универсальном Win32 вызове с таким
именем. Документация от30.11.2026 для Windows App SDK2.6.6-experimental / contract v2 уже
описывает GPU; более старые snippets «GPU не поддерживается» не отражают этот контракт.
[S08, S09]

| Режим | Текущий документированный выбор устройства | Значение для проекта |
|---|---|---|
| FaceFocused | NPU/GPU/CPU, с отдельными вариантами quality/speed | Кандидат сравнения для лиц; не доказательство общего codec restoration |
| TextFocused | GPU/CPU | Не NPU-универсальная замена |
| Gaming | GPU | Не подтверждает кино/низкий bitrate |
| Stabilization | CPU, последовательная история | Другая задача |

Явно выбранное недоступное устройство вызывает отказ; автоматической реакции на каждый
медленный/ошибочный кадр этот выбор не гарантирует. API получает D3D11 surfaces либо image
buffers и использует системную модель, а не произвольный ONNX-файл. Для face path документация
ограничивает realtime guidance входом240–1440p; 4K указан для offline. Это не готовое выполнение
требования4K/1x/30FPS. [S08, S09]

У NV12 по умолчанию описан full-range BT.601; для обычного SDR-видео требуется явно правильная
матрица/range, обычно limited BT.709. Вход/выход должны быть различными ресурсами; требования
к surface formats и размерам не являются доказательством отсутствия копий. Отдельный HDR
path не следует выводить из поддержки NV12. Этот API полезен как дополнительный измеряемый
backend, но из-за experimental SDK, deployment model и несовпадения задач не выбран основным.
[S08]

## 6. Модели: восстановление, upscale и интерполяция

| Модель / источник | Что обучено | Размер/скорость в первичном источнике | Решение для GrandHonor |
|---|---|---|---|
| TNTwise DeH264 batch: RTMoSR_L/RTMoSR/SPAN | Native1x H.264 compression removal, nomosv2 с codec degradation | Автор указывает213/26/15FPS TensorRT RTX3080; размер benchmark-кадра в release не задан | Первый открытый1x model shortlist для export + OpenVINO compile/quality/performance проверки; не Intel FPS |
| Remaster DRUNet student | Native1x HEVC-oriented enhancement, distilled SCUNet GAN + USM targets | 1.06M параметров, около4MB; авторский CUDA pipeline53FPS1080/13FPS4K на RTX3060 laptop | Готовый ONNX удобен для1x backend PoC; отдельно проверять brightness/detail/flicker и Intel operator support |
| Phips1xDeH264 RealPLKSR | Native1x H.264 restoration | Model card: photography/image input, training6000 images | Quality comparison; не заявленная лёгкая realtime модель, license spelling inconsistency требует фиксации |
| QuickSRNet Small | Лёгкий single-image SR; plain Conv/Clip/PixelShuffle | Около33K параметров в конкретном Qualcomm AI Hub профиле; мобильные Qualcomm результаты не переносятся на Intel | Хороший optional SR baseline или архитектурная основа нового обучения; опубликованный SR checkpoint не считать codec restorer |
| NanoVSR | Bidirectional recurrent video SR, преимущественно bicubic4× | Nano226K:43.86FPS на Orin NX16GB25W, TensorRTFP16, вход320×180, T=15; на480×27019.55FPS | Не подходит как готовое доказательство1080/4K realtime restoration; требует temporal lookahead и другой деградационной проверки |
| Real-ESRGAN general-x4v3 | Общие реальные деградации, компактнее x4plus | Нативный scale4; outscale1/2/3 выполняется resize после inference | Полезен для quality comparison на малом входе; x1 CLI не означает дешёвую модель1x |
| ARSR22K | CNN именно для compression artifacts + SR | Авторы описывают22K параметров и оценку compressed video | Подходящая исследовательская идея; проверенные материалы не дали готового официального checkpoint с завершённым пакетом прав |
| COMISR | Compressed-video SR, temporal propagation/flow, low bitrate | Официальный research code + pretrained model location, TF pipeline | Содержательный quality reference; не доказан лёгкий Windows NPU deployment |
| DnCNN-3 / FastAR-CNN | JPEG deblocking (и другие image задачи у DnCNN-3) | Есть оригинальные тесты и weights; у FastAR-CNN ускорение относительно AR-CNN | Реальное learned deblocking1x возможно, но JPEG не эквивалент H.264/HEVC/AV1 и temporal consistency; лицензии конкретных weights проверять отдельно |
| ReBotNet | Recurrent enhancement; официально выложены architecture/config/portrait loader | Paper realtime; открытый README не даёт завершённый universal video checkpoint pipeline | Не выдавать статью за готовую модель произвольного web-видео |
| RIFE / Practical-RIFE | Optical-flow-based frame interpolation | Оригинальный720p30+FPS пример относится к RTX2080Ti; есть lite variants | Кандидат VFI fallback после export/operator test; не Intel/NPU benchmark |

Источники таблицы: [S14–S24, S38–S40]. Названия и parameter counts не являются измерением full pipeline.

### Важные детали выбора

**Native1x DeH264.** Проверен exact release tag `DeH264_V1_Batch` (27.06.2025), а не название
пакета `1x_DeH264_BATCH_V1`. Автор явно указывает scale1, compression removal, training
degradationH.264 и CC BY4.0. Для RTMoSR_L есть safetensors, для RTMoSR — `.pth` и NCNN;
наличие train weights не равно готовому ONNX. Нужны совпадающие architecture/config,
проверяемый export/fusion и фиксированный artifact. У раннего отдельногоV1 лицензия MIT и
прямо указаны фоновые артефакты: нельзя смешивать качество/права разных releases. [S38]

Release API публикует для `1xDeH264_RTMoSR_Light.safetensors` размер12,265,576 bytes и
digest `e647896a282e71661d1f155c488be35c4349f96584fc74389a06fc1ea4822431`. Это **заявленный
сервером digest**, не выполненная здесь проверка скачанных weights. Сравнение FPS213/26/15
без входного разрешения и повторения benchmark не используется для выбора устройства.

**Remaster.** Проверены repository LICENSE и официальная HF model card: MIT заявлен также
для моделей, есть student ONNX. U-Net включает strided и transposed convolutions; размеры
кратны8, input/output RGB[0,1]. Это полезнее предположения «любой Conv+ReLU сразу работает
на NPU»: реальный граф всё равно нужно compile. [S40]

Заявленные PSNR рассчитаны относительно SCUNet GAN + unsharp-mask targets, не исходного
несжатого ground truth. Модель single-frame, temporal consistency не обучена. README признаёт
изменения яркости тёмных сцен и SDR-only ограничения, а также приводит разные timing contexts
по сравнению с model card. Поэтому claims о неизменности цвета/содержания и линейном
масштабировании производительности на другой GPU не принимаются без проверки. Существующий
NVDEC/CUDA/TensorRT/NVENC pipeline надо портировать; его zero-copy claim не переносится в
browser/OpenVINO path. [S40]

**RealPLKSR DeH264.** Metadata карточки указывает `cc-by-4.0`, а её текст — `CC-BY-0.4`.
Это конкретное противоречие для release manifest; не следует самостоятельно «исправлять»
условия автора. До выбора права на точный weights artifact нужно установить однозначно.
Модель годится для сравнения качества1x, а её скорость на358H не измерена. [S39]

**QuickSRNet.** Оригинальный код AIMET Model Zoo поддерживает1.5× через pixel unshuffle/shuffle;
в официальном release `phase_2_january_artifacts` есть small1.5× float и quantized artifacts.
При этом текущий AI Hub wrapper Small ограничивает scales2/3/4. Нельзя приписывать одному
wrapper возможности другого artifact. Для720→1080 нужен именно проверенный1.5× путь, а не
промежуточный4×. BSD-3-Clause в текущих исходниках/карточке следует связывать с точным файлом:
исторические compiled Qualcomm assets имели отдельные условия. [S14–S16]

**NanoVSR.** Официальный export использует15 кадров и фиксирует temporal length; модель
bidirectional, а обучение bicubic4× не подтверждает устранение кодековых блоков. Если ждать
полный15-кадровый фрагмент, первый кадр получает минимум14 интервалов lookahead: около467ms
при30FPS, до вычислений. Это вывод из интерфейса экспорта, а не измерение. MIT code и ссылка
на weights — начало provenance; точный release/hash/notice всё равно фиксируются. [S17]

**Real-ESRGAN.** Проверен `utils.py`: дополнительный `outscale` применяется после native-scale
output. Поэтому «4K input, outscale=1» для4× модели не является восстановлением1x по стоимости:
промежуточное изображение имеет в16 раз больше пикселей. Покадровая image model также требует
отдельной проверки flicker, лица/текста и чрезмерного удаления texture. [S18, S19]

**Restoration checkpoint.** Для fallback следует выбрать или обучить компактную residual CNN
со штатным1x выходом, с обычными свёртками и без обязательного flow/grid warp на NPU. Обучение
должно включать лицензированные clean/degraded последовательности, несколько codecs,
bitrates, chroma subsampling, двойное сжатие, dark gradients и scene cuts. Это отдельная ML
работа: поменять последний upscale layer у существующей модели недостаточно. Опубликованные
ARSR22K/COMISR полезны как постановка задачи и quality references. [S20, S21]

**RIFE.** Practical-RIFE README явно распространяет размещённые trained models по MIT, что
лучше неопределённой лицензии скачанного mirror. Всё равно нужны версия, SHA и сохранённый
notice. Вычисление flow/warp требует проверки конкретного ONNX graph; нельзя автоматически
объявить все GridSample либо поддерживаемыми, либо запрещёнными на NPU. [S24]

## 7. GPU, NPU и runtime

358H имеет Arc B390 и Intel NPU; ARK указывает122 GPU INT8 TOPS и50 NPU INT8 TOPS.
Это **не TFLOPS** и не FPS восстановления. Общая память, bandwidth, precision, graph partition,
копии, конкуренция с декодером и SoC power limits могут определять результат сильнее пиковой
численной оценки. Для пользователя полезнее измеренный watt/frame и p95 полного тракта.
[S01]

### OpenVINO

NPU plugin поддерживает image graphs с FP16/INT8/mixed execution; требование INT4-CW из
некоторых LLM workflows нельзя переносить на CNN. Документированная bounded-dynamic-shape
поддержка NPU является preview и зависит от compiler/driver; первый PoC должен использовать
фиксированные размерные профили. `query_model` недостаточно: нужно compile на явном `NPU`,
проверить execution device и численные результаты. Frontend import ONNX не равен поддержке
оператора устройством. FP16 — исходная проверка; INT8 вводится после calibration и quality
tests, поскольку ошибки небольших residual values могут ухудшить градиенты и temporal stability.
[S10]

GPU Remote Tensor API описывает D3D11/NV12 interoperability и GPU preprocessing. NPU Remote
Tensor API описывает shared native handles (Windows NT handles, Linux DMA-BUF) и явные
требования lifetime/alignment. Это инструменты native приложения, не доступ к opaque surface
чужого browser process. В обоих случаях должны совпасть adapter/context/layout, выполняться
fences и сохраняться ресурсы до завершения inference; наличие shared memory не доказывает
отсутствие conversion/transfer/synchronization overhead. [S11, S12]

Локальный `honor-linux/docs/NPU.md` — полезный firsthand Linux материал, но описывает в том
числе **X9 388H и LLM**, а не Windows video benchmark358H. Его выводы об INT4 и скорости
текстовой генерации не являются основанием отвергать NPU для небольшой CNN или обещать её
скорость. В данном исследовании эти результаты не используются как Windows acceptance.

### DirectML / Windows ML

ONNX Runtime DirectML — GPU/DX12 backend, не универсальный путь на Intel NPU. Документация
называет DirectML sustained engineering и направляет новые Windows ONNX deployments к
Windows ML. Для DML важны same-device interop, sequential session, отключение memory pattern
и отсутствие concurrent Run одной session. Ограничения конкретной версии opset проверяются
по модели: например, исключение5D GridSample не означает запрет любого4D warp. Это возможный
GPU fallback, но не аргумент выбрать LLM-oriented runtime. [S13]

`llama.cpp`/LLM text-generation runtimes не выбраны: проекту нужен runtime изображений с
нужными convolution/activation/resize/warp операторами, tensor interop и измеримой очередью.
Сам факт наличия GPU/NPU backend у LLM программы не устанавливает эти свойства.

## 8. Browser capture и границы совместимости

| Путь | Что получает | Практическая граница |
|---|---|---|
| In-page WebGPU `importExternalTexture` | HTMLVideoElement/VideoFrame, пока origin-clean | Cross-origin/tainted и protected media нельзя считать доступными; lifetime external texture ограничен |
| WebCodecs | Явно переданные приложению encoded/decoded frames и timestamps | Не даёт расширению автоматически перехватить произвольный MSE/EME pipeline страницы |
| Chrome tabCapture | Разрешённый пользователем rendered tab stream | User gesture, Chromium-specific adapter, composed output; захват audio требует корректно вернуть playback |
| Native WGC | Composited Windows window surface + QPC time | Caption/controls, размер окна, clipping/occlusion и HDR; это не media presentation clock |
| Native messaging | JSON control/state | Не zero-copy frame transport; host→browser сообщение ограничено1MiB |

Первичные contracts: [S25–S30]. Например,1080pBGRA8 —8,294,400 bytes/frame; при30FPS это
248.8MB/s в одну сторону до base64/copies. Для4K — примерно995.3MB/s. Это арифметика формата,
не измерение машины. Передавать такие кадры через JSON native messaging не следует.

WebGPU external textures требуют origin-clean; API может вернуть SecurityError. Permissions
расширения и content script не являются общей отменой CORS/EME. `requestVideoFrameCallback`
даёт mediaTime/expectedDisplayTime и полезные счётчики, но callback best-effort и зависит от
display/video cadence. Он не превращает main thread в hard realtime scheduler. [S26, S29]

Для Chrome/Edge разумен общий Chromium adapter; Firefox использует другой native manifest,
`allowed_extensions` и registry location. Firefox141 добавил WebGPU Windows, но поддержка
конкретного extension/worker path всё равно проверяется. Другие Chromium browsers нельзя
обещать только по наличию Chromium внутри. WebView2 зависит от embedding application.
[S31, S32]

Если inference выполняется в странице, ORT WebGPU позволяет GPU-buffer I/O binding;
обычный CPU input/output приводит к копиям. Нужны общий GPUDevice и pre/post shaders без
покадрового `getData`/readback. Это отдельная реализация от native OpenVINO. [S33]

WebNN быстро меняется: текущий draft убрал старый `deviceType` из MLContextOptions, тогда
как некоторые ORT guidance всё ещё описывают NPU/GPU device preference. Поэтому checkbox
«NPU» нельзя реализовать как предположение о результате старого options object. Нужны
feature/operator limits, проверка compile, diagnostics выбранного backend и честная
индикация неизвестного устройства. MLTensor/WebGPU interop также не обещает zero-copy.
[S34, S35]

Для MV3 JS/WASM должны быть поставлены как проверенный код расширения; remote-hosted code
ограничен Chrome policy. Weights — отдельный versioned data artifact с license/hash/size
проверками, а не повод загружать произвольный runtime script. [S36]

## 9. Cadence, A/V sync и adaptive budget

24→60 — множитель2.5, 25→60 —2.4; фиксированное «два/четыре output на input» не описывает
все переходы. Для24FPS соседние кадры находятся на0 и3750 ticks90k;60Hz target grid содержит
0,1500,3000, затем4500,6000. Нужны соответствующие fractional interpolation positions и
исходный рациональный rate, включая24000/1001,30000/1001 и60000/1001. Переносимый тест
проверяет эти расчёты; фактическое распределение VPL ещё надо сопоставить с output PTS.

Модель, использующая следующий кадр, добавляет lookahead: для30FPS хотя бы один33.3ms interval,
плюс вычисления и presentation. Увеличение плавности не устраняет эту задержку. Нужно измерять
смещение относительно исходного audio clock, корректно вести seek/pause/resume, playbackRate,
scene cuts, stream/resolution change и device loss. Если browser bridge не позволяет соблюсти
заданный A/V budget, VFI отключается с явной причиной.

Рекомендуемый порядок первого эксперимента: **restoration одного исходного кадра → optional
небольшой upscale → optional VFI → presentation**. Он не умножает restoration work на число
сгенерированных кадров, как текущий старый FI→SR pipeline. Это начальная инженерная гипотеза:
порядок влияет на стоимость flow и temporal quality, поэтому оба допустимых порядка сравниваются,
а не объявляются универсально лучшими заранее.

Контроллер нагрузки должен использовать время capture/pre/inference/post/present и очередь,
а не только среднее model FPS. При превышении бюджета сначала отбрасываются устаревшие
generated frames, затем снижается targetFI/отключаетсяFI, затем optional upscale. Restoration
приоритетен; если он не укладывается, включается ограниченная частота обработки/явный bypass,
а не бесконечно растущая задержка. Для термальных/батарейных переходов нужны hysteresis и
cooldown; неизвестный sensor не должен превращаться в выдуманную температуру или power.

На60Hz display target120 не следует автоматически включать без полезной причины. Refresh-linked
mode должен читать реальное устройство вывода и учитывать смену монитора/VRR, а manual60/120 —
оставаться отдельным явным выбором. В исследовательской ветке эти product controllers не заявлены
реализованными: пока проверены лишь bounded queue/age и reference timing contracts.

## 10. Поэтапный PoC и критерии приёмки

| Gate | Выполнимо без HONOR | Критерий и сохраняемые доказательства |
|---|---|---|
| P0: portable contracts | Linux/Windows | Рациональные rates, resolution policy, duplicate/seek reset, device-identity rejection, model-file hashes; сейчас5 Rust +6 Python tests PASS |
| P1: native build / unavailable cases | Windows VM | Эксперимент собирается отдельно; отсутствующий DLL/driver/model даёт blocked JSON, приложение/релиз не включает неработающую функцию |
| P2: actual capability | Нужен поддерживаемый Intel GPU/NPU | VPL exact Query/Init/GetVideoParam каждого профиля; OpenVINO operator map+compile+execution device; версии ОС/драйвера/SDK и хеши |
| P3: correctness/quality | CPU возможен для offline reference | CPU/backend numerical comparison, реальная compression restoration на последовательностях, без destructive smoothing/halos/text corruption/flicker |
| P4: browser/cadence | Windows VM проверяет часть contracts | Origin-clean и CORS-negative fixtures; aspect/zoom/fullscreen/DPI; VFR/seek/pause/cut; реальные PTS, bounded queue и измеренный A/V offset |
| P5: full device acceptance | Реальный358H/ArcB390 | Sustained30–36FPS restoration по каждому заявленному profile, p50/p95/p99 всего тракта, unique source/generated/presented counts, drops, memory, power, thermal, AC/DC |
| P6: release readiness | Смешанная проверка | Поддерживаемые browsers/drivers, модель/weights/runtime notices+hashes, rollback/update/offline behavior, truthful UI; только затем включение в payload |

Для цели36FPS бюджет кадра —27.78ms, для30FPS —33.33ms. Это критерий испытания, не результат.
Нужно разделить measured model throughput, обработку уникальных source frames, generated
outputs, submissions и действительно показанные кадры. Один удачный Present или repeated
inference одного массива не подтверждает36FPS воспроизведения. При30FPS source нельзя получить
36 уникальных восстановленных исходных кадров в секунду без интерполяции; throughput margin
проверяется отдельной достаточно быстрой входной последовательностью.

Аппаратный тест длится достаточно для выхода на установившийся power/thermal режим — исходно
10–20min на сценарий, с warmup и явно зафиксированным профилем питания. СравнениеGPU/NPU
использует одинаковые model/input hashes, разрешение, precision и допуски качества. Для4K
отдельно измеряются peak memory и tiling seams; tiling требует halo и согласованной temporal
истории. Не следует экстраполировать720p measurements на4K.

Набор качества должен включать собственные/лицензированные clean clips и воспроизводимое
сжатие H.264/HEVC/AV1 с несколькими bitrate/CRF, движение, scene cuts, субтитры, лица, line art,
dark gradients и grain. PSNR/SSIM/VMAF дополняются temporal/визуальной проверкой; улучшение одной
скалярной метрики не разрешает терять детали или создавать мигающие лица. Инференс случайного
тензора проверяет операторы/числа, но не deblocking.

## 11. Что добавлено для следующего реального запуска

Команды и форматы находятся в [`tools/video/README.md`](../../tools/video/README.md).

- `crates/video/src/contracts.rs`: переносимые policy/timing helpers, используемые overlay,
  и reference cadence tests. Не требует Windows SDK для запуска через `rustc --test`.
- `grandhonor-video --probe-vpl PATH`: explicit device/configuration diagnostics; без capture,
  browser injection, inference FPS или firmware writes.
- `tools/video/probe_vpl.ps1`: запускает только выбранный локальный probe binary, сохраняет
  process exit/hash/module provenance и timeout/loader failure.
- `tools/video/probe_openvino.py`: локальный ONNX/IR + подготовленный `.npy`, explicit device,
  operator map, actual compile, CPU numerical comparison, raw samples/latency percentiles.
  Это model-only host-tensor path; browser/energy/temporal quality остаются `not measured`.
- `tools/video/test_probe.py`: device fallback, invalid-time rejection, weights provenance и
  machine-readable failure contracts.

Проверка этой ветки на Linux: **5 Rust tests PASS,6 Python tests PASS; Windows-target
`cargo check -p grandhonor-video --locked --target x86_64-pc-windows-msvc` PASS без warnings;
PowerShell AST parse PASS.** NPU/GPU inference и Windows capture здесь не выполнялись.
Дополнительно выполнен **реальный CPU architecture smoke Remaster student**: author revision
`018e7815aa8ef6e3eb6433d2572433d4f36e180e`, скачанные2,141,385 bytes совпали с LFS SHA256
`b366ac68ed8e30a5d5a4db7776219ea3bd72929a81a53ef3b6f7e8fd0703206a`; pinned model card
также проверена. OpenVINO2026.5.0 native ONNX→IR и явный CPU успешно обработали
синтетический RGBfp16 тензор1×3×64×64. Численная повторяемость CPU/CPU exact; это проверка
архитектуры/API, не независимая оценка качества. NPU/GPU requests на машине с единственным
CPU вернули blocked/exit2 без fallback. [Сырые JSON и границы](../validation/video-research-2026-12-06/README.md).
Ни лицензированных weights, ни нового браузерного расширения, ни model performance result
в эту ветку не добавлено. Новые runtime/weights не скачиваются инструментами автоматически.

## 12. Первичные источники и provenance

Все ссылки проверялись06.12.2026. GitHub `main/master/develop` и documentation `latest`
изменяемы: для выбранного PoC artifact нужно закрепить полный commit/version/hash.

| ID | Первичный источник |
|---|---|
| S01 | [Intel ARK: Core Ultra X7 358H, SKU245527](https://www.intel.com/content/www/us/en/products/sku/245527/intel-core-ultra-x7-processor-358h-18m-cache-up-to-4-80-ghz/specifications.html) |
| S02 | [Intel VPL change log](https://intel.github.io/libvpl/latest/VPL_change_log.html), [Experimental API](https://intel.github.io/libvpl/latest/Experimental.html) |
| S03 | [Intel VPL enums](https://intel.github.io/libvpl/latest/API_ref/VPL_enums.html), [actual mfxstructures.h](https://github.com/intel/libvpl/blob/main/api/vpl/mfxstructures.h) |
| S04 | [Intel VPL VPP structures](https://intel.github.io/libvpl/latest/API_ref/VPL_structs_vpp.html) |
| S05 | [Intel VPL VPP programming guide](https://intel.github.io/libvpl/latest/programming_guide/VPL_prg_vpp.html) |
| S06 | [Intel libvpl releases](https://github.com/intel/libvpl/releases), [vpl-gpu-rt](https://github.com/intel/vpl-gpu-rt) |
| S07 | [CyberLink: Intel AI frame interpolation, export context](https://www.cyberlink.com/eng/press_room/view_5106.html) |
| S08 | [Microsoft Video Super Resolution API](https://learn.microsoft.com/en-us/windows/ai/apis/video-super-resolution) |
| S09 | [Microsoft VideoScaler device selection, updated30.11.2026](https://learn.microsoft.com/en-us/windows/ai/apis/video-super-resolution-device-selection) |
| S10 | [OpenVINO2026 NPU device](https://docs.openvino.ai/2026/openvino-workflow/running-inference/inference-devices-and-modes/npu-device.html) |
| S11 | [OpenVINO GPU Remote Tensor API](https://docs.openvino.ai/2026/openvino-workflow/running-inference/inference-devices-and-modes/gpu-device/remote-tensor-api-gpu-plugin.html) |
| S12 | [OpenVINO NPU Remote Tensor API](https://docs.openvino.ai/2026/openvino-workflow/running-inference/inference-devices-and-modes/npu-device/remote-tensor-api-npu-plugin.html) |
| S13 | [ONNX Runtime DirectML execution provider](https://onnxruntime.ai/docs/execution-providers/DirectML-ExecutionProvider.html) |
| S14 | [QuickSRNet CVPR2023 workshop paper](https://openaccess.thecvf.com/content/CVPR2023W/MobileAI/papers/Berger_QuickSRNet_Plain_Single-Image_Super-Resolution_Architecture_for_Faster_Inference_on_Mobile_CVPRW_2023_paper.pdf) |
| S15 | [Qualcomm AIMET original QuickSRNet](https://github.com/quic/aimet-model-zoo/tree/develop/aimet_zoo_torch/quicksrnet), [official release artifacts](https://github.com/quic/aimet-model-zoo/releases/tag/phase_2_january_artifacts) |
| S16 | [Qualcomm QuickSRNetSmall model card](https://huggingface.co/qualcomm/QuickSRNetSmall), [AI Hub](https://aihub.qualcomm.com/models/quicksrnetsmall) |
| S17 | [NanoVSR official repository](https://github.com/filippawlicki/nanovsr), [paper arXiv2607.10495](https://arxiv.org/abs/2607.10495); checked main `feab9d259977ace3be4fca659394c3043bcc34c5` |
| S18 | [Real-ESRGAN model zoo](https://github.com/xinntao/Real-ESRGAN/blob/master/docs/model_zoo.md) |
| S19 | [Real-ESRGAN actual outscale implementation](https://github.com/xinntao/Real-ESRGAN/blob/master/realesrgan/utils.py); checked blob `67e5232d61e93807f22b052499a733cd348a61a0` |
| S20 | [ARSR22K WACV2024 workshop paper](https://openaccess.thecvf.com/content/WACV2024W/VAQ/papers/Ma_Super_Efficient_Neural_Network_for_Compression_Artifacts_Reduction_and_Super_WACVW_2024_paper.pdf) |
| S21 | [Google Research COMISR](https://github.com/google-research/google-research/tree/master/comisr) |
| S22 | [Official DnCNN](https://github.com/cszn/DnCNN), [KAIR tests](https://github.com/cszn/KAIR/blob/master/main_test_dncnn3_deblocking.py), [CUHK AR-CNN/FastAR-CNN](https://mmlab.ie.cuhk.edu.hk/projects/ARCNN.html) |
| S23 | [Official ReBotNet](https://github.com/jeya-maria-jose/rebot-net), [WACV2025 paper](https://openaccess.thecvf.com/content/WACV2025/papers/Valanarasu_ReBotNet_Fast_Real-Time_Video_Enhancement_WACV_2025_paper.pdf) |
| S24 | [RIFE](https://github.com/hzwer/ECCV2022-RIFE), [Practical-RIFE and model-license statement](https://github.com/hzwer/Practical-RIFE) |
| S25 | [Microsoft screen capture, frame ownership and QPC](https://learn.microsoft.com/en-us/windows/apps/develop/media-authoring-processing/screen-capture) |
| S26 | [W3C WebGPU21.05.2026: external textures/origin cleanliness](https://www.w3.org/TR/2026/CRD-webgpu-20260521/) |
| S27 | [W3C capture from element](https://w3c.github.io/mediacapture-fromelement/), [Chrome captureStream/EME limitations](https://developer.chrome.com/blog/capture-stream?hl=en) |
| S28 | [W3C WebCodecs](https://www.w3.org/TR/webcodecs/) |
| S29 | [Google Chrome rVFC article source](https://github.com/GoogleChrome/web.dev/blob/main/src/site/content/en/blog/requestvideoframecallback-rvfc/index.md) |
| S30 | [Chrome native messaging](https://developer.chrome.com/docs/extensions/develop/concepts/native-messaging), [tabCapture](https://developer.chrome.com/docs/extensions/reference/api/tabCapture) |
| S31 | [Mozilla native messaging](https://developer.mozilla.org/en-US/docs/Mozilla/Add-ons/WebExtensions/Native_messaging), [native manifests](https://developer.mozilla.org/en-US/docs/Mozilla/Add-ons/WebExtensions/Native_manifests) |
| S32 | [Firefox141 release notes for developers](https://developer.mozilla.org/en-US/docs/Mozilla/Firefox/Releases/141) |
| S33 | [ONNX Runtime WebGPU I/O binding and graph capture](https://onnxruntime.ai/docs/tutorials/web/ep-webgpu.html) |
| S34 | [W3C WebNN draft](https://webmachinelearning.github.io/webnn/), [device-selection explainer](https://github.com/webmachinelearning/webnn/blob/main/device-selection-explainer.md), [MLTensor explainer](https://github.com/webmachinelearning/webnn/blob/main/mltensor-explainer.md) |
| S35 | [ONNX Runtime WebNN guidance](https://onnxruntime.ai/docs/tutorials/web/ep-webnn.html) |
| S36 | [Chrome MV3 remotely hosted code policy](https://developer.chrome.com/docs/extensions/develop/migrate/remote-hosted-code) |
| S37 | [Official PyPI OpenVINO metadata](https://pypi.org/pypi/openvino/json), [ONNX metadata](https://pypi.org/pypi/onnx/json) |
| S38 | [TNTwise native1x DeH264 batch release](https://github.com/TNTwise/Models/releases/tag/DeH264_V1_Batch), [earlier V1 with caveat](https://github.com/TNTwise/Models/releases/tag/DeH264_RTMoSR_V1), [release API with asset digests](https://api.github.com/repos/TNTwise/Models/releases/tags/DeH264_V1_Batch) |
| S39 | [Phips1xDeH264 RealPLKSR model card](https://huggingface.co/Phips/1xDeH264_realplksr/blob/main/README.md) |
| S40 | [Remaster official repository](https://github.com/seantempesta/remaster), [student model card](https://github.com/seantempesta/remaster/blob/master/docs/model-card-student.md), [architecture](https://github.com/seantempesta/remaster/blob/master/docs/architecture.md), [official model/weights license](https://huggingface.co/seantempesta/remaster-drunet/blob/main/README.md) |
| S41 | [Intel VPL memory/import completion contract](https://intel.github.io/libvpl/latest/API_ref/VPL_structs_memory.html), [surface-sharing/reference-counting COPY contract](https://github.com/intel/libvpl/blob/main/doc/surface_sharing_apis_overview.md) |

Дополнительные проверенные source blobs: QuickSRNet models.py `2e461f3fec7af9ee470334f68f6378d59cedf7cd`,
Small AI Hub model.py `caebdd1e7b4376fc62a0dc65d99fe9a5b1653e42`, NanoVSR export_onnx.py
`8d69bc3af51fce05a62d3cb5ed9d6db0f0f73233`, Practical-RIFE README
`2a697484325450203b63985346449926020f14fc`. Это Git blob IDs исходников, не SHA256 weights.
Для Remaster выше приведён отдельно реально проверенный download SHA256. TNT asset digest
пока проверен лишь как опубликованная author metadata, без загрузки weights.
