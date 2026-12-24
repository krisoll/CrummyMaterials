/* CrummyMaterials studio chrome: menus, docks, shortcuts and status bar.
   Vanilla JS, no build step. App-specific logic stays in app.js and bg.js. */
(() => {
  'use strict';

  const STORE_KEY = 'crummy.studio.layout.v1';
  const DEFAULTS = { left: 328, right: 356, leftHidden: false, rightHidden: false, filmHidden: false };
  const MIN_LEFT = 248;
  const MAX_LEFT = 500;
  const MIN_RIGHT = 280;
  const MAX_RIGHT = 540;

  function loadPrefs() {
    try {
      const raw = JSON.parse(localStorage.getItem(STORE_KEY) || '{}');
      return {
        left: clamp(Number(raw.left) || DEFAULTS.left, MIN_LEFT, MAX_LEFT),
        right: clamp(Number(raw.right) || DEFAULTS.right, MIN_RIGHT, MAX_RIGHT),
        leftHidden: !!raw.leftHidden,
        rightHidden: !!raw.rightHidden,
        filmHidden: !!raw.filmHidden,
      };
    } catch (_) {
      return { ...DEFAULTS };
    }
  }

  function clamp(value, min, max) {
    return Math.max(min, Math.min(max, value));
  }

  let prefs = loadPrefs();
  let cachedHealth = null;
  let healthAt = 0;
  let jobFrame = 0;
  let statusTimer = null;

  const PROJECT_STORE_KEY = 'crummy.projects.v1';
  const PROJECT_DEFAULTS = {
    pbr: { name: 'Untitled material', path: null },
    photo: { name: 'Untitled photo material', path: null },
    bg: { name: 'Untitled cutout', path: null },
  };
  let projectInfo = loadProjects();
  const projectDirty = { pbr: false, photo: false, bg: false };
  let exportFallback = false;
  let dirtyWatcherReady = false;
  let prevResultsHidden = true;
  let prevBgViewHidden = true;
  let prevProgressHidden = true;
  let prevBgWorkingHidden = true;

  function savePrefs() {
    try { localStorage.setItem(STORE_KEY, JSON.stringify(prefs)); } catch (_) { /* private mode */ }
  }

  function applyPrefs() {
    const root = document.documentElement;
    root.style.setProperty('--dock-left', `${Math.round(prefs.left)}px`);
    root.style.setProperty('--dock-right', `${Math.round(prefs.right)}px`);
    document.body.classList.toggle('dock-left-hidden', !!prefs.leftHidden);
    document.body.classList.toggle('dock-right-hidden', !!prefs.rightHidden);
    document.body.classList.toggle('filmstrip-hidden', !!prefs.filmHidden);
    for (const splitter of document.querySelectorAll('.dock-splitter')) {
      const side = splitter.dataset.split;
      const hidden = side === 'left' ? prefs.leftHidden : prefs.rightHidden;
      splitter.setAttribute('aria-hidden', hidden ? 'true' : 'false');
    }
    updateMenuChecks();
  }

  function activeTool() {
    const bg = document.getElementById('tool-bg');
    if (bg && !bg.hidden) return 'bg';
    const photoTab = document.getElementById('tab-photo');
    if (photoTab && photoTab.classList.contains('active')) return 'photo';
    return 'pbr';
  }

  // ---------------------------------------------------------------- projects

  function loadProjects() {
    try {
      const raw = JSON.parse(localStorage.getItem(PROJECT_STORE_KEY) || '{}');
      return {
        pbr: { ...PROJECT_DEFAULTS.pbr, ...(raw.pbr || {}) },
        photo: { ...PROJECT_DEFAULTS.photo, ...(raw.photo || {}) },
        bg: { ...PROJECT_DEFAULTS.bg, ...(raw.bg || {}) },
      };
    } catch (_) {
      return { pbr: { ...PROJECT_DEFAULTS.pbr }, photo: { ...PROJECT_DEFAULTS.photo }, bg: { ...PROJECT_DEFAULTS.bg } };
    }
  }

  function saveProjects() {
    try { localStorage.setItem(PROJECT_STORE_KEY, JSON.stringify(projectInfo)); } catch (_) { /* private mode */ }
  }

  function updateProjectChip() {
    const tool = activeTool();
    const nameEl = document.getElementById('project-name');
    const kindEl = document.getElementById('project-kind');
    const dot = document.getElementById('project-dirty-dot');
    const chip = document.getElementById('project-chip');
    const info = projectInfo[tool] || PROJECT_DEFAULTS[tool];
    if (nameEl) nameEl.textContent = info.name || PROJECT_DEFAULTS[tool].name;
    if (kindEl) kindEl.textContent = tool === 'bg' ? 'BG' : tool === 'photo' ? 'PHOTO' : 'PBR';
    if (dot) dot.classList.toggle('dirty', !!projectDirty[tool]);
    if (chip) {
      const where = info.path || 'Temporary session - save as a .crummy project to keep it';
      chip.title = `${where}${projectDirty[tool] ? ' (unsaved changes)' : ''}`;
      chip.classList.toggle('dirty', !!projectDirty[tool]);
    }
  }

  function markDirty(tool) {
    const target = tool || activeTool();
    projectDirty[target] = true;
    updateProjectChip();
  }

  function watchDirty() {
    const results = document.getElementById('results');
    const bgView = document.getElementById('bg-result-view');
    const progress = document.getElementById('progress-panel');
    const bgWorking = document.getElementById('bg-working');
    const resultsHidden = results ? results.hidden : true;
    const bgHidden = bgView ? bgView.hidden : true;
    const progressHidden = progress ? progress.hidden : true;
    const bgWorkingHidden = bgWorking ? bgWorking.hidden : true;
    if (!dirtyWatcherReady) {
      prevResultsHidden = resultsHidden;
      prevBgViewHidden = bgHidden;
      prevProgressHidden = progressHidden;
      prevBgWorkingHidden = bgWorkingHidden;
      return;
    }
    if (prevProgressHidden && !progressHidden) markDirty(activeTool() === 'photo' ? 'photo' : 'pbr');
    if (prevBgWorkingHidden && !bgWorkingHidden) markDirty('bg');
    if (prevResultsHidden && !resultsHidden) markDirty(activeTool() === 'photo' ? 'photo' : 'pbr');
    if (prevBgViewHidden && !bgHidden) markDirty('bg');
    prevResultsHidden = resultsHidden;
    prevBgViewHidden = bgHidden;
    prevProgressHidden = progressHidden;
    prevBgWorkingHidden = bgWorkingHidden;
  }

  async function postJson(url, body) {
    try {
      const res = await fetch(url, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(body || {}),
      });
      let data = null;
      try { data = await res.json(); } catch (_) { data = null; }
      return { res, data };
    } catch (err) {
      return { res: null, data: null, error: err };
    }
  }

  function defaultProjectName(tool) {
    return (PROJECT_DEFAULTS[tool] || PROJECT_DEFAULTS.pbr).name;
  }

  function serverProjectKind(tool) {
    return tool === 'bg' ? 'bg' : 'pbr';
  }

  function reloadTool(tool) {
    if (tool === 'bg') {
      location.hash = '#background-remover';
    } else if (tool === 'photo') {
      location.hash = '#photo-material';
    } else {
      history.replaceState(null, '', location.pathname + location.search);
    }
    location.reload();
  }

  function confirmDiscard(message) {
    return !projectDirty.pbr && !projectDirty.photo && !projectDirty.bg ? true : window.confirm(message);
  }

  async function projectNew() {
    const tool = activeTool();
    if (!confirmDiscard('Discard unsaved changes in this workspace and start a new project?')) return;
    const { res, data } = await postJson('/api/projects/new', { kind: serverProjectKind(tool) });
    if (!res || !res.ok) {
      toast(data && data.detail ? data.detail : 'New projects are available in the desktop app.');
      return;
    }
    projectInfo[tool] = { name: defaultProjectName(tool), path: null };
    projectDirty[tool] = false;
    saveProjects();
    toast('New project started');
    reloadTool(tool);
  }

  async function projectOpen() {
    if (!confirmDiscard('Opening another project replaces the cached workspace. Discard unsaved changes?')) return;
    const { res, data } = await postJson('/api/projects/open', {});
    if (!res || !res.ok) {
      toast(data && data.detail ? data.detail : 'Open Project is available in the desktop app.');
      return;
    }
    if (!data || !data.opened || !data.project) return;
    const info = data.project;
    const targetTool = info.kind === 'bg' ? 'bg' : (activeTool() === 'photo' ? 'photo' : 'pbr');
    projectInfo[targetTool] = { name: info.name, path: info.path };
    projectDirty[targetTool] = false;
    saveProjects();
    toast(`Opened project: ${info.name}`);
    reloadTool(targetTool);
  }

  async function projectSave(saveAs) {
    const tool = activeTool();
    const info = projectInfo[tool] || PROJECT_DEFAULTS[tool];
    const body = { kind: serverProjectKind(tool), name: info.name };
    if (!saveAs && info.path) body.path = info.path;
    const { res, data } = await postJson('/api/projects/save', body);
    if (!res || !res.ok) {
      toast(data && data.detail ? data.detail : 'Save Project is available in the desktop app.');
      return;
    }
    if (!data || data.cancelled) {
      toast('Save cancelled.');
      return;
    }
    if (data.saved && data.project) {
      projectInfo[tool] = { name: data.project.name, path: data.project.path };
      projectDirty[tool] = false;
      saveProjects();
      updateProjectChip();
      toast(`Saved project: ${data.project.path}`);
    }
  }

  async function exportPbrNative() {
    const link = document.getElementById('download-zip');
    if (!link) return false;
    const href = link.getAttribute('href') || '';
    const m = href.match(/\/api\/jobs\/([^/]+)\/download/);
    if (!m) { toast('Generate a material first.'); return true; }
    const { res, data, error } = await postJson('/api/export/pbr', { job_id: decodeURIComponent(m[1]) });
    if (!res) { toast(error ? String(error) : 'Export failed.'); return true; }
    if (res.status === 404 || res.status === 405 || res.status === 501) return false;
    if (!res.ok) { toast(data && data.detail ? data.detail : `Export failed (HTTP ${res.status}).`); return true; }
    if (data && data.saved) toast(`Exported: ${data.path}`);
    else if (data && data.cancelled) toast('Export cancelled.');
    return true;
  }

  async function exportBgNative(kind, link) {
    if (!link) return false;
    const href = link.getAttribute('href') || '';
    const m = href.match(/\/api\/bg\/results\/([^/]+)\/download/);
    if (!m) { toast('Remove a background first.'); return true; }
    let erode = 0; let feather = 0;
    try {
      const url = new URL(href, location.origin);
      erode = Number(url.searchParams.get('erode') || 0) || 0;
      feather = Number(url.searchParams.get('feather') || 0) || 0;
    } catch (_) { /* defaults */ }
    const { res, data, error } = await postJson('/api/export/bg', {
      result_id: decodeURIComponent(m[1]), kind, erode, feather,
    });
    if (!res) { toast(error ? String(error) : 'Export failed.'); return true; }
    if (res.status === 404 || res.status === 405 || res.status === 501) return false;
    if (!res.ok) { toast(data && data.detail ? data.detail : `Export failed (HTTP ${res.status}).`); return true; }
    if (data && data.saved) toast(`Exported: ${data.path}`);
    else if (data && data.cancelled) toast('Export cancelled.');
    return true;
  }

  async function exportSelected() {
    const tool = activeTool();
    if (tool !== 'bg') {
      const handled = await exportPbrNative();
      if (!handled) { const link = document.getElementById('download-zip'); if (link) link.click(); }
    } else {
      const link = document.getElementById('bg-download-zip');
      const handled = await exportBgNative('zip', link);
      if (!handled && link) link.click();
    }
  }

  function isTyping(target) {
    if (!target) return false;
    const tag = target.tagName;
    return tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || target.isContentEditable;
  }

  // ---------------------------------------------------------------- toast

  let toastTimer = null;
  function toast(message) {
    let el = document.querySelector('.studio-toast');
    if (!el) {
      el = document.createElement('div');
      el.className = 'studio-toast';
      el.setAttribute('role', 'status');
      el.setAttribute('aria-live', 'polite');
      document.body.appendChild(el);
    }
    el.textContent = message;
    el.classList.add('show');
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => el.classList.remove('show'), 2200);
  }

  // ---------------------------------------------------------------- menus

  function closeMenus() {
    for (const root of document.querySelectorAll('.menu-root')) {
      const button = root.querySelector('.menu-button');
      const popup = root.querySelector('.menu-popup');
      if (button) button.setAttribute('aria-expanded', 'false');
      if (popup) popup.hidden = true;
      root.classList.remove('open');
    }
  }

  function openMenu(root) {
    closeMenus();
    const button = root.querySelector('.menu-button');
    const popup = root.querySelector('.menu-popup');
    if (!button || !popup) return;
    updateMenuAvailability();
    updateMenuChecks();
    popup.hidden = false;
    button.setAttribute('aria-expanded', 'true');
    root.classList.add('open');
  }

  function updateMenuChecks() {
    const tile = document.getElementById('tile-toggle');
    const tileOn = !!(tile && tile.getAttribute('aria-pressed') === 'true');
    const checks = {
      'view.toggle-left': !prefs.leftHidden,
      'view.toggle-right': !prefs.rightHidden,
      'view.toggle-filmstrip': !prefs.filmHidden,
      'view.toggle-tile': tileOn,
    };
    for (const item of document.querySelectorAll('.menu-check-item')) {
      const on = !!checks[item.dataset.command];
      item.classList.toggle('checked', on);
      item.setAttribute('aria-checked', on ? 'true' : 'false');
      const check = item.querySelector('.menu-check');
      if (check) check.textContent = on ? '✓' : '';
    }
  }

  function hasDownloadSelection() {
    const id = activeTool() === 'bg' ? 'bg-download-zip' : 'download-zip';
    const link = document.getElementById(id);
    if (!link || link.hidden) return false;
    const href = link.getAttribute('href') || '';
    return href !== '' && href !== '#' && /\/download(?:[?#]|$)/.test(href);
  }

  function updateMenuAvailability() {
    const pbr = activeTool() !== 'bg';
    const dl = document.getElementById(pbr ? 'download-zip' : 'bg-download-zip');
    const available = hasDownloadSelection();
    for (const item of document.querySelectorAll('[data-command="file.download"], [data-command="file.copy-folder"]')) {
      item.disabled = !available;
    }
    const tileItem = document.querySelector('[data-command="view.toggle-tile"]');
    const results = document.getElementById('results');
    if (tileItem) tileItem.disabled = !pbr || !results || results.hidden;
    void dl;
  }

  async function getHealth(force = false) {
    if (!force && cachedHealth && Date.now() - healthAt < 8000) return cachedHealth;
    try {
      const res = await fetch('/api/health', { cache: 'no-store' });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      cachedHealth = await res.json();
      healthAt = Date.now();
      return cachedHealth;
    } catch (_) {
      return cachedHealth;
    }
  }

  async function copyText(text) {
    try {
      if (navigator.clipboard && navigator.clipboard.writeText) {
        await navigator.clipboard.writeText(text);
        return true;
      }
    } catch (_) { /* fall back below */ }
    try {
      const area = document.createElement('textarea');
      area.value = text;
      area.setAttribute('readonly', '');
      area.style.position = 'fixed';
      area.style.left = '-9999px';
      document.body.appendChild(area);
      area.select();
      const ok = document.execCommand('copy');
      area.remove();
      return ok;
    } catch (_) {
      return false;
    }
  }

  function selectedJobId() {
    if (activeTool() !== 'bg') {
      const link = document.getElementById('download-zip');
      const href = link ? link.getAttribute('href') || '' : '';
      const m = href.match(/\/api\/jobs\/([^/]+)\/download/);
      return m ? decodeURIComponent(m[1]) : null;
    }
    const link = document.getElementById('bg-download-zip');
    const href = link ? link.getAttribute('href') || '' : '';
    const m = href.match(/\/api\/bg\/results\/([^/]+)\/download/);
    return m ? decodeURIComponent(m[1]) : null;
  }

  async function copyFolderPath() {
    const id = selectedJobId();
    if (!id) {
      toast('Select a completed material or cutout first.');
      return;
    }
    const health = await getHealth(true);
    const isBg = activeTool() === 'bg';
    const root = isBg ? (health && health.bg_output_dir) : (health && health.output_dir);
    const sep = root && root.includes('/') && !root.includes('\\') ? '/' : '\\';
    const path = root ? `${String(root).replace(/[\\/]+$/, '')}${sep}${id}` : `${isBg ? 'bg_outputs' : 'outputs'}${sep}${id}`;
    const ok = await copyText(path);
    toast(ok ? `Copied cache folder path: ${path}` : `Cache folder: ${path}`);
  }

  function triggerDownload() {
    if (!hasDownloadSelection()) {
      toast('Nothing to export yet.');
      return;
    }
    exportSelected();
  }

  function triggerPrimary() {
    const id = activeTool() === 'pbr' ? 'generate-btn' : 'bg-remove-btn';
    const button = document.getElementById(id);
    if (button && !button.disabled) {
      button.click();
    } else {
      toast(activeTool() === 'pbr' ? 'Generation is not available right now.' : 'Background removal is not available right now.');
    }
  }

  function refreshHistory() {
    const id = activeTool() === 'pbr' ? 'refresh-history' : 'bg-refresh-history';
    const button = document.getElementById(id);
    if (button) button.click();
  }

  function toggleTiling() {
    const results = document.getElementById('results');
    const toggle = document.getElementById('tile-toggle');
    if (!toggle || !results || results.hidden) return;
    toggle.click();
    updateMenuChecks();
  }

  function openShortcuts() {
    const dialog = document.getElementById('shortcuts-dialog');
    if (dialog && !dialog.open) {
      closeMenus();
      dialog.showModal();
    }
  }

  async function runCommand(command) {
    closeMenus();
    switch (command) {
      case 'file.download': triggerDownload(); break;
      case 'file.copy-folder': await copyFolderPath(); break;
      case 'project.new': await projectNew(); break;
      case 'project.open': await projectOpen(); break;
      case 'project.save': await projectSave(false); break;
      case 'project.save-as': await projectSave(true); break;
      case 'file.export': triggerDownload(); break;
      case 'file.refresh': refreshHistory(); break;
      case 'view.toggle-left':
        prefs.leftHidden = !prefs.leftHidden; savePrefs(); applyPrefs();
        toast(prefs.leftHidden ? 'Settings dock hidden' : 'Settings dock shown');
        break;
      case 'view.toggle-right':
        prefs.rightHidden = !prefs.rightHidden; savePrefs(); applyPrefs();
        toast(prefs.rightHidden ? 'Inspector dock hidden' : 'Inspector dock shown');
        break;
      case 'view.toggle-filmstrip':
        prefs.filmHidden = !prefs.filmHidden; savePrefs(); applyPrefs();
        toast(prefs.filmHidden ? 'Filmstrip hidden' : 'Filmstrip shown');
        break;
      case 'view.toggle-tile': toggleTiling(); break;
      case 'view.reset-layout':
        prefs = { ...DEFAULTS }; savePrefs(); applyPrefs(); toast('Layout reset');
        break;
      case 'tool.pbr': { const b = document.getElementById('tab-pbr'); if (b) b.click(); break; }
      case 'tool.photo': { const b = document.getElementById('tab-photo'); if (b) b.click(); break; }
      case 'tool.bg': { const b = document.getElementById('tab-bg'); if (b) b.click(); break; }
      case 'tool.addon': {
        const link = document.getElementById('blender-addon-link');
        if (link) link.click();
        break;
      }
      case 'help.update': triggerUpdateCheck(true); break;
      case 'help.shortcuts': openShortcuts(); break;
      case 'help.model':
        window.open('https://huggingface.co/gvecchio/StableMaterials', '_blank', 'noopener');
        break;
      case 'help.repo':
        window.open('https://github.com/krisoll/CrummyMaterials', '_blank', 'noopener');
        break;
      default:
        document.dispatchEvent(new CustomEvent('studio:command', { detail: { command } }));
    }
  }

  function initMenus() {
    for (const root of document.querySelectorAll('.menu-root')) {
      const button = root.querySelector('.menu-button');
      const popup = root.querySelector('.menu-popup');
      if (!button || !popup) continue;
      button.addEventListener('click', (event) => {
        event.stopPropagation();
        if (root.classList.contains('open')) closeMenus();
        else openMenu(root);
      });
      button.addEventListener('mouseenter', () => {
        if (document.querySelector('.menu-root.open') && !root.classList.contains('open')) openMenu(root);
      });
      popup.addEventListener('click', (event) => {
        const item = event.target.closest('[data-command]');
        if (!item || item.disabled) return;
        event.stopPropagation();
        runCommand(item.dataset.command);
      });
    }
    document.addEventListener('click', (event) => {
      if (!event.target.closest('.menu-root')) closeMenus();
      const trigger = event.target.closest('[data-command]');
      if (trigger && !trigger.closest('.menu-popup') && !trigger.disabled) {
        if (trigger.classList.contains('rail-help')) {
          event.preventDefault();
          runCommand(trigger.dataset.command);
        }
      }
    });
    document.addEventListener('keydown', (event) => {
      if (event.key === 'Escape') closeMenus();
      if (!document.querySelector('.menu-root.open')) return;
      const items = Array.from(document.querySelectorAll('.menu-root.open .menu-item:not(:disabled)'));
      if (!items.length) return;
      const index = items.indexOf(document.activeElement);
      if (event.key === 'ArrowDown') {
        event.preventDefault();
        items[(index + 1 + items.length) % items.length].focus();
      } else if (event.key === 'ArrowUp') {
        event.preventDefault();
        items[(index - 1 + items.length) % items.length].focus();
      }
    });
    // The tile toggle is changed by app.js too; keep the View menu check in sync.
    const tile = document.getElementById('tile-toggle');
    if (tile) {
      const observer = new MutationObserver(updateMenuChecks);
      observer.observe(tile, { attributes: true, attributeFilter: ['aria-pressed'] });
    }
  }

  // ---------------------------------------------------------------- splitters

  function initSplitters() {
    for (const splitter of document.querySelectorAll('.dock-splitter')) {
      splitter.addEventListener('pointerdown', (event) => {
        if (event.button !== 0) return;
        const side = splitter.dataset.split;
        const workspace = splitter.closest('.workspace');
        if (!workspace) return;
        event.preventDefault();
        const startX = event.clientX;
        const startWidth = side === 'left' ? prefs.left : prefs.right;
        splitter.setPointerCapture?.(event.pointerId);
        document.body.classList.add('is-resizing');
        splitter.classList.add('dragging');
        const onMove = (moveEvent) => {
          const dx = moveEvent.clientX - startX;
          if (side === 'left') {
            prefs.left = clamp(startWidth + dx, MIN_LEFT, MAX_LEFT);
          } else {
            prefs.right = clamp(startWidth - dx, MIN_RIGHT, MAX_RIGHT);
          }
          applyPrefs();
        };
        const onUp = () => {
          document.body.classList.remove('is-resizing');
          splitter.classList.remove('dragging');
          window.removeEventListener('pointermove', onMove);
          window.removeEventListener('pointerup', onUp);
          window.removeEventListener('pointercancel', onUp);
          savePrefs();
        };
        window.addEventListener('pointermove', onMove);
        window.addEventListener('pointerup', onUp);
        window.addEventListener('pointercancel', onUp);
      });
      splitter.addEventListener('dblclick', () => {
        const side = splitter.dataset.split;
        prefs[side] = DEFAULTS[side];
        savePrefs();
        applyPrefs();
      });
    }
  }

  // ---------------------------------------------------------------- collapsible panels

  function initCollapsiblePanels() {
    document.addEventListener('click', (event) => {
      const head = event.target.closest('.panel-head');
      if (!head) return;
      if (event.target.closest('button, a, input, select, textarea, label')) return;
      const panel = head.parentElement;
      if (!panel || !panel.classList.contains('panel')) return;
      panel.classList.toggle('is-collapsed');
    });
  }

  // ---------------------------------------------------------------- status bar

  function shortGpu(info) {
    const name = String((info && info.gpu_name) || '')
      .replace(/NVIDIA\s+(GeForce\s+)?/i, '')
      .replace(/AMD\s+(Radeon\s+)?/i, '')
      .trim();
    if (name) return name;
    return info && info.device === 'cuda' ? 'CUDA' : 'CPU';
  }

  function updateModelStatus(info) {
    const dot = document.getElementById('status-model-dot');
    const text = document.getElementById('status-model-text');
    const gpu = document.getElementById('status-gpu');
    if (!dot || !text) return;
    if (!info) {
      dot.className = 'status-dot err';
      text.textContent = 'Server unreachable';
      if (gpu) gpu.textContent = 'GPU offline';
      return;
    }
    const tool = activeTool();
    const state = info.state || 'idle';
    const isBg = tool === 'bg';
    const label = isBg ? 'BiRefNet-V2' : 'StableMaterials';
    dot.className = `status-dot ${state === 'ready' ? 'ok' : (state === 'loading' || state === 'downloading' || state === 'idle') ? 'warn pulse' : 'err'}`;
    const stateText = {
      ready: `${label} ready${!isBg && info.mode ? ` · ${String(info.mode).toUpperCase()}` : ''}`,
      loading: `Loading ${label}…`,
      downloading: `Downloading ${label}…`,
      idle: isBg ? 'BiRefNet-V2 idle' : 'Model idle',
      missing: `${label} not downloaded`,
      error: `${label} failed`,
    }[state] || `${label} ${state}`;
    text.textContent = stateText;
    dot.title = info.error || stateText;
    if (gpu) {
      const free = isFinite(Number(info.vram_free_gb)) && Number(info.vram_free_gb) > 0 ? ` · ${Number(info.vram_free_gb).toFixed(1)} free` : '';
      const total = isFinite(Number(info.vram_total_gb)) && Number(info.vram_total_gb) > 0 ? ` · ${Number(info.vram_total_gb).toFixed(0)} GB VRAM` : '';
      gpu.textContent = `${info.device === 'cuda' ? 'GPU' : 'CPU'} · ${shortGpu(info)}${total || free}`;
      gpu.title = [info.gpu_name, info.device, info.dtype].filter(Boolean).join(' · ');
    }
  }

  function updateJobStatus() {
    jobFrame = 0;
    const text = document.getElementById('status-job-text');
    const fill = document.getElementById('status-job-fill');
    if (!text || !fill) return;
    const tool = activeTool();
    let label = 'Ready';
    let percent = 0;
    let active = false;
    if (tool !== 'bg') {
      const panel = document.getElementById('progress-panel');
      const results = document.getElementById('results');
      if (panel && !panel.hidden) {
        const phase = (document.getElementById('progress-phase') || {}).textContent || 'Generating';
        const pct = (document.getElementById('progress-percent') || {}).textContent || '';
        label = pct ? `${phase} · ${pct}` : phase;
        percent = parseFloat(pct) || parseFloat(((document.getElementById('progress-fill') || {}).style || {}).width) || 0;
        active = true;
      } else if (results && !results.hidden) {
        label = 'Material ready';
      }
    } else {
      const working = document.getElementById('bg-working');
      const view = document.getElementById('bg-result-view');
      if (working && !working.hidden) {
        label = (document.getElementById('bg-working-phase') || {}).textContent || 'Removing background…';
        active = true;
      } else if (view && !view.hidden) {
        label = 'Cutout ready';
      }
    }
    text.textContent = label;
    fill.style.width = active ? `${Math.max(4, Math.min(100, percent))}%` : '0%';
    fill.classList.toggle('active', active);
    fill.classList.toggle('indeterminate', active && percent === 0);
  }

  function scheduleJobStatus() {
    if (jobFrame) return;
    jobFrame = requestAnimationFrame(updateJobStatus);
  }

  async function refreshStatusBar() {
    clearTimeout(statusTimer);
    try {
      const res = await fetch('/api/health', { cache: 'no-store' });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const health = await res.json();
      cachedHealth = health;
      healthAt = Date.now();
      const portEl = document.getElementById('status-port');
      if (portEl) portEl.textContent = `${location.host || '127.0.0.1:8765'}`;
      const versionEl = document.getElementById('status-version');
      if (versionEl) versionEl.textContent = `CrummyMaterials${health.version ? ` ${health.version}` : ''}`;
      let modelInfo = health.model;
      if (activeTool() === 'bg') {
        try {
          const bres = await fetch('/api/bg/status', { cache: 'no-store' });
          if (bres.ok) modelInfo = await bres.json();
        } catch (_) { /* keep PBR info as fallback */ }
      }
      updateModelStatus(modelInfo);
    } catch (_) {
      updateModelStatus(null);
    }
    scheduleJobStatus();
    statusTimer = setTimeout(refreshStatusBar, 5000);
  }

  function initStatusBar() {
    const app = document.getElementById('app');
    if (app) {
      const observer = new MutationObserver(() => { scheduleJobStatus(); watchDirty(); });
      observer.observe(app, {
        subtree: true, childList: true, characterData: true,
        attributes: true, attributeFilter: ['hidden', 'style', 'class'],
      });
    }
    const tabPbr = document.getElementById('tab-pbr');
    const tabPhoto = document.getElementById('tab-photo');
    const tabBg = document.getElementById('tab-bg');
    document.addEventListener('studio:tool-changed', () => {
      cachedHealth = null;
      setTimeout(() => { refreshStatusBar(); updateProjectChip(); }, 100);
    });
    for (const tab of [tabPbr, tabPhoto, tabBg]) {
      if (tab) tab.addEventListener('click', () => {
        cachedHealth = null;
        setTimeout(() => { refreshStatusBar(); updateProjectChip(); }, 100);
      });
    }
    setTimeout(() => {
      const results = document.getElementById('results');
      const bgView = document.getElementById('bg-result-view');
      const progress = document.getElementById('progress-panel');
      const bgWorking = document.getElementById('bg-working');
      prevResultsHidden = results ? results.hidden : true;
      prevBgViewHidden = bgView ? bgView.hidden : true;
      prevProgressHidden = progress ? progress.hidden : true;
      prevBgWorkingHidden = bgWorking ? bgWorking.hidden : true;
      dirtyWatcherReady = true;
    }, 2200);
    document.addEventListener('studio:dirty', (event) => {
      markDirty((event.detail && event.detail.kind) || activeTool());
    });
    document.addEventListener('studio:project-saved', () => {
      projectDirty[activeTool()] = false;
      updateProjectChip();
    });
    updateProjectChip();
    refreshStatusBar();
  }

  // ---------------------------------------------------------------- shortcuts

  function initShortcuts() {
    document.addEventListener('keydown', (event) => {
      const key = String(event.key || '').toLowerCase();
      const ctrl = event.ctrlKey || event.metaKey;
      if (event.key === 'Escape') { closeMenus(); return; }
      // Ctrl+Enter generates even while typing in a prompt textarea.
      if (ctrl && !event.altKey && event.key === 'Enter') {
        event.preventDefault();
        triggerPrimary();
        return;
      }
      const modalOpen = !!document.querySelector('dialog[open]');
      if (modalOpen) return;
      if (ctrl && !event.altKey && key === 's') {
        event.preventDefault();
        projectSave(!!event.shiftKey);
        return;
      }
      if (ctrl && !event.altKey && key === 'n') {
        event.preventDefault();
        projectNew();
        return;
      }
      if (ctrl && !event.altKey && key === 'o') {
        event.preventDefault();
        projectOpen();
        return;
      }
      if (ctrl && !event.altKey && key === 'e') {
        event.preventDefault();
        triggerDownload();
        return;
      }
      if (ctrl && event.shiftKey && !event.altKey && key === 'c') {
        event.preventDefault();
        copyFolderPath();
        return;
      }
      if (ctrl && (event.key === '0' || event.code === 'Digit0')) {
        event.preventDefault();
        runCommand('view.reset-layout');
        return;
      }
      if (isTyping(event.target)) return;
      if (ctrl || event.altKey) return;
      if (event.key === '?') { event.preventDefault(); openShortcuts(); return; }
      if (key === '1') { runCommand('tool.pbr'); return; }
      if (key === '2') { runCommand('tool.bg'); return; }
      if (key === '3') { runCommand('tool.photo'); return; }
      if (key === '[') { runCommand('view.toggle-left'); return; }
      if (key === ']') { runCommand('view.toggle-right'); return; }
      if (key === 't') { toggleTiling(); return; }
      if (event.key === 'F5') { event.preventDefault(); refreshHistory(); }
    });
  }

  // ---------------------------------------------------------------- updates

  let updateStatus = { state: 'idle' };
  let updateTimer = null;
  let updateManualPending = false;
  let lastUpdateState = 'idle';
  let lastUpdateVersion = null;

  function renderUpdateButton() {
    const button = document.getElementById('update-btn');
    if (!button) return;
    const st = updateStatus || {};
    const state = st.state || 'idle';
    if (state === 'available') {
      button.hidden = false;
      button.disabled = false;
      button.textContent = `Update to ${st.version || 'new version'}`;
      button.title = `Download and install CrummyMaterials ${st.version || ''} in the background, then restart.`;
    } else if (state === 'downloading') {
      button.hidden = false;
      button.disabled = true;
      button.textContent = `Updating? ${Number(st.percent) || 0}%`;
      button.title = 'Downloading the signed update?';
    } else if (state === 'installing') {
      button.hidden = false;
      button.disabled = true;
      button.textContent = 'Installing update?';
      button.title = 'Installing the update and restarting?';
    } else if (state === 'restarting') {
      button.hidden = false;
      button.disabled = true;
      button.textContent = 'Restarting?';
      button.title = 'CrummyMaterials is restarting with the new version.';
    } else {
      button.hidden = true;
      button.disabled = false;
      button.textContent = 'Update';
    }
  }

  function scheduleUpdatePoll(delay) {
    clearTimeout(updateTimer);
    const state = (updateStatus && updateStatus.state) || 'idle';
    const active = ['checking', 'downloading', 'installing', 'restarting'].includes(state);
    const next = delay !== undefined ? delay : (active ? 1200 : state === 'unsupported' ? 0 : 45000);
    if (!next) return;
    updateTimer = setTimeout(pollUpdateStatus, next);
  }

  async function pollUpdateStatus() {
    try {
      const res = await fetch('/api/updates/status', { cache: 'no-store' });
      if (res.ok) updateStatus = await res.json();
    } catch (_) { /* server may be restarting */ }
    const state = updateStatus.state || 'idle';
    renderUpdateButton();
    if (state === 'checking') {
      lastUpdateState = 'checking';
    } else {
      if (state !== lastUpdateState) {
        if (state === 'available') {
          toast(`Update available: CrummyMaterials ${updateStatus.version} ? click Update.`);
        } else if (state === 'uptodate' && updateManualPending) {
          toast(`CrummyMaterials ${updateStatus.current_version || ''} is up to date.`);
        } else if (state === 'error' && updateManualPending) {
          toast(updateStatus.message || 'Update check failed.');
        } else if (state === 'restarting') {
          toast('Update installed ? restarting CrummyMaterials?');
        }
        if (['available', 'uptodate', 'error', 'unsupported', 'idle'].includes(state)) updateManualPending = false;
      }
      lastUpdateState = state;
      lastUpdateVersion = updateStatus.version || null;
    }
    scheduleUpdatePoll();
  }

  async function triggerUpdateCheck(manual) {
    if (manual) updateManualPending = true;
    const { res, data, error } = await postJson('/api/updates/check', {});
    if (!res) { if (manual) { updateManualPending = false; toast(error ? String(error) : 'Update check failed.'); } return; }
    if (!res.ok) { if (manual) { updateManualPending = false; toast('Update check failed.'); } return; }
    if (data) updateStatus = data;
    if ((updateStatus.state || '') === 'unsupported') {
      updateManualPending = false;
      renderUpdateButton();
      if (manual) toast(updateStatus.message || 'Auto-update is available in the installed desktop app.');
      return;
    }
    if (updateStatus.state === 'checking') lastUpdateState = 'checking';
    renderUpdateButton();
    scheduleUpdatePoll(600);
  }

  async function installUpdate() {
    if ((updateStatus.state || '') !== 'available') return;
    const { res, data } = await postJson('/api/updates/install', {});
    if (!res || !res.ok) {
      toast((data && data.detail) || 'The update could not start.');
      return;
    }
    if (data) updateStatus = data;
    renderUpdateButton();
    scheduleUpdatePoll(700);
  }

  function initUpdater() {
    const button = document.getElementById('update-btn');
    if (button) button.addEventListener('click', () => installUpdate());
    pollUpdateStatus();
    setTimeout(() => triggerUpdateCheck(false), 3000);
  }

  function initNativeExport() {
    document.addEventListener('click', async (event) => {
      const blenderLink = event.target.closest('#blender-addon-link');
      if (blenderLink) {
        event.preventDefault();
        event.stopImmediatePropagation();
        const { res, data, error } = await postJson('/api/blender/install', {});
        if (!res || !res.ok) {
          if (res && [404, 405, 501].includes(res.status)) {
            const anchor = document.createElement('a');
            anchor.href = '/api/blender/addon.zip';
            anchor.download = 'crummy_materials_blender.zip';
            document.body.appendChild(anchor);
            anchor.click();
            anchor.remove();
          } else {
            toast((data && data.detail) || (error ? String(error) : 'Blender add-on installation failed.'));
          }
          return;
        }
        if (data && data.installed) {
          blenderLink.textContent = 'Blender add-on installed';
          blenderLink.classList.add('installed');
        }
        toast((data && data.message) || 'Blender add-on install finished.');
        return;
      }
      const link = event.target.closest('[data-export]');
      if (!link) return;
      if (exportFallback) { exportFallback = false; return; }
      const href = link.getAttribute('href') || '';
      if (!href || href === '#') {
        event.preventDefault();
        toast('Nothing to export yet.');
        return;
      }
      event.preventDefault();
      event.stopImmediatePropagation();
      const kind = link.dataset.export || '';
      let handled;
      if (kind === 'pbr') handled = await exportPbrNative();
      else handled = await exportBgNative(kind.replace(/^bg-/, ''), link);
      if (!handled) {
        exportFallback = true;
        link.click();
      }
    }, true);
  }

  function initFileDropGuard() {
    for (const type of ['dragover', 'drop']) {
      window.addEventListener(type, (event) => {
        if (event.target.closest && event.target.closest('.dropzone, .palette-drop')) return;
        event.preventDefault();
        if (type === 'drop' && event.dataTransfer) event.dataTransfer.dropEffect = 'none';
      }, false);
    }
  }

  function initDialogs() {
    const shortcuts = document.getElementById('shortcuts-dialog');
    const close = document.getElementById('shortcuts-close');
    if (close && shortcuts) close.addEventListener('click', () => shortcuts.close());
    if (shortcuts) {
      shortcuts.addEventListener('click', (event) => {
        if (event.target === shortcuts) shortcuts.close();
      });
    }
  }

  function init() {
    applyPrefs();
    initMenus();
    initSplitters();
    initCollapsiblePanels();
    initStatusBar();
    initShortcuts();
    initNativeExport();
    initFileDropGuard();
    initDialogs();
    initUpdater();
    updateProjectChip();
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', init, { once: true });
  } else {
    init();
  }
})();
