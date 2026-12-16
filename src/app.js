(() => {
  'use strict';

  /* ---------- helpers ---------- */
  const B = location.pathname.replace(/\/+$/, '');
  const $ = (s, r = document) => r.querySelector(s);
  const $$ = (s, r = document) => Array.from(r.querySelectorAll(s));
  const NS = 'http://www.w3.org/2000/svg';

  function h(tag, attrs, ...kids) {
    const n = document.createElement(tag);
    if (attrs) {
      for (const [k, v] of Object.entries(attrs)) {
        if (v == null || v === false) continue;
        if (k === 'class') n.className = v;
        else if (k === 'dataset') Object.assign(n.dataset, v);
        else if (k === 'style') n.style.cssText = v;
        else if (k.startsWith('on') && typeof v === 'function') n.addEventListener(k.slice(2), v);
        else n.setAttribute(k, v === true ? '' : String(v));
      }
    }
    for (const kid of kids.flat(3)) {
      if (kid == null || kid === '') continue;
      n.append(kid.nodeType ? kid : document.createTextNode(String(kid)));
    }
    return n;
  }

  function svg(name, cls = '') {
    const s = document.createElementNS(NS, 'svg');
    s.setAttribute('class', 'i ' + cls);
    s.setAttribute('aria-hidden', 'true');
    const u = document.createElementNS(NS, 'use');
    u.setAttribute('href', '#i-' + name);
    s.append(u);
    return s;
  }

  const KIND_ICON = { image: 'image', video: 'video', audio: 'audio', doc: 'doc', archive: 'archive', file: 'file' };
  const KIND_LABEL = { image: 'Imagen', video: 'Video', audio: 'Audio', doc: 'Documento', archive: 'Comprimido', file: 'Archivo' };

  /* Espejo de store.rs — la tabla canónica vive en el servidor. */
  const EXT_KIND = {
    image: ['jpg', 'jpeg', 'png', 'gif', 'webp', 'avif', 'bmp', 'svg', 'tif', 'tiff'],
    video: ['mp4', 'm4v', 'mov', 'webm', 'mkv', 'avi', 'ogv'],
    audio: ['mp3', 'm4a', 'wav', 'ogg', 'oga', 'flac', 'aac', 'opus'],
    doc: ['pdf', 'doc', 'docx', 'xls', 'xlsx', 'ppt', 'pptx', 'txt', 'md', 'csv', 'rtf', 'pages', 'numbers', 'key', 'json'],
    archive: ['zip', 'rar', '7z', 'tar', 'gz', 'tgz', 'bz2', 'xz'],
  };
  const TEXT_EXT = new Set(['txt', 'md', 'csv', 'json', 'log', 'srt', 'vtt', 'ini', 'yml', 'yaml', 'toml', 'xml', 'html', 'htm', 'css', 'js', 'ts']);

  function extOf(name) {
    const i = name.lastIndexOf('.');
    return i >= 0 ? name.slice(i + 1).toLowerCase() : '';
  }

  /* ---------- format ---------- */
  function fmtSize(n) {
    if (!n) return '0 B';
    const u = ['B', 'KB', 'MB', 'GB', 'TB'];
    let i = 0, v = n;
    while (v >= 1024 && i < u.length - 1) { v /= 1024; i++; }
    const d = i > 0 && v < 10 ? 1 : 0;
    return v.toLocaleString('es', { minimumFractionDigits: d, maximumFractionDigits: d }) + ' ' + u[i];
  }
  const dShort = new Intl.DateTimeFormat('es', { day: 'numeric', month: 'short' });
  const dLong = new Intl.DateTimeFormat('es', { day: 'numeric', month: 'short', year: 'numeric' });
  const rtf = new Intl.RelativeTimeFormat('es', { numeric: 'auto' });
  function fmtWhen(ms) {
    if (!ms) return '';
    const s = (Date.now() - ms) / 1000;
    if (s < 45) return 'recién';
    if (s < 3600) return rtf.format(-Math.round(s / 60), 'minute');
    if (s < 86400) return rtf.format(-Math.round(s / 3600), 'hour');
    if (s < 86400 * 7) return rtf.format(-Math.round(s / 86400), 'day');
    const d = new Date(ms);
    return d.getFullYear() === new Date().getFullYear() ? dShort.format(d) : dLong.format(d);
  }

  const enc = encodeURIComponent;

  /* ---------- colección ----------
     Dueña de ítems, filtro, orden y selección. El resto solo la consulta. */
  const collection = (() => {
    let items = [];
    let q = '';
    let kind = 'all';
    let sort = 'recent';
    const sel = new Set();
    let lastPick = null;

    function visible() {
      const needle = q.trim().toLowerCase();
      const arr = items.filter(it =>
        (kind === 'all' || it.kind === kind) &&
        (!needle || it.name.toLowerCase().includes(needle))
      );
      const byName = (a, b) => a.name.localeCompare(b.name, 'es', { numeric: true, sensitivity: 'base' });
      if (sort === 'old') arr.sort((a, b) => a.time - b.time);
      else if (sort === 'name') arr.sort(byName);
      else if (sort === 'size') arr.sort((a, b) => b.size - a.size || byName(a, b));
      else arr.sort((a, b) => b.time - a.time);
      return arr;
    }

    function toggleSel(name, { shiftKey } = {}) {
      const arr = visible();
      const idx = arr.findIndex(i => i.name === name);
      if (shiftKey && lastPick) {
        const j = arr.findIndex(i => i.name === lastPick);
        if (j > -1 && idx > -1) {
          const [a, b] = j < idx ? [j, idx] : [idx, j];
          const add = !sel.has(name);
          for (let i = a; i <= b; i++) add ? sel.add(arr[i].name) : sel.delete(arr[i].name);
        }
      } else if (sel.has(name)) {
        sel.delete(name);
      } else {
        sel.add(name);
      }
      lastPick = name;
    }

    return {
      setItems(next) { items = Array.isArray(next) ? next : []; },
      upsert(item) { items = [item, ...items.filter(x => x.name !== item.name)]; },
      find(name) { return items.find(x => x.name === name); },
      visible,
      toggleSel,
      clearSel() { sel.clear(); },
      pruneSel(aliveNames) {
        const alive = aliveNames instanceof Set ? aliveNames : new Set(aliveNames);
        for (const n of [...sel]) if (!alive.has(n)) sel.delete(n);
      },
      select(names) { for (const n of names) sel.add(n); },
      resetPick() { lastPick = null; },
      isSelected(name) { return sel.has(name); },
      selectedNames() { return [...sel]; },
      setQ(v) { q = v; lastPick = null; },
      setKind(v) { kind = v; lastPick = null; },
      setSort(v) { sort = v; },
      count() { return items.length; },
      selCount() { return sel.size; },
      all() { return items.slice(); },
      qValue() { return q; },
      kindValue() { return kind; },
      sortValue() { return sort; },
    };
  })();

  /* ---------- cliente del servidor ----------
     Único lugar con fetch/XHR. Los errores traen el texto del servidor. */
  const client = (() => {
    let savedEtag = null;

    function fileUrl(name) { return B + '/f/' + enc(name); }
    function dlUrl(name) { return fileUrl(name) + '?dl=1'; }
    // Solo llamar cuando item.thumb es true.
    function thumbUrl(it) { return B + '/t/' + enc(it.name) + '?v=' + it.time; }

    async function serverError(r) {
      const body = await r.text().catch(() => '');
      const text = (body || '').trim();
      const err = new Error(text || ('http ' + r.status));
      err.status = r.status;
      err.serverText = text;
      return err;
    }

    async function list(ifNoneMatchEtag) {
      const headers = {};
      if (ifNoneMatchEtag) headers['If-None-Match'] = ifNoneMatchEtag;
      const r = await fetch(B + '/api/files', { cache: 'no-store', headers });
      if (r.status === 304) return { notModified: true, items: null, etag: savedEtag };
      if (!r.ok) throw await serverError(r);
      savedEtag = r.headers.get('etag');
      const items = await r.json();
      if (!Array.isArray(items)) throw new Error('bad payload');
      return { notModified: false, items, etag: savedEtag };
    }

    async function remove(name) {
      const r = await fetch(B + '/api/files/' + enc(name), { method: 'DELETE' });
      if (!r.ok) throw await serverError(r);
    }

    function upload(file, callbacks = {}) {
      const xhr = new XMLHttpRequest();
      xhr.open('POST', B + '/api/upload');
      xhr.upload.onprogress = (e) => { if (callbacks.onprogress) callbacks.onprogress(e); };
      xhr.onload = () => { if (callbacks.onload) callbacks.onload(xhr.status, xhr.responseText); };
      xhr.onerror = () => { if (callbacks.onerror) callbacks.onerror(); };
      xhr.onabort = () => { if (callbacks.onabort) callbacks.onabort(); };
      const fd = new FormData();
      fd.append('f', file, file.name || 'archivo');
      xhr.send(fd);
      return xhr;
    }

    function zipUrl(names) {
      return B + '/api/zip?' + names.map(n => 'n=' + enc(n)).join('&');
    }
    function zipAllUrl() { return B + '/api/zip?all=1'; }
    function qrUrl() { return B + '/qr'; }

    // Vista previa de texto en el visor.
    async function fileBuffer(name) {
      const r = await fetch(fileUrl(name));
      if (!r.ok) throw await serverError(r);
      return r.arrayBuffer();
    }

    async function qrUrlText() {
      const r = await fetch(B + '/url');
      if (!r.ok) throw await serverError(r);
      return r.text();
    }

    return {
      list, remove, upload, zipUrl, zipAllUrl, qrUrl, fileUrl, dlUrl, thumbUrl, fileBuffer, qrUrlText,
      currentEtag() { return savedEtag; },
      invalidateEtag() { savedEtag = null; },
    };
  })();

  /* ---------- estado global de la interfaz ---------- */
  const st = {
    view: localStorage.getItem('cueva-view') === 'list' ? 'list' : 'grid',
    selecting: false,
    loading: true,
    online: true,
  };

  /* ---------- toasts ---------- */
  const toastBox = $('#toasts');
  function toast(text, opt = {}) {
    const kind = opt.kind || 'ok';
    const t = h('div', { class: 'toast' + (kind === 'error' ? ' error' : '') },
      svg(kind === 'error' ? 'alert' : 'check-circle'),
      h('span', {}, text)
    );
    toastBox.append(t);
    while (toastBox.children.length > 3) toastBox.firstElementChild.remove();
    setTimeout(() => {
      t.classList.add('out');
      setTimeout(() => t.remove(), 200);
    }, opt.ms || 4200);
  }

  /* ---------- theme ---------- */
  const themeColor = $('#themeColor');
  function applyTheme(t) {
    document.documentElement.dataset.theme = t;
    $('#themeIcon').setAttribute('href', t === 'dark' ? '#i-sun' : '#i-moon');
    $('#themeBtn').setAttribute('aria-label', t === 'dark' ? 'Cambiar a tema claro' : 'Cambiar a tema oscuro');
    themeColor.setAttribute('content', t === 'dark' ? '#151112' : '#fbf8f4');
  }
  applyTheme(document.documentElement.dataset.theme === 'dark' ? 'dark' : 'light');
  $('#themeBtn').addEventListener('click', () => {
    const next = document.documentElement.dataset.theme === 'dark' ? 'light' : 'dark';
    applyTheme(next);
    try { localStorage.setItem('cueva-theme', next); } catch (e) {}
  });

  /* ---------- render ---------- */
  const grid = $('#grid');
  const emptyState = $('#emptyState');
  const countEl = $('#count');

  function placeholder(it) {
    const k = it.kind;
    const ext = extOf(it.name);
    return h('div', { class: 'card-ph' },
      svg(KIND_ICON[k]),
      ext ? h('span', { class: 'card-ext' }, ext) : null
    );
  }

  function makeCard(it) {
    const name = it.name;
    const isSel = collection.isSelected(name);
    const card = h('article', {
      class: 'card' + (isSel ? ' is-selected' : ''),
      role: 'listitem',
      dataset: { name },
    });

    const check = h('button', {
      class: 'card-check', type: 'button', role: 'checkbox',
      'aria-checked': String(isSel),
      'aria-label': 'Seleccionar ' + name,
      onclick: (e) => { e.stopPropagation(); toggleSel(name, { shiftKey: e.shiftKey }); },
    }, svg('check'));

    const thumb = h('button', {
      class: 'card-thumb', type: 'button',
      'aria-label': 'Vista previa de ' + name,
      onclick: (e) => activate(name, e),
    });
    if (it.thumb) {
      const img = h('img', {
        src: client.thumbUrl(it),
        alt: '', loading: 'lazy', decoding: 'async',
      });
      img.addEventListener('load', () => img.classList.add('is-loaded'), { once: true });
      img.addEventListener('error', () => { img.remove(); thumb.append(placeholder(it)); }, { once: true });
      thumb.append(img);
    } else {
      thumb.append(placeholder(it));
    }

    const tools = h('div', { class: 'card-tools' },
      h('button', {
        class: 'icon-btn', type: 'button', 'data-act': 'copy', title: 'Copiar enlace',
        'aria-label': 'Copiar enlace de ' + name,
        onclick: (e) => { e.stopPropagation(); copyLink(name); },
      }, svg('link')),
      h('button', {
        class: 'icon-btn', type: 'button', 'data-act': 'view', title: 'Vista previa',
        'aria-label': 'Vista previa de ' + name,
        onclick: (e) => { e.stopPropagation(); openViewer(name); },
      }, svg('eye')),
      h('a', {
        class: 'icon-btn', href: client.dlUrl(name), download: name, 'data-act': 'dl',
        title: 'Descargar', 'aria-label': 'Descargar ' + name,
        onclick: (e) => e.stopPropagation(),
      }, svg('download')),
      h('button', {
        class: 'icon-btn danger', type: 'button', 'data-act': 'del', title: 'Eliminar',
        'aria-label': 'Eliminar ' + name,
        onclick: (e) => { e.stopPropagation(); askDelete([name]); },
      }, svg('trash'))
    );

    const meta = h('p', { class: 'card-meta' },
      h('span', { class: 'sz' }, fmtSize(it.size)),
      h('span', { class: 'dot', 'aria-hidden': 'true' }),
      h('span', { class: 'when' }, fmtWhen(it.time))
    );

    const body = h('div', { class: 'card-body' },
      h('button', {
        class: 'card-name', type: 'button', title: name,
        onclick: (e) => activate(name, e),
      }, name),
      meta
    );

    card.append(check, thumb, tools, body);
    card.addEventListener('click', (e) => {
      if (e.target.closest('button, a')) return;
      if (st.selecting) {
        e.preventDefault();
        toggleSel(name, { shiftKey: e.shiftKey });
      } else {
        openViewer(name);
      }
    });
    return card;
  }

  function activate(name, ev) {
    if (st.selecting || ev.shiftKey || ev.metaKey || ev.ctrlKey) {
      toggleSel(name, { shiftKey: ev.shiftKey });
    } else {
      openViewer(name);
    }
  }

  function render() {
    const arr = collection.visible();
    const allItems = collection.all();
    const total = allItems.length;

    // header stats
    if (st.loading) {
      countEl.textContent = 'cargando…';
    } else {
      let bytes = 0;
      for (const it of allItems) bytes += it.size;
      countEl.replaceChildren(
        document.createTextNode(total === 0 ? 'vacío' : total + (total === 1 ? ' archivo' : ' archivos')),
        h('span', { class: 'meta-size' }, ' · ' + fmtSize(bytes)),
      );
    }

    // chips
    const counts = { all: total };
    for (const it of allItems) { const k = it.kind; counts[k] = (counts[k] || 0) + 1; }
    const curKind = collection.kindValue();
    for (const btn of $$('#chips .chip')) {
      const k = btn.dataset.kind;
      btn.setAttribute('aria-pressed', String(curKind === k));
      const n = $('.chip-n', btn);
      const v = counts[k] || 0;
      n.textContent = k === 'all' || v > 0 ? String(v) : '';
      btn.hidden = k !== 'all' && v === 0 && curKind !== k;
    }

    $('#filesHint').textContent = st.loading ? ''
      : arr.length === total ? (total === 1 ? '1 archivo' : total + ' archivos')
      : arr.length + ' de ' + total;
    $('#zipAll').disabled = total === 0;

    // grid
    grid.classList.toggle('is-list', st.view === 'list');
    grid.classList.toggle('is-selecting', st.selecting);
    const frag = document.createDocumentFragment();
    for (const it of arr) frag.append(makeCard(it));
    grid.replaceChildren(frag);
    grid.hidden = arr.length === 0;

    // empty / no results
    const showEmpty = !st.loading && arr.length === 0;
    emptyState.hidden = !showEmpty;
    if (showEmpty) {
      const offline = !st.online;
      const none = total === 0 && !offline;
      const filtered = total > 0;
      $('#emptyTitle').textContent = offline ? 'Sin conexión' : none ? 'Todavía no hay archivos' : 'Nada coincide';
      $('#emptyBody').textContent = offline
        ? 'No pudimos hablar con Cueva. Revisá que estés en la misma red wifi y volvé a intentar.'
        : none
          ? 'Subí tu primera foto o archivo con los botones de arriba, arrastralo a la ventana o pegalo con Ctrl+V.'
          : 'Probá con otra búsqueda o quitá los filtros para ver todo.';
      const act = $('#emptyAction');
      act.hidden = false;
      act.textContent = offline ? 'Reintentar' : filtered ? 'Quitar filtros' : 'Subir archivos';
      act.onclick = () => offline ? refresh(true) : filtered ? clearFilters() : $('#fileAny').click();
    }

    renderBulk();
  }

  function renderBulk() {
    const n = collection.selCount();
    const show = st.selecting || n > 0;
    const bar = $('#bulk');
    bar.hidden = !show;
    document.body.classList.toggle('has-bulk', show);
    $('#bulkCount').textContent = n === 0 ? 'Nada seleccionado' : n === 1 ? '1 archivo' : n + ' archivos';
    $('#bulkZip').disabled = n === 0;
    $('#bulkDel').disabled = n === 0;
    $('#bulkAll').setAttribute('aria-label', n === collection.visible().length && n > 0 ? 'Deseleccionar todo' : 'Seleccionar todo');
  }

  function syncSel() {
    for (const c of $$('.card', grid)) {
      const on = collection.isSelected(c.dataset.name);
      c.classList.toggle('is-selected', on);
      const cb = $('.card-check', c);
      if (cb) cb.setAttribute('aria-checked', String(on));
    }
    renderBulk();
  }

  function toggleSel(name, { shiftKey } = {}) {
    collection.toggleSel(name, { shiftKey });
    syncSel();
  }

  function setSelecting(on) {
    st.selecting = on;
    if (!on) collection.clearSel();
    $('#selBtn').setAttribute('aria-pressed', String(on));
    $('#selBtn .lbl').textContent = on ? 'Listo' : 'Seleccionar';
    render();
  }

  function clearFilters() {
    collection.setQ('');
    collection.setKind('all');
    $('#q').value = '';
    render();
  }

  /* ---------- data ---------- */
  function upsertItem(item) {
    st.loading = false;
    collection.upsert(item);
    client.invalidateEtag();
    render();
  }

  async function refresh(force) {
    let result;
    try {
      result = await client.list(force ? null : client.currentEtag());
    } catch (e) {
      setOnline(false);
      if (e && e.serverText) {
        console.error(e.serverText);
        if (force) toast(e.serverText, { kind: 'error' });
      }
      if (st.loading || !collection.count()) { st.loading = false; render(); }
      return;
    }
    const wasOffline = !st.online;
    setOnline(true);
    if (result.notModified) {
      if (st.loading) { st.loading = false; render(); }
      else if (wasOffline) render();
      return;
    }
    st.loading = false;
    collection.setItems(result.items);

    // limpiar selección de archivos que ya no están
    collection.pruneSel(result.items.map(i => i.name));

    render();
    syncViewerAfterRefresh();
  }

  function setOnline(on) {
    if (on === st.online && $('#netBtn').hidden === on) return;
    st.online = on;
    $('#netBtn').hidden = on;
    if (!on) countEl.textContent = 'sin conexión';
  }

  /* ---------- selection actions ---------- */
  $('#selBtn').addEventListener('click', () => setSelecting(!st.selecting));
  $('#bulkCancel').addEventListener('click', () => setSelecting(false));
  $('#bulkAll').addEventListener('click', () => {
    const arr = collection.visible();
    if (collection.selCount() === arr.length && arr.length) collection.clearSel();
    else collection.select(arr.map(i => i.name));
    collection.resetPick();
    syncSel();
  });
  $('#bulkZip').addEventListener('click', downloadSelection);
  $('#bulkDel').addEventListener('click', () => askDelete(collection.selectedNames()));

  function downloadSelection() {
    const names = collection.selectedNames();
    if (!names.length) return;
    if (names.length === 1) {
      triggerDownload(client.dlUrl(names[0]), names[0]);
      toast('Descargando ' + names[0]);
      return;
    }
    triggerDownload(client.zipUrl(names));
    toast('Preparando ZIP con ' + names.length + ' archivos…');
  }

  function triggerDownload(href, name) {
    const a = h('a', { href, download: name || null, style: 'display:none' });
    document.body.append(a);
    a.click();
    setTimeout(() => a.remove(), 1000);
  }

  /* ---------- viewer ---------- */
  const viewer = $('#viewer');
  const vMedia = $('#vMedia');
  let viewName = null;
  let textToken = 0;

  function fillViewerChrome() {
    const it = collection.find(viewName);
    if (!it) return;
    const arr = collection.visible();
    const i = arr.findIndex(x => x.name === viewName);
    $('#vTitle').textContent = it.name;
    $('#vTitle').title = it.name;
    $('#vMeta').textContent = [KIND_LABEL[it.kind], fmtSize(it.size), fmtWhen(it.time)].filter(Boolean).join(' · ');
    $('#vDl').href = client.dlUrl(it.name);
    $('#vDl').download = it.name;
    $('#vOpen').href = client.fileUrl(it.name);
    $('#vOpenM').href = client.fileUrl(it.name);
    $('#vCount').textContent = i > -1 ? (i + 1) + ' de ' + arr.length : '';
    for (const b of [$('#vPrev'), $('#vPrevM')]) b.disabled = i <= 0;
    for (const b of [$('#vNext'), $('#vNextM')]) b.disabled = i < 0 || i >= arr.length - 1;
    $('#vHint').textContent = it.kind === 'image' ? 'Clic en la imagen para ampliar' : '';
    document.title = it.name + ' · Cueva';
  }

  // si el visor quedó apuntando a algo borrado, cerrar o saltar
  function syncViewerAfterRefresh() {
    if (!viewer.open) return;
    if (viewName && !collection.find(viewName)) {
      const arr = collection.visible();
      if (arr.length) openViewer(arr[0].name, true);
      else viewer.close();
    } else {
      fillViewerChrome();
    }
  }

  function openViewer(name, keep) {
    const it = collection.find(name);
    if (!it) return;
    const changed = viewName !== name;
    viewName = name;
    fillViewerChrome();
    if (changed) buildMedia(it);
    if (!viewer.open) {
      viewer.showModal();
      viewer.focus({ preventScroll: true });
    }
    document.body.classList.add('no-scroll');
  }

  function buildMedia(it) {
    vMedia.replaceChildren();
    vMedia.classList.remove('is-zoom');
    vMedia.style.backgroundImage = '';
    const token = ++textToken;
    const k = it.kind;
    const url = client.fileUrl(it.name);

    if (k === 'image') {
      // la miniatura ya está en caché del navegador: se ve al instante mientras baja el original
      if (it.thumb) vMedia.style.backgroundImage = 'url("' + client.thumbUrl(it) + '")';
      const img = h('img', { src: url, alt: it.name });
      img.addEventListener('click', () => vMedia.classList.toggle('is-zoom'));
      vMedia.append(img);
      vMedia.style.touchAction = 'pan-y pinch-zoom';
    } else if (k === 'video') {
      vMedia.append(h('video', { src: url, controls: true, playsinline: true, preload: 'metadata' }));
      vMedia.style.touchAction = 'auto';
    } else if (k === 'audio') {
      vMedia.append(h('audio', { src: url, controls: true, preload: 'metadata' }));
      vMedia.style.touchAction = 'auto';
    } else if (k === 'doc' && extOf(it.name) === 'pdf') {
      vMedia.append(h('iframe', { src: url + '#view=FitH', title: it.name }));
      vMedia.style.touchAction = 'auto';
    } else if (TEXT_EXT.has(extOf(it.name))) {
      const pre = h('pre', { class: 'pv-text' }, 'Cargando…');
      vMedia.append(pre);
      vMedia.style.touchAction = 'auto';
      client.fileBuffer(it.name).then(buf => {
        if (token !== textToken) return;
        if (buf.byteLength > 512 * 1024) { pre.textContent = 'Archivo muy grande para vista previa. Descargalo para abrirlo.'; return; }
        pre.textContent = new TextDecoder().decode(buf).slice(0, 200000);
      }).catch(() => { if (token === textToken) pre.textContent = 'No se pudo cargar la vista previa.'; });
    } else {
      vMedia.style.touchAction = 'auto';
      vMedia.append(h('div', { class: 'v-ph' },
        svg(KIND_ICON[k], 'big'),
        h('p', {}, 'Este tipo de archivo no tiene vista previa. Descargalo para abrirlo con la app que corresponda.')
      ));
    }
  }

  function step(delta) {
    const arr = collection.visible();
    const i = arr.findIndex(x => x.name === viewName);
    const j = i + delta;
    if (j < 0 || j >= arr.length) return;
    openViewer(arr[j].name);
  }

  const copyCurrent = () => { if (viewName) copyLink(viewName); };
  $('#vCopy').addEventListener('click', copyCurrent);
  $('#vCopyM').addEventListener('click', copyCurrent);
  $('#vClose').addEventListener('click', () => viewer.close());
  for (const b of [$('#vPrev'), $('#vPrevM')]) b.addEventListener('click', () => step(-1));
  for (const b of [$('#vNext'), $('#vNextM')]) b.addEventListener('click', () => step(1));

  viewer.addEventListener('close', () => {
    document.body.classList.remove('no-scroll');
    vMedia.replaceChildren();
    vMedia.classList.remove('is-zoom');
    vMedia.style.backgroundImage = '';
    viewName = null;
    textToken++;
    document.title = 'Cueva · compartir archivos';
  });
  viewer.addEventListener('click', (e) => { if (e.target === viewer) viewer.close(); });

  viewer.addEventListener('keydown', (e) => {
    if (e.key === 'ArrowLeft') { e.preventDefault(); step(-1); }
    else if (e.key === 'ArrowRight') { e.preventDefault(); step(1); }
  });

  // swipe
  let sw = null;
  vMedia.addEventListener('pointerdown', (e) => {
    if (vMedia.classList.contains('is-zoom') || e.target.closest('video, audio, iframe')) return;
    sw = { x: e.clientX, y: e.clientY, t: Date.now(), id: e.pointerId };
  });
  vMedia.addEventListener('pointerup', (e) => {
    if (!sw || e.pointerId !== sw.id) return;
    const dx = e.clientX - sw.x, dy = e.clientY - sw.y;
    const quick = Date.now() - sw.t < 700;
    sw = null;
    if (quick && Math.abs(dx) > 60 && Math.abs(dx) > Math.abs(dy) * 1.4) step(dx < 0 ? 1 : -1);
    else if (quick && dy > 90 && Math.abs(dy) > Math.abs(dx) * 1.4) viewer.close();
  });
  vMedia.addEventListener('pointercancel', () => { sw = null; });

  /* ---------- confirm ---------- */
  function askConfirm({ title, body, confirm = 'Eliminar', danger = true }) {
    const dlg = $('#confirm');
    $('#confirmTitle').textContent = title;
    $('#confirmBody').textContent = body;
    const ok = $('#confirmOk');
    ok.textContent = confirm;
    ok.className = 'btn ' + (danger ? 'danger-solid' : 'primary');
    dlg.returnValue = '';
    return new Promise((resolve) => {
      dlg.addEventListener('close', () => resolve(dlg.returnValue === 'ok'), { once: true });
      if (!dlg.open) dlg.showModal();
    });
  }

  async function askDelete(names) {
    if (!names.length) return;
    const one = names.length === 1;
    const ok = await askConfirm({
      title: one ? '¿Eliminar este archivo?' : '¿Eliminar ' + names.length + ' archivos?',
      body: (one ? '“' + names[0] + '” ' : 'Se van a borrar ') +
        (one ? 'se va a borrar del servidor. ' : 'del servidor. ') + 'No se puede deshacer.',
      confirm: one ? 'Eliminar' : 'Eliminar ' + names.length,
    });
    if (!ok) return;

    let failed = 0;
    await Promise.all(names.map(async (n) => {
      try {
        await client.remove(n);
      } catch (e) {
        failed++;
        if (e && e.serverText) console.error(e.serverText);
      }
    }));
    collection.clearSel();
    if (collection.selCount() === 0 && st.selecting) st.selecting = false;
    $('#selBtn').setAttribute('aria-pressed', String(st.selecting));
    $('#selBtn .lbl').textContent = st.selecting ? 'Listo' : 'Seleccionar';
    await refresh(true);
    if (failed) toast(failed + (failed === 1 ? ' archivo no se pudo eliminar' : ' archivos no se pudieron eliminar'), { kind: 'error' });
    else toast(names.length === 1 ? 'Archivo eliminado' : names.length + ' archivos eliminados');
  }

  /* ---------- upload ---------- */
  const queueBox = $('#queue');
  const pending = [];
  const MAX_PARALLEL = 2;
  let active = 0;
  const batch = { ok: 0, fail: 0 };

  // Solo para File locales de la cola de subida; los ítems del servidor ya traen kind/thumb.
  function localKindOf(name) {
    const e = extOf(name);
    for (const [kind, exts] of Object.entries(EXT_KIND)) {
      if (exts.includes(e)) return kind;
    }
    return 'file';
  }

  function addUploads(files) {
    const list = Array.from(files).filter((f) => f instanceof File);
    if (!list.length) return;
    for (const f of list) pending.push(f);
    pump();
  }

  function pump() {
    while (active < MAX_PARALLEL && pending.length) {
      const f = pending.shift();
      active++;
      uploadOne(f).then((r) => {
        active--;
        if (r !== 'abort') { if (r) batch.ok++; else batch.fail++; }
        if (active === 0 && pending.length === 0) finishBatch();
        else pump();
      });
    }
  }

  async function finishBatch() {
    const ok = batch.ok;
    const fail = batch.fail;
    batch.ok = 0;
    batch.fail = 0;
    await refresh(true);
    if (ok) toast(ok === 1 ? 'Archivo compartido' : ok + ' archivos compartidos');
    if (fail) toast(fail === 1 ? 'Una subida falló' : fail + ' subidas fallaron', { kind: 'error' });
  }

  function uploadOne(file) {
    return new Promise((resolve) => {
      const k = localKindOf(file.name || '');
      const thumb = h('div', { class: 'up-thumb' }, svg(KIND_ICON[k]));
      let objUrl = null;
      if (/^image\//.test(file.type) || (file.name && localKindOf(file.name) === 'image')) {
        objUrl = URL.createObjectURL(file);
        thumb.replaceChildren(h('img', { src: objUrl, alt: '' }));
      }
      const pct = h('span', { class: 'up-pct' }, '0%');
      const prog = h('progress', { max: 100, value: 0, 'aria-label': 'Progreso de ' + (file.name || 'archivo') });
      const state = h('span', { class: 'up-state' }, 'Subiendo…');
      const nameEl = h('span', { class: 'up-name' }, file.name || 'archivo');
      const row = h('div', { class: 'up', role: 'listitem' },
        thumb,
        h('div', { class: 'up-main' },
          h('div', { class: 'up-top' }, nameEl, pct),
          prog,
          state
        ),
        h('button', { class: 'icon-btn up-x', type: 'button', title: 'Cancelar', 'aria-label': 'Cancelar subida' }, svg('x'))
      );
      queueBox.append(row);

      let finished = false;
      const cleanupUrl = () => { if (objUrl) { URL.revokeObjectURL(objUrl); objUrl = null; } };

      const done = (ok, msg) => {
        if (finished) return;
        finished = true;
        row.classList.add(ok ? 'is-ok' : 'is-err');
        state.textContent = msg;
        pct.textContent = ok ? '100%' : '';
        if (ok) {
          prog.value = 100;
          const mark = h('span', { class: 'up-done', 'aria-hidden': 'true' }, svg('check'));
          $('.up-x', row).replaceWith(mark);
          cleanupUrl();
          setTimeout(() => row.remove(), 1100);
        }
        else {
          cleanupUrl();
          const retry = h('button', { class: 'icon-btn', type: 'button', title: 'Reintentar', 'aria-label': 'Reintentar subida' }, svg('refresh'));
          retry.addEventListener('click', () => {
            row.remove();
            uploadOne(file).then((ok) => { if (ok) { refresh(true); toast('Archivo compartido'); } });
          });
          $('.up-x', row).replaceWith(retry);
        }
        resolve(ok);
      };

      const xhr = client.upload(file, {
        onprogress: (e) => {
          if (!e.lengthComputable) return;
          const p = Math.round((e.loaded / e.total) * 100);
          prog.value = p;
          pct.textContent = p + '%';
          if (p >= 100) state.textContent = 'Procesando…';
        },
        onload: (status, responseText) => {
          if (status >= 200 && status < 300) {
            let item = null;
            try { item = JSON.parse(responseText); } catch (e) {}
            if (item && typeof item.name === 'string' && typeof item.size === 'number') upsertItem(item);
            done(true, 'Compartido');
          } else done(false, (responseText && responseText.trim()) || ('Falló (' + status + ')'));
        },
        onerror: () => done(false, 'Sin conexión'),
        onabort: () => {
          if (finished) return;
          finished = true;
          row.remove();
          cleanupUrl();
          resolve('abort');
        },
      });

      $('.up-x', row).addEventListener('click', () => {
        if (finished) { row.remove(); return; }
        xhr.abort();
      });
    });
  }

  /* ---------- inputs ---------- */
  const fileAny = $('#fileAny');
  const fileCam = $('#fileCam');
  $('#pickBtn').addEventListener('click', () => fileAny.click());
  $('#camBtn').addEventListener('click', () => fileCam.click());
  for (const inp of [fileAny, fileCam]) {
    inp.addEventListener('change', () => {
      const files = Array.from(inp.files || []);
      inp.value = '';
      if (files.length) addUploads(files);
    });
  }

  // drag & drop
  const overlay = $('#dropOverlay');
  const dropZone = $('#drop');
  let dragDepth = 0;
  const hasFiles = (e) => Array.from((e.dataTransfer && e.dataTransfer.types) || []).includes('Files');

  addEventListener('dragenter', (e) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    dragDepth++;
    overlay.hidden = false;
    dropZone.classList.add('is-over');
  });
  addEventListener('dragover', (e) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = 'copy';
  });
  addEventListener('dragleave', (e) => {
    if (!hasFiles(e)) return;
    dragDepth = Math.max(0, dragDepth - 1);
    if (dragDepth === 0) { overlay.hidden = true; dropZone.classList.remove('is-over'); }
  });
  addEventListener('drop', (e) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    dragDepth = 0;
    overlay.hidden = true;
    dropZone.classList.remove('is-over');
    const files = Array.from((e.dataTransfer && e.dataTransfer.files) || []);
    if (files.length) addUploads(files);
  });

  // paste
  addEventListener('paste', (e) => {
    const t = e.target;
    if (t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.isContentEditable)) return;
    const files = Array.from((e.clipboardData && e.clipboardData.files) || []);
    if (!files.length) return;
    e.preventDefault();
    addUploads(files.map((f, i) => {
      if (f.name) return f;
      return new File([f], 'pegado-' + Date.now() + '-' + (i + 1) + (f.type === 'image/png' ? '.png' : ''), { type: f.type });
    }));
  });

  // search / filters / view
  const qEl = $('#q');
  let qTimer = 0;
  qEl.addEventListener('input', () => {
    clearTimeout(qTimer);
    qTimer = setTimeout(() => { collection.setQ(qEl.value); render(); }, 80);
  });
  qEl.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') { qEl.value = ''; collection.setQ(''); render(); qEl.blur(); }
  });
  $('#chips').addEventListener('click', (e) => {
    const b = e.target.closest('.chip');
    if (!b) return;
    collection.setKind(b.dataset.kind);
    render();
  });
  $('#zipAll').addEventListener('click', () => {
    const n = collection.count();
    if (!n) return;
    triggerDownload(client.zipAllUrl());
    toast('Preparando ZIP con ' + n + ' archivos…');
  });
  $('#sort').addEventListener('change', (e) => {
    collection.setSort(e.target.value);
    try { localStorage.setItem('cueva-sort', collection.sortValue()); } catch (err) {}
    render();
  });
  $('#viewGrid').addEventListener('click', () => setView('grid'));
  $('#viewList').addEventListener('click', () => setView('list'));
  function setView(v) {
    st.view = v;
    $('#viewGrid').setAttribute('aria-pressed', String(v === 'grid'));
    $('#viewList').setAttribute('aria-pressed', String(v === 'list'));
    try { localStorage.setItem('cueva-view', v); } catch (e) {}
    render();
  }
  $('#viewGrid').setAttribute('aria-pressed', String(st.view === 'grid'));
  $('#viewList').setAttribute('aria-pressed', String(st.view === 'list'));
  try {
    const savedSort = localStorage.getItem('cueva-sort');
    if (['recent', 'old', 'name', 'size'].includes(savedSort)) collection.setSort(savedSort);
  } catch (e) {}
  $('#sort').value = collection.sortValue();

  // keyboard
  addEventListener('keydown', (e) => {
    const t = e.target;
    const typing = t && (t.tagName === 'INPUT' || t.tagName === 'SELECT' || t.tagName === 'TEXTAREA' || t.isContentEditable);
    if (e.key === '/' && !typing && !e.metaKey && !e.ctrlKey) {
      e.preventDefault();
      qEl.focus();
      qEl.select();
    }
    const dlgOpen = viewer.open || $('#confirm').open || $('#qrDlg').open;
    if (e.key === 'Escape' && collection.selCount() > 0 && !typing && !dlgOpen) {
      setSelecting(false);
    }
  });

  // net retry
  $('#netBtn').addEventListener('click', () => refresh(true));
  addEventListener('online', () => refresh(true));

  /* ---------- qr ---------- */
  const qrDlg = $('#qrDlg');
  $('#qrBtn').addEventListener('click', async () => {
    if (!$('#qrImg').getAttribute('src')) $('#qrImg').src = client.qrUrl();
    qrDlg.showModal();
    if (!$('#qrUrl').textContent) {
      try {
        $('#qrUrl').textContent = await client.qrUrlText();
      } catch (e) { $('#qrUrl').textContent = location.href; }
    }
  });
  $('#qrCopy').addEventListener('click', async () => {
    const text = $('#qrUrl').textContent || location.href;
    try {
      await navigator.clipboard.writeText(text);
      toast('Enlace copiado');
    } catch (e) {
      const r = document.createRange();
      r.selectNodeContents($('#qrUrl'));
      const sel = getSelection();
      sel.removeAllRanges();
      sel.addRange(r);
      toast('Copiá el enlace seleccionado');
    }
  });
  $('#qrShare').addEventListener('click', async () => {
    const url = $('#qrUrl').textContent || location.href;
    if (navigator.share) {
      try { await navigator.share({ title: 'Cueva', text: 'Compartir archivos', url }); } catch (e) {}
    } else {
      try { await navigator.clipboard.writeText(url); toast('Enlace copiado'); }
      catch (e) { toast('No se pudo compartir', { kind: 'error' }); }
    }
  });

  /* ---------- init ---------- */
  refresh(true);
  setInterval(() => { if (!document.hidden) refresh(false); }, 3000);
  document.addEventListener('visibilitychange', () => { if (!document.hidden) refresh(false); });

  // copiar enlace de un archivo con Alt+clic en su nombre (atajo discreto)
  grid.addEventListener('click', (e) => {
    const nameEl = e.target.closest('.card-name');
    if (!nameEl || !e.altKey) return;
    e.preventDefault();
    e.stopPropagation();
    copyLink(nameEl.closest('.card').dataset.name);
  });

  async function copyLink(name) {
    const url = location.origin + client.fileUrl(name);
    try { await navigator.clipboard.writeText(url); toast('Enlace copiado'); }
    catch (e) { toast('No se pudo copiar el enlace', { kind: 'error' }); }
  }
})();
