(() => {
  const $ = (id) => document.getElementById(id);
  const state = { token: localStorage.getItem('zera-token') || '', notes: [], current: null, dirty: false, view: 'capture' };

  const status = (msg) => { $('status').textContent = msg || ''; };
  const hint = (msg) => { $('capture-hint').textContent = msg || ''; };

  function setView(view) {
    state.view = view;
    $('capture-view').classList.toggle('hidden', view !== 'capture');
    $('review-view').classList.toggle('hidden', view !== 'review');
    $('tab-capture').classList.toggle('active', view === 'capture');
    $('tab-review').classList.toggle('active', view === 'review');
  }

  async function api(path, options = {}) {
    const opts = { ...options, headers: { ...(options.headers || {}) } };
    if (state.token) opts.headers.Authorization = `Bearer ${state.token}`;
    if (opts.body && typeof opts.body !== 'string') {
      opts.headers['Content-Type'] = 'application/json';
      opts.body = JSON.stringify(opts.body);
    }
    const res = await fetch(path, opts);
    if (res.status === 401) {
      $('app').classList.add('hidden');
      status('Token inválido');
      throw new Error('Token inválido');
    }
    if (!res.ok) {
      const text = await res.text().catch(() => '');
      throw new Error(text || `HTTP ${res.status}`);
    }
    if (res.status === 204) return null;
    return res.json();
  }

  async function enter() {
    state.token = $('token').value.trim();
    if (!state.token) { status('Escribe el token'); return; }
    localStorage.setItem('zera-token', state.token);
    try {
      await api('/api/health');
      $('app').classList.remove('hidden');
      status('Conectado');
      setView('capture');
      await refresh();
    } catch (e) { status(e.message); }
  }

  async function refresh() {
    const q = $('search').value.trim();
    state.notes = q ? await api('/api/search', { method: 'POST', body: { query: q } })
                    : await api('/api/notes');
    const list = $('notes');
    list.innerHTML = '';
    for (const note of state.notes) {
      const li = document.createElement('li');
      li.textContent = note.title;
      const small = document.createElement('small');
      small.textContent = note.path + (note.tags.length ? `  ·  ${note.tags.join(', ')}` : '');
      li.appendChild(small);
      if (state.current === note.path) li.classList.add('active');
      li.addEventListener('click', () => open(note.path));
      list.appendChild(li);
    }
    status(`${state.notes.length} notas`);
  }

  async function capture() {
    const text = $('capture-text').value.trim();
    if (!text) { hint('Escribe algo primero'); return; }
    const button = $('capture-save');
    button.disabled = true;
    hint('Clasificando…');
    try {
      const res = await api('/api/capture', { method: 'POST', body: { content: text } });
      $('capture-text').value = '';
      hint(`${res.classified ? 'Clasificada' : 'Guardada en inbox'} · ${res.folder || 'raíz'} · ${res.tags.join(', ') || 'sin etiquetas'}`);
      status('Nota guardada');
      await refresh();
    } catch (e) {
      hint(`Error: ${e.message}`);
    } finally {
      button.disabled = false;
    }
  }

  async function open(path) {
    if (state.dirty && !confirm('Hay cambios sin guardar. ¿Descartarlos?')) return;
    const note = await api(`/api/notes/${encodeURI(path)}`);
    state.current = note.path;
    state.dirty = false;
    $('current').textContent = note.path;
    $('editor').value = note.content;
    const inFolder = note.path.split('/').slice(0, -1).join('/');
    const declared = note.content.match(/^carpeta:\s*(.*)$/m);
    $('folder-edit').value = declared ? declared[1].trim() : inFolder;
    const declaredTags = note.content.match(/^tags:\s*(.*)$/m);
    $('tag-edit').value = declaredTags
      ? declaredTags[1].replace(/#/g, '').trim()
      : '';
    setView('review');
    refresh();
  }

  async function save() {
    if (!state.current) { status('Selecciona una nota'); return; }
    await api(`/api/notes/${encodeURI(state.current)}`, {
      method: 'PUT', body: { content: $('editor').value },
    });
    state.dirty = false;
    status('Guardada');
    refresh();
  }

  async function reclassify() {
    if (!state.current) { status('Selecciona una nota'); return; }
    const tags = $('tag-edit').value.split(',').map((t) => t.trim()).filter(Boolean);
    const res = await api('/api/reclassify', {
      method: 'POST',
      body: { path: state.current, tags, folder: $('folder-edit').value.trim() },
    });
    state.current = res.path;
    state.dirty = false;
    $('current').textContent = res.path;
    status('Reclasificada');
    await refresh();
    await open(res.path);
  }

  async function create() {
    const name = $('new-name').value.trim();
    if (!name) { status('Escribe un nombre'); return; }
    const note = await api('/api/notes', { method: 'POST', body: { name } });
    $('new-name').value = '';
    await refresh();
    await open(note.path);
  }

  async function remove() {
    if (!state.current || !confirm(`¿Borrar ${state.current}?`)) return;
    await api(`/api/notes/${encodeURI(state.current)}`, { method: 'DELETE' });
    state.current = null;
    state.dirty = false;
    $('editor').value = '';
    $('current').textContent = 'Sin nota';
    status('Borrada');
    refresh();
  }

  async function commit() {
    const res = await api('/api/git/commit', { method: 'POST', body: { message: '' } });
    status(`Backup ${res.hash || 'listo'}`);
  }

  async function log() {
    const box = $('log');
    const commits = await api('/api/git/log');
    box.textContent = commits.map(c => `${c.hash} ${c.date} ${c.message}\n  ${c.files.join(', ')}`).join('\n\n') || 'Sin historial';
    box.classList.remove('hidden');
  }

  async function ask() {
    const prompt = $('ai-prompt').value.trim();
    if (!prompt) { status('Escribe una pregunta'); return; }
    const box = $('ai-result');
    box.textContent = 'Pensando…';
    box.classList.remove('hidden');
    try {
      const res = await api('/api/ai', {
        method: 'POST',
        body: { prompt: `${prompt}\n\nNota actual (${state.current || 'ninguna'}):\n${$('editor').value}` },
      });
      box.textContent = res.text;
    } catch (e) { box.textContent = `Error: ${e.message}`; }
  }

  $('login').addEventListener('click', enter);
  $('token').addEventListener('keydown', (e) => { if (e.key === 'Enter') enter(); });
  $('tab-capture').addEventListener('click', () => setView('capture'));
  $('tab-review').addEventListener('click', () => { setView('review'); refresh(); });
  $('capture-save').addEventListener('click', capture);
  $('capture-text').addEventListener('keydown', (e) => {
    if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') capture();
  });
  $('reclassify-save').addEventListener('click', reclassify);
  $('refresh').addEventListener('click', refresh);
  $('new-note').addEventListener('click', create);
  $('save').addEventListener('click', save);
  $('delete').addEventListener('click', remove);
  $('git-commit').addEventListener('click', commit);
  $('git-log').addEventListener('click', log);
  $('ai-ask').addEventListener('click', ask);
  $('editor').addEventListener('input', () => { state.dirty = true; status('Cambios sin guardar'); });
  document.addEventListener('keydown', (e) => {
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 's') { e.preventDefault(); save(); }
  });
  if (state.token) {
    $('token').value = state.token;
    enter();
  }
  if ('serviceWorker' in navigator) navigator.serviceWorker.register('/sw.js').catch(() => {});
})();
