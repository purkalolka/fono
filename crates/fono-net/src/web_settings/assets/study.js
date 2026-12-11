/* Study Copilot uses the Fono settings shell and daemon's local API. */
'use strict';

let studyList = null;
let studyView = null;
let studyDevices = null;
let studySession = null;
let studyInterval = null;
let studyBusy = false;

function studyApi(action, args = {}) {
  return api('/api/study', { method: 'POST', body: JSON.stringify({ action, ...args }) });
}

function studyRoot() { return document.getElementById('view-study'); }
function studyBtn(action, text, cls = '') {
  return '<button class="btn ' + cls + '" type="button" data-study-action="' + action + '">' + esc(text) + '</button>';
}
function studyOptions(items, active) {
  return items.map(([id, name]) => '<option value="' + esc(id) + '"' + (id === active ? ' selected' : '') + '>' + esc(name) + '</option>').join('');
}
function studySelect(name, items, active) {
  return '<select class="input" data-study-setting="' + name + '">' + studyOptions(items, active) + '</select>';
}
function studyInput(name, value, options = '') {
  return '<input class="input" data-study-setting="' + name + '" value="' + esc(value) + '" ' + options + ' />';
}
function studyTextarea(name, value, rows) {
  return '<textarea class="input" data-study-setting="' + name + '" rows="' + rows + '">' + esc(value) + '</textarea>';
}
function studyToggle(name, on) {
  return '<input class="toggle" type="checkbox" data-study-setting="' + name + '"' + (on ? ' checked' : '') + ' />';
}
function studyNotice(text) {
  const node = document.getElementById('study-notice');
  if (node) node.textContent = text;
}

async function openStudy() {
  if (!['localhost', '127.0.0.1', '[::1]'].includes(location.hostname)) {
    studyRoot().textContent = 'Study Copilot доступен в локальных настройках Fono.';
    return;
  }
  renderStudy();
  try {
    await studyReload(studyView?.profile.id);
    studyDevices = await studyApi('devices').catch(() => null);
    if (currentView() !== 'study') return;
    renderStudy();
    if (!studyDevices) studyNotice('Сервер аудио недоступен. Проверьте PipeWire или PulseAudio и утилиту pactl.');
    await pollStudy();
    if (currentView() === 'study' && !studyInterval) studyInterval = setInterval(pollStudy, 500);
  } catch (error) { studyNotice(error.message); }
}

function closeStudy() {
  if (studyInterval) clearInterval(studyInterval);
  studyInterval = null;
}

async function pollStudy() {
  try {
    studySession = await studyApi('status');
    renderStudyStatus();
  } catch (error) {
    studyNotice(error.message);
  }
}

async function studyReload(id) {
  studyList = await studyApi('list');
  const selected = studyList.profiles.find((p) => p.id === id) || studyList.profiles[0];
  studyView = selected ? await studyApi('view', { id: selected.id }) : null;
}

function renderStudyStatus() {
  const container = document.getElementById('study-status');
  if (!container || !studySession) return;
  const { phase, metrics, message, microphone_active } = studySession;
  const labels = {
    idle: 'Готов к запуску', preparing: 'Подготовка контекста', connecting: 'Подключение к Gemini',
    listening: 'Слушает', processing: 'Обрабатывает вопрос', speaking: 'Отвечает', paused: 'Пауза',
    reconnecting: 'Переподключение', error: 'Ошибка',
  };
  const active = phase !== 'idle' && phase !== 'error';
  const statusText = labels[phase] + (microphone_active ? ' · Микрофон включён' : '') + (message ? ' · ' + message : '');
  if (container.textContent !== statusText) container.textContent = statusText;
  for (const [action, disabled] of Object.entries({ start: active, stop: !active, pause: !active || phase === 'paused', resume: phase !== 'paused', cancel_reply: !['speaking', 'processing'].includes(phase) })) {
    const button = studyRoot().querySelector('[data-study-action="' + action + '"]');
    if (button) button.disabled = disabled || studyBusy;
  }
  const stats = document.getElementById('study-metrics');
  if (!stats) return;
  const values = metrics.first_audio_ms.slice().sort((a, b) => a - b);
  const percentile = (q) => values[Math.ceil(values.length * q) - 1];
  stats.textContent = (values.length ? 'Первый аудиофрагмент: медиана ' + percentile(0.5) + ' мс, P95 ' + percentile(0.95) + ' мс, ответов ' + values.length + '. ' : '')
    + (metrics.first_write_ms.length ? 'Последняя передача в проигрыватель: ' + metrics.first_write_ms.at(-1) + ' мс. ' : '')
    + (metrics.response_ms.length ? 'Последний ответ до конца генерации: ' + metrics.response_ms.at(-1) + ' мс. ' : '')
    + (metrics.interruptions || metrics.reconnections || metrics.playback_errors ? 'Прерываний: ' + metrics.interruptions + ', переподключений: ' + metrics.reconnections + ', ошибок аудио: ' + metrics.playback_errors + '.' : '');
}

