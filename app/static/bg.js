/* CrummyMaterials — Background Remover tab (vanilla JS, no build step). */
(() => {
  'use strict';

  const MAX_UPLOAD = 256 * 1024 * 1024;
  const ALLOWED_TYPES = ['image/png', 'image/jpeg', 'image/webp'];
  const ERODE_MIN = -20;
  const ERODE_MAX = 20;
  const FEATHER_MAX = 20;
  const MAX_PALETTE_BYTES = 1024 * 1024;
  const PALETTE_MAX_COLORS = 256;
  const PALETTE_PATTERN_LABELS = {
    none: 'nearest only',
    bayer4: 'Bayer 4x4',
    bayer8: 'Bayer 8x8',
    dots: 'halftone dots',
    noise: 'noise',
  };

  const state = {
    tool: 'pbr',
    status: null,
    statusError: null,
    statusTimer: null,
    preparing: false,
    upload: null, // { file, url, name, width, height }
    result: null,
    history: [],
    historyLoaded: false,
    historyRequest: 0,
    restored: false,
    busy: false,
    view: 'compare',
    backdrop: 'checker',
    customColor: '#6f7cff',
    erode: 0,
    feather: 0,
    split: 50,
    dragging: false,
    edgeTimer: null,
    edgeToken: 0,
    // Palette reduction (non-destructive live preview + apply/reset)
    paletteFile: null,
    paletteColors: [],
    paletteLiveActive: false,
    paletteBusy: false,
    palettePreviewUrl: null,
    palettePreviewTimer: null,
    palettePreviewToken: 0,
    paletteSyncToken: 0,
  };

  const IDS = [
    'tab-pbr', 'tab-photo', 'tab-bg', 'tool-pbr', 'tool-bg',
    'model-pill', 'bg-model-pill', 'bg-model-dot', 'bg-model-pill-text',
    'bg-drop', 'bg-file', 'bg-drop-empty', 'bg-drop-loaded', 'bg-input-thumb',
    'bg-file-name', 'bg-clear-file', 'bg-remove-btn', 'bg-remove-label',
    'bg-error', 'bg-summary',
    'bg-model-dot-2', 'bg-model-title', 'bg-model-sub', 'bg-model-progress',
    'bg-model-error', 'bg-model-btn',
    'bg-erode', 'bg-erode-value', 'bg-feather', 'bg-feather-value', 'bg-edges-reset',
    'bg-palette-count', 'bg-palette-drop', 'bg-palette-file', 'bg-palette-empty',
    'bg-palette-loaded', 'bg-palette-swatches', 'bg-palette-name', 'bg-palette-remove',
    'bg-palette-controls', 'bg-palette-pattern', 'bg-palette-scale',
    'bg-palette-scale-value', 'bg-palette-strength', 'bg-palette-strength-value',
    'bg-palette-apply', 'bg-palette-reset', 'bg-palette-status',
    'bg-refresh-history', 'bg-history',
    'bg-empty', 'bg-source', 'bg-source-title', 'bg-source-meta', 'bg-source-img',
    'bg-source-wrap', 'bg-working', 'bg-working-phase', 'bg-working-note',
    'bg-result-view', 'bg-result-title', 'bg-result-meta',
    'bg-download-cutout', 'bg-download-mask', 'bg-download-zip',
    'bg-view-tabs', 'bg-palette-live-badge', 'bg-backdrop-picker', 'bg-backdrop-color',
    'bg-backdrop-custom', 'bg-frame-wrap', 'bg-frame', 'bg-img-original', 'bg-img-mask',
    'bg-img-cutout', 'bg-compare-divider', 'bg-compare-tag-before', 'bg-compare-tag-after',
    'bg-stage-help',
    'bg-inspector-file', 'bg-inspector-size', 'bg-inspector-model',
    'bg-inspector-erode', 'bg-inspector-feather', 'bg-inspector-palette', 'bg-output-size',
  ];
  const ui = Object.fromEntries(IDS.map((id) => [id, document.getElementById(id)]));

  // -------------------------------------------------------------- utilities

  function el(tag, className, text) {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (text !== undefined) node.textContent = text;
    return node;
  }

  function formatSeconds(seconds) {
    const s = Number(seconds);
    if (!isFinite(s) || s <= 0) return '0s';
    if (s < 10) return `${s.toFixed(1)}s`;
    if (s < 60) return `${Math.round(s)}s`;
    return `${Math.floor(s / 60)}m ${Math.round(s % 60)}s`;
  }

  function formatBytes(bytes) {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  }

  function timeAgo(iso) {
    const t = Date.parse(iso);
    if (!isFinite(t)) return '';
    const sec = Math.max(0, (Date.now() - t) / 1000);
    if (sec < 45) return 'just now';
    if (sec < 3600) return `${Math.round(sec / 60)} min ago`;
    if (sec < 86400) return `${Math.round(sec / 3600)} h ago`;
    return `${Math.round(sec / 86400)} d ago`;
  }

  function fmtPx(value) {
    const n = Number(value);
    if (!isFinite(n)) return '0';
    return Number.isInteger(n) ? String(n) : n.toFixed(1);
  }

  function gpuLabel(status) {
    const raw = String((status && status.gpu_name) || '');
    const short = raw
      .replace(/NVIDIA\s+(GeForce\s+)?/i, '')
      .replace(/AMD\s+(Radeon\s+)?/i, '')
      .trim();
    if (short) return short;
    return status && status.device === 'cuda' ? 'CUDA' : 'CPU';
  }

  function showError(message) {
    ui['bg-error'].textContent = message;
    ui['bg-error'].hidden = !message;
  }

  function hideError() {
    ui['bg-error'].hidden = true;
    ui['bg-error'].textContent = '';
  }

  function formatApiError(data, status) {
    if (data && typeof data.detail === 'string') return data.detail;
    if (data && Array.isArray(data.detail) && data.detail.length) {
      return data.detail.map((d) => d.msg || String(d)).join('; ');
    }
    return `Request failed (HTTP ${status}).`;
  }

  // ------------------------------------------------------- palette parsing

  function cleanPaletteColors(colors) {
    const cleaned = [];
    const seen = new Set();
    for (const c of colors) {
      const rgb = [c[0], c[1], c[2]].map((v) => Math.max(0, Math.min(255, Number(v) || 0)));
      const key = (rgb[0] << 16) | (rgb[1] << 8) | rgb[2];
      if (!seen.has(key)) {
        seen.add(key);
        cleaned.push(rgb);
      }
    }
    if (!cleaned.length) throw new Error('The palette contains no visible colors.');
    if (cleaned.length > PALETTE_MAX_COLORS) {
      throw new Error(`Palette has ${cleaned.length} colors; the maximum is ${PALETTE_MAX_COLORS}.`);
    }
    return cleaned;
  }

  function parsePalettePalBytes(bytes) {
    const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    const tag = (start, len) => {
      let text = '';
      for (let i = 0; i < len; i++) text += String.fromCharCode(bytes[start + i]);
      return text;
    };
    if (bytes.length >= 12 && tag(0, 4) === 'RIFF' && tag(8, 12) === 'PAL ') {
      let pos = 12;
      while (pos + 8 <= bytes.length) {
        const id = tag(pos, 4);
        const size = view.getUint32(pos + 4, true);
        const start = pos + 8;
        if (id === 'data') {
          if (size < 4) throw new Error('Invalid RIFF PAL data chunk.');
          const count = Math.floor((size - 4) / 4);
          if (count < 1) throw new Error('The palette contains no colors.');
          const out = [];
          for (let i = 0; i < count; i++) {
            out.push([bytes[start + 4 + i * 4], bytes[start + 5 + i * 4], bytes[start + 6 + i * 4]]);
          }
          return out;
        }
        pos = start + size + (size & 1);
      }
      throw new Error('RIFF PAL file has no palette data chunk.');
    }
    const text = new TextDecoder('utf-8').decode(bytes).replace(/^\uFEFF/, '').replace(/\r\n?/g, '\n');
    const lines = text.split('\n').map((line) => line.trim());
    const triple = (parts) => {
      if (parts.length < 3) return null;
      const rgb = parts.slice(0, 3).map((v) => (/^\d{1,3}$/.test(v) ? Number(v) : NaN));
      if (rgb.some((v) => !Number.isInteger(v) || v < 0 || v > 255)) return null;
      return rgb;
    };
    if (lines.length && lines[0].toUpperCase().startsWith('JASC-PAL')) {
      if (lines.length < 3) throw new Error('Invalid JASC-PAL file.');
      const count = Number(lines[2]);
      if (!Number.isInteger(count) || count < 1) throw new Error('Invalid JASC-PAL color count.');
      if (count > PALETTE_MAX_COLORS) {
        throw new Error(`Palette has ${count} colors; the maximum is ${PALETTE_MAX_COLORS}.`);
      }
      const out = [];
      for (const line of lines.slice(3)) {
        if (!line) continue;
        const rgb = triple(line.split(/\s+/));
        if (!rgb) throw new Error('Invalid JASC-PAL color row.');
        out.push(rgb);
        if (out.length >= count) break;
      }
      if (out.length < count) throw new Error('JASC-PAL file ended before all colors were read.');
      return out;
    }
    if (lines.length && lines[0].toUpperCase().startsWith('GIMP PALETTE')) {
      const out = [];
      for (const line of lines.slice(1)) {
        if (!line || line.startsWith('#')) continue;
        const rgb = triple(line.split(/\s+/));
        if (rgb) out.push(rgb);
      }
      if (!out.length) throw new Error('The GIMP palette contains no colors.');
      return out;
    }
    const out = [];
    for (const line of lines) {
      const m = line.match(/^\s*(\d{1,3})\s+(\d{1,3})\s+(\d{1,3})(?:\s|$)/);
      if (m) {
        const rgb = triple([m[1], m[2], m[3]]);
        if (rgb) out.push(rgb);
      }
    }
    if (!out.length) throw new Error('Unsupported .pal format. Use JASC-PAL, GIMP palette or RIFF PAL.');
    return out;
  }

  async function parsePaletteFile(file) {
    const name = (file.name || '').toLowerCase();
    const isPng = file.type === 'image/png' || name.endsWith('.png');
    if (!isPng && !name.endsWith('.pal')) {
      throw new Error('Palette must be a .png or .pal file.');
    }
    if (file.size > MAX_PALETTE_BYTES) throw new Error('Palette file is too large (max 1 MB).');
    let colors;
    if (isPng) {
      colors = await new Promise((resolve, reject) => {
        const url = URL.createObjectURL(file);
        const img = new Image();
        img.onload = () => {
          try {
            if (img.naturalWidth * img.naturalHeight > 65536) {
              throw new Error('Palette PNG is too large; use one pixel per color (e.g. a 16 × 1 strip).');
            }
            const canvas = document.createElement('canvas');
            canvas.width = img.naturalWidth;
            canvas.height = img.naturalHeight;
            const ctx = canvas.getContext('2d', { willReadFrequently: true });
            ctx.drawImage(img, 0, 0);
            const data = ctx.getImageData(0, 0, canvas.width, canvas.height).data;
            let hasVisible = false;
            for (let i = 3; i < data.length; i += 4) {
              if (data[i] > 0) { hasVisible = true; break; }
            }
            const out = [];
            for (let i = 0; i < data.length; i += 4) {
              if (hasVisible && data[i + 3] === 0) continue;
              out.push([data[i], data[i + 1], data[i + 2]]);
            }
            resolve(out);
          } catch (err) {
            reject(err);
          } finally {
            URL.revokeObjectURL(url);
          }
        };
        img.onerror = () => {
          URL.revokeObjectURL(url);
          reject(new Error('Could not read the palette PNG.'));
        };
        img.src = url;
      });
    } else {
      colors = parsePalettePalBytes(new Uint8Array(await file.arrayBuffer()));
    }
    return cleanPaletteColors(colors);
  }

  // ------------------------------------------------------------ preset state

  function resetEdgeState() {
    state.erode = 0;
    state.feather = 0;
    ui['bg-erode'].value = '0';
    ui['bg-feather'].value = '0';
    renderEdgeControls();
  }

  function clearUpload() {
    if (state.upload && state.upload.url) {
      URL.revokeObjectURL(state.upload.url);
    }
    state.upload = null;
  }

  // ------------------------------------------------------------- edge query

  function edgeParams({ dl = false, version = null } = {}) {
    const params = new URLSearchParams();
    if (state.erode !== 0) params.set('erode', String(state.erode));
    if (state.feather > 0) params.set('feather', String(state.feather));
    if (dl) params.set('dl', '1');
    if (version != null) params.set('v', String(version));
    return params.toString();
  }

  function edgeUrl(base, options = {}) {
    const q = edgeParams(options);
    return q ? `${base}?${q}` : base;
  }

  function edgeSummary() {
    const parts = [];
    if (state.erode > 0) parts.push(`erode ${state.erode} px`);
    else if (state.erode < 0) parts.push(`dilate ${-state.erode} px`);
    if (state.feather > 0) parts.push(`feather ${fmtPx(state.feather)} px`);
    return parts.length ? parts.join(' · ') : 'edges untouched';
  }

  // ----------------------------------------------------------- palette state

  function hasPalette() {
    return state.paletteColors.length > 0;
  }

  function palettePreviewActive() {
    return hasPalette() && state.paletteLiveActive && !!state.result && !state.busy && !state.paletteBusy;
  }

  function updatePaletteBadge() {
    ui['bg-palette-live-badge'].hidden = !palettePreviewActive();
  }

  function setPaletteStatus(text, isError) {
    ui['bg-palette-status'].textContent = text;
    ui['bg-palette-status'].classList.toggle('error', !!isError);
  }

  function updatePaletteUI() {
    const scale = Math.max(1, Math.min(8, Number(ui['bg-palette-scale'].value) || 1));
    ui['bg-palette-scale-value'].textContent = `${scale} px`;
    const strength = Math.max(0, Math.min(100, Number(ui['bg-palette-strength'].value) || 0));
    ui['bg-palette-strength-value'].textContent = `${strength}%`;
  }

  function paletteFormValues() {
    return {
      pattern: ui['bg-palette-pattern'].value,
      scale: Math.max(1, Math.min(16, Math.round(Number(ui['bg-palette-scale'].value) || 1))),
      strength: Math.max(0, Math.min(100, Number(ui['bg-palette-strength'].value) || 0)) / 100,
    };
  }

  function updateBgPaletteButtons() {
    const loaded = hasPalette();
    const r = state.result;
    const ready = !!(r && !state.busy);
    const busy = !!state.paletteBusy;
    ui['bg-palette-apply'].disabled = busy || !ready || !loaded;
    ui['bg-palette-reset'].disabled = busy || !ready || !(r && r.palette);
    updatePaletteBadge();
  }

  function renderPaletteUI() {
    const colors = state.paletteColors || [];
    const loaded = colors.length > 0;
    ui['bg-palette-empty'].hidden = loaded;
    ui['bg-palette-loaded'].hidden = !loaded;
    ui['bg-palette-count'].textContent = loaded ? `${colors.length} color${colors.length === 1 ? '' : 's'}` : 'optional';
    const controlsDisabled = !loaded || state.paletteBusy || state.busy;
    for (const id of ['bg-palette-pattern', 'bg-palette-scale', 'bg-palette-strength']) {
      ui[id].disabled = controlsDisabled;
    }
    ui['bg-palette-controls'].classList.toggle('inactive', !loaded);
    const swatches = ui['bg-palette-swatches'];
    swatches.textContent = '';
    if (loaded) {
      const frag = document.createDocumentFragment();
      colors.forEach(([r, g, b], index) => {
        const dot = el('span', 'palette-swatch');
        dot.style.background = `rgb(${r}, ${g}, ${b})`;
        dot.title = `Palette ${index + 1}: rgb(${r}, ${g}, ${b})`;
        frag.appendChild(dot);
      });
      swatches.appendChild(frag);
      ui['bg-palette-name'].textContent = `${state.paletteFile ? state.paletteFile.name : 'palette'} · ${colors.length} color${colors.length === 1 ? '' : 's'}`;
    } else {
      ui['bg-palette-name'].textContent = '';
    }
    updateBgPaletteButtons();
  }

  function stopPalettePreview() {
    state.palettePreviewToken += 1;
    if (state.palettePreviewTimer) {
      clearTimeout(state.palettePreviewTimer);
      state.palettePreviewTimer = null;
    }
    if (state.palettePreviewUrl) {
      URL.revokeObjectURL(state.palettePreviewUrl);
      state.palettePreviewUrl = null;
    }
    updatePaletteBadge();
  }

  function onResultCleared() {
    stopPalettePreview();
    state.paletteLiveActive = false;
    state.paletteBusy = false;
    state.paletteSyncToken += 1;
    state.edgeToken += 1;
    if (state.edgeTimer) {
      clearTimeout(state.edgeTimer);
      state.edgeTimer = null;
    }
    renderPaletteUI();
    updatePaletteUI();
    setPaletteStatus(
      hasPalette()
        ? 'Palette loaded. Remove a background to preview and apply it.'
        : 'Remove a background, then remap the cutout here.'
    );
    updateBgPaletteButtons();
  }

  // ------------------------------------------------------------- render bits

  function renderDropzone() {
    const current = state.upload || state.result;
    const has = !!current;
    ui['bg-drop-empty'].hidden = has;
    ui['bg-drop-loaded'].hidden = !has;
    if (!has) {
      ui['bg-input-thumb'].removeAttribute('src');
      ui['bg-file-name'].textContent = '';
      return;
    }
    const thumbUrl = state.upload ? state.upload.url : state.result.urls.thumb;
    if (ui['bg-input-thumb'].getAttribute('src') !== thumbUrl) {
      ui['bg-input-thumb'].src = thumbUrl;
    }
    ui['bg-file-name'].textContent = state.upload ? state.upload.name : state.result.filename;
  }

  function renderEdgeControls() {
    const disabled = !state.result || state.busy;
    ui['bg-erode'].disabled = disabled;
    ui['bg-feather'].disabled = disabled;
    let erodeLabel = '0 px';
    if (state.erode > 0) erodeLabel = `+${state.erode} px`;
    else if (state.erode < 0) erodeLabel = `-${-state.erode} px`;
    ui['bg-erode-value'].textContent = erodeLabel;
    ui['bg-feather-value'].textContent = `${fmtPx(state.feather)} px`;
    ui['bg-edges-reset'].disabled = disabled || (state.erode === 0 && state.feather === 0);
    renderInspector();
  }

  function renderInspector() {
    if (!ui['bg-inspector-file']) return;
    const r = state.result;
    if (!r) {
      ui['bg-inspector-file'].textContent = '\u2014';
      ui['bg-inspector-size'].textContent = '\u2014';
      if (ui['bg-output-size']) ui['bg-output-size'].value = '0';
      ui['bg-inspector-model'].textContent = 'BiRefNet-V2 \u00b7 local GPU';
      ui['bg-inspector-erode'].textContent = '0 px';
      ui['bg-inspector-feather'].textContent = '0 px';
      ui['bg-inspector-palette'].textContent = 'None';
      return;
    }
    ui['bg-inspector-file'].textContent = r.filename || '\u2014';
    const ow = Number(r.output_width) || r.width;
    const oh = Number(r.output_height) || r.height;
    ui['bg-inspector-size'].textContent = (ow !== r.width || oh !== r.height)
      ? `${ow} \u00d7 ${oh} px (from ${r.width} \u00d7 ${r.height})`
      : `${r.width} \u00d7 ${r.height} px`;
    if (ui['bg-output-size']) ui['bg-output-size'].value = String(Number(r.output_size) || 0);
    const device = state.status && state.status.device === 'cuda' ? 'CUDA bf16' : 'CPU fp32';
    ui['bg-inspector-model'].textContent = `BiRefNet-V2 \u00b7 ${device} \u00b7 ${formatSeconds(r.seconds)}`;
    const erode = state.erode > 0 ? `+${state.erode} px` : (state.erode < 0 ? `${state.erode} px` : '0 px');
    ui['bg-inspector-erode'].textContent = erode;
    ui['bg-inspector-feather'].textContent = `${fmtPx(state.feather)} px`;
    const pal = r.palette;
    if (pal && Number(pal.colors) > 0) {
      const pat = PALETTE_PATTERN_LABELS[pal.pattern] || pal.pattern || 'pattern';
      ui['bg-inspector-palette'].textContent = `${pal.colors} colors \u00b7 ${pat}`;
    } else {
      ui['bg-inspector-palette'].textContent = 'None';
    }
  }

  function renderResultMeta() {
    const r = state.result;
    const meta = ui['bg-result-meta'];
    meta.textContent = '';
    if (!r) { renderInspector(); return; }
    const dtype = state.status ? (state.status.device === 'cuda' ? ' · bf16' : ' · fp32') : '';
    const parts = [
      `${r.width} × ${r.height} px`,
      formatSeconds(r.seconds),
      `BiRefNet-V2${dtype}`,
      edgeSummary(),
    ];
    const pal = r.palette;
    if (pal && Number(pal.colors) > 0) {
      const pat = PALETTE_PATTERN_LABELS[pal.pattern] || pal.pattern || 'pattern';
      const pscale = Number(pal.scale) || 1;
      const pstrength = Math.round(Number(pal.strength ?? 1) * 100);
      parts.push(`palette ${pal.colors}c · ${pat} · ${pscale}px · ${pstrength}%`);
    }
    parts.forEach((text, i) => {
      if (i) meta.appendChild(el('span', 'meta-sep', '·'));
      meta.appendChild(el('span', '', text));
    });
    renderInspector();
  }

  function renderDownloads() {
    const r = state.result;
    if (!r) return;
    const rev = Date.now();
    ui['bg-download-cutout'].href = edgeUrl(r.urls.cutout, { dl: true, version: rev });
    ui['bg-download-mask'].href = edgeUrl(r.urls.mask, { dl: true, version: rev });
    ui['bg-download-zip'].href = edgeUrl(r.urls.download, { version: rev });
  }

  function renderModelStatus() {
    const s = state.status;
    let dot = 'idle';
    let pill = 'Checking model…';
    let title = 'Checking BiRefNet-V2…';
    let sub = 'Background removal model';
    let showProgress = false;
    let showBtn = false;
    let btnLabel = '';
    let modelError = '';
    let pillTitle = 'BiRefNet-V2-DIS5K background removal model.';

    if (state.statusError && !s) {
      dot = 'err';
      pill = 'Server unreachable';
      title = 'Background remover offline';
      sub = 'Could not reach the local server.';
      modelError = state.statusError;
      showBtn = true;
      btnLabel = 'Retry';
    } else if (!s) {
      dot = 'warn pulse';
      pill = 'Checking model…';
    } else {
      const st = s.state || 'idle';
      if (st === 'ready') {
        dot = 'ok';
        pill = 'BiRefNet-V2 ready';
        title = 'BiRefNet-V2 ready';
        sub = `${gpuLabel(s)} · local inference · MIT + DINOv3 License`;
        pillTitle = `BiRefNet-V2 is loaded and ready on ${gpuLabel(s)}.`;
      } else if (st === 'downloading') {
        dot = 'warn pulse';
        pill = 'Downloading BiRefNet-V2';
        title = 'Downloading BiRefNet-V2…';
        sub = 'One-time ~596 MB download from Hugging Face. Keep the app open.';
        showProgress = true;
        pillTitle = 'BiRefNet-V2 weights are downloading locally.';
      } else if (st === 'loading') {
        dot = 'warn pulse';
        pill = 'Loading BiRefNet-V2';
        title = 'Loading BiRefNet-V2…';
        sub = 'Starting the helper and moving weights into VRAM — about 10 s.';
        showProgress = true;
        pillTitle = 'BiRefNet-V2 is loading into VRAM.';
      } else if (st === 'idle') {
        dot = 'warn pulse';
        pill = 'BiRefNet-V2 idle';
        title = 'BiRefNet-V2 ready to load';
        sub = 'Loads automatically when you open this tab.';
      } else if (st === 'missing') {
        dot = 'err';
        pill = 'BiRefNet-V2 not downloaded';
        title = 'BiRefNet-V2 not downloaded';
        sub = 'One-time ~596 MB download into models\\bg-removal\\BiRefNet-V2-DIS5K.';
        showBtn = true;
        btnLabel = 'Download model (596 MB)';
        pillTitle = 'BiRefNet-V2 weights are not downloaded yet.';
      } else if (st === 'error') {
        dot = 'err';
        pill = 'BiRefNet-V2 failed';
        title = 'BiRefNet-V2 unavailable';
        sub = 'The model could not be downloaded or loaded.';
        modelError = s.error || 'Unknown error';
        showBtn = true;
        btnLabel = s.model_present ? 'Retry loading' : 'Retry download';
        pillTitle = modelError;
      }
    }

    for (const dotEl of [ui['bg-model-dot'], ui['bg-model-dot-2']]) {
      dotEl.className = `status-dot ${dot}`;
    }
    ui['bg-model-pill-text'].textContent = pill;
    ui['bg-model-pill'].title = pillTitle;
    ui['bg-model-pill'].dataset.state = s ? (s.state || 'idle') : 'checking';
    ui['bg-model-title'].textContent = title;
    ui['bg-model-sub'].textContent = sub;
    ui['bg-model-progress'].hidden = !showProgress;
    ui['bg-model-error'].hidden = !modelError;
    ui['bg-model-error'].textContent = modelError.slice(0, 320);
    ui['bg-model-btn'].hidden = !showBtn;
    ui['bg-model-btn'].textContent = btnLabel;
    ui['bg-model-btn'].disabled = state.preparing;
  }

  function renderRemoveControls() {
    const s = state.status;
    const st = s ? s.state : null;
    const hasImage = !!(state.upload || state.result);
    let label = 'Remove background';
    if (state.busy) label = 'Removing background…';
    else if (state.statusError && !s) label = 'Server unreachable';
    else if (!s) label = 'Preparing model…';
    else if (st === 'missing') label = 'Download model first';
    else if (st === 'downloading') label = 'Downloading model…';
    else if (st === 'loading' || st === 'idle') label = 'Preparing model…';
    else if (st === 'error') label = 'Model unavailable';

    ui['bg-remove-label'].textContent = label;
    ui['bg-remove-btn'].disabled = !(st === 'ready' && hasImage && !state.busy);
    ui['bg-clear-file'].disabled = state.busy;
    ui['bg-file'].disabled = state.busy;

    let summary = 'Transparent PNG at original resolution · BiRefNet-V2 · local GPU';
    if (state.busy) summary = 'Removing background on the GPU…';
    else if (state.statusError && !s) summary = 'Could not reach the local server.';
    else if (st === 'missing') summary = 'Download BiRefNet-V2 to enable background removal.';
    else if (st === 'downloading') summary = 'Downloading BiRefNet-V2 (one time)…';
    else if (st === 'loading' || st === 'idle') summary = 'Preparing BiRefNet-V2 in VRAM…';
    else if (st === 'error') summary = 'BiRefNet-V2 could not be prepared — see the model panel.';
    else if (!hasImage) summary = 'Upload an image to remove its background.';
    ui['bg-summary'].textContent = summary;
  }

  function renderSource() {
    const u = state.upload;
    if (!u) return;
    ui['bg-source-title'].textContent = u.name || 'image';
    const meta = ui['bg-source-meta'];
    meta.textContent = '';
    const parts = [];
    if (u.width && u.height) parts.push(`${u.width} × ${u.height} px`);
    if (u.file && u.file.size) parts.push(formatBytes(u.file.size));
    parts.push('local only');
    parts.forEach((text, i) => {
      if (i) meta.appendChild(el('span', 'meta-sep', '·'));
      meta.appendChild(el('span', '', text));
    });
    ui['bg-source-img'].src = u.url;
  }

  function renderMain() {
    const working = state.busy;
    const showResult = !working && !!state.result;
    const showSource = !working && !state.result && !!state.upload;
    const showEmpty = !working && !state.result && !state.upload;
    ui['bg-working'].hidden = !working;
    ui['bg-result-view'].hidden = !showResult;
    ui['bg-source'].hidden = !showSource;
    ui['bg-empty'].hidden = !showEmpty;
    if (showSource) renderSource();
  }

  function applyView() {
    const frame = ui['bg-frame'];
    for (const v of ['compare', 'cutout', 'mask']) frame.classList.remove(`bg-view-${v}`);
    frame.classList.add(`bg-view-${state.view}`);
    for (const tab of ui['bg-view-tabs'].querySelectorAll('[data-bg-view]')) {
      const on = tab.dataset.bgView === state.view;
      tab.classList.toggle('active', on);
      tab.setAttribute('aria-selected', on ? 'true' : 'false');
    }
    const help = {
      compare: 'Drag across the image to compare before and after.',
      cutout: 'Cutout over the selected backdrop. Downloads always keep transparency.',
      mask: 'Grayscale alpha mask after edge refinement.',
    };
    ui['bg-stage-help'].textContent = help[state.view] || '';
  }

  function applyBackdrop() {
    const frame = ui['bg-frame'];
    for (const cls of ['backdrop-checker', 'backdrop-white', 'backdrop-black', 'backdrop-custom']) {
      frame.classList.remove(cls);
    }
    frame.classList.add(`backdrop-${state.backdrop}`);
    if (state.backdrop === 'custom') frame.style.backgroundColor = state.customColor;
    else frame.style.removeProperty('background-color');
    for (const sw of ui['bg-backdrop-picker'].querySelectorAll('[data-backdrop]')) {
      sw.classList.toggle('active', sw.dataset.backdrop === state.backdrop);
    }
    ui['bg-backdrop-custom'].classList.toggle('active', state.backdrop === 'custom');
    ui['bg-backdrop-custom'].style.backgroundColor = state.customColor;
  }

  // ------------------------------------------------------- live edge preview

  function preloadInto(img, url) {
    img.dataset.pending = url;
    const pre = new Image();
    pre.onload = () => {
      if (img.dataset.pending !== url) return;
      delete img.dataset.pending;
      img.src = url;
    };
    pre.onerror = () => {
      if (img.dataset.pending === url) delete img.dataset.pending;
    };
    pre.src = url;
  }

  function refreshEdgeImages() {
    const r = state.result;
    if (!r) {
      updatePaletteBadge();
      return;
    }
    if (state.edgeTimer) {
      clearTimeout(state.edgeTimer);
      state.edgeTimer = null;
    }
    const version = ++state.edgeToken;
    preloadInto(ui['bg-img-mask'], edgeUrl(r.urls.mask, { version }));
    if (palettePreviewActive()) {
      requestPalettePreview({ quiet: true });
    } else {
      if (state.palettePreviewTimer) {
        clearTimeout(state.palettePreviewTimer);
        state.palettePreviewTimer = null;
      }
      state.palettePreviewToken += 1;
      preloadInto(ui['bg-img-cutout'], edgeUrl(r.urls.cutout, { version }));
    }
    updatePaletteBadge();
  }

  function scheduleEdgePreview() {
    if (state.edgeTimer) clearTimeout(state.edgeTimer);
    state.edgeTimer = setTimeout(refreshEdgeImages, 110);
  }

  function onEdgeInput() {
    if (!state.result || state.busy) return;
    const erode = Number.parseInt(ui['bg-erode'].value, 10);
    const feather = Number.parseFloat(ui['bg-feather'].value);
    state.erode = Math.max(ERODE_MIN, Math.min(ERODE_MAX, Number.isFinite(erode) ? erode : 0));
    state.feather = Math.max(0, Math.min(FEATHER_MAX, Number.isFinite(feather) ? feather : 0));
    renderEdgeControls();
    renderResultMeta();
    renderDownloads();
    scheduleEdgePreview();
  }

  function resetEdges() {
    if (!state.result || state.busy) return;
    state.erode = 0;
    state.feather = 0;
    ui['bg-erode'].value = '0';
    ui['bg-feather'].value = '0';
    renderEdgeControls();
    renderResultMeta();
    renderDownloads();
    refreshEdgeImages();
  }

  // --------------------------------------------------- live palette preview

  async function requestPalettePreview({ quiet = false } = {}) {
    const r = state.result;
    if (!r || !hasPalette() || !state.paletteFile || state.paletteBusy || state.busy) return;
    if (state.palettePreviewTimer) {
      clearTimeout(state.palettePreviewTimer);
      state.palettePreviewTimer = null;
    }
    const token = ++state.palettePreviewToken;
    const resultId = r.id;
    const vals = paletteFormValues();
    const form = new FormData();
    form.append('palette', state.paletteFile, state.paletteFile.name || 'palette.png');
    form.append('palette_pattern', vals.pattern);
    form.append('palette_scale', String(vals.scale));
    form.append('palette_strength', String(vals.strength));
    form.append('erode', String(state.erode));
    form.append('feather', String(state.feather));
    if (!quiet) setPaletteStatus('Updating live preview…');
    try {
      const res = await fetch(`/api/bg/results/${encodeURIComponent(resultId)}/palette-preview`, {
        method: 'POST',
        body: form,
        cache: 'no-store',
      });
      if (!res.ok) {
        let data = null;
        try { data = await res.json(); } catch (_) { data = null; }
        throw new Error(formatApiError(data, res.status));
      }
      const blob = await res.blob();
      if (token !== state.palettePreviewToken || !state.result || state.result.id !== resultId || state.paletteBusy) return;
      if (state.palettePreviewUrl) URL.revokeObjectURL(state.palettePreviewUrl);
      state.palettePreviewUrl = URL.createObjectURL(blob);
      preloadInto(ui['bg-img-cutout'], state.palettePreviewUrl);
      setPaletteStatus('Live preview — not applied yet. Click Apply to update the PNG, thumbnail and ZIP.');
      updateBgPaletteButtons();
    } catch (err) {
      if (token === state.palettePreviewToken) {
        state.paletteLiveActive = false;
        updateBgPaletteButtons();
        setPaletteStatus(err && err.message ? err.message : 'Live preview failed.', true);
      }
    }
  }

  function schedulePalettePreview(delay = 140) {
    if (state.palettePreviewTimer) {
      clearTimeout(state.palettePreviewTimer);
      state.palettePreviewTimer = null;
    }
    if (!palettePreviewActive()) {
      updateBgPaletteButtons();
      return;
    }
    state.palettePreviewTimer = setTimeout(() => {
      state.palettePreviewTimer = null;
      requestPalettePreview({ quiet: false });
    }, delay);
  }

  async function syncPaletteForResult(meta) {
    const token = ++state.paletteSyncToken;
    if (!meta.palette || !meta.palette.url) {
      renderPaletteUI();
      updatePaletteUI();
      if (hasPalette()) {
        setPaletteStatus('Live preview — updating…');
      } else {
        setPaletteStatus('Upload a palette PNG or .pal file to remap the cutout live.');
      }
      updateBgPaletteButtons();
      return;
    }
    try {
      const res = await fetch(meta.palette.url, { cache: 'no-store' });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const blob = await res.blob();
      const file = new File([blob], 'palette.png', { type: 'image/png' });
      const colors = await parsePaletteFile(file);
      if (token !== state.paletteSyncToken || !state.result || state.result.id !== meta.id) return;
      state.paletteFile = file;
      state.paletteColors = colors;
      state.paletteLiveActive = false;
      ui['bg-palette-pattern'].value = meta.palette.pattern || 'bayer8';
      ui['bg-palette-scale'].value = String(meta.palette.scale || 1);
      ui['bg-palette-strength'].value = String(Math.round(Number(meta.palette.strength ?? 1) * 100));
      renderPaletteUI();
      updatePaletteUI();
      setPaletteStatus('Palette applied to this result. Tweak settings to preview live; Apply updates the PNG and ZIP.');
    } catch (err) {
      if (token !== state.paletteSyncToken || !state.result || state.result.id !== meta.id) return;
      renderPaletteUI();
      setPaletteStatus('Could not load the stored palette for this result.', true);
    }
    updateBgPaletteButtons();
  }

  async function handleBgPaletteFile(file) {
    if (!file) return;
    ui['bg-palette-file'].value = '';
    if (state.busy || state.paletteBusy) return;
    try {
      const colors = await parsePaletteFile(file);
      stopPalettePreview();
      state.paletteFile = file;
      state.paletteColors = colors;
      state.paletteLiveActive = true;
      renderPaletteUI();
      updatePaletteUI();
      if (state.result) {
        setPaletteStatus('Live preview — updating…');
        schedulePalettePreview(0);
      } else {
        setPaletteStatus('Palette loaded. Remove a background to preview and apply it.');
      }
      updateBgPaletteButtons();
    } catch (err) {
      setPaletteStatus(err && err.message ? err.message : 'Could not read the palette file.', true);
    }
  }

  function clearBgPalette() {
    if (state.paletteBusy) return;
    stopPalettePreview();
    state.paletteFile = null;
    state.paletteColors = [];
    state.paletteLiveActive = false;
    state.paletteSyncToken += 1;
    ui['bg-palette-file'].value = '';
    renderPaletteUI();
    if (state.result) {
      refreshEdgeImages();
      setPaletteStatus(
        state.result.palette
          ? 'Palette removed from the panel; the applied palette remains on this result. Upload it again to adjust.'
          : 'Palette removed.'
      );
    } else {
      setPaletteStatus('Remove a background, then remap the cutout here.');
    }
    updateBgPaletteButtons();
  }

  function onBgPaletteControlInput() {
    updatePaletteUI();
    if (!hasPalette() || state.paletteBusy) return;
    if (state.result && !state.busy) {
      state.paletteLiveActive = true;
      setPaletteStatus('Live preview — updating…');
      schedulePalettePreview(140);
    }
    updateBgPaletteButtons();
  }

  function replaceHistoryEntry(meta) {
    const index = state.history.findIndex((item) => item.id === meta.id);
    if (index >= 0) state.history[index] = meta;
  }

  async function applyBgPalette() {
    const r = state.result;
    if (!r || !hasPalette() || !state.paletteFile || state.paletteBusy || state.busy) return;
    const resultId = r.id;
    const vals = paletteFormValues();
    state.paletteBusy = true;
    state.paletteLiveActive = false;
    stopPalettePreview();
    renderPaletteUI();
    setPaletteStatus('Applying palette to the cutout, thumbnail and ZIP…');
    const form = new FormData();
    form.append('palette', state.paletteFile, state.paletteFile.name || 'palette.png');
    form.append('palette_pattern', vals.pattern);
    form.append('palette_scale', String(vals.scale));
    form.append('palette_strength', String(vals.strength));
    try {
      const res = await fetch(`/api/bg/results/${encodeURIComponent(resultId)}/palette`, {
        method: 'POST',
        body: form,
      });
      const data = await res.json().catch(() => null);
      if (!res.ok) throw new Error(formatApiError(data, res.status));
      if (!state.result || state.result.id !== resultId) {
        state.paletteBusy = false;
        return;
      }
      state.paletteBusy = false;
      state.result = data;
      state.paletteLiveActive = false;
      document.dispatchEvent(new CustomEvent('studio:dirty'));
      replaceHistoryEntry(data);
      state.edgeToken += 1;
      if (state.edgeTimer) {
        clearTimeout(state.edgeTimer);
        state.edgeTimer = null;
      }
      const version = Date.now();
      preloadInto(ui['bg-img-cutout'], edgeUrl(data.urls.cutout, { version }));
      preloadInto(ui['bg-img-mask'], edgeUrl(data.urls.mask, { version }));
      renderResultMeta();
      renderDownloads();
      renderDropzone();
      renderPaletteUI();
      renderHistory();
      setPaletteStatus('Applied to the cutout, thumbnail and ZIP.');
    } catch (err) {
      state.paletteBusy = false;
      state.paletteLiveActive = false;
      renderPaletteUI();
      setPaletteStatus(err && err.message ? err.message : 'Apply failed.', true);
    }
    updateBgPaletteButtons();
  }

  async function resetBgPalette() {
    const r = state.result;
    if (!r || !r.palette || state.paletteBusy || state.busy) return;
    const resultId = r.id;
    state.paletteBusy = true;
    state.paletteLiveActive = false;
    stopPalettePreview();
    renderPaletteUI();
    setPaletteStatus('Restoring the original cutout colors…');
    const form = new FormData();
    form.append('reset', 'true');
    try {
      const res = await fetch(`/api/bg/results/${encodeURIComponent(resultId)}/palette`, {
        method: 'POST',
        body: form,
      });
      const data = await res.json().catch(() => null);
      if (!res.ok) throw new Error(formatApiError(data, res.status));
      if (!state.result || state.result.id !== resultId) {
        state.paletteBusy = false;
        return;
      }
      state.paletteBusy = false;
      state.result = data;
      state.paletteLiveActive = false;
      document.dispatchEvent(new CustomEvent('studio:dirty'));
      replaceHistoryEntry(data);
      state.edgeToken += 1;
      if (state.edgeTimer) {
        clearTimeout(state.edgeTimer);
        state.edgeTimer = null;
      }
      const version = Date.now();
      preloadInto(ui['bg-img-cutout'], edgeUrl(data.urls.cutout, { version }));
      preloadInto(ui['bg-img-mask'], edgeUrl(data.urls.mask, { version }));
      renderResultMeta();
      renderDownloads();
      renderDropzone();
      renderPaletteUI();
      renderHistory();
      setPaletteStatus('Original cutout colors restored. Tweak the palette to preview live again.');
    } catch (err) {
      state.paletteBusy = false;
      state.paletteLiveActive = false;
      renderPaletteUI();
      setPaletteStatus(err && err.message ? err.message : 'Reset failed.', true);
    }
    updateBgPaletteButtons();
  }

  // ------------------------------------------------------- result lifecycle

  function applyResult(meta, { keepUpload = false } = {}) {
    if (!keepUpload) clearUpload();
    state.result = meta;
    state.paletteBusy = false;
    resetEdgeState();
    state.view = 'compare';
    state.split = 50;
    stopPalettePreview();
    const storedPalette = !!(meta.palette && meta.palette.url);
    state.paletteLiveActive = !storedPalette && hasPalette();

    const frame = ui['bg-frame'];
    if (frame.dataset.resultId !== meta.id) {
      frame.dataset.resultId = meta.id;
      ui['bg-img-mask'].removeAttribute('src');
      ui['bg-img-cutout'].removeAttribute('src');
    }
    ui['bg-result-title'].textContent = meta.filename || 'image';
    ui['bg-img-original'].src = meta.urls.original;
    const ar = meta.width && meta.height ? meta.width / meta.height : 1;
    frame.style.setProperty('--bg-ar', String(ar));
    frame.style.setProperty('--bg-split', `${state.split}%`);
    hideError();
    applyView();
    applyBackdrop();
    renderResultMeta();
    renderDownloads();
    refreshEdgeImages();
    syncPaletteForResult(meta);
    renderDropzone();
    renderPaletteUI();
    updatePaletteUI();
    renderEdgeControls();
    renderMain();
    renderRemoveControls();
    renderHistory();
  }

  async function openResult(resultId) {
    if (state.busy) return;
    const known = state.history.find((item) => item.id === resultId);
    if (known) {
      applyResult(known);
      return;
    }
    try {
      const res = await fetch(`/api/bg/results/${encodeURIComponent(resultId)}`, { cache: 'no-store' });
      const data = await res.json().catch(() => ({}));
      if (!res.ok) throw new Error(formatApiError(data, res.status));
      applyResult(data);
    } catch (err) {
      showError(err.message || 'Could not open that result.');
    }
  }

  // ------------------------------------------------------------- file input

  function validateFile(file) {
    if (!file) return 'Choose an image first.';
    const type = (file.type || '').toLowerCase();
    const extOk = /\.(png|jpe?g|webp)$/i.test(file.name || '');
    if (!ALLOWED_TYPES.includes(type) && !(type === '' && extOk)) {
      return 'Unsupported file type. Use PNG, JPG, or WebP.';
    }
    if (file.size > MAX_UPLOAD) return 'Image is too large (max 256 MB).';
    if (file.size === 0) return 'That file is empty.';
    return null;
  }

  function imageDims(url) {
    return new Promise((resolve, reject) => {
      const img = new Image();
      img.onload = () => resolve({ width: img.naturalWidth, height: img.naturalHeight });
      img.onerror = () => reject(new Error('decode failed'));
      img.src = url;
    });
  }

  async function handleFile(file) {
    if (state.busy) return;
    const problem = validateFile(file);
    if (problem) {
      showError(problem);
      return;
    }
    hideError();
    const url = URL.createObjectURL(file);
    let dims;
    try {
      dims = await imageDims(url);
    } catch (err) {
      URL.revokeObjectURL(url);
      showError('Could not read that image. Upload a valid PNG, JPG, or WebP.');
      return;
    }
    clearUpload();
    state.upload = {
      file,
      url,
      name: file.name || 'image',
      width: dims.width,
      height: dims.height,
    };
    state.result = null;
    delete ui['bg-frame'].dataset.resultId;
    resetEdgeState();
    state.view = 'compare';
    state.split = 50;
    onResultCleared();
    renderDropzone();
    renderEdgeControls();
    renderMain();
    renderRemoveControls();
    renderHistory();
    maybePrepareModel();
  }

  function clearCurrentImage() {
    if (state.busy) return;
    clearUpload();
    state.result = null;
    delete ui['bg-frame'].dataset.resultId;
    resetEdgeState();
    onResultCleared();
    hideError();
    renderDropzone();
    renderMain();
    renderRemoveControls();
    renderHistory();
  }

  // ---------------------------------------------------------------- removal

  async function sourceFileForRemoval() {
    if (state.upload && state.upload.file) return state.upload.file;
    if (state.result) {
      const res = await fetch(state.result.urls.original, { cache: 'no-store' });
      if (!res.ok) throw new Error('Could not read the original image for another run.');
      const blob = await res.blob();
      return new File([blob], state.result.filename || 'image.png', { type: 'image/png' });
    }
    throw new Error('Upload an image first.');
  }

  async function runRemoval() {
    if (state.busy) return;
    const s = state.status;
    if (!s || s.state !== 'ready') {
      showError('BiRefNet-V2 is still preparing. Wait for the model status to say ready.');
      maybePrepareModel();
      return;
    }
    if (!state.upload && !state.result) {
      showError('Upload an image first.');
      return;
    }
    hideError();
    state.busy = true;
    renderMain();
    renderRemoveControls();
    renderEdgeControls();
    renderPaletteUI();
    updateBgPaletteButtons();
    try {
      const file = await sourceFileForRemoval();
      const form = new FormData();
      form.append('file', file, file.name || 'image.png');
      const res = await fetch('/api/bg/remove', { method: 'POST', body: form });
      const data = await res.json().catch(() => ({}));
      if (!res.ok) {
        if (res.status === 409) refreshStatus();
        throw new Error(formatApiError(data, res.status));
      }
      state.busy = false;
      state.history = [data, ...state.history.filter((item) => item.id !== data.id)];
      applyResult(data, { keepUpload: !!state.upload });
    } catch (err) {
      state.busy = false;
      showError(err.message || 'Background removal failed.');
      renderMain();
      renderRemoveControls();
      renderEdgeControls();
      renderPaletteUI();
      updateBgPaletteButtons();
    }
  }

  // ---------------------------------------------------------------- history

  async function refreshHistory() {
    const token = ++state.historyRequest;
    try {
      const res = await fetch('/api/bg/results', { cache: 'no-store' });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const data = await res.json();
      if (token !== state.historyRequest) return;
      state.history = Array.isArray(data) ? data : [];
    } catch (err) {
      if (token !== state.historyRequest) return;
      state.history = state.history || [];
    }
    state.historyLoaded = true;
    renderHistory();
    if (!state.restored && state.tool === 'bg' && !state.upload && !state.result) {
      state.restored = true;
      const latest = state.history[0];
      if (latest) applyResult(latest);
    }
  }

  function renderHistory() {
    const list = ui['bg-history'];
    list.textContent = '';
    if (!state.history.length) {
      list.appendChild(el('div', 'history-empty', state.historyLoaded ? 'No images yet.' : 'Loading…'));
      return;
    }
    for (const item of state.history) {
      const row = el('div', 'bg-history-item');
      if (state.result && state.result.id === item.id) row.classList.add('active');
      row.dataset.resultId = item.id;

      const open = el('button', 'bg-history-open');
      open.type = 'button';
      open.title = `Open ${item.filename || 'result'}`;
      const thumb = el('span', 'history-thumb bg-history-thumb');
      thumb.style.backgroundImage = `url("${item.urls.thumb}")`;
      const text = el('span', 'history-text');
      text.appendChild(el('strong', '', item.filename || 'image'));
      const sub = `${item.width} × ${item.height} px · ${formatSeconds(item.seconds)}`;
      const palCount = item.palette && Number(item.palette.colors) > 0 ? ` · ${item.palette.colors}c palette` : '';
      text.appendChild(el('span', '', `${sub}${palCount} · ${timeAgo(item.created_at)}`));
      open.append(thumb, text);

      const del = el('button', 'bg-history-delete', '×');
      del.type = 'button';
      del.title = 'Delete result';
      del.dataset.deleteId = item.id;
      del.setAttribute('aria-label', `Delete ${item.filename || 'result'}`);
      row.append(open, del);
      list.appendChild(row);
    }
  }

  async function deleteResult(resultId) {
    if (state.busy) return;
    const item =
      state.history.find((entry) => entry.id === resultId) ||
      (state.result && state.result.id === resultId ? state.result : null);
    const name = item ? item.filename : 'this result';
    if (!window.confirm(`Delete "${name}" from recent removals?`)) return;
    try {
      const res = await fetch(`/api/bg/results/${encodeURIComponent(resultId)}`, { method: 'DELETE' });
      if (!res.ok && res.status !== 404) {
        const data = await res.json().catch(() => ({}));
        throw new Error(formatApiError(data, res.status));
      }
    } catch (err) {
      showError(`Could not delete result: ${err.message}`);
      return;
    }
    state.history = state.history.filter((entry) => entry.id !== resultId);
    if (state.result && state.result.id === resultId) {
      state.result = null;
      delete ui['bg-frame'].dataset.resultId;
      resetEdgeState();
      onResultCleared();
      renderDropzone();
      renderMain();
      renderRemoveControls();
    }
    renderHistory();
  }

  // ----------------------------------------------------------- model status

  function scheduleStatus(fast = false) {
    if (state.statusTimer) clearTimeout(state.statusTimer);
    const st = state.status ? state.status.state : 'idle';
    const active = st === 'downloading' || st === 'loading' || state.preparing;
    let delay = active ? 1500 : state.tool === 'bg' ? 5000 : 15000;
    if (fast) delay = Math.min(delay, 600);
    state.statusTimer = setTimeout(refreshStatus, delay);
  }

  async function refreshStatus() {
    if (state.statusTimer) clearTimeout(state.statusTimer);
    try {
      const res = await fetch('/api/bg/status', { cache: 'no-store' });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const data = await res.json();
      state.status = data;
      state.statusError = null;
    } catch (err) {
      state.statusError = err.message || 'Request failed';
    }
    if (state.result) renderResultMeta();
    renderModelStatus();
    renderRemoveControls();
    maybePrepareModel();
    scheduleStatus();
  }

  async function prepareModel() {
    if (state.preparing) return;
    state.preparing = true;
    state.statusError = null;
    hideError();
    renderModelStatus();
    renderRemoveControls();
    try {
      const res = await fetch('/api/bg/model/download', { method: 'POST' });
      if (res.ok) {
        state.status = await res.json();
      } else {
        const data = await res.json().catch(() => ({}));
        throw new Error(formatApiError(data, res.status));
      }
    } catch (err) {
      state.statusError = err.message || 'Request failed';
    }
    state.preparing = false;
    renderModelStatus();
    renderRemoveControls();
    renderEdgeControls();
    scheduleStatus(true);
  }

  function maybePrepareModel() {
    if (state.tool !== 'bg') return;
    const s = state.status;
    if (!s || state.statusError) return;
    const st = s.state || 'idle';
    if (st === 'idle' && s.model_present && !state.preparing) prepareModel();
  }

  // ----------------------------------------------------------- tab switching

  function bgOnShow() {
    refreshStatus();
    refreshHistory();
  }

  function setTool(tool, { fromHash = false } = {}) {
    const normalized = tool === 'bg' ? 'bg' : tool === 'photo' ? 'photo' : 'pbr';
    const isBg = normalized === 'bg';
    const isPhoto = normalized === 'photo';
    state.tool = normalized;
    ui['tool-pbr'].hidden = isBg;
    ui['tool-bg'].hidden = !isBg;
    for (const [key, btn] of [['pbr', ui['tab-pbr']], ['photo', ui['tab-photo']], ['bg', ui['tab-bg']]]) {
      if (!btn) continue;
      const on = key === normalized;
      btn.classList.toggle('active', on);
      btn.setAttribute('aria-selected', on ? 'true' : 'false');
      btn.tabIndex = on ? 0 : -1;
    }
    ui['model-pill'].hidden = isBg;
    ui['bg-model-pill'].hidden = !isBg;
    document.title = normalized === 'bg'
      ? 'Background Remover - CrummyMaterials'
      : normalized === 'photo'
        ? 'Photo Material - CrummyMaterials'
        : 'CrummyMaterials - Texture Generator';
    if (!fromHash) {
      const hash = normalized === 'bg' ? '#background-remover' : normalized === 'photo' ? '#photo-material' : '';
      try {
        history.replaceState(null, '', location.pathname + location.search + hash);
      } catch (_) {
        /* ignore */
      }
    }
    if (isBg) {
      bgOnShow();
    } else if (state.statusTimer) {
      clearTimeout(state.statusTimer);
      state.statusTimer = null;
    }
    document.dispatchEvent(new CustomEvent('studio:tool-changed', { detail: { tool: normalized } }));
    window.dispatchEvent(new Event('resize'));
  }

  // ------------------------------------------------------------------ events

  function bind() {
    // Tabs
    const toolTabs = [ui['tab-pbr'], ui['tab-photo'], ui['tab-bg']].filter(Boolean);
    for (const btn of toolTabs) {
      btn.addEventListener('click', () => setTool(btn.dataset.tool));
      btn.addEventListener('keydown', (e) => {
        if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') return;
        e.preventDefault();
        const idx = toolTabs.indexOf(btn);
        const next = toolTabs[(idx + (e.key === 'ArrowRight' ? 1 : toolTabs.length - 1)) % toolTabs.length];
        setTool(next.dataset.tool);
        next.focus();
      });
    }
    window.addEventListener('hashchange', () => {
      const want = location.hash === '#background-remover' ? 'bg' : location.hash === '#photo-material' ? 'photo' : 'pbr';
      if (want !== state.tool) setTool(want, { fromHash: true });
      if (want === 'bg') bgOnShow();
    });

    // Upload / drop / paste
    ui['bg-file'].addEventListener('change', () => {
      const file = ui['bg-file'].files && ui['bg-file'].files[0];
      ui['bg-file'].value = '';
      if (file) handleFile(file);
    });
    ui['bg-drop'].addEventListener('click', (e) => {
      if (e.target.closest('#bg-clear-file')) return;
      if (state.busy) return;
      ui['bg-file'].click();
    });
    ui['bg-drop'].addEventListener('keydown', (e) => {
      if (e.target.closest('#bg-clear-file')) return;
      if (state.busy) return;
      if (e.key === 'Enter' || e.key === ' ') {
        e.preventDefault();
        ui['bg-file'].click();
      }
    });
    ui['bg-clear-file'].addEventListener('click', (e) => {
      e.stopPropagation();
      clearCurrentImage();
    });
    for (const type of ['dragenter', 'dragover']) {
      ui['bg-drop'].addEventListener(type, (e) => {
        e.preventDefault();
        ui['bg-drop'].classList.add('dragover');
      });
    }
    for (const type of ['dragleave', 'dragend', 'drop']) {
      ui['bg-drop'].addEventListener(type, (e) => {
        e.preventDefault();
        ui['bg-drop'].classList.remove('dragover');
      });
    }
    ui['bg-drop'].addEventListener('drop', (e) => {
      const file = e.dataTransfer && e.dataTransfer.files ? e.dataTransfer.files[0] : null;
      if (file) handleFile(file);
    });
    window.addEventListener('paste', (e) => {
      if (state.tool !== 'bg' || state.busy) return;
      const items = e.clipboardData && e.clipboardData.items
        ? Array.from(e.clipboardData.items)
        : [];
      const imageItem = items.find((item) => item.kind === 'file' && /^image\//i.test(item.type));
      if (!imageItem) return;
      const file = imageItem.getAsFile();
      if (!file) return;
      e.preventDefault();
      handleFile(file);
    });

    // Remove / clear
    ui['bg-remove-btn'].addEventListener('click', runRemoval);
    ui['bg-model-btn'].addEventListener('click', () => {
      if (state.statusError && !state.status) refreshStatus();
      else prepareModel();
    });

    // Edge sliders
    ui['bg-erode'].addEventListener('input', onEdgeInput);
    ui['bg-feather'].addEventListener('input', onEdgeInput);
    ui['bg-edges-reset'].addEventListener('click', resetEdges);

    // Palette upload / controls
    ui['bg-palette-file'].addEventListener('change', () => {
      const file = ui['bg-palette-file'].files && ui['bg-palette-file'].files[0];
      if (file) handleBgPaletteFile(file);
    });
    ui['bg-palette-drop'].addEventListener('click', (e) => {
      if (e.target.closest('#bg-palette-remove')) return;
      if (state.busy || state.paletteBusy) return;
      ui['bg-palette-file'].click();
    });
    ui['bg-palette-drop'].addEventListener('keydown', (e) => {
      if (e.target.closest('#bg-palette-remove')) return;
      if (state.busy || state.paletteBusy) return;
      if (e.key === 'Enter' || e.key === ' ') {
        e.preventDefault();
        ui['bg-palette-file'].click();
      }
    });
    for (const type of ['dragenter', 'dragover']) {
      ui['bg-palette-drop'].addEventListener(type, (e) => {
        e.preventDefault();
        ui['bg-palette-drop'].classList.add('dragover');
      });
    }
    for (const type of ['dragleave', 'dragend', 'drop']) {
      ui['bg-palette-drop'].addEventListener(type, (e) => {
        e.preventDefault();
        ui['bg-palette-drop'].classList.remove('dragover');
      });
    }
    ui['bg-palette-drop'].addEventListener('drop', (e) => {
      const file = e.dataTransfer && e.dataTransfer.files ? e.dataTransfer.files[0] : null;
      if (file) handleBgPaletteFile(file);
    });
    ui['bg-palette-remove'].addEventListener('click', (e) => {
      e.stopPropagation();
      clearBgPalette();
    });
    ui['bg-palette-scale'].addEventListener('input', onBgPaletteControlInput);
    ui['bg-palette-strength'].addEventListener('input', onBgPaletteControlInput);
    ui['bg-palette-pattern'].addEventListener('change', onBgPaletteControlInput);
    ui['bg-palette-apply'].addEventListener('click', applyBgPalette);
    ui['bg-palette-reset'].addEventListener('click', resetBgPalette);

    // Result view controls
    ui['bg-view-tabs'].addEventListener('click', (e) => {
      const btn = e.target.closest('[data-bg-view]');
      if (!btn) return;
      state.view = btn.dataset.bgView;
      applyView();
    });
    ui['bg-backdrop-picker'].addEventListener('click', (e) => {
      const sw = e.target.closest('[data-backdrop]');
      if (!sw) return;
      state.backdrop = sw.dataset.backdrop;
      applyBackdrop();
    });
    ui['bg-backdrop-color'].addEventListener('input', () => {
      state.customColor = ui['bg-backdrop-color'].value;
      state.backdrop = 'custom';
      applyBackdrop();
    });

    // Compare slider drag
    const frame = ui['bg-frame'];
    const splitFromEvent = (e) => {
      const rect = frame.getBoundingClientRect();
      if (!rect.width) return;
      const pct = Math.max(0, Math.min(100, ((e.clientX - rect.left) / rect.width) * 100));
      state.split = pct;
      frame.style.setProperty('--bg-split', `${pct.toFixed(2)}%`);
    };
    frame.addEventListener('pointerdown', (e) => {
      if (state.view !== 'compare' || !state.result) return;
      if (e.button !== undefined && e.button !== 0) return;
      state.dragging = true;
      if (frame.setPointerCapture) {
        try { frame.setPointerCapture(e.pointerId); } catch (_) { /* ignore */ }
      }
      splitFromEvent(e);
      e.preventDefault();
    });
    frame.addEventListener('pointermove', (e) => {
      if (!state.dragging) return;
      splitFromEvent(e);
    });
    const endDrag = (e) => {
      if (!state.dragging) return;
      state.dragging = false;
      if (frame.releasePointerCapture) {
        try { frame.releasePointerCapture(e.pointerId); } catch (_) { /* ignore */ }
      }
    };
    frame.addEventListener('pointerup', endDrag);
    frame.addEventListener('pointercancel', endDrag);
    frame.addEventListener('dblclick', () => {
      if (state.view !== 'compare' || !state.result) return;
      state.split = 50;
      frame.style.setProperty('--bg-split', '50%');
    });

    // History
    ui['bg-output-size'].addEventListener('change', async () => {
      if (!state.result || state.busy) return;
      const chosen = Number(ui['bg-output-size'].value) || 0;
      const size = chosen > 0 ? chosen : null;
      try {
        const res = await fetch(`/api/bg/results/${encodeURIComponent(state.result.id)}/resize`, {
          method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ size }),
        });
        const data = await res.json().catch(() => ({}));
        if (!res.ok) throw new Error(formatApiError(data, res.status));
        state.result = data;
        state.history = state.history.map((h) => (h.id === data.id ? data : h));
        renderResultMeta(); renderDownloads(); refreshEdgeImages(); renderHistory();
        document.dispatchEvent(new CustomEvent('studio:dirty'));
      } catch (err) {
        renderInspector();
        showError(err && err.message ? err.message : 'Resize failed.');
      }
    });
    ui['bg-history'].addEventListener('click', (e) => {
      const del = e.target.closest('[data-delete-id]');
      if (del) {
        e.stopPropagation();
        deleteResult(del.dataset.deleteId);
        return;
      }
      const row = e.target.closest('[data-result-id]');
      if (row) openResult(row.dataset.resultId);
    });
    ui['bg-refresh-history'].addEventListener('click', refreshHistory);
  }

  function init() {
    bind();
    renderModelStatus();
    renderEdgeControls();
    renderPaletteUI();
    updatePaletteUI();
    setPaletteStatus('Remove a background, then remap the cutout here.');
    renderDropzone();
    renderMain();
    renderRemoveControls();
    renderHistory();
    const openTool = location.hash === '#background-remover' ? 'bg' : location.hash === '#photo-material' ? 'photo' : 'pbr';
    setTool(openTool, { fromHash: true });
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', init);
  } else {
    init();
  }
})();