function renderStudyFiles(materials) {
  return materials.map((material, index) => {
    const contents = material.sections.map((section) => (section.label ? section.label + '\n' : '') +
      (material.kind === 'code' ? section.text.split('\n').map((line, i) => (i + 1) + ' | ' + line).join('\n') : section.text)).join('\n\n');
    return '<details class="study-material"><summary>' + esc(material.path) + '</summary><pre>' + esc(contents) + '</pre>'
      + '<button class="btn danger" type="button" data-study-remove="' + index + '">Убрать из профиля</button></details>';
  }).join('');
}

function renderStudyProfile(profile, context) {
  const s = profile.settings;
  const deviceOptions = (kind, selected) => {
    const list = (studyDevices?.[kind] || []).map((device) => [device.id, device.name]);
    if (selected && !list.some(([id]) => id === selected)) list.push([selected, selected + ' (недоступно)']);
    return [['', 'По умолчанию при запуске'], ...list];
  };
  return '<div class="card study-card"><h2>Учебная сессия</h2>'
    + '<p>После запуска Fono передаёт микрофонное аудио и материалы из списка ниже в Google Gemini API.</p>'
    + '<p id="study-status" role="status">Проверка состояния…</p><div class="study-buttons">'
    + studyBtn('start', 'Запустить Voice Q&A', 'primary') + studyBtn('pause', 'Пауза') + studyBtn('resume', 'Продолжить')
    + studyBtn('cancel_reply', 'Прервать ответ') + studyBtn('stop', 'Остановить', 'danger') + '</div><p id="study-metrics" class="hint"></p></div>'
    + '<div class="card study-card"><h2>Материалы для Gemini</h2><p class="hint">' + context.files + ' файлов · '
    + context.characters.toLocaleString('ru') + ' символов · около ' + context.estimated_tokens.toLocaleString('ru')
    + ' токенов из ' + context.model_limit.toLocaleString('ru') + '. Бюджет материалов — ' + context.material_budget.toLocaleString('ru') + '.</p>'
    + (context.estimated_tokens > context.material_budget ? '<p role="alert">Контекст слишком большой. Уберите лишние файлы или импортируйте нужные разделы отдельно.</p>' : '')
    + '<div class="study-buttons">' + studyBtn('pick_files', 'Добавить файлы') + studyBtn('pick_directory', 'Добавить папку') + '</div>'
    + '<input hidden type="file" id="study-files" multiple accept=".cpp,.c,.h,.hpp,.asm,.s,.rs,.py,.java,.pdf,.docx,.txt,.md,.json,.toml,.yaml,.yml" />'
    + '<input hidden type="file" id="study-directory" webkitdirectory multiple />' + renderStudyFiles(profile.materials) + '</div>'
    + '<div class="card study-card"><h2>Профиль</h2>'
    + row('Название', '', studyInput('name', s.name, 'maxlength="120"'))
    + row('Описание лабораторной', '', studyTextarea('description', s.description, 3))
    + row('Дополнительные инструкции', '', studyTextarea('instructions', s.instructions, 3))
    + row('Текущий файл или символ', '', studyInput('focus', s.focus, 'list="study-focus-files"') + '<datalist id="study-focus-files">'
      + studyOptions(profile.materials.map((m) => [m.path, m.path]), '') + '</datalist>')
    + row('Язык ответа', '', studyInput('language', s.language))
    + row('Длина ответа', '', studySelect('answer_length', [['1–3 предложения', 'Кратко'], ['до 6 предложений', 'Подробно']], s.answer_length))
    + '<details class="study-material"><summary>Системный промпт</summary>' + studyTextarea('prompt', s.prompt ?? studyList.default_prompt, 7) + '</details>'
    + row('Хранить последнюю транскрипцию', 'Текст хранится локально. Аудио не сохраняется.', studyToggle('keep_transcript', s.keep_transcript))
    + '<div class="study-buttons">' + studyBtn('save', 'Сохранить профиль', 'primary') + studyBtn('show_transcript', 'Открыть транскрипцию')
    + studyBtn('clear_transcript', 'Очистить транскрипцию') + '</div><pre id="study-transcript" hidden></pre></div>'
    + '<div class="card study-card"><h2>Gemini Live и звук</h2>'
    + row('Модель', '', studySelect('model', studyList.models.map((m) => [m, m]), s.model))
    + row('Рассуждения', 'Минимальный уровень сокращает задержку. Gemini 3.8 Live сам выбирает глубину.', studySelect('thinking', [['MINIMAL', 'Минимум'], ['LOW', 'Низкие'], ['MEDIUM', 'Средние'], ['HIGH', 'Высокие']], s.thinking))
    + row('Голос', '', studyInput('voice', s.voice, 'maxlength="100"'))
    + row('Микрофон', '', studySelect('microphone', deviceOptions('inputs', s.microphone), s.microphone) + studyBtn('test_microphone', 'Проверить'))
    + row('Наушники или динамики', '', studySelect('output', deviceOptions('outputs', s.output), s.output) + studyBtn('test_output', 'Проверить'))
    + row('Громкость', '', studyInput('volume', String(s.volume), 'type="number" min="0" max="100"'))
    + row('Перебивать голосом', 'Включайте при работе в наушниках. Со встроенными динамиками используйте кнопку прерывания.', studyToggle('barge_in', s.barge_in))
    + '<div class="study-buttons">' + studyBtn('test_connection', 'Проверить Gemini API') + studyBtn('refresh_devices', 'Обновить устройства') + '</div></div>';
}

function renderStudy() {
  const root = studyRoot();
  root.innerHTML = '<div class="card study-card"><h1>Study Copilot</h1><p id="study-notice" role="status"></p>'
    + (studyList ? '<div class="study-buttons"><select class="input" id="study-picker" aria-label="Профиль лабораторной">'
      + studyOptions(studyList.profiles.map((p) => [p.id, p.name]), studyView?.profile.id) + '</select>'
      + studyBtn('create', 'Новый профиль') + studyBtn('pick_profile', 'Импорт профиля')
      + (studyView ? studyBtn('duplicate', 'Дублировать') + studyBtn('export_profile', 'Экспорт') + studyBtn('delete', 'Удалить', 'danger') : '')
      + '<input hidden type="file" id="study-profile-file" accept=".json,application/json" /></div>' : '') + '</div>'
    + (studyView ? renderStudyProfile(studyView.profile, studyView.context) : '');
  updateStudyThinking();
  renderStudyStatus();
}

function updateStudyThinking() {
  const model = studyRoot().querySelector('[data-study-setting="model"]');
  const thinking = studyRoot().querySelector('[data-study-setting="thinking"]');
  if (!model || !thinking) return;
  thinking.disabled = model.value === 'gemini-3.8-live';
  if (thinking.disabled) thinking.value = 'MINIMAL';
}

async function saveStudy() {
  const settings = { ...studyView.profile.settings };
  for (const control of studyRoot().querySelectorAll('[data-study-setting]')) {
    const name = control.dataset.studySetting;
    settings[name] = control.type === 'checkbox' ? control.checked : control.type === 'number' ? control.valueAsNumber : control.value;
  }
  if (settings.prompt === studyList.default_prompt) settings.prompt = null;
  studyView = await studyApi('save', { id: studyView.profile.id, settings });
}

async function importStudyMaterials(files, directory) {
  await saveStudy();
  const id = studyView.profile.id;
  const paths = new Map(Array.from(files, (file) => [directory ? file.webkitRelativePath.split('/').slice(1).join('/') : file.name, file]));
  let selected = Array.from(paths.keys());
  if (directory) {
    const rules = [];
    for (const [path, file] of paths) {
      if (path.split('/').at(-1) !== '.gitignore') continue;
      if (file.size > 64 * 1024) throw new Error('Файл правил превышает 64 КиБ: ' + path);
      rules.push({ path, text: await file.text() });
    }
    selected = (await studyApi('filter_directory', { paths: selected, rules })).paths;
  }
  const failures = [];
  let imported = 0;
  for (const path of selected) {
    const file = paths.get(path);
    try {
      if (file.size > 8 * 1024 * 1024) throw new Error('лимит 8 МиБ');
      studyNotice('Импорт ' + path + '…');
      const data = await new Promise((resolve, reject) => {
        const reader = new FileReader();
        reader.onerror = reject;
        reader.onload = () => resolve(reader.result.split(',')[1]);
        reader.readAsDataURL(file);
      });
      studyView = await studyApi('import_material', { id, path, data });
      imported++;
    } catch (error) { failures.push(path + ' — ' + (error.message ?? 'ошибка чтения')); }
  }
  renderStudy();
  const excluded = paths.size - selected.length;
  studyNotice('Добавлено файлов: ' + imported + (excluded ? '. Исключено правилами и фильтрами: ' + excluded : '')
    + (failures.length ? '. Ошибки: ' + failures.join('; ') : '.'));
}

function downloadStudy(profile) {
  const url = URL.createObjectURL(new Blob([JSON.stringify(profile, null, 2)], { type: 'application/json' }));
  const link = document.createElement('a');
  link.href = url;
  link.download = 'fono-study-' + profile.id + '.json';
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

async function studyAction(action) {
  const id = studyView?.profile.id;
  if (action === 'pick_files') { document.getElementById('study-files').click(); return; }
  if (action === 'pick_directory') { document.getElementById('study-directory').click(); return; }
  if (action === 'pick_profile') { document.getElementById('study-profile-file').click(); return; }
  if (action === 'delete' && !window.confirm('Удалить профиль и его транскрипцию?')) return;
  if (action === 'clear_transcript' && !window.confirm('Удалить сохранённую транскрипцию?')) return;
  if (action === 'show_transcript') {
    const turns = await studyApi('get_transcript', { id });
    const node = document.getElementById('study-transcript');
    node.textContent = turns.length ? turns.map((turn) => (turn.role === 'user' ? 'Вы' : 'Ассистент') + '\n' + turn.text).join('\n\n') : 'Транскрипции пока нет.';
    node.hidden = false;
    return;
  }
  if (action === 'create' || action === 'duplicate') {
    const view = await studyApi(action, action === 'duplicate' ? { id } : {});
    await studyReload(view.profile.id);
    renderStudy();
    return;
  }
  if (action === 'save' || action === 'start' || action.startsWith('test_') || action === 'export_profile') await saveStudy();
  if (action === 'start') {
    await studyApi('start', { id, confirmed_files: studyView.profile.materials.map((file) => file.path) });
  } else if (action === 'test_microphone') {
    studyNotice('Скажите несколько слов для проверки микрофона…');
    const { peak } = await studyApi(action, { id });
    studyNotice(peak > 0.01 ? 'Микрофон работает. Пиковый уровень: ' + Math.round(100 * peak) + '%.' : 'Сигнал слишком слабый. Проверьте микрофон и попробуйте снова.');
  } else if (action === 'test_output' || action === 'test_connection') {
    await studyApi(action, { id });
    studyNotice(action === 'test_output' ? 'Тестовый сигнал отправлен на выбранный выход.' : 'Выбранная модель приняла подключение.');
  } else if (action === 'export_profile') {
    downloadStudy(await studyApi(action, { id }));
  } else if (action === 'refresh_devices') {
    await saveStudy();
    studyDevices = await studyApi('devices');
    renderStudy();
  } else if (action === 'save') {
    await studyReload(id);
    renderStudy();
    studyNotice('Профиль сохранён.');
  } else if (action === 'delete' || action === 'clear_transcript') {
    await studyApi(action, { id });
    await studyReload(id);
    renderStudy();
  } else {
    await studyApi(action);
  }
  await pollStudy();
}

async function studyJob(work) {
  if (studyBusy) return;
  studyBusy = true;
  renderStudyStatus();
  try { await work(); } catch (error) { studyNotice(error.message); }
  finally { studyBusy = false; renderStudyStatus(); }
}

document.addEventListener('click', (event) => {
  const control = event.target.closest('#view-study [data-study-action], #view-study [data-study-remove]');
  if (!control) return;
  studyJob(async () => {
    if (control.dataset.studyAction) await studyAction(control.dataset.studyAction);
    else {
      await saveStudy();
      const { id, materials } = studyView.profile;
      studyView = await studyApi('remove_material', { id, path: materials[Number(control.dataset.studyRemove)].path });
      renderStudy();
    }
  });
});

document.addEventListener('change', (event) => {
  const control = event.target;
  if (!control.closest('#view-study')) return;
  studyJob(async () => {
    if (control.id === 'study-picker') {
      studyView = await studyApi('view', { id: control.value });
      renderStudy();
    } else if (control.id === 'study-files' || control.id === 'study-directory') {
      if (control.files.length) await importStudyMaterials(control.files, control.id === 'study-directory');
      control.value = '';
    } else if (control.id === 'study-profile-file' && control.files.length) {
      const file = control.files[0];
      if (file.size > 8 * 1024 * 1024) throw new Error('Импортируемый профиль превышает 8 МиБ.');
      const view = await studyApi('import_profile', { profile: JSON.parse(await file.text()) });
      await studyReload(view.profile.id);
      renderStudy();
    } else if (control.dataset.studySetting === 'model') updateStudyThinking();
  });
});
