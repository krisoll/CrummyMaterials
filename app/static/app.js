/* CrummyMaterials frontend — vanilla JS, no build step. */
(() => {
  'use strict';

  // ------------------------------------------------------------------ data

  const MAPS = [
    { key: 'basecolor', label: 'Base Color', previewLabel: 'Base Color', file: 'basecolor', seam: true },
    { key: 'normal', label: 'Normal', previewLabel: 'Normal (OpenGL)', file: 'normal_opengl', seam: true },
    { key: 'height', label: 'Height', previewLabel: 'Height', file: 'height', seam: true },
    { key: 'roughness', label: 'Roughness', previewLabel: 'Roughness', file: 'roughness', seam: true },
    { key: 'metallic', label: 'Metallic', previewLabel: 'Metallic', file: 'metallic', seam: true },
    { key: 'ao', label: 'AO', previewLabel: 'Ambient Occlusion (derived)', file: 'ao', seam: false },
    { key: 'orm', label: 'ORM', previewLabel: 'ORM · R=AO G=Roughness B=Metallic', file: 'orm', seam: false },
  ];
  const MAP_BY_KEY = Object.fromEntries(MAPS.map((m) => [m.key, m]));
  const SEAM_ORDER = ['basecolor', 'normal', 'height', 'roughness', 'metallic'];
  const VERDICT_LABEL = { good: 'Good', check: 'Check', bad: 'Bad' };
  const VERDICT_RANK = { good: 0, check: 1, bad: 2 };
  const STATUS_LABEL = { queued: 'Queued', running: 'Running', complete: 'Done', error: 'Failed' };
  const MODE_INFO = {
    lcm: {
      label: 'LCM',
      steps: 4,
      min: 1,
      max: 12,
    },
    standard: {
      label: 'Standard',
      steps: 50,
      min: 10,
      max: 60,
    },
  };
  const DEFAULT_SIZE = 512;
  // Must mirror SIZE_RENDER_BASE in app/config.py.
  const SIZE_INFO = {
    64: {
      kind: 'down',
      short: 'downscaled from 512',
      note: 'Rendered at 512, then downscaled to 64 with wrap-aware Lanczos — same tileability.',
    },
    128: {
      kind: 'down',
      short: 'downscaled from 512',
      note: 'Rendered at 512, then downscaled to 128 with wrap-aware Lanczos — same tileability.',
    },
    256: {
      kind: 'down',
      short: 'downscaled from 512',
      note: 'Rendered at 512, then downscaled to 256 with wrap-aware Lanczos — same tileability.',
    },
    512: {
      kind: 'native',
      short: 'native',
      note: "Native 512 × 512 render — the model's training resolution and the fastest option.",
    },
    768: {
      kind: 'native',
      short: 'native',
      note: 'Native 768 × 768 render with patched attention — more detail than 512.',
    },
    1024: {
      kind: 'native',
      short: 'native',
      note: 'Native 1024 × 1024 render with patched attention — best detail, heavier on VRAM.',
    },
    1536: {
      kind: 'up',
      short: 'upscaled from 1024',
      note: 'Rendered at 1024, then upscaled to 1536 with wrap-aware Lanczos — extra pixels, not new detail.',
    },
    2048: {
      kind: 'up',
      short: 'upscaled from 1024',
      note: 'Rendered at 1024, then upscaled to 2048 with wrap-aware Lanczos — extra pixels, not new detail.',
    },
  };
  const SAMPLE_PROMPTS = [
    'Weathered red brick with pale lime mortar and subtle moss',
    'Brushed stainless steel plate with fine circular scratches',
    'Aged oak wood planks with dark grain and worn edges',
    'Rough grey concrete with small pores and faint cracks',
    'Woven natural linen fabric, neutral beige',
    'Dark slate tiles with light mineral veining',
    'Warm terracotta clay plaster, hand-troweled',
    'Black leather with fine pebbled grain and soft sheen',
  ];
  const MAX_UPLOAD = 256 * 1024 * 1024;
  const REF_TYPES = ['image/png', 'image/jpeg', 'image/webp'];
  const MAX_PALETTE_BYTES = 1024 * 1024;
  const PALETTE_MAX_COLORS = 256;
  const PALETTE_PATTERN_LABELS = {
    none: 'nearest only',
    bayer4: 'Bayer 4×4',
    bayer8: 'Bayer 8×8',
    dots: 'halftone dots',
    noise: 'noise',
  };

  // ----------------------------------------------------------------- state

  const state = {
    promptMode: 'text',
    mode: 'lcm',
    size: DEFAULT_SIZE,
    tool: 'pbr',
    generationSize: 512,
    resizing: false,
    photoPreviewMode: false,
    photoPreviewFromJob: false,
    photoReapplying: false,
    photoAutoStrength: false,
    referenceFile: null,
    referenceUrl: null,
    referenceSource: null,
    referenceCrop: null,
    referenceLoadToken: 0,
    referenceMode: 'ai',
    aiCandidates: null,
    paletteFile: null,
    paletteColors: [],
    palettePreviewUrl: null,
    palettePreviewTimer: null,
    palettePreviewToken: 0,
    paletteBusy: false,
    crop: null,
    cropOutputSize: 512,
    cropTilePreview: false,
    health: null,
    job: null,
    activeJobId: null,
    pollTimer: null,
    pollErrors: 0,
    healthTimer: null,
    history: [],
    historyLoaded: false,
    restored: false,
    selectedIndex: 0,
    mapKey: 'basecolor',
    tiled: true,
    view: 'sphere',
    pointFilter: false,
    negativeDirty: false,
    busy: false,
  };

  // -------------------------------------------------------------------- dom

  const IDS = [
    'model-pill', 'model-dot', 'model-pill-text', 'gpu-pill',
    'prompt-mode-tabs', 'text-mode', 'prompt', 'sample-chips',
    'reference-mode', 'reference-file', 'dropzone', 'dropzone-empty', 'dropzone-preview',
    'reference-preview', 'reference-name', 'reference-edit', 'clear-reference',
    'reference-style-tabs', 'reference-style-note', 'reference-guide-field',
    'reference-prompt', 'reference-strength', 'reference-strength-field',
    'reference-strength-value', 'reference-strength-note',
    'crop-dialog', 'crop-close', 'crop-title', 'crop-canvas', 'crop-size', 'crop-size-value',
    'crop-mode-tabs', 'crop-help', 'crop-note', 'crop-preview-canvas', 'crop-tile-toggle',
    'crop-output-tabs', 'crop-square-size-field', 'crop-quick-square', 'crop-quick-free',
    'crop-free-center', 'crop-free-full', 'crop-free-reset',
    'crop-source-info', 'crop-output-info', 'crop-center', 'crop-max', 'crop-cancel', 'crop-apply',
    'negative-prompt', 'mode-tabs', 'size-tabs', 'size-value', 'size-note',
    'generation-size-tabs', 'generation-size-value', 'generation-size-note',
    'seed', 'random-seed', 'candidates', 'steps',
    'guidance', 'guidance-value', 'generate-btn', 'generate-label', 'form-error', 'output-summary',
    'generation-panel', 'photo-material-panel', 'generate-photo-btn', 'generate-photo-label', 'photo-form-error',
    'conditioning-eyebrow', 'conditioning-title',
    'photo-settings-panel', 'photo-seam', 'photo-seam-value', 'photo-detail', 'photo-detail-value',
    'photo-height-mix', 'photo-height-mix-value', 'photo-relief', 'photo-relief-value', 'photo-rough', 'photo-rough-value',
    'photo-ao', 'photo-ao-value', 'photo-reset-settings', 'photo-tune-btn', 'photo-reapply-btn', 'photo-reapply-label',
    'photo-preview-view', 'photo-preview-back', 'photo-preview-map', 'photo-preview-tile-toggle', 'photo-preview-tile',
    'photo-preview-status', 'photo-preview-meta', 'photo-seam-badge', 'photo-seam-badge-label',
    'photo-preset', 'photo-seed', 'photo-seed-dice', 'photo-variation', 'photo-variation-value',
    'photo-band', 'photo-band-value', 'photo-taper', 'photo-taper-value', 'photo-colorspace',
    'photo-preserve-color', 'photo-align-seam', 'photo-delight', 'photo-delight-value',
    'photo-auto-strength', 'photo-variants', 'photo-output-summary', 'photo-variant-warning',
    'palette-file', 'palette-drop', 'palette-empty', 'palette-loaded', 'palette-swatches',
    'palette-name', 'palette-remove', 'palette-count', 'palette-controls', 'palette-pattern',
    'palette-scale', 'palette-scale-value', 'palette-strength', 'palette-strength-value',
    'palette-apply', 'palette-reset', 'palette-status',
    'model-panel', 'model-dot-2', 'model-title', 'model-sub', 'model-help',
    'history-list', 'refresh-history',
    'empty-state', 'progress-panel', 'progress-spinner', 'progress-phase',
    'progress-percent', 'progress-fill', 'progress-note',
    'results', 'result-kicker', 'result-title', 'result-meta', 'download-zip', 'candidate-grid',
    'detail-panel', 'viewer-mode-tabs', 'viewer-mode-title', 'filter-toggle', 'gl-canvas', 'gl-fallback',
    'ctl-light', 'ctl-height', 'ctl-rough', 'ctl-light-val', 'ctl-height-val', 'ctl-rough-val',
    'selected-candidate-title', 'tile-toggle', 'map-tabs', 'map-tile', 'map-stage-label',
    'seam-table', 'viewer-note',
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

  function worstVerdict(candidate) {
    let worst = 'good';
    for (const key of SEAM_ORDER) {
      const v = candidate.seam && candidate.seam[key] ? candidate.seam[key].verdict : 'good';
      if ((VERDICT_RANK[v] || 0) > VERDICT_RANK[worst]) worst = v;
    }
    return worst;
  }

  function currentCandidate() {
    const cands = state.job && state.job.candidates ? state.job.candidates : [];
    return cands[state.selectedIndex] || null;
  }

  function candidateTitle(candidate) {
    return candidate && candidate.title ? candidate.title : `Seed ${candidate ? candidate.seed : 0}`;
  }

  function jobSize(job) {
    const first = job && job.candidates && job.candidates[0];
    return (first && Number(first.size)) || Number(job && job.params && job.params.size) || 512;
  }

  function candidateSize(candidate) {
    const direct = candidate && (Number(candidate.size) || Number(candidate.generator && candidate.generator.size));
    if (direct) return direct;
    // Older manifests predate the size field and were all 512.
    return jobSize(state.job);
  }

  function sizeRuntimeNote(size) {
    const info = SIZE_INFO[size];
    if (!info) return '';
    if (info.kind === 'down') return ` Rendered at 512, then downscaled to ${size}.`;
    if (info.kind === 'up') return ` Rendered at 1024, then upscaled to ${size}.`;
    return '';
  }

  // ---------------------------------------------------------------- health

  async function refreshHealth() {
    clearTimeout(state.healthTimer);
    try {
      const res = await fetch('/api/health', { cache: 'no-store' });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      state.health = await res.json();
    } catch (err) {
      if (!state.health) {
        ui['model-pill-text'].textContent = 'Server unreachable';
        for (const dot of [ui['model-dot'], ui['model-dot-2']]) dot.className = 'status-dot err';
      }
    }
    renderHealth();
    const modelState = state.health && state.health.model ? state.health.model.state : 'idle';
    const delay = modelState === 'loading' || modelState === 'idle' ? 1500 : 5000;
    state.healthTimer = setTimeout(refreshHealth, document.hidden ? 15000 : delay);
  }

  function renderHealth() {
    const h = state.health;
    if (!h) return;

    if (!state.negativeDirty && !ui['negative-prompt'].value && h.defaults) {
      ui['negative-prompt'].value = h.defaults.negative_prompt || '';
    }

    const m = h.model || {};
    const st = m.state || 'idle';
    const dotClass = st === 'ready' ? 'ok' : st === 'loading' ? 'warn pulse' : (st === 'missing' || st === 'error') ? 'err' : 'idle';
    for (const dot of [ui['model-dot'], ui['model-dot-2']]) dot.className = `status-dot ${dotClass}`;

    const gpuShort = String(m.gpu_name || '')
      .replace(/NVIDIA\s+(GeForce\s+)?/i, '')
      .replace(/AMD\s+(Radeon\s+)?/i, '')
      .trim();
    const gpuLabel = gpuShort || (m.device === 'cuda' ? 'CUDA' : 'CPU');
    const pill = ui['gpu-pill'];
    pill.textContent = m.device === 'cuda' ? `GPU · ${gpuLabel}` : `CPU · ${gpuLabel}`;
    pill.title = [
      m.gpu_name,
      m.dtype,
      m.vram_total_gb ? `${m.vram_total_gb} GB VRAM` : null,
      m.device,
    ].filter(Boolean).join(' · ');
    pill.classList.toggle('cpu', m.device !== 'cuda');

    let pillText = 'Model idle';
    let pillTitle = 'The model loads on the first generation.';
    if (st === 'ready') {
      pillText = `Model ready · ${(m.mode || 'lcm').toUpperCase()}`;
      pillTitle = 'StableMaterials is loaded and ready.';
    } else if (st === 'loading') {
      pillText = `Loading model · ${(m.mode || 'lcm').toUpperCase()}`;
      pillTitle = 'StableMaterials is loading into VRAM.';
    } else if (st === 'missing') {
      pillText = 'Model not downloaded';
      pillTitle = 'Run run.cmd or install.ps1 to download the pinned model.';
    } else if (st === 'error') {
      pillText = 'Model failed to load';
      pillTitle = m.error || 'Model error';
    }
    ui['model-pill-text'].textContent = pillText;
    ui['model-pill'].title = pillTitle;
    ui['model-pill'].dataset.state = st;

    if (st === 'ready') {
      ui['model-title'].textContent = 'StableMaterials ready';
      ui['model-sub'].textContent = `${(m.mode || 'lcm').toUpperCase()} pipeline · ${m.dtype || (m.device === 'cuda' ? 'float16' : 'float32')} · ${gpuLabel}`;
    } else if (st === 'loading') {
      ui['model-title'].textContent = 'Loading StableMaterials…';
      ui['model-sub'].textContent = 'Moving weights into VRAM — the first load takes 15–40 s.';
    } else if (st === 'missing') {
      ui['model-title'].textContent = 'StableMaterials not found';
      ui['model-sub'].textContent = 'Download the pinned snapshot once (~8.3 GB):';
    } else if (st === 'error') {
      ui['model-title'].textContent = 'Model failed to load';
      ui['model-sub'].textContent = (m.error || 'Unknown error').slice(0, 240);
    } else {
      ui['model-title'].textContent = 'Model idle';
      ui['model-sub'].textContent = 'Loads on the first generation.';
    }
    ui['model-help'].hidden = st !== 'missing';
  }

  // --------------------------------------------------------------- history

  function isPhotoJob(job) {
    return !!(job && job.params && job.params.reference_mode === 'faithful');
  }

  const PHOTO_DEFAULT_SETTINGS = {
    seam_strength: 1.0, detail_radius: 3.0, height_mix: 0.55,
    normal_strength: 4.0, roughness_base: 0.78, ao_strength: 0.75,
    correction_band: 100, edge_taper: 25, color_space: 'srgb',
    preserve_color: false, align_seam: false, delight: 0.0,
    variation: 0.0, seed: 0,
  };
  const photoPreview = {
    token: 0, timer: null, url: null, refId: null, refKey: null, refPromise: null,
    presetsLoaded: false, presets: [],
  };
  const PHOTO_MAP_NAMES = { basecolor: 'Base Color', normal: 'Normal', height: 'Height', roughness: 'Roughness', ao: 'AO', orm: 'ORM', metallic: 'Metallic' };
  const PHOTO_SLIDER_IDS = [
    'photo-seam', 'photo-variation', 'photo-band', 'photo-taper', 'photo-delight',
    'photo-detail', 'photo-height-mix', 'photo-relief', 'photo-rough', 'photo-ao',
  ];

  function photoSeed() {
    const raw = Number(ui['photo-seed'] && ui['photo-seed'].value);
    return Number.isFinite(raw) ? Math.max(0, Math.min(4294967295, Math.floor(raw))) : 0;
  }

  function photoSettings() {
    const num = (id, fallback) => { const v = Number(ui[id] && ui[id].value); return Number.isFinite(v) ? v : fallback; };
    return {
      seam_strength: Math.max(0, Math.min(1, num('photo-seam', 100) / 100)),
      detail_radius: Math.max(1, Math.min(10, num('photo-detail', 3))),
      height_mix: Math.max(0, Math.min(1, num('photo-height-mix', 55) / 100)),
      normal_strength: Math.max(0, Math.min(10, num('photo-relief', 4))),
      roughness_base: Math.max(0.05, Math.min(0.98, num('photo-rough', 78) / 100)),
      ao_strength: Math.max(0, Math.min(1, num('photo-ao', 75) / 100)),
      correction_band: Math.max(5, Math.min(100, num('photo-band', 100))),
      edge_taper: Math.max(0, Math.min(50, num('photo-taper', 25))),
      color_space: (ui['photo-colorspace'] && ui['photo-colorspace'].value === 'linear') ? 'linear' : 'srgb',
      preserve_color: !!(ui['photo-preserve-color'] && ui['photo-preserve-color'].checked),
      align_seam: !!(ui['photo-align-seam'] && ui['photo-align-seam'].checked),
      delight: Math.max(0, Math.min(1, num('photo-delight', 0) / 100)),
      variation: Math.max(0, Math.min(1, num('photo-variation', 0) / 100)),
      seed: photoSeed(),
    };
  }

  function updatePhotoSettingsLabels() {
    const s = photoSettings();
    ui['photo-seam-value'].textContent = `${Math.round(s.seam_strength * 100)}%`;
    ui['photo-detail-value'].textContent = `${Number(s.detail_radius.toFixed(1))}%`;
    ui['photo-height-mix-value'].textContent = `${Math.round(s.height_mix * 100)}%`;
    ui['photo-relief-value'].textContent = s.normal_strength.toFixed(2);
    ui['photo-rough-value'].textContent = s.roughness_base.toFixed(2);
    ui['photo-ao-value'].textContent = `${Math.round(s.ao_strength * 100)}%`;
    ui['photo-variation-value'].textContent = `${Math.round(s.variation * 100)}%`;
    ui['photo-band-value'].textContent = `${Math.round(s.correction_band)}%`;
    ui['photo-taper-value'].textContent = `${Math.round(s.edge_taper)}%`;
    ui['photo-delight-value'].textContent = `${Math.round(s.delight * 100)}%`;
  }

  const PHOTO_MULTI_VARIANT_DEFAULT = 40;

  function photoVariantCount() {
    return Math.max(1, Math.min(4, Number(ui['photo-variants'] && ui['photo-variants'].value) || 1));
  }

  function photoNeedsVariation() {
    return photoVariantCount() > 1 && photoSettings().variation <= 0;
  }

  function updatePhotoOutputSummary() {
    const el = ui['photo-output-summary'];
    if (!el) return;
    const s = photoSettings();
    const variants = photoVariantCount();
    const vpct = Math.round(s.variation * 100);
    const variation = vpct > 0 ? `variation ${vpct}%` : 'deterministic';
    if (variants === 1) {
      el.textContent = `1 material - 512 x 512 native - seed ${s.seed} - ${variation}`;
    } else {
      const last = (s.seed + variants - 1) >>> 0;
      el.textContent = `${variants} variants - 512 x 512 native - seeds ${s.seed}-${last} - ${variation}${vpct > 0 ? '' : ' (identical at 0%)'}`;
    }
    const needsVariation = variants > 1 && vpct === 0;
    if (ui['photo-variant-warning']) ui['photo-variant-warning'].hidden = !needsVariation;
    if (ui['generate-photo-btn']) {
      ui['generate-photo-btn'].disabled = !!state.busy || needsVariation;
      ui['generate-photo-btn'].classList.toggle('blocked', needsVariation);
    }
  }

  function onPhotoVariantsChanged() {
    // Multi-variant output with Variation 0 would produce identical copies, so
    // selecting 2 or 4 variants switches on a sensible default variation.
    if (photoVariantCount() > 1 && photoSettings().variation <= 0) {
      ui['photo-variation'].value = String(PHOTO_MULTI_VARIANT_DEFAULT);
      updatePhotoSettingsLabels();
      if (state.photoPreviewMode) schedulePhotoPreview(0);
    }
    updatePhotoOutputSummary();
  }

  function setPhotoSettings(settings) {
    const s = Object.assign({}, PHOTO_DEFAULT_SETTINGS, settings || {});
    const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, Number.isFinite(Number(v)) ? Number(v) : lo));
    ui['photo-seam'].value = String(Math.round(clamp(s.seam_strength, 0, 1) * 100));
    ui['photo-detail'].value = String(clamp(s.detail_radius, 1, 10));
    ui['photo-height-mix'].value = String(Math.round(clamp(s.height_mix, 0, 1) * 100));
    ui['photo-relief'].value = String(clamp(s.normal_strength, 0, 10));
    ui['photo-rough'].value = String(Math.round(clamp(s.roughness_base, 0.05, 0.98) * 100));
    ui['photo-ao'].value = String(Math.round(clamp(s.ao_strength, 0, 1) * 100));
    ui['photo-band'].value = String(Math.round(clamp(s.correction_band, 5, 100)));
    ui['photo-taper'].value = String(Math.round(clamp(s.edge_taper, 0, 50)));
    ui['photo-colorspace'].value = s.color_space === 'linear' ? 'linear' : 'srgb';
    ui['photo-preserve-color'].checked = !!s.preserve_color;
    ui['photo-align-seam'].checked = !!s.align_seam;
    ui['photo-delight'].value = String(Math.round(clamp(s.delight, 0, 1) * 100));
    ui['photo-variation'].value = String(Math.round(clamp(s.variation, 0, 1) * 100));
    ui['photo-seed'].value = String(clamp(Math.floor(Number(s.seed) || 0), 0, 4294967295));
    if (ui['photo-preset']) ui['photo-preset'].value = '';
    updatePhotoSettingsLabels();
    updatePhotoOutputSummary();
  }

  function updatePhotoSettingsUI() {
    const photo = isPhotoMaterialMode();
    if (ui['photo-settings-panel']) ui['photo-settings-panel'].hidden = !photo;
    const complete = !!(state.job && isPhotoJob(state.job) && state.job.status === 'complete');
    const busyExtra = !!state.photoReapplying || !!state.photoAutoStrength;
    const newPhotoPreview = photo && state.photoPreviewMode && !state.photoPreviewFromJob;
    if (ui['photo-reapply-btn']) {
      ui['photo-reapply-btn'].hidden = !photo || !complete || newPhotoPreview;
      ui['photo-reapply-btn'].disabled = busyExtra;
    }
    if (ui['photo-tune-btn']) ui['photo-tune-btn'].disabled = !photo || !!state.photoAutoStrength || newPhotoPreview;
    if (ui['photo-auto-strength']) {
      ui['photo-auto-strength'].disabled = !photo || busyExtra;
      ui['photo-auto-strength'].textContent = state.photoAutoStrength ? 'Finding...' : 'Auto';
    }
    if (ui['generate-photo-btn']) {
      const blocked = photo && photoNeedsVariation();
      ui['generate-photo-btn'].disabled = !!state.busy || blocked;
      ui['generate-photo-btn'].classList.toggle('blocked', blocked);
    }
  }

  async function loadPhotoPresets() {
    if (photoPreview.presetsLoaded) return;
    try {
      const res = await fetch('/api/photo/presets', { cache: 'no-store' });
      const data = await res.json();
      if (!res.ok || !Array.isArray(data.presets)) return;
      photoPreview.presets = data.presets;
      photoPreview.presetsLoaded = true;
      const sel = ui['photo-preset'];
      const current = sel.value;
      sel.textContent = '';
      const custom = document.createElement('option');
      custom.value = '';
      custom.textContent = 'Custom';
      sel.appendChild(custom);
      for (const preset of data.presets) {
        const opt = document.createElement('option');
        opt.value = preset.id;
        opt.textContent = preset.label;
        sel.appendChild(opt);
      }
      sel.value = current;
    } catch (_) { /* presets are optional */ }
  }

  function applyPhotoPreset(id) {
    const sel = ui['photo-preset'];
    if (!id) return;
    const preset = photoPreview.presets.find((p) => p.id === id);
    if (!preset) return;
    const s = preset.settings || {};
    const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, Number.isFinite(Number(v)) ? Number(v) : lo));
    ui['photo-seam'].value = String(Math.round(clamp(s.seam_strength, 0, 1) * 100));
    ui['photo-band'].value = String(Math.round(clamp(s.correction_band, 5, 100)));
    ui['photo-taper'].value = String(Math.round(clamp(s.edge_taper, 0, 50)));
    ui['photo-colorspace'].value = s.color_space === 'linear' ? 'linear' : 'srgb';
    ui['photo-preserve-color'].checked = !!s.preserve_color;
    ui['photo-align-seam'].checked = !!s.align_seam;
    ui['photo-delight'].value = String(Math.round(clamp(s.delight, 0, 1) * 100));
    updatePhotoSettingsLabels();
    updatePhotoOutputSummary();
    if (state.photoPreviewMode) schedulePhotoPreview(0);
  }

  function markPhotoPresetCustom() {
    if (ui['photo-preset'] && ui['photo-preset'].value) ui['photo-preset'].value = '';
  }

  function setSeamBadge(verdict, ratio, ratioLow) {
    const badge = ui['photo-seam-badge'];
    if (!badge) return;
    const v = ['good', 'check', 'bad'].includes(verdict) ? verdict : 'check';
    badge.classList.remove('good', 'check', 'bad');
    badge.classList.add(v);
    ui['photo-seam-badge-label'].textContent = verdict ? `Seam ${VERDICT_LABEL[v] || v}` : 'Seam ...';
    const parts = [];
    if (Number.isFinite(Number(ratio))) parts.push(`${Number(ratio).toFixed(2)}x full-res`);
    if (Number.isFinite(Number(ratioLow))) parts.push(`${Number(ratioLow).toFixed(2)}x low-res`);
    badge.title = `Base Color seam verdict: ${v}${parts.length ? ' - ' + parts.join(', ') : ''}`;
  }

  async function ensureLocalPhotoFile() {
    if (state.referenceFile) return state.referenceFile;
    const job = state.job;
    if (isPhotoJob(job) && job.status === 'complete') {
      try {
        const res = await fetch(`/api/jobs/${encodeURIComponent(job.id)}/reference`, { cache: 'no-store' });
        if (res.ok) {
          const blob = await res.blob();
          state.referenceFile = new File([blob], 'reference.png', { type: 'image/png', lastModified: Date.now() });
          return state.referenceFile;
        }
      } catch (_) { /* ignore */ }
    }
    return null;
  }

  async function ensurePhotoReference() {
    const file = await ensureLocalPhotoFile();
    if (!file) return null;
    const key = `${file.name}:${file.size}:${file.lastModified}`;
    if (photoPreview.refId && photoPreview.refKey === key) return photoPreview.refId;
    if (photoPreview.refPromise && photoPreview.refKey === key) return photoPreview.refPromise;
    photoPreview.refKey = key;
    const promise = (async () => {
      const fd = new FormData();
      fd.append('file', file, file.name || 'reference.png');
      const res = await fetch('/api/reference', { method: 'POST', body: fd });
      const data = await res.json().catch(() => null);
      if (!res.ok || !data || !data.id) throw new Error((data && data.detail) || 'Could not stage the photo for preview.');
      photoPreview.refId = data.id;
      return data.id;
    })().finally(() => { if (photoPreview.refPromise === promise) photoPreview.refPromise = null; });
    photoPreview.refPromise = promise;
    return promise;
  }

  async function updatePhotoPreview() {
    if (!isPhotoMaterialMode() || !state.photoPreviewMode) return;
    const status = ui['photo-preview-status'];
    const tileEl = ui['photo-preview-tile'];
    const token = ++photoPreview.token;
    status.textContent = 'Updating live preview...';
    try {
      const refId = await ensurePhotoReference();
      if (token !== photoPreview.token) return;
      if (!refId) {
        tileEl.style.backgroundImage = '';
        setSeamBadge('', NaN, NaN);
        status.textContent = 'Add a source photo above to see the live seamless preview.';
        return;
      }
      const tile = ui['photo-preview-tile-toggle'].getAttribute('aria-pressed') === 'true' ? 2 : 1;
      const map = ui['photo-preview-map'].value || 'basecolor';
      const s = photoSettings();
      const res = await fetch('/api/photo/preview', {
        method: 'POST', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ reference_id: refId, settings: s, map, size: 512, tile }),
      });
      if (token !== photoPreview.token) return;
      if (!res.ok) {
        const data = await res.json().catch(() => ({}));
        throw new Error(data.detail || `Preview failed (HTTP ${res.status}).`);
      }
      const verdict = res.headers.get('X-Seam-Verdict') || '';
      const ratio = Number.parseFloat(res.headers.get('X-Seam-Ratio'));
      const ratioLow = Number.parseFloat(res.headers.get('X-Seam-Ratio-Low'));
      const blob = await res.blob();
      if (token !== photoPreview.token) return;
      if (photoPreview.url) URL.revokeObjectURL(photoPreview.url);
      photoPreview.url = URL.createObjectURL(blob);
      tileEl.style.backgroundImage = `url("${photoPreview.url}")`;
      setSeamBadge(verdict, ratio, ratioLow);
      const count = map === 'basecolor'
        ? `seam strength ${Math.round(s.seam_strength * 100)}%`
        : `relief ${s.normal_strength.toFixed(2)}`;
      const variantInfo = `variant 1 - seed ${s.seed} - variation ${Math.round(s.variation * 100)}%`;
      status.textContent = `Live preview - ${PHOTO_MAP_NAMES[map] || map} - 512 px - ${tile === 2 ? '2 x 2 tiled (seam at center)' : '1 x 1'} - ${count} - ${variantInfo}`;
      ui['photo-preview-meta'].textContent = `Preview of "${(state.referenceFile && state.referenceFile.name) || 'reference photo'}" - ${variantInfo} - computed locally in Rust. No model run.`;
    } catch (err) {
      if (token !== photoPreview.token) return;
      status.textContent = (err && err.message) ? err.message : 'Preview failed.';
    }
  }

  function schedulePhotoPreview(delay = 120) {
    clearTimeout(photoPreview.timer);
    photoPreview.timer = setTimeout(updatePhotoPreview, delay);
  }

  function showPhotoPreviewView(fromJob = false) {
    state.photoPreviewMode = true;
    const hasResult = !!(fromJob && state.job && isPhotoJob(state.job) && state.job.status === 'complete');
    state.photoPreviewFromJob = hasResult;
    ui['photo-preview-view'].hidden = false;
    ui['empty-state'].hidden = true;
    ui['results'].hidden = true;
    ui['progress-panel'].hidden = true;
    ui['photo-preview-back'].hidden = !hasResult;
    updatePhotoSettingsUI();
    schedulePhotoPreview(0);
  }

  function photoPreviewBack() {
    const fromJob = state.photoPreviewFromJob;
    state.photoPreviewMode = false;
    state.photoPreviewFromJob = false;
    ui['photo-preview-view'].hidden = true;
    if (fromJob && state.job && isPhotoJob(state.job) && state.job.status === 'complete') showResults(state.job);
    else showEmptyStage();
  }

  async function runPhotoAutoStrength() {
    if (!isPhotoMaterialMode() || state.photoAutoStrength) return;
    clearFormError();
    state.photoAutoStrength = true;
    updatePhotoSettingsUI();
    try {
      const refId = await ensurePhotoReference();
      if (!refId) {
        showFormError('Add a source photo first, then run Auto strength.');
        return;
      }
      const res = await fetch('/api/photo/auto-strength', {
        method: 'POST', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ reference_id: refId, settings: photoSettings(), size: 512 }),
      });
      let data = null; try { data = await res.json(); } catch (_) { data = null; }
      if (!res.ok) throw new Error(formatApiError(data, res.status));
      const strength = Math.max(0, Math.min(1, Number(data.strength) || 0));
      const pct = Math.max(0, Math.min(100, Math.ceil(strength * 100 - 1e-6)));
      ui['photo-seam'].value = String(pct);
      markPhotoPresetCustom();
      updatePhotoSettingsLabels();
      updatePhotoOutputSummary();
      if (data.seam) setSeamBadge(data.seam.verdict, Number(data.seam.seam_ratio), Number(data.seam.seam_ratio_low));
      if (state.photoPreviewMode) schedulePhotoPreview(0);
    } catch (err) {
      showFormError((err && err.message) ? err.message : 'Auto strength failed.');
    } finally {
      state.photoAutoStrength = false;
      updatePhotoSettingsUI();
    }
  }

  async function reapplyPhotoSettings() {
    const job = state.job;
    const cand = currentCandidate();
    if (!job || !isPhotoJob(job) || job.status !== 'complete' || !cand || state.photoReapplying) return;
    state.photoReapplying = true;
    updatePhotoSettingsUI();
    if (ui['photo-reapply-label']) ui['photo-reapply-label'].textContent = 'Applying...';
    clearFormError();
    try {
      const res = await fetch(`/api/jobs/${encodeURIComponent(job.id)}/candidates/${state.selectedIndex}/photo-settings`, {
        method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ settings: photoSettings() }),
      });
      let data = null; try { data = await res.json(); } catch (_) { data = null; }
      if (!res.ok) throw new Error(formatApiError(data, res.status));
      if (!state.job || state.job.id !== job.id) return;
      state.job = data;
      state.photoPreviewMode = false;
      state.photoPreviewFromJob = false;
      ui['photo-preview-view'].hidden = true;
      renderCandidateGrid();
      renderDetail();
      renderPaletteUI();
      updatePaletteButtons();
      refreshHistory();
      showResults(data);
      document.dispatchEvent(new CustomEvent('studio:dirty'));
    } catch (err) {
      showFormError((err && err.message) ? err.message : 'Could not re-apply settings.');
    } finally {
      state.photoReapplying = false;
      if (ui['photo-reapply-label']) ui['photo-reapply-label'].textContent = 'Re-apply to material';
      updatePhotoSettingsUI();
    }
  }

  async function refreshHistory() {
    try {
      const res = await fetch('/api/jobs', { cache: 'no-store' });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      state.history = await res.json();
    } catch (err) {
      state.history = state.history || [];
    }
    state.historyLoaded = true;
    renderHistory();

    // Restore the latest job on first load.
    if (!state.restored && !state.job && !state.activeJobId) {
      state.restored = true;
      const latest = state.history.find((job) => isPhotoJob(job) === (state.tool === 'photo'));
      if (latest && latest.status === 'complete') {
        state.job = latest;
        showResults(latest);
      } else if (latest && (latest.status === 'queued' || latest.status === 'running')) {
        state.job = latest;
        startPolling(latest);
      }
    }
  }

  function renderHistory() {
    const list = ui['history-list'];
    list.textContent = '';
    const jobs = state.history
      .filter((j) => isPhotoJob(j) === (state.tool === 'photo'))
      .map((j) => (state.job && state.job.id === j.id ? { ...j, ...state.job } : j));
    if (!jobs.length) {
      const label = state.tool === 'photo' ? 'No photo materials yet.' : 'No generated materials yet.';
      list.appendChild(el('div', 'history-empty', state.historyLoaded ? label : 'Loading...'));
      return;
    }
    for (const job of jobs) {
      const item = el('button', 'history-item');
      item.type = 'button';
      item.dataset.jobId = job.id;
      if (state.job && state.job.id === job.id) item.classList.add('active');

      const thumb = el('span', 'history-thumb');
      thumb.setAttribute('aria-hidden', 'true');
      const first = job.candidates && job.candidates[0];
      if (first && first.maps && first.maps.basecolor) {
        thumb.style.backgroundImage = `url("${first.maps.basecolor}")`;
      } else {
        thumb.textContent = job.status === 'error' ? '!' : job.status === 'complete' ? '✓' : '…';
      }

      const text = el('span', 'history-text');
      const params = job.params || {};
      const guide = String(params.guide_prompt || '').trim();
      const faithful = params.reference_mode === 'faithful';
      const title = faithful
        ? 'Photo material'
        : (params.has_reference && !params.prompt
          ? (guide ? `Reference + text: ${guide}` : 'Reference image')
          : (params.prompt || 'Untitled material'));
      text.appendChild(el('strong', '', title));
      const mode = (params.mode || 'lcm').toUpperCase();
      const done = job.candidates ? job.candidates.length : 0;
      const total = params.candidates || 0;
      const paletteCount = Math.max(0, ...((job.candidates || []).map((c) => (c.palette && Number(c.palette.colors)) || 0)));
      const paletteTag = paletteCount > 0 ? ` · ${paletteCount}c palette` : '';
      const subtitle = faithful
        ? `PHOTO · ${jobSize(job)}px · PBR derived${paletteTag} · ${timeAgo(job.created_at)}`
        : `${mode} · ${jobSize(job)}px · ${done}/${total} seeds${paletteTag} · ${timeAgo(job.created_at)}`;
      text.appendChild(el('span', '', subtitle));

      const status = el('span', `history-status ${job.status}`, STATUS_LABEL[job.status] || job.status);
      item.append(thumb, text, status);
      list.appendChild(item);
    }
  }

  async function openJob(jobId) {
    if (state.activeJobId) return;
    try {
      const res = await fetch(`/api/jobs/${encodeURIComponent(jobId)}`, { cache: 'no-store' });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const job = await res.json();
      state.job = job;
      if (job.status === 'complete') {
        showResults(job);
      } else if (job.status === 'queued' || job.status === 'running') {
        startPolling(job);
      } else {
        setBusy(false);
        showJobError(job.error || 'Generation failed.');
      }
      renderHistory();
    } catch (err) {
      console.warn('openJob failed', err);
    }
  }

  // -------------------------------------------------------------- job flow

  function setBusy(busy) {
    state.busy = busy;
    ui['generate-btn'].disabled = busy;
    if (ui['generate-photo-btn']) ui['generate-photo-btn'].disabled = busy || (isPhotoMaterialMode() && photoNeedsVariation());
    if (!busy) setGenerateLabel('Generate material');
  }

  function setGenerateLabel(text) {
    ui['generate-label'].textContent = text;
    if (ui['generate-photo-label']) {
      ui['generate-photo-label'].textContent = text === 'Generate material' ? 'Create seamless material' : text;
    }
  }

  function showFormError(message) {
    for (const id of ['form-error', 'photo-form-error']) {
      if (!ui[id]) continue;
      ui[id].textContent = message;
      ui[id].hidden = false;
    }
  }

  function clearFormError() {
    for (const id of ['form-error', 'photo-form-error']) {
      if (!ui[id]) continue;
      ui[id].hidden = true;
      ui[id].textContent = '';
    }
  }

  function showEmptyStage() {
    ui.results.hidden = true;
    ui['progress-panel'].hidden = true;
    if (state.tool === 'photo' && state.photoPreviewMode) {
      const hasFile = !!state.referenceFile || !!(state.job && isPhotoJob(state.job));
      if (hasFile) {
        ui['empty-state'].hidden = true;
        ui['photo-preview-view'].hidden = false;
        ui['photo-preview-back'].hidden = !state.photoPreviewFromJob;
        schedulePhotoPreview(0);
        return;
      }
      ui['empty-state'].hidden = false;
      ui['photo-preview-view'].hidden = true;
      return;
    }
    ui['photo-preview-view'].hidden = true;
    ui['empty-state'].hidden = false;
  }

  function restorePreviousOrEmpty() {
    if (state.job && state.job.status === 'complete' && state.job.candidates && state.job.candidates.length) {
      showResults(state.job);
    } else {
      showEmptyStage();
    }
  }

  function progressNote(job) {
    const params = job.params || {};
    const mode = params.mode || 'lcm';
    const size = Number(params.size) || 512;
    const sizeNote = sizeRuntimeNote(size);
    if (params.reference_mode === 'faithful') {
      return 'Building a seamless Base Color from the cropped photo and deriving height, normal, roughness, metallic and AO maps. No diffusion model is used.';
    }
    if (job.status === 'queued') {
      return `Waiting for the current job in the GPU queue (${size} × ${size}).`;
    }
    const phase = String(job.phase || '');
    if (!(job.candidates && job.candidates.length) && /prepar|load/i.test(phase)) {
      return mode === 'standard'
        ? `Loading the 50-step Standard pipeline into VRAM. This can take 20–60 s on first use.${sizeNote}`
        : `Loading the StableMaterials LCM pipeline into VRAM. The first run can take 15–40 s.${sizeNote}`;
    }
    return mode === 'standard'
      ? `Standard mode runs 50 steps per candidate at ${size} × ${size}.${sizeNote} Keep this page open.`
      : `LCM mode runs 4 steps per candidate at ${size} × ${size}.${sizeNote} The job keeps running on the server if you switch tabs.`;
  }

  function showProgress(job) {
    ui['empty-state'].hidden = true;
    ui['photo-preview-view'].hidden = true;
    ui.results.hidden = true;
    const panel = ui['progress-panel'];
    panel.hidden = false;
    panel.classList.remove('error');
    ui['progress-spinner'].hidden = false;

    const pct = Math.round(Math.max(0, Math.min(1, Number(job.progress) || 0)) * 100);
    ui['progress-phase'].textContent = job.phase || (job.status === 'queued' ? 'Queued' : 'Working…');
    ui['progress-percent'].textContent = `${pct}%`;
    ui['progress-fill'].style.width = `${pct}%`;
    ui['progress-note'].textContent = progressNote(job);

    const params = job.params || {};
    const total = params.candidates || 1;
    const done = job.candidates ? job.candidates.length : 0;
    if (job.status === 'queued') {
      setGenerateLabel('Queued…');
    } else if (params.reference_mode === 'faithful') {
      setGenerateLabel('Deriving maps…');
    } else if (/prepar|load/i.test(job.phase || '') && done === 0) {
      setGenerateLabel('Loading model…');
    } else {
      setGenerateLabel(`Generating ${Math.min(total, done + 1)}/${total}…`);
    }
    renderHistory();
  }

  function showJobError(message) {
    ui['empty-state'].hidden = true;
    ui['photo-preview-view'].hidden = true;
    ui.results.hidden = true;
    const panel = ui['progress-panel'];
    panel.hidden = false;
    panel.classList.add('error');
    ui['progress-spinner'].hidden = true;
    ui['progress-phase'].textContent = 'Generation failed';
    ui['progress-percent'].textContent = '!';
    ui['progress-fill'].style.width = '100%';
    ui['progress-note'].textContent = message || 'The generation job failed.';
    setGenerateLabel('Generate material');
  }

  function startPolling(job) {
    state.activeJobId = job.id;
    state.pollErrors = 0;
    setBusy(true);
    showProgress(job);
    clearTimeout(state.pollTimer);
    state.pollTimer = setTimeout(() => pollJob(job.id), 400);
  }

  async function pollJob(jobId) {
    if (state.activeJobId !== jobId) return;
    let job;
    try {
      const res = await fetch(`/api/jobs/${encodeURIComponent(jobId)}`, { cache: 'no-store' });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      job = await res.json();
    } catch (err) {
      state.pollErrors += 1;
      if (state.pollErrors <= 6) {
        state.pollTimer = setTimeout(() => pollJob(jobId), 1200);
        return;
      }
      state.activeJobId = null;
      setBusy(false);
      showJobError(`Lost contact with the server: ${err.message || err}`);
      return;
    }
    if (state.activeJobId !== jobId) return;
    state.pollErrors = 0;
    state.job = job;

    if (job.status === 'queued' || job.status === 'running') {
      showProgress(job);
      state.pollTimer = setTimeout(() => pollJob(jobId), 700);
      return;
    }

    state.activeJobId = null;
    setBusy(false);
    if (job.status === 'complete') {
      showResults(job);
      refreshHistory();
      refreshHealth();
    } else {
      showJobError(job.error || 'Generation failed.');
      refreshHistory();
    }
  }

  function formatApiError(data, status) {
    if (data && data.detail) {
      if (typeof data.detail === 'string') return data.detail;
      if (Array.isArray(data.detail)) {
        return data.detail
          .map((d) => {
            if (!d) return '';
            const loc = Array.isArray(d.loc) ? d.loc.filter((x) => x !== 'body').join('.') : '';
            return loc ? `${loc}: ${d.msg || 'invalid value'}` : (d.msg || JSON.stringify(d));
          })
          .filter(Boolean)
          .join('; ');
      }
    }
    return `Request failed (HTTP ${status}).`;
  }

  async function submitJob() {
    if (state.activeJobId || ui['generate-btn'].disabled || ui['generate-photo-btn'].disabled) return;
    clearFormError();

    const prompt = ui.prompt.value.trim();
    const negative = ui['negative-prompt'].value.trim();
    const mode = state.mode;
    const info = MODE_INFO[mode];
    const faithful = isPhotoMaterialMode();

    let seed = 0;
    let steps = 4;
    if (faithful) {
      const seedRaw = String(ui['photo-seed'].value).trim();
      seed = Number(seedRaw);
      if (!/^\d+$/.test(seedRaw) || !Number.isInteger(seed) || seed < 0 || seed > 4294967295) {
        showFormError('Seed must be a whole number between 0 and 4294967295.');
        ui['photo-seed'].focus();
        return;
      }
    } else {
      const seedRaw = String(ui.seed.value).trim();
      seed = Number(seedRaw);
      if (!/^\d+$/.test(seedRaw) || !Number.isInteger(seed) || seed < 0 || seed > 4294967295) {
        showFormError('Seed must be a whole number between 0 and 4294967295.');
        ui.seed.focus();
        return;
      }
      const stepsRaw = String(ui.steps.value).trim();
      steps = Number(stepsRaw);
      if (!/^\d+$/.test(stepsRaw) || steps < info.min || steps > info.max) {
        showFormError(`${info.label} steps must be a whole number between ${info.min} and ${info.max}.`);
        ui.steps.focus();
        return;
      }
    }

    const candidates = faithful ? photoVariantCount() : Math.max(1, Math.min(8, Number(ui.candidates.value) || 4));
    if (faithful && candidates > 1 && photoSettings().variation <= 0) {
      showFormError('Multiple variants need Variation above 0%, otherwise they are identical. Raise Variation or set Variants to 1.');
      updatePhotoOutputSummary();
      return;
    }
    const guidance = faithful ? 7.5 : Math.max(1, Math.min(20, Number(ui.guidance.value) || 7.5));

    if (state.promptMode === 'text') {
      if (!prompt) {
        showFormError('Describe the material first, or switch to Reference image.');
        ui.prompt.focus();
        return;
      }
    } else if (!state.referenceFile) {
      showFormError('Add a reference image first, or switch to Text prompt.');
      return;
    }

    const guidePrompt = !faithful && state.promptMode === 'reference' ? ui['reference-prompt'].value.trim() : '';
    const guidePercent = guidePrompt
      ? Math.max(0, Math.min(100, Number(ui['reference-strength'].value) || 0))
      : 0;

    const form = new FormData();
    if (state.promptMode === 'text') {
      form.append('prompt', prompt);
    } else {
      form.append('prompt', '');
      form.append('reference', state.referenceFile, state.referenceFile.name || 'reference.png');
      form.append('reference_mode', faithful ? 'faithful' : 'ai');
      if (!faithful) {
        form.append('guide_prompt', guidePrompt);
        form.append('guide_strength', String(guidePercent / 100));
      }
    }
    form.append('negative_prompt', negative);
    form.append('mode', mode);
    form.append('seed', String(seed));
    form.append('candidates', String(candidates));
    form.append('steps', String(steps));
    form.append('guidance', String(guidance));
    const requestedRender = faithful ? 512 : state.generationSize;
    form.append('render_size', String(requestedRender));
    form.append('size', String(requestedRender));
    if (faithful) form.append('photo_settings', JSON.stringify(photoSettings()));
    form.append('tileable', 'true');

    state.activeJobId = 'submitting';
    setBusy(true);
    setGenerateLabel('Starting…');
    try {
      const res = await fetch('/api/jobs', { method: 'POST', body: form });
      let data = null;
      try {
        data = await res.json();
      } catch (_) {
        data = null;
      }
      if (!res.ok) throw new Error(formatApiError(data, res.status));
      if (!data || !data.id) throw new Error('The server returned an unexpected response.');
      state.job = data;
      state.activeJobId = data.id;
      state.pollErrors = 0;
      showProgress(data);
      refreshHistory();
      clearTimeout(state.pollTimer);
      state.pollTimer = setTimeout(() => pollJob(data.id), 450);
    } catch (err) {
      state.activeJobId = null;
      setBusy(false);
      showFormError(err && err.message ? err.message : 'Could not start the job.');
      if (!(state.job && state.job.status === 'complete')) showEmptyStage();
    }
  }

  // --------------------------------------------------------------- results

  function showResults(job) {
    state.photoPreviewMode = false;
    state.photoPreviewFromJob = false;
    ui['photo-preview-view'].hidden = true;
    ui['progress-panel'].hidden = true;
    ui['progress-panel'].classList.remove('error');
    ui['empty-state'].hidden = true;
    ui.results.hidden = false;

    const params = job.params || {};
    const cands = job.candidates || [];
    const first = cands[0] || {};
    const faithful = params.reference_mode === 'faithful';
    const modeLabel = faithful ? 'Photo PBR' : (MODE_INFO[params.mode] || { label: params.mode || 'LCM' }).label;
    const ref = !!params.has_reference;

    ui['result-kicker'].textContent = faithful
      ? `SEAMLESS PHOTO MATERIAL · ${cands.length} MAP SET`
      : `GENERATED MATERIAL · ${String(modeLabel).toUpperCase()} · ${cands.length} CANDIDATE${cands.length === 1 ? '' : 'S'}`;
    ui['result-title'].textContent = faithful
      ? 'Seamless photo material'
      : (ref && !params.prompt ? 'Reference image material' : (params.prompt || 'Material'));

    const dl = ui['download-zip'];
    if (job.download_url) {
      dl.href = job.download_url;
      dl.hidden = false;
    } else {
      dl.hidden = true;
    }

    if (state.selectedIndex < 0 || state.selectedIndex >= cands.length) state.selectedIndex = 0;
    cancelPalettePreview();
    renderCandidateGrid();
    renderDetail();
    syncPaletteForCandidate(true);
  }

  function updateResultMeta(job) {
    if (!job) return;
    const params = job.params || {};
    const cands = job.candidates || [];
    const first = cands[0] || {};
    const cand = cands[state.selectedIndex] || first;
    const faithful = params.reference_mode === 'faithful';
    const ref = !!params.has_reference;
    const meta = ui['result-meta'];
    meta.textContent = '';
    const items = [];
    if (ref) items.push(faithful ? 'Photo as base color' : 'Reference image');
    if (faithful) {
      const total = cands.length || 1;
      const idx = cands.indexOf(cand);
      const variantNo = idx >= 0 ? idx + 1 : state.selectedIndex + 1;
      items.push(`variant ${variantNo}/${total} ? seed ${cand.seed !== undefined ? cand.seed : params.seed}`);
      const settings = (cand.generator && cand.generator.photo) || params.photo || {};
      const variation = Number(settings.variation) || 0;
      items.push(variation > 0 ? `variation ${Math.round(variation * 100)}%` : 'deterministic');
      if (Number(settings.correction_band) < 100) items.push(`band ${Math.round(Number(settings.correction_band))}%`);
      if (settings.color_space === 'linear') items.push('linear solve');
      if (settings.preserve_color) items.push('preserve color');
      if (settings.align_seam) items.push('aligned seam');
      if (Number(settings.delight) > 0) items.push(`de-light ${Math.round(Number(settings.delight) * 100)}%`);
    }
    const guidePrompt = String(params.guide_prompt || '').trim();
    const guidePercent = Math.round((Number(params.guide_strength) || 0) * 100);
    if (!faithful) {
      if (ref && guidePrompt && guidePercent > 0) items.push(`text guidance ${guidePercent}%`);
      items.push(`${params.steps} steps`);
      items.push(`guidance ${Number(params.guidance).toFixed(1)}`);
      const seeds = cands.map((c) => c.seed);
      items.push(seeds.length > 1 ? `seeds ${seeds[0]}–${seeds[seeds.length - 1]}` : `seed ${seeds.length ? seeds[0] : params.seed}`);
      const totalGen = cands.reduce((acc, c) => acc + (Number(c.generation_seconds) || 0), 0);
      if (totalGen > 0) items.push(`${formatSeconds(totalGen)} generation`);
    }
    const pal = cand && cand.palette;
    if (pal && Number(pal.colors) > 0) {
      const pat = PALETTE_PATTERN_LABELS[pal.pattern] || pal.pattern || 'pattern';
      const pscale = Number(pal.scale) || 1;
      const pstrength = Math.round((Number(pal.strength ?? 1)) * 100);
      items.push(`palette ${pal.colors}c · ${pat} · ${pscale}px · ${pstrength}%`);
    }
    const outSize = jobSize(job);
    let sizeText = `${outSize} × ${outSize}`;
    if (first.resampled && first.render_size) {
      const dir = first.resample_mode === 'up' ? 'upscaled' : 'downscaled';
      sizeText += ` (${dir} from ${first.render_size})`;
    }
    items.push(sizeText);
    items.forEach((text, i) => {
      if (i) meta.appendChild(el('span', 'meta-sep', '·'));
      meta.appendChild(el('span', '', text));
    });
  }

  function renderCandidateGrid() {
    const grid = ui['candidate-grid'];
    grid.textContent = '';
    const cands = state.job && state.job.candidates ? state.job.candidates : [];
    cands.forEach((cand, index) => {
      const card = el('button', 'candidate-card');
      card.type = 'button';
      card.dataset.index = String(index);
      card.setAttribute('aria-pressed', index === state.selectedIndex ? 'true' : 'false');
      if (index === state.selectedIndex) card.classList.add('active');

      const thumb = el('div', 'candidate-thumb');
      const thumbUrl = index === state.selectedIndex && state.palettePreviewUrl
        ? state.palettePreviewUrl
        : (cand.maps && cand.maps.basecolor);
      if (thumbUrl) thumb.style.backgroundImage = `url("${thumbUrl}")`;

      const meta = el('div', 'candidate-meta');
      meta.append(
        el('strong', '', candidateTitle(cand)),
        el('small', '', `${formatSeconds(cand.generation_seconds)} · ${candidateSize(cand)}px`)
      );

      const foot = el('div', 'candidate-foot');
      const verdict = worstVerdict(cand);
      const pill = el('span', `verdict ${verdict}`);
      pill.append(el('i'), document.createTextNode(`Seam ${VERDICT_LABEL[verdict] || verdict}`));
      foot.append(el('span', 'candidate-conv', cand.normal_convention === 'DirectX' ? 'Raw DX' : 'Raw GL'), pill);

      card.append(thumb, meta, foot);
      grid.appendChild(card);
    });
  }

  function selectCandidate(index) {
    const cands = state.job && state.job.candidates ? state.job.candidates : [];
    if (index < 0 || index >= cands.length || index === state.selectedIndex) return;
    cancelPalettePreview();
    state.selectedIndex = index;
    renderCandidateGrid();
    renderDetail();
    syncPaletteForCandidate(true);
  }

  function renderDetail() {
    const cand = currentCandidate();
    if (!cand) return;
    ui['selected-candidate-title'].textContent = candidateTitle(cand);
    if (!MAP_BY_KEY[state.mapKey]) state.mapKey = 'basecolor';
    updateResultMeta(state.job);
    if (isPhotoMaterialMode() && cand.generator && cand.generator.photo) setPhotoSettings(cand.generator.photo);
    updatePhotoSettingsUI();
    syncSizeUI(candidateSize(cand));
    renderMapTabs(cand);
    renderMapStage(cand);
    renderSeamTable(cand);
    renderViewerNote(cand);
    if (viewer) viewer.setMaps(cand.maps);
  }

  function renderMapTabs(cand) {
    const wrap = ui['map-tabs'];
    wrap.textContent = '';
    for (const m of MAPS) {
      const btn = el('button', 'map-tab');
      btn.type = 'button';
      btn.dataset.map = m.key;
      btn.setAttribute('role', 'tab');
      const on = state.mapKey === m.key;
      btn.setAttribute('aria-selected', on ? 'true' : 'false');
      if (on) btn.classList.add('active');
      if (m.seam) {
        const v = cand.seam && cand.seam[m.key] ? cand.seam[m.key].verdict : 'good';
        const dot = el('i', `tab-dot ${v}`);
        dot.title = `Seam: ${VERDICT_LABEL[v] || v}`;
        btn.appendChild(dot);
      }
      btn.appendChild(el('span', '', m.label));
      wrap.appendChild(btn);
    }
  }

  function renderMapStage(cand) {
    const m = MAP_BY_KEY[state.mapKey] || MAPS[0];
    const preview = m.key === 'basecolor' && !!state.palettePreviewUrl;
    const url = preview ? state.palettePreviewUrl : (cand.maps ? cand.maps[m.file] : null);
    const tile = ui['map-tile'];
    tile.style.backgroundImage = url ? `url("${url}")` : '';
    tile.classList.toggle('tiled', state.tiled);
    tile.classList.toggle('single', !state.tiled);
    const toggle = ui['tile-toggle'];
    toggle.textContent = state.tiled ? '3 × 3' : '1 × 1';
    toggle.classList.toggle('active', state.tiled);
    toggle.setAttribute('aria-pressed', state.tiled ? 'true' : 'false');
    const size = candidateSize(cand);
    let label = `${m.previewLabel} · ${state.tiled ? '3 × 3 tiled' : 'single tile'} · ${size} × ${size}`;
    if (preview) label += ' · live palette preview';
    ui['map-stage-label'].textContent = label;
  }

  function renderSeamTable(cand) {
    const rows = SEAM_ORDER.map((key) => {
      const m = MAP_BY_KEY[key];
      const s = cand.seam ? cand.seam[key] : null;
      if (!s) return '';
      const ratio = Number(s.seam_ratio).toFixed(2);
      const low = Number(s.seam_ratio_low).toFixed(2);
      const verdict = VERDICT_LABEL[s.verdict] ? s.verdict : 'check';
      const active = state.mapKey === key ? ' class="active"' : '';
      const tip = `Seam ÷ average neighbor difference: full-res ${ratio}, low-res ${low}. Click to inspect ${m.label}.`;
      return `<tr data-map="${key}"${active} title="${tip}"><td>${m.label}</td><td class="num">${ratio}×</td><td class="status"><span class="verdict ${verdict}"><i></i>${VERDICT_LABEL[verdict]}</span></td></tr>`;
    }).join('');
    ui['seam-table'].innerHTML = `<thead><tr><th>Map</th><th class="num">Seam ÷ avg</th><th class="status">Check</th></tr></thead><tbody>${rows}</tbody>`;
  }

  function renderViewerNote(cand) {
    const conv = cand.normal_convention || 'OpenGL';
    const conf = Math.round((Number(cand.normal_confidence) || 0) * 100);
    let resampleNote = '';
    if (cand.resampled && cand.render_size) {
      const dir = cand.resample_mode === 'up' ? 'upscaled' : 'downscaled';
      resampleNote = `Rendered at ${cand.render_size} × ${cand.render_size}, then ${dir} to ${candidateSize(cand)} × ${candidateSize(cand)} with wrap-aware Lanczos. `;
    }
    const filterNote = state.pointFilter
      ? 'Point sampling is on: nearest-neighbour texture filtering, so texels look blocky when zoomed in. '
      : '';
    const pal = cand.palette || (cand.generator && cand.generator.palette);
    let paletteNote = '';
    if (pal && Number(pal.colors) > 0) {
      const pat = PALETTE_PATTERN_LABELS[pal.pattern] || pal.pattern;
      const pstrength = Math.round((Number(pal.strength) || 0) * 100);
      paletteNote = `Base Color remapped to a ${pal.colors}-color palette (${pat}, ${pal.scale} px scale, ${pstrength}% strength). `;
    }
    const previewNote = state.palettePreviewUrl ? 'Live palette preview — not applied yet. ' : '';
    if (cand.generator && cand.generator.method === 'reference_faithful') {
      ui['viewer-note'].textContent = `${filterNote}${previewNote}${paletteNote}${resampleNote}Base Color is the seamlessly tiling cropped photo; Height, Normal (OpenGL), Roughness and AO are derived from its luminance, and Metallic is 0 (non-metal).`;
      return;
    }
    let guideNote = '';
    if (cand.guide_method) {
      const pct = Math.round((Number(cand.generator && cand.generator.guide_strength) || 0) * 100);
      guideNote = cand.guide_method === 'dual_cfg'
        ? `Text guidance ${pct}% (dual-condition CFG with the reference). `
        : `Text guidance ${pct}% (image/text embeddings blended). `;
    }
    ui['viewer-note'].textContent = `${filterNote}${previewNote}${paletteNote}${guideNote}${resampleNote}Preview uses the OpenGL (+Y up) normal map with base color, height relief, roughness, metallic and derived AO. StableMaterials' raw normal output matched ${conv} (heuristic confidence ${conf}%). Both conventions are in the ZIP.`;
  }

  function selectMap(key) {
    if (!MAP_BY_KEY[key] || state.mapKey === key) return;
    state.mapKey = key;
    const cand = currentCandidate();
    if (!cand) return;
    renderMapTabs(cand);
    renderMapStage(cand);
    renderSeamTable(cand);
  }

  function toggleTiling() {
    state.tiled = !state.tiled;
    const cand = currentCandidate();
    if (cand) renderMapStage(cand);
  }

  const VIEWER_VIEWS = {
    sphere: { title: 'Material ball', yaw: 0.65, pitch: 0.22, dist: 3.75, lim: 1.45, minDist: 2.2, maxDist: 7.5, disp: 0.05, cull: true },
    plane: { title: 'Tiled plane', yaw: -0.45, pitch: 0.34, dist: 4.7, lim: 1.25, minDist: 2.6, maxDist: 9.5, disp: 0.065, cull: false },
    cube: { title: 'Material cube', yaw: 0.72, pitch: 0.3, dist: 4.6, lim: 1.4, minDist: 2.4, maxDist: 9.0, disp: 0.055, cull: false },
    terrain: { title: 'Noised terrain', yaw: -0.56, pitch: 0.42, dist: 5.15, lim: 1.35, minDist: 2.9, maxDist: 10.5, disp: 0.045, cull: false },
  };

  function setView(view) {
    const cfg = VIEWER_VIEWS[view];
    if (!cfg) return;
    state.view = view;
    for (const btn of ui['viewer-mode-tabs'].querySelectorAll('[data-view]')) {
      const on = btn.dataset.view === view;
      btn.classList.toggle('active', on);
      btn.setAttribute('aria-selected', on ? 'true' : 'false');
    }
    if (ui['viewer-mode-title']) ui['viewer-mode-title'].textContent = cfg.title;
    if (viewer) viewer.setView(view);
  }

  function setPointFilter(enabled) {
    state.pointFilter = !!enabled;
    const btn = ui['filter-toggle'];
    btn.classList.toggle('active', state.pointFilter);
    btn.setAttribute('aria-pressed', state.pointFilter ? 'true' : 'false');
    if (viewer) viewer.setPointFilter(state.pointFilter);
    const cand = currentCandidate();
    if (cand) renderViewerNote(cand);
  }

  // --------------------------------------------------------------- controls

  function isPhotoMaterialMode() {
    return state.tool === 'photo';
  }

  function updateGenerationPanelMode() {
    const photo = isPhotoMaterialMode();
    ui['generation-panel'].hidden = photo;
    ui['photo-material-panel'].hidden = !photo;
    if (ui['generate-photo-btn']) ui['generate-photo-btn'].disabled = !!state.busy;
    if (ui['conditioning-title']) ui['conditioning-title'].textContent = photo ? 'Source photo' : 'Conditioning';
    if (ui['conditioning-eyebrow']) ui['conditioning-eyebrow'].textContent = photo ? 'PHOTO' : '01';
    document.body.classList.toggle('tool-photo', photo);
    if (!photo) { state.photoPreviewMode = false; state.photoPreviewFromJob = false; if (ui['photo-preview-view']) ui['photo-preview-view'].hidden = true; }
    updatePhotoSettingsUI();
    updateOutputSummary();
    updatePhotoOutputSummary();
  }

  function onStudioToolChanged(tool) {
    const next = tool === 'photo' ? 'photo' : 'pbr';
    const prev = state.tool || 'pbr';
    state.tool = next;
    if (next === 'photo') {
      state.referenceMode = 'faithful';
      setPromptMode('reference');
    } else {
      state.referenceMode = 'ai';
    }
    updateGuidanceUI();
    updateGenerationPanelMode();
    clearFormError();
    if (prev !== next && !(state.activeJobId && state.activeJobId !== 'submitting')) {
      const wantPhoto = next === 'photo';
      if (!state.job || isPhotoJob(state.job) !== wantPhoto) {
        const match = (state.history || []).find((j) => isPhotoJob(j) === wantPhoto);
        state.job = match || null;
        state.selectedIndex = 0;
        if (state.job && state.job.status === 'complete') showResults(state.job);
        else if (state.job && (state.job.status === 'queued' || state.job.status === 'running')) startPolling(state.job);
        else { if (next === 'photo' && state.referenceFile) state.photoPreviewMode = true; showEmptyStage(); }
      }
    }
    renderHistory();
  }

  function setPromptMode(mode) {
    state.promptMode = mode === 'reference' ? 'reference' : 'text';
    const isRef = state.promptMode === 'reference';
    for (const btn of ui['prompt-mode-tabs'].querySelectorAll('[data-prompt-mode]')) {
      const on = btn.dataset.promptMode === state.promptMode;
      btn.classList.toggle('active', on);
      btn.setAttribute('aria-selected', on ? 'true' : 'false');
    }
    ui['text-mode'].hidden = isRef;
    ui['reference-mode'].hidden = !isRef;
    clearFormError();
    updateGenerationPanelMode();
  }

  function updateGuidanceUI() {
    const faithful = state.referenceMode === 'faithful';
    ui['reference-guide-field'].hidden = faithful;
    const hasText = !faithful && ui['reference-prompt'].value.trim().length > 0;
    ui['reference-strength-field'].hidden = !hasText;
    const pct = Math.max(0, Math.min(100, Number(ui['reference-strength'].value) || 0));
    ui['reference-strength-value'].textContent = `${pct}% text · ${100 - pct}% image`;
    ui['reference-strength-note'].textContent = state.mode === 'standard'
      ? 'Standard mode guides with image and text as separate CFG conditions; the negative prompt also applies.'
      : 'LCM blends image and text into one embedding. Standard mode separates them for cleaner text guidance.';
  }

  function setReferenceMode(mode) {
    const faithful = mode === 'faithful' || state.tool === 'photo';
    state.referenceMode = faithful ? 'faithful' : 'ai';
    clearFormError();
    if (faithful) {
      if (!ui.candidates.disabled) {
        state.aiCandidates = ui.candidates.value;
        ui.candidates.value = '1';
        ui.candidates.disabled = true;
      }
    } else if (ui.candidates.disabled) {
      ui.candidates.disabled = false;
      ui.candidates.value = state.aiCandidates || '4';
    }
    updateGuidanceUI();
    updateGenerationPanelMode();
  }

  function setMode(mode) {
    if (!MODE_INFO[mode]) return;
    state.mode = mode;
    for (const btn of ui['mode-tabs'].querySelectorAll('[data-mode]')) {
      const on = btn.dataset.mode === mode;
      btn.classList.toggle('active', on);
      btn.setAttribute('aria-selected', on ? 'true' : 'false');
    }
    const info = MODE_INFO[mode];
    ui.steps.min = String(info.min);
    ui.steps.max = String(info.max);
    ui.steps.value = String(info.steps);
    updateGuidanceUI();
    updateOutputSummary();
  }

  function updateOutputSummary() {
    const gen = state.tool === 'photo' ? 512 : (Number(state.generationSize) || 512);
    const out = Number(state.size) || gen;
    ui['output-summary'].textContent = `Generate at ${gen} x ${gen} native -> resize output to ${out} x ${out} - 5 PBR maps + AO + ORM`;
    updatePhotoOutputSummary();
  }
  function setGenerationSize(size) {
    const value = Number(size);
    if (![512, 768, 1024].includes(value)) return;
    state.generationSize = value;
    for (const btn of ui['generation-size-tabs'].querySelectorAll('[data-generation-size]')) {
      const on = Number(btn.dataset.generationSize) === value;
      btn.classList.toggle('active', on); btn.setAttribute('aria-selected', on ? 'true' : 'false');
    }
    if (ui['generation-size-value']) ui['generation-size-value'].textContent = `${value} x ${value}`;
    if (ui['generation-size-note']) ui['generation-size-note'].textContent = value === 512 ? 'Native 512 x 512 render (training resolution, fastest).' : `Native ${value} x ${value} render with patched attention${value === 1024 ? ' - heavy on 12 GB VRAM.' : ' - more detail than 512.'}`;
    updateOutputSummary();
  }
  function syncSizeUI(size) {
    const value = Number(size); if (!SIZE_INFO[value]) return;
    state.size = value;
    for (const btn of ui['size-tabs'].querySelectorAll('[data-size]')) {
      const on = Number(btn.dataset.size) === value;
      btn.classList.toggle('active', on); btn.setAttribute('aria-selected', on ? 'true' : 'false');
    }
    ui['size-value'].textContent = `${value} x ${value}`;
    const cand = currentCandidate();
    const native = cand ? (Number(cand.render_size) || Number(cand.generator && cand.generator.render_size) || 512) : null;
    const pal = cand && cand.palette && Number(cand.palette.colors) > 0;
    let note;
    if (!cand) note = 'Generate a material, then click a size to resize it from its untouched native maps.';
    else if (!native || value === native) note = `Native ${value} x ${value} maps from generation. Click another size to resize from these originals.`;
    else note = `${value} x ${value} ${value < native ? 'downscaled' : 'upscaled'} from native ${native} px maps${pal ? '; palette re-dithered at the new size' : ''}. Originals are kept, so repeated resizes never compound.`;
    ui['size-note'].textContent = note; updateOutputSummary();
  }
  function setSize(size) {
    const value = Number(size); if (!SIZE_INFO[value]) return;
    syncSizeUI(value);
    const job = state.job, cand = currentCandidate();
    if (!job || job.status !== 'complete' || !cand) return;
    const native = Number(cand.render_size) || Number(cand.generator && cand.generator.render_size) || 512;
    if (value === (Number(cand.size) || native)) return;
    resizeCandidate(value);
  }
  async function resizeCandidate(size) {
    const job = state.job, cand = currentCandidate();
    if (!job || job.status !== 'complete' || !cand || state.resizing) return;
    const jobId = job.id, index = state.selectedIndex;
    state.resizing = true; ui['size-tabs'].classList.add('busy');
    ui['size-note'].textContent = `Resizing material to ${size} x ${size} from native maps...`;
    cancelPalettePreview();
    try {
      const res = await fetch(`/api/jobs/${encodeURIComponent(jobId)}/candidates/${index}/resize`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ size }) });
      let data = null; try { data = await res.json(); } catch (_) { data = null; }
      if (!res.ok) throw new Error(formatApiError(data, res.status));
      if (!state.job || state.job.id !== jobId) return;
      state.job = data; state.resizing = false; ui['size-tabs'].classList.remove('busy');
      renderCandidateGrid(); renderDetail(); renderPaletteUI(); updatePaletteButtons(); refreshHistory();
      document.dispatchEvent(new CustomEvent('studio:dirty'));
    } catch (err) {
      state.resizing = false; ui['size-tabs'].classList.remove('busy'); syncSizeUI(candidateSize(cand));
      ui['size-note'].textContent = (err && err.message) ? err.message : 'Resize failed.';
    }
  }

  const CROP_OUTPUT_SIZES = [256, 512, 1024];
  const CROP_OUTPUT_SIZE = 512;
  const CROP_PREVIEW_SIZE = 256;
  const CROP_APPLY_HTML = 'Use square crop <span class="primary-arrow" aria-hidden="true">→</span>';
  const CROP_APPLY_FREE_HTML = 'Use transformed crop <span class="primary-arrow" aria-hidden="true">→</span>';
  const CROP_HELP_SQUARE = 'Drag the square to choose the area, or drag any corner to resize it. Only this square crop is sent to StableMaterials as the reference.';
  const CROP_HELP_FREE = 'Drag the four corners to match the surface in perspective, drag inside to move, and scroll to scale. The corrected square is previewed on the right.';
  const CROP_NOTE_SQUARE = 'Arrow keys nudge the crop (hold Shift for larger steps); <code>+</code> / <code>-</code> resize it. The crop guides appearance through the model\'s image embedding and does not preserve layout pixel-for-pixel.';
  const CROP_NOTE_FREE = 'Arrow keys nudge the selected corner (press <code>1</code>-<code>4</code> or <code>Tab</code> to pick one); hold Shift for larger steps. <code>+</code> / <code>-</code> or the mouse wheel scales the quad. Hold <code>Alt</code> while dragging to disable snapping.';

  function clamp(value, lo, hi) {
    return Math.min(hi, Math.max(lo, value));
  }

  function loadReferenceSource(file) {
    return new Promise((resolve, reject) => {
      const url = URL.createObjectURL(file);
      const image = new Image();
      image.onload = () => {
        const width = image.naturalWidth || image.width;
        const height = image.naturalHeight || image.height;
        if (!width || !height) {
          URL.revokeObjectURL(url);
          reject(new Error('Image has no pixels.'));
          return;
        }
        resolve({ file, url, image, width, height, name: file.name || 'reference' });
      };
      image.onerror = () => {
        URL.revokeObjectURL(url);
        reject(new Error('Could not decode image.'));
      };
      image.src = url;
    });
  }

  function clearReference() {
    closeCropEditor(false);
    if (state.referenceUrl) URL.revokeObjectURL(state.referenceUrl);
    if (state.referenceSource) URL.revokeObjectURL(state.referenceSource.url);
    state.referenceLoadToken += 1;
    state.referenceFile = null;
    state.referenceUrl = null;
    state.referenceSource = null;
    state.referenceCrop = null;
    ui['reference-file'].value = '';
    ui['reference-preview'].removeAttribute('src');
    ui['reference-preview'].removeAttribute('title');
    ui['reference-name'].textContent = '';
    ui['reference-name'].removeAttribute('title');
    ui['dropzone-empty'].hidden = false;
    ui['dropzone-preview'].hidden = true;
    photoPreview.refId = null; photoPreview.refKey = null; photoPreview.refPromise = null;
    if (state.tool === 'photo') { state.photoPreviewMode = false; state.photoPreviewFromJob = false; if (ui['photo-preview-tile']) ui['photo-preview-tile'].style.backgroundImage = ''; showEmptyStage(); }
  }

  async function handleReferenceFile(file) {
    if (!file) return;
    ui['reference-file'].value = '';
    if (!REF_TYPES.includes(file.type)) {
      showFormError('Reference must be a PNG, JPG, or WebP image.');
      return;
    }
    if (file.size > MAX_UPLOAD) {
      showFormError('Reference image is too large (max 256 MB).');
      return;
    }
    clearFormError();
    const token = ++state.referenceLoadToken;
    let source;
    try {
      source = await loadReferenceSource(file);
    } catch (err) {
      if (token === state.referenceLoadToken) {
        showFormError('Could not read that image. Try another PNG, JPG, or WebP.');
      }
      return;
    }
    if (token !== state.referenceLoadToken) {
      URL.revokeObjectURL(source.url);
      return;
    }
    openCropEditor(source, null);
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

  function setPaletteStatus(text, isError) {
    ui['palette-status'].textContent = text;
    ui['palette-status'].classList.toggle('error', !!isError);
  }

  function updatePaletteUI() {
    const scale = Math.max(1, Math.min(8, Number(ui['palette-scale'].value) || 1));
    ui['palette-scale-value'].textContent = `${scale} px`;
    const strength = Math.max(0, Math.min(100, Number(ui['palette-strength'].value) || 0));
    ui['palette-strength-value'].textContent = `${strength}%`;
  }

  function updatePaletteButtons() {
    const loaded = state.paletteColors.length > 0;
    const cand = currentCandidate();
    const ready = !!(state.job && state.job.status === 'complete' && cand);
    const busy = !!state.paletteBusy;
    ui['palette-apply'].disabled = busy || !ready || !loaded;
    ui['palette-reset'].disabled = busy || !ready || !(cand && cand.palette);
  }

  function renderPaletteUI() {
    const colors = state.paletteColors || [];
    const loaded = colors.length > 0;
    ui['palette-empty'].hidden = loaded;
    ui['palette-loaded'].hidden = !loaded;
    ui['palette-count'].textContent = loaded ? `${colors.length} color${colors.length === 1 ? '' : 's'}` : 'optional';
    for (const id of ['palette-pattern', 'palette-scale', 'palette-strength']) {
      ui[id].disabled = !loaded || state.paletteBusy;
    }
    ui['palette-controls'].classList.toggle('inactive', !loaded);
    const swatches = ui['palette-swatches'];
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
      ui['palette-name'].textContent = `${state.paletteFile ? state.paletteFile.name : 'palette'} · ${colors.length} color${colors.length === 1 ? '' : 's'}`;
      updatePaletteUI();
    } else {
      ui['palette-name'].textContent = '';
    }
    updatePaletteButtons();
  }

  function revokePalettePreviewUrl() {
    if (state.palettePreviewUrl) {
      URL.revokeObjectURL(state.palettePreviewUrl);
      state.palettePreviewUrl = null;
    }
  }

  function cancelPalettePreview() {
    state.palettePreviewToken += 1;
    if (state.palettePreviewTimer) {
      clearTimeout(state.palettePreviewTimer);
      state.palettePreviewTimer = null;
    }
    revokePalettePreviewUrl();
  }

  function applyPreviewVisuals() {
    const cand = currentCandidate();
    if (!cand) return;
    renderCandidateGrid();
    renderMapStage(cand);
    renderViewerNote(cand);
    if (viewer) viewer.setBaseColor(state.palettePreviewUrl || (cand.maps && cand.maps.basecolor));
    updatePaletteButtons();
  }

  function schedulePalettePreview(delay = 120) {
    if (state.palettePreviewTimer) {
      clearTimeout(state.palettePreviewTimer);
      state.palettePreviewTimer = null;
    }
    if (!state.paletteFile || !state.paletteColors.length || state.paletteBusy) {
      updatePaletteButtons();
      return;
    }
    const cand = currentCandidate();
    if (!(state.job && state.job.status === 'complete' && cand)) {
      updatePaletteButtons();
      return;
    }
    state.palettePreviewTimer = setTimeout(() => {
      state.palettePreviewTimer = null;
      requestPalettePreview();
    }, delay);
  }

  async function requestPalettePreview() {
    const cand = currentCandidate();
    if (!state.paletteFile || !state.paletteColors.length || !(state.job && state.job.status === 'complete' && cand) || state.paletteBusy) {
      return;
    }
    const jobId = state.job.id;
    const index = state.selectedIndex;
    const token = ++state.palettePreviewToken;
    const form = new FormData();
    form.append('palette', state.paletteFile, state.paletteFile.name || 'palette.png');
    form.append('palette_pattern', ui['palette-pattern'].value);
    form.append('palette_scale', String(Math.max(1, Math.min(16, Math.round(Number(ui['palette-scale'].value) || 1)))));
    form.append('palette_strength', String(Math.max(0, Math.min(100, Number(ui['palette-strength'].value) || 0)) / 100));
    setPaletteStatus('Updating live preview…');
    try {
      const res = await fetch(`/api/jobs/${encodeURIComponent(jobId)}/candidates/${index}/palette-preview`, {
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
      if (token !== state.palettePreviewToken) return;
      if (!state.job || state.job.id !== jobId || state.selectedIndex !== index) return;
      revokePalettePreviewUrl();
      state.palettePreviewUrl = URL.createObjectURL(blob);
      applyPreviewVisuals();
      setPaletteStatus('Live preview — not applied yet. Click Apply to update the material and ZIP.');
    } catch (err) {
      if (token === state.palettePreviewToken) {
        setPaletteStatus(err && err.message ? err.message : 'Live preview failed.', true);
      }
    }
  }

  async function syncPaletteForCandidate(autoPreview = true) {
    state.palettePreviewToken += 1;
    if (state.palettePreviewTimer) {
      clearTimeout(state.palettePreviewTimer);
      state.palettePreviewTimer = null;
    }
    revokePalettePreviewUrl();
    const cand = currentCandidate();
    const jobId = state.job && state.job.id;
    const index = state.selectedIndex;
    const token = state.palettePreviewToken;
    if (!(state.job && state.job.status === 'complete' && cand)) {
      renderPaletteUI();
      setPaletteStatus(
        state.paletteFile && state.paletteColors.length
          ? 'Generate or open a material to preview and apply this palette.'
          : 'Generate a material, then remap its Base Color here.'
      );
      updatePaletteButtons();
      return;
    }
    if (cand.palette && cand.palette.url) {
      try {
        const res = await fetch(cand.palette.url, { cache: 'no-store' });
        if (!res.ok) throw new Error(`HTTP ${res.status}`);
        const blob = await res.blob();
        if (token !== state.palettePreviewToken || !state.job || state.job.id !== jobId || state.selectedIndex !== index) return;
        const file = new File([blob], 'palette.png', { type: 'image/png' });
        const colors = await parsePaletteFile(file);
        if (token !== state.palettePreviewToken || !state.job || state.job.id !== jobId || state.selectedIndex !== index) return;
        state.paletteFile = file;
        state.paletteColors = colors;
        ui['palette-pattern'].value = cand.palette.pattern || 'bayer8';
        ui['palette-scale'].value = String(cand.palette.scale || 1);
        ui['palette-strength'].value = String(Math.round((Number(cand.palette.strength ?? 1)) * 100));
        renderPaletteUI();
        updatePaletteUI();
        setPaletteStatus('Palette applied to this candidate. Tweak settings to preview live; Apply updates the material and ZIP.');
      } catch (err) {
        if (token === state.palettePreviewToken) {
          renderPaletteUI();
          setPaletteStatus('Could not load the stored palette for this candidate.', true);
        }
      }
      updatePaletteButtons();
      return;
    }
    renderPaletteUI();
    updatePaletteUI();
    updatePaletteButtons();
    if (state.paletteFile && state.paletteColors.length && autoPreview) {
      setPaletteStatus('Live preview — updating…');
      schedulePalettePreview(40);
    } else if (state.paletteFile && state.paletteColors.length) {
      setPaletteStatus('Palette loaded. Tweak a control to preview live.');
    } else {
      setPaletteStatus('Upload a palette PNG or .pal file to remap the selected Base Color live.');
    }
  }

  async function handlePaletteFile(file) {
    if (!file) return;
    ui['palette-file'].value = '';
    try {
      const colors = await parsePaletteFile(file);
      state.paletteFile = file;
      state.paletteColors = colors;
      renderPaletteUI();
      updatePaletteUI();
      const cand = currentCandidate();
      if (state.job && state.job.status === 'complete' && cand) {
        schedulePalettePreview(0);
      } else {
        setPaletteStatus('Generate or open a material to preview and apply this palette.');
      }
    } catch (err) {
      showFormError(err && err.message ? err.message : 'Could not read the palette file.');
    }
  }

  function clearPalette() {
    cancelPalettePreview();
    state.paletteFile = null;
    state.paletteColors = [];
    ui['palette-file'].value = '';
    renderPaletteUI();
    const cand = currentCandidate();
    if (cand && state.job && state.job.status === 'complete') {
      renderCandidateGrid();
      renderMapStage(cand);
      renderViewerNote(cand);
      if (viewer) viewer.setBaseColor(cand.maps && cand.maps.basecolor);
      updateResultMeta(state.job);
      setPaletteStatus(
        cand.palette
          ? 'Palette removed from the panel; the applied palette remains on this material. Upload it again to adjust.'
          : 'Palette removed.'
      );
    } else {
      setPaletteStatus('Generate a material, then remap its Base Color here.');
    }
    updatePaletteButtons();
  }

  function onPaletteControlInput() {
    updatePaletteUI();
    if (!state.paletteFile || !state.paletteColors.length) return;
    const cand = currentCandidate();
    if (state.job && state.job.status === 'complete' && cand) {
      setPaletteStatus('Live preview — updating…');
      schedulePalettePreview(140);
    }
  }

  async function applyPaletteToMaterial() {
    const cand = currentCandidate();
    if (!state.paletteFile || !state.paletteColors.length || !(state.job && state.job.status === 'complete' && cand) || state.paletteBusy) return;
    const jobId = state.job.id;
    const index = state.selectedIndex;
    state.paletteBusy = true;
    cancelPalettePreview();
    updatePaletteButtons();
    setPaletteStatus('Applying palette to Base Color and rebuilding ZIP…');
    const form = new FormData();
    form.append('palette', state.paletteFile, state.paletteFile.name || 'palette.png');
    form.append('palette_pattern', ui['palette-pattern'].value);
    form.append('palette_scale', String(Math.max(1, Math.min(16, Math.round(Number(ui['palette-scale'].value) || 1)))));
    form.append('palette_strength', String(Math.max(0, Math.min(100, Number(ui['palette-strength'].value) || 0)) / 100));
    try {
      const res = await fetch(`/api/jobs/${encodeURIComponent(jobId)}/candidates/${index}/palette`, {
        method: 'POST',
        body: form,
      });
      let data = null;
      try { data = await res.json(); } catch (_) { data = null; }
      if (!res.ok) throw new Error(formatApiError(data, res.status));
      if (!state.job || state.job.id !== jobId) return;
      state.job = data;
      state.paletteBusy = false;
      document.dispatchEvent(new CustomEvent('studio:dirty'));
      if (!data.candidates || state.selectedIndex >= data.candidates.length) state.selectedIndex = 0;
      renderCandidateGrid();
      renderDetail();
      refreshHistory();
      updatePaletteButtons();
      setPaletteStatus('Applied to Base Color, manifest and ZIP.');
    } catch (err) {
      state.paletteBusy = false;
      renderPaletteUI();
      updatePaletteButtons();
      setPaletteStatus(err && err.message ? err.message : 'Apply failed.', true);
    }
  }

  async function resetPaletteOnMaterial() {
    const cand = currentCandidate();
    if (!(state.job && state.job.status === 'complete' && cand && cand.palette) || state.paletteBusy) return;
    const jobId = state.job.id;
    const index = state.selectedIndex;
    state.paletteBusy = true;
    cancelPalettePreview();
    updatePaletteButtons();
    setPaletteStatus('Restoring the original generated Base Color…');
    const form = new FormData();
    form.append('reset', 'true');
    try {
      const res = await fetch(`/api/jobs/${encodeURIComponent(jobId)}/candidates/${index}/palette`, {
        method: 'POST',
        body: form,
      });
      let data = null;
      try { data = await res.json(); } catch (_) { data = null; }
      if (!res.ok) throw new Error(formatApiError(data, res.status));
      if (!state.job || state.job.id !== jobId) return;
      state.job = data;
      state.paletteBusy = false;
      document.dispatchEvent(new CustomEvent('studio:dirty'));
      renderCandidateGrid();
      renderDetail();
      refreshHistory();
      updatePaletteButtons();
      setPaletteStatus('Original Base Color restored. Tweak the palette to preview again.');
    } catch (err) {
      state.paletteBusy = false;
      renderPaletteUI();
      updatePaletteButtons();
      setPaletteStatus(err && err.message ? err.message : 'Reset failed.', true);
    }
  }

  // --------------------------------------------------- reference crop editor

  function defaultCrop(source) {
    const maxSide = Math.min(source.width, source.height);
    return {
      sx: Math.round((source.width - maxSide) / 2),
      sy: Math.round((source.height - maxSide) / 2),
      size: maxSide,
    };
  }

  function cornersFromSquare(sx, sy, size) {
    return [[sx, sy], [sx + size, sy], [sx + size, sy + size], [sx, sy + size]];
  }

  function clampCornersToImage(corners, width, height) {
    return corners.map(([x, y]) => [
      clamp(Number(x) || 0, 0, width),
      clamp(Number(y) || 0, 0, height),
    ]);
  }

  function validFreeQuad(corners, width, height, minArea) {
    const P = window.CrummyMaterialsPerspective;
    if (!P || !Array.isArray(corners) || corners.length !== 4) return false;
    for (const p of corners) {
      if (!Array.isArray(p) || p.length !== 2) return false;
      if (!Number.isFinite(p[0]) || !Number.isFinite(p[1])) return false;
      if (p[0] < -0.01 || p[0] > width + 0.01 || p[1] < -0.01 || p[1] > height + 0.01) return false;
    }
    return P.isConvexQuad(corners) && P.quadArea(corners) >= minArea;
  }

  function clampOutputSize(value) {
    const n = Number(value);
    return CROP_OUTPUT_SIZES.includes(n) ? n : CROP_OUTPUT_SIZE;
  }

  function normalizeCrop(source, initial) {
    const width = source.width;
    const height = source.height;
    const maxSide = Math.min(width, height);
    const minSide = Math.min(maxSide, Math.max(8, Math.round(maxSide * 0.05)));
    const minArea = minSide * minSide;
    // New references open in free transform mode with a centered square quad.
    // Legacy crop data ({sx,sy,size} without mode) opens in square mode.
    const mode = initial ? (initial.mode === 'free' ? 'free' : 'square') : 'free';
    const base = initial || defaultCrop(source);
    const size = clamp(Number(base.size) || maxSide, minSide, maxSide);
    const sx = clamp(Number(base.sx) || 0, 0, width - size);
    const sy = clamp(Number(base.sy) || 0, 0, height - size);
    let corners = cornersFromSquare(sx, sy, size);
    if (initial && initial.mode === 'free' && Array.isArray(initial.corners) && initial.corners.length === 4) {
      const candidate = clampCornersToImage(
        initial.corners.map((p) => (Array.isArray(p) ? [Number(p[0]), Number(p[1])] : [NaN, NaN])),
        width,
        height
      );
      if (validFreeQuad(candidate, width, height, minArea)) corners = candidate;
    }
    const requestedOutput = initial && initial.outputSize !== undefined ? initial.outputSize : state.cropOutputSize;
    const outputSize = clampOutputSize(requestedOutput);
    return { mode, sx, sy, size, corners, minSide, maxSide, minArea, outputSize };
  }

  function resetCropApplyButton() {
    const free = !!(state.crop && state.crop.mode === 'free');
    ui['crop-apply'].disabled = false;
    ui['crop-apply'].innerHTML = free ? CROP_APPLY_FREE_HTML : CROP_APPLY_HTML;
  }

  function buildCropSampler(source) {
    const cap = 2048;
    const maxDim = Math.max(source.width, source.height);
    const ratio = Math.min(1, cap / maxDim);
    const sw = Math.max(1, Math.round(source.width * ratio));
    const sh = Math.max(1, Math.round(source.height * ratio));
    const canvas = document.createElement('canvas');
    canvas.width = sw;
    canvas.height = sh;
    const ctx = canvas.getContext('2d', { willReadFrequently: true });
    if (!ctx) throw new Error('Canvas not available.');
    ctx.imageSmoothingEnabled = true;
    ctx.imageSmoothingQuality = 'high';
    ctx.fillStyle = '#808080';
    ctx.fillRect(0, 0, sw, sh);
    ctx.drawImage(source.image, 0, 0, sw, sh);
    const data = ctx.getImageData(0, 0, sw, sh).data;
    return {
      canvas,
      sw,
      sh,
      scaleX: sw / source.width,
      scaleY: sh / source.height,
      data,
    };
  }

  function applyCropModeUI(c) {
    const free = c.mode === 'free';
    for (const btn of ui['crop-mode-tabs'].querySelectorAll('[data-crop-mode]')) {
      const on = btn.dataset.cropMode === c.mode;
      btn.classList.toggle('active', on);
      btn.setAttribute('aria-selected', on ? 'true' : 'false');
    }
    ui['crop-title'].textContent = free ? 'Transform reference' : 'Crop to square';
    ui['crop-help'].textContent = free ? CROP_HELP_FREE : CROP_HELP_SQUARE;
    ui['crop-note'].innerHTML = free ? CROP_NOTE_FREE : CROP_NOTE_SQUARE;
    ui['crop-square-size-field'].hidden = free;
    ui['crop-quick-square'].hidden = free;
    ui['crop-quick-free'].hidden = !free;
    ui['crop-canvas'].setAttribute(
      'aria-label',
      free
        ? 'Free transform crop editor. Drag the four corners to match a surface in perspective, drag inside to move, scroll to scale, and use number keys 1 to 4 to select a corner.'
        : 'Square crop editor. Drag the square to move it, drag a corner or use the Crop size slider to resize, and use arrow keys to nudge it.'
    );
  }

  function openCropEditor(source, initialCrop) {
    if (!source || !source.image) return;
    closeCropEditor(false);
    const normalized = normalizeCrop(source, initialCrop);
    const sampler = buildCropSampler(source);
    const dialog = ui['crop-dialog'];
    if (dialog.open) dialog.close();
    state.crop = {
      source,
      width: source.width,
      height: source.height,
      mode: normalized.mode,
      corners: normalized.corners,
      sx: normalized.sx,
      sy: normalized.sy,
      size: normalized.size,
      minSide: normalized.minSide,
      maxSide: normalized.maxSide,
      minArea: normalized.minArea,
      outputSize: normalized.outputSize,
      tilePreview: !!state.cropTilePreview,
      selectedCorner: -1,
      drag: null,
      view: { cssW: 1, cssH: 1, dpr: 1 },
      sampler,
      previewScratch: null,
      previewRaf: 0,
    };
    state.cropOutputSize = normalized.outputSize;
    resetCropApplyButton();
    applyCropModeUI(state.crop);
    updateCropUI();
    dialog.showModal();
    requestAnimationFrame(() => {
      if (!state.crop || state.crop.source !== source) return;
      resizeCropCanvas();
      drawCrop();
      renderCropPreview(state.crop);
      ui['crop-canvas'].focus({ preventScroll: true });
    });
  }

  function closeCropEditor(applied) {
    const c = state.crop;
    if (c && c.previewRaf) {
      cancelAnimationFrame(c.previewRaf);
      c.previewRaf = 0;
    }
    state.crop = null;
    ui['crop-canvas'].classList.remove('dragging');
    ui['crop-canvas'].style.cursor = '';
    if (ui['crop-dialog'].open) ui['crop-dialog'].close();
    resetCropApplyButton();
    if (!applied && c && c.source !== state.referenceSource) {
      URL.revokeObjectURL(c.source.url);
    }
  }

  function editCrop() {
    if (!state.referenceSource || !state.referenceCrop) return;
    openCropEditor(state.referenceSource, state.referenceCrop);
  }

  function cropLayout(c) {
    const pad = 14;
    const availW = Math.max(1, c.view.cssW - pad * 2);
    const availH = Math.max(1, c.view.cssH - pad * 2);
    const scale = Math.min(availW / c.width, availH / c.height);
    const dw = c.width * scale;
    const dh = c.height * scale;
    return {
      scale,
      ox: (c.view.cssW - dw) / 2,
      oy: (c.view.cssH - dh) / 2,
      dw,
      dh,
    };
  }

  function resizeCropCanvas() {
    const c = state.crop;
    if (!c) return;
    const canvas = ui['crop-canvas'];
    const rect = canvas.getBoundingClientRect();
    const cssW = Math.max(1, Math.floor(rect.width));
    const cssH = Math.max(1, Math.floor(rect.height));
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    canvas.width = Math.max(1, Math.round(cssW * dpr));
    canvas.height = Math.max(1, Math.round(cssH * dpr));
    c.view = { cssW, cssH, dpr };
  }

  function updateCropUI() {
    const c = state.crop;
    if (!c) return;
    const free = c.mode === 'free';
    const out = c.outputSize;
    for (const btn of ui['crop-output-tabs'].querySelectorAll('[data-crop-output]')) {
      const on = Number(btn.dataset.cropOutput) === out;
      btn.classList.toggle('active', on);
      btn.setAttribute('aria-selected', on ? 'true' : 'false');
    }
    ui['crop-tile-toggle'].classList.toggle('active', !!c.tilePreview);
    ui['crop-tile-toggle'].setAttribute('aria-pressed', c.tilePreview ? 'true' : 'false');
    if (free) {
      const P = window.CrummyMaterialsPerspective;
      const avg = P ? Math.sqrt(P.quadArea(c.corners)) : 0;
      ui['crop-source-info'].textContent = `Source ${c.width} × ${c.height} px · quad ~${avg.toFixed(0)} px`;
      ui['crop-output-info'].textContent = `Transformed reference · ${out} × ${out} PNG`;
    } else {
      const sizePx = Math.round(c.size);
      ui['crop-size-value'].textContent = `${sizePx} × ${sizePx} px`;
      const slider = ui['crop-size'];
      const minPct = Math.min(100, (c.minSide / c.maxSide) * 100);
      slider.min = String(minPct);
      slider.max = '100';
      slider.step = '0.1';
      slider.value = String(clamp((c.size / c.maxSide) * 100, minPct, 100));
      ui['crop-source-info'].textContent = `Source ${c.width} × ${c.height} px`;
      ui['crop-output-info'].textContent = `Square reference · ${out} × ${out} PNG`;
    }
  }

  function effectiveCropCorners(c) {
    if (c.mode === 'square') return cornersFromSquare(c.sx, c.sy, c.size);
    return c.corners;
  }

  function renderCropPreview(c) {
    const canvas = ui['crop-preview-canvas'];
    if (!canvas) return;
    const size = CROP_PREVIEW_SIZE;
    if (canvas.width !== size || canvas.height !== size) {
      canvas.width = size;
      canvas.height = size;
    }
    const ctx = canvas.getContext('2d');
    const P = window.CrummyMaterialsPerspective;
    if (!ctx || !P) return;
    if (!c.previewScratch) {
      c.previewScratch = document.createElement('canvas');
      c.previewScratch.width = size;
      c.previewScratch.height = size;
    }
    const scratch = c.previewScratch;
    const sctx = scratch.getContext('2d');
    if (!sctx) return;
    P.renderWarp(sctx, c.sampler, effectiveCropCorners(c), size, size, 1);
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.clearRect(0, 0, size, size);
    ctx.imageSmoothingEnabled = true;
    ctx.imageSmoothingQuality = 'high';
    if (c.tilePreview) {
      const half = size / 2;
      for (const [dx, dy] of [[0, 0], [half, 0], [0, half], [half, half]]) {
        ctx.drawImage(scratch, 0, 0, size, size, dx, dy, half, half);
      }
    } else {
      ctx.drawImage(scratch, 0, 0, size, size, 0, 0, size, size);
    }
    canvas.setAttribute(
      'aria-label',
      c.tilePreview ? 'Corrected crop preview, tiled 2 by 2' : 'Corrected crop preview'
    );
  }

  function scheduleCropPreview() {
    const c = state.crop;
    if (!c || c.previewRaf) return;
    c.previewRaf = requestAnimationFrame(() => {
      c.previewRaf = 0;
      if (state.crop === c) renderCropPreview(c);
    });
  }

  function drawFreeCrop(c, ctx, L) {
    const P = window.CrummyMaterialsPerspective;
    const corners = c.corners;
    const pts = corners.map(([x, y]) => [L.ox + x * L.scale, L.oy + y * L.scale]);

    // Dim the area outside the quad, then redraw the quad at full brightness.
    ctx.fillStyle = 'rgba(5, 7, 10, 0.68)';
    ctx.fillRect(L.ox, L.oy, L.dw, L.dh);
    ctx.save();
    ctx.beginPath();
    ctx.moveTo(pts[0][0], pts[0][1]);
    for (let i = 1; i < 4; i++) ctx.lineTo(pts[i][0], pts[i][1]);
    ctx.closePath();
    ctx.clip();
    ctx.imageSmoothingEnabled = true;
    ctx.imageSmoothingQuality = 'high';
    ctx.drawImage(c.sampler.canvas, L.ox, L.oy, L.dw, L.dh);
    ctx.restore();

    // Perspective rule-of-thirds guides (images of lines under the homography).
    const H = P ? P.homographyFromUnitSquare(corners) : null;
    if (H) {
      ctx.save();
      ctx.strokeStyle = 'rgba(255, 255, 255, 0.3)';
      ctx.lineWidth = 1;
      ctx.beginPath();
      for (const t of [1 / 3, 2 / 3]) {
        const v0 = P.project(H, t, 0);
        const v1 = P.project(H, t, 1);
        const h0 = P.project(H, 0, t);
        const h1 = P.project(H, 1, t);
        if (v0 && v1) {
          ctx.moveTo(L.ox + v0[0] * L.scale, L.oy + v0[1] * L.scale);
          ctx.lineTo(L.ox + v1[0] * L.scale, L.oy + v1[1] * L.scale);
        }
        if (h0 && h1) {
          ctx.moveTo(L.ox + h0[0] * L.scale, L.oy + h0[1] * L.scale);
          ctx.lineTo(L.ox + h1[0] * L.scale, L.oy + h1[1] * L.scale);
        }
      }
      ctx.stroke();
      ctx.restore();
    }

    // Quad frame.
    ctx.save();
    ctx.strokeStyle = '#ff9a62';
    ctx.lineWidth = 2;
    ctx.shadowColor = 'rgba(255, 123, 77, 0.55)';
    ctx.shadowBlur = 14;
    ctx.beginPath();
    ctx.moveTo(pts[0][0], pts[0][1]);
    for (let i = 1; i < 4; i++) ctx.lineTo(pts[i][0], pts[i][1]);
    ctx.closePath();
    ctx.stroke();
    ctx.restore();

    // Corner handles.
    for (let i = 0; i < 4; i++) {
      const [hx, hy] = pts[i];
      const selected = i === c.selectedCorner;
      const active = c.drag && c.drag.type === 'corner' && c.drag.index === i;
      const radius = active ? 8 : selected ? 7 : 6;
      ctx.save();
      if (selected || active) {
        ctx.beginPath();
        ctx.arc(hx, hy, radius + 5, 0, Math.PI * 2);
        ctx.strokeStyle = 'rgba(255, 180, 107, 0.85)';
        ctx.lineWidth = 2;
        ctx.stroke();
      }
      ctx.beginPath();
      ctx.arc(hx, hy, radius, 0, Math.PI * 2);
      ctx.fillStyle = active ? '#ffd2a8' : '#ffb46b';
      ctx.fill();
      ctx.strokeStyle = 'rgba(18, 12, 8, 0.9)';
      ctx.lineWidth = 1.5;
      ctx.stroke();
      ctx.restore();
    }

    if (c.drag && c.drag.type === 'corner' && c.drag.index >= 0) {
      drawCropLoupe(c, ctx, L, corners[c.drag.index]);
    }
  }

  function drawCropLoupe(c, ctx, L, corner) {
    const radius = Math.min(54, Math.max(38, c.view.cssW * 0.09));
    const cx = c.view.cssW - radius - 14;
    const cy = radius + 14;
    const zoom = 2.5;
    const k = (L.scale * zoom) / c.sampler.scaleX;
    ctx.save();
    ctx.beginPath();
    ctx.arc(cx, cy, radius, 0, Math.PI * 2);
    ctx.clip();
    ctx.fillStyle = '#111418';
    ctx.fillRect(cx - radius, cy - radius, radius * 2, radius * 2);
    ctx.translate(cx, cy);
    ctx.scale(k, k);
    ctx.imageSmoothingEnabled = true;
    ctx.drawImage(
      c.sampler.canvas,
      -(corner[0] * c.sampler.scaleX),
      -(corner[1] * c.sampler.scaleY)
    );
    ctx.restore();
    ctx.save();
    ctx.beginPath();
    ctx.arc(cx, cy, radius, 0, Math.PI * 2);
    ctx.strokeStyle = 'rgba(255, 180, 107, 0.9)';
    ctx.lineWidth = 2;
    ctx.stroke();
    ctx.strokeStyle = 'rgba(255, 255, 255, 0.7)';
    ctx.lineWidth = 1;
    ctx.beginPath();
    ctx.moveTo(cx - radius, cy);
    ctx.lineTo(cx + radius, cy);
    ctx.moveTo(cx, cy - radius);
    ctx.lineTo(cx, cy + radius);
    ctx.stroke();
    ctx.restore();
  }

  function drawCrop() {
    const c = state.crop;
    if (!c) return;
    const canvas = ui['crop-canvas'];
    const ctx = canvas.getContext('2d');
    if (!ctx) return;
    const { dpr, cssW, cssH } = c.view;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, cssW, cssH);
    ctx.fillStyle = '#090b0e';
    ctx.fillRect(0, 0, cssW, cssH);

    const L = cropLayout(c);
    ctx.imageSmoothingEnabled = true;
    ctx.imageSmoothingQuality = 'high';
    ctx.drawImage(c.sampler.canvas, L.ox, L.oy, L.dw, L.dh);

    if (c.mode === 'free') {
      drawFreeCrop(c, ctx, L);
      return;
    }

    const x = L.ox + c.sx * L.scale;
    const y = L.oy + c.sy * L.scale;
    const s = c.size * L.scale;

    // Dim everything outside the square crop.
    ctx.fillStyle = 'rgba(5, 7, 10, 0.68)';
    ctx.fillRect(L.ox, L.oy, L.dw, Math.max(0, y - L.oy));
    ctx.fillRect(L.ox, y + s, L.dw, Math.max(0, L.oy + L.dh - (y + s)));
    ctx.fillRect(L.ox, y, Math.max(0, x - L.ox), s);
    ctx.fillRect(x + s, y, Math.max(0, L.ox + L.dw - (x + s)), s);

    // Rule-of-thirds guides.
    ctx.strokeStyle = 'rgba(255, 255, 255, 0.3)';
    ctx.lineWidth = 1;
    ctx.beginPath();
    for (let i = 1; i <= 2; i++) {
      const gx = x + (s * i) / 3;
      const gy = y + (s * i) / 3;
      ctx.moveTo(gx, y);
      ctx.lineTo(gx, y + s);
      ctx.moveTo(x, gy);
      ctx.lineTo(x + s, gy);
    }
    ctx.stroke();

    // Crop frame.
    ctx.save();
    ctx.strokeStyle = '#ff9a62';
    ctx.lineWidth = 2;
    ctx.shadowColor = 'rgba(255, 123, 77, 0.55)';
    ctx.shadowBlur = 14;
    ctx.strokeRect(x, y, s, s);
    ctx.restore();

    // Corner handles.
    const hs = 9;
    ctx.fillStyle = '#ffb46b';
    ctx.strokeStyle = 'rgba(18, 12, 8, 0.9)';
    ctx.lineWidth = 1.5;
    for (const [hx, hy] of [[x, y], [x + s, y], [x + s, y + s], [x, y + s]]) {
      ctx.beginPath();
      ctx.rect(hx - hs / 2, hy - hs / 2, hs, hs);
      ctx.fill();
      ctx.stroke();
    }
  }

  // ------------------------------------------------- free quad manipulation

  function centroidOf(corners) {
    let cx = 0;
    let cy = 0;
    for (const [x, y] of corners) {
      cx += x;
      cy += y;
    }
    return [cx / 4, cy / 4];
  }

  function translateFreeQuad(c, dx, dy) {
    let minX = Infinity;
    let maxX = -Infinity;
    let minY = Infinity;
    let maxY = -Infinity;
    for (const [x, y] of c.corners) {
      if (x < minX) minX = x;
      if (x > maxX) maxX = x;
      if (y < minY) minY = y;
      if (y > maxY) maxY = y;
    }
    const cdx = clamp(dx, -minX, c.width - maxX);
    const cdy = clamp(dy, -minY, c.height - maxY);
    if (!cdx && !cdy) return false;
    c.corners = c.corners.map(([x, y]) => [x + cdx, y + cdy]);
    return true;
  }

  function scaleFreeQuad(c, factor) {
    const P = window.CrummyMaterialsPerspective;
    if (!P) return false;
    let f = Number(factor);
    if (!Number.isFinite(f) || f <= 0) return false;
    const center = centroidOf(c.corners);
    if (f > 1) {
      let maxFactor = Infinity;
      for (const [x, y] of c.corners) {
        const dx = x - center[0];
        const dy = y - center[1];
        if (dx > 1e-9) maxFactor = Math.min(maxFactor, (c.width - center[0]) / dx);
        else if (dx < -1e-9) maxFactor = Math.min(maxFactor, -center[0] / dx);
        if (dy > 1e-9) maxFactor = Math.min(maxFactor, (c.height - center[1]) / dy);
        else if (dy < -1e-9) maxFactor = Math.min(maxFactor, -center[1] / dy);
      }
      if (Number.isFinite(maxFactor)) f = Math.min(f, maxFactor);
    } else {
      const area = P.quadArea(c.corners);
      const minFactor = Math.sqrt(c.minArea / Math.max(area, 1e-9));
      if (f < minFactor) f = minFactor;
    }
    if (!Number.isFinite(f) || Math.abs(f - 1) < 1e-5) return false;
    const candidate = clampCornersToImage(
      c.corners.map(([x, y]) => [
        center[0] + (x - center[0]) * f,
        center[1] + (y - center[1]) * f,
      ]),
      c.width,
      c.height
    );
    if (!validFreeQuad(candidate, c.width, c.height, c.minArea)) return false;
    c.corners = candidate;
    return true;
  }

  function centerFreeCrop() {
    const c = state.crop;
    if (!c || c.mode !== 'free') return;
    let minX = Infinity;
    let maxX = -Infinity;
    let minY = Infinity;
    let maxY = -Infinity;
    for (const [x, y] of c.corners) {
      if (x < minX) minX = x;
      if (x > maxX) maxX = x;
      if (y < minY) minY = y;
      if (y > maxY) maxY = y;
    }
    translateFreeQuad(c, c.width / 2 - (minX + maxX) / 2, c.height / 2 - (minY + maxY) / 2);
    updateCropUI();
    drawCrop();
    scheduleCropPreview();
  }

  function fullFreeCrop() {
    const c = state.crop;
    if (!c || c.mode !== 'free') return;
    c.corners = [[0, 0], [c.width, 0], [c.width, c.height], [0, c.height]];
    c.selectedCorner = -1;
    c.drag = null;
    updateCropUI();
    drawCrop();
    scheduleCropPreview();
  }

  function resetFreeCrop() {
    const c = state.crop;
    if (!c || c.mode !== 'free') return;
    const base = defaultCrop(c);
    c.corners = cornersFromSquare(base.sx, base.sy, base.size);
    c.selectedCorner = -1;
    c.drag = null;
    updateCropUI();
    drawCrop();
    scheduleCropPreview();
  }

  function squareFromCorners(corners, c) {
    let minX = Infinity;
    let maxX = -Infinity;
    let minY = Infinity;
    let maxY = -Infinity;
    for (const [x, y] of corners) {
      if (x < minX) minX = x;
      if (x > maxX) maxX = x;
      if (y < minY) minY = y;
      if (y > maxY) maxY = y;
    }
    const cx = (minX + maxX) / 2;
    const cy = (minY + maxY) / 2;
    const size = clamp(Math.max(maxX - minX, maxY - minY), c.minSide, c.maxSide);
    return {
      size,
      sx: clamp(cx - size / 2, 0, c.width - size),
      sy: clamp(cy - size / 2, 0, c.height - size),
    };
  }

  function setCropMode(mode) {
    const c = state.crop;
    if (!c || (mode !== 'free' && mode !== 'square') || c.mode === mode) return;
    if (mode === 'square') {
      const sq = squareFromCorners(c.corners, c);
      c.sx = sq.sx;
      c.sy = sq.sy;
      c.size = sq.size;
    } else {
      c.corners = cornersFromSquare(c.sx, c.sy, c.size);
    }
    c.mode = mode;
    c.drag = null;
    c.selectedCorner = -1;
    ui['crop-canvas'].style.cursor = '';
    applyCropModeUI(c);
    resetCropApplyButton();
    updateCropUI();
    drawCrop();
    scheduleCropPreview();
  }

  function setCropOutputSize(size) {
    const n = Number(size);
    if (!CROP_OUTPUT_SIZES.includes(n)) return;
    state.cropOutputSize = n;
    const c = state.crop;
    if (!c) return;
    c.outputSize = n;
    updateCropUI();
    scheduleCropPreview();
  }

  function toggleCropTilePreview() {
    const c = state.crop;
    if (!c) return;
    c.tilePreview = !c.tilePreview;
    state.cropTilePreview = c.tilePreview;
    updateCropUI();
    scheduleCropPreview();
  }

  // ---------------------------------------------------- square manipulation

  function cropPointer(e) {
    const rect = ui['crop-canvas'].getBoundingClientRect();
    return { x: e.clientX - rect.left, y: e.clientY - rect.top };
  }

  function cropHandleAt(c, pos) {
    const L = cropLayout(c);
    const x = L.ox + c.sx * L.scale;
    const y = L.oy + c.sy * L.scale;
    const s = c.size * L.scale;
    const corners = [
      ['nw', x, y],
      ['ne', x + s, y],
      ['se', x + s, y + s],
      ['sw', x, y + s],
    ];
    for (const [name, cx, cy] of corners) {
      if (Math.abs(pos.x - cx) <= 16 && Math.abs(pos.y - cy) <= 16) return name;
    }
    return null;
  }

  function freeCornerAt(c, pos, L) {
    for (let i = 0; i < 4; i++) {
      const p = c.corners[i];
      const sx = L.ox + p[0] * L.scale;
      const sy = L.oy + p[1] * L.scale;
      if (Math.hypot(pos.x - sx, pos.y - sy) <= 18) return i;
    }
    return -1;
  }

  function pointInQuad2D(corners, x, y) {
    let sign = 0;
    for (let i = 0; i < 4; i++) {
      const a = corners[i];
      const b = corners[(i + 1) % 4];
      const cross = (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0]);
      if (Math.abs(cross) < 1e-9) return true;
      const current = cross > 0 ? 1 : -1;
      if (sign === 0) sign = current;
      else if (current !== sign) return false;
    }
    return true;
  }

  function resizeCropAroundCenter(c, newSize) {
    const size = clamp(newSize, c.minSide, c.maxSide);
    const cx = c.sx + c.size / 2;
    const cy = c.sy + c.size / 2;
    c.size = size;
    c.sx = clamp(cx - size / 2, 0, c.width - size);
    c.sy = clamp(cy - size / 2, 0, c.height - size);
  }

  function centerCrop() {
    const c = state.crop;
    if (!c || c.mode !== 'square') return;
    c.sx = clamp((c.width - c.size) / 2, 0, c.width - c.size);
    c.sy = clamp((c.height - c.size) / 2, 0, c.height - c.size);
    updateCropUI();
    drawCrop();
    scheduleCropPreview();
  }

  function maxCrop() {
    const c = state.crop;
    if (!c || c.mode !== 'square') return;
    c.size = c.maxSide;
    c.sx = (c.width - c.size) / 2;
    c.sy = (c.height - c.size) / 2;
    updateCropUI();
    drawCrop();
    scheduleCropPreview();
  }

  // ------------------------------------------------------------- pointer/KB

  function onCropPointerDown(e) {
    const c = state.crop;
    if (!c) return;
    if (e.pointerType === 'mouse' && e.button !== 0) return;
    const canvas = ui['crop-canvas'];
    const pos = cropPointer(e);
    const L = cropLayout(c);
    const inImage = pos.x >= L.ox && pos.x <= L.ox + L.dw && pos.y >= L.oy && pos.y <= L.oy + L.dh;
    if (!inImage) return;
    e.preventDefault();
    canvas.focus({ preventScroll: true });

    if (c.mode === 'free') {
      const srcX = (pos.x - L.ox) / L.scale;
      const srcY = (pos.y - L.oy) / L.scale;
      const cornerIndex = freeCornerAt(c, pos, L);
      if (cornerIndex >= 0) {
        c.selectedCorner = cornerIndex;
        c.drag = {
          type: 'corner',
          index: cornerIndex,
          offsetX: c.corners[cornerIndex][0] - srcX,
          offsetY: c.corners[cornerIndex][1] - srcY,
        };
        canvas.style.cursor = 'grabbing';
      } else if (pointInQuad2D(c.corners, srcX, srcY)) {
        c.selectedCorner = -1;
        c.drag = {
          type: 'move',
          startClientX: e.clientX,
          startClientY: e.clientY,
          startCorners: c.corners.map(([x, y]) => [x, y]),
        };
        canvas.style.cursor = 'grabbing';
      } else {
        c.selectedCorner = -1;
        c.drag = null;
        canvas.style.cursor = '';
        updateCropUI();
        drawCrop();
        return;
      }
      canvas.classList.add('dragging');
      try {
        canvas.setPointerCapture(e.pointerId);
      } catch (_) { /* ignore */ }
      updateCropUI();
      drawCrop();
      return;
    }

    const handle = cropHandleAt(c, pos);
    if (handle) {
      const anchorX = handle.includes('w') ? c.sx + c.size : c.sx;
      const anchorY = handle.includes('n') ? c.sy + c.size : c.sy;
      c.drag = { type: 'resize', handle, anchorX, anchorY };
      canvas.style.cursor = handle === 'nw' || handle === 'se' ? 'nwse-resize' : 'nesw-resize';
    } else {
      const x = L.ox + c.sx * L.scale;
      const y = L.oy + c.sy * L.scale;
      const s = c.size * L.scale;
      const inside = pos.x >= x && pos.x <= x + s && pos.y >= y && pos.y <= y + s;
      if (!inside) {
        // Clicking elsewhere on the image recenters the crop there, then drags it.
        c.sx = clamp((pos.x - L.ox) / L.scale - c.size / 2, 0, c.width - c.size);
        c.sy = clamp((pos.y - L.oy) / L.scale - c.size / 2, 0, c.height - c.size);
        updateCropUI();
        drawCrop();
        scheduleCropPreview();
      }
      c.drag = { type: 'move', startX: e.clientX, startY: e.clientY, startSx: c.sx, startSy: c.sy };
      canvas.style.cursor = 'grabbing';
    }
    canvas.classList.add('dragging');
    try {
      canvas.setPointerCapture(e.pointerId);
    } catch (_) { /* ignore */ }
  }

  function onCropPointerMove(e) {
    const c = state.crop;
    if (!c) return;
    const canvas = ui['crop-canvas'];
    const pos = cropPointer(e);
    const L = cropLayout(c);

    if (!c.drag) {
      const inImage = pos.x >= L.ox && pos.x <= L.ox + L.dw && pos.y >= L.oy && pos.y <= L.oy + L.dh;
      if (c.mode === 'free') {
        if (!inImage) {
          canvas.style.cursor = 'default';
          return;
        }
        const srcX = (pos.x - L.ox) / L.scale;
        const srcY = (pos.y - L.oy) / L.scale;
        if (freeCornerAt(c, pos, L) >= 0) canvas.style.cursor = 'crosshair';
        else if (pointInQuad2D(c.corners, srcX, srcY)) canvas.style.cursor = 'grab';
        else canvas.style.cursor = 'default';
        return;
      }
      const handle = cropHandleAt(c, pos);
      const x = L.ox + c.sx * L.scale;
      const y = L.oy + c.sy * L.scale;
      const s = c.size * L.scale;
      const inside = pos.x >= x && pos.x <= x + s && pos.y >= y && pos.y <= y + s;
      if (!inImage) canvas.style.cursor = 'default';
      else if (handle === 'nw' || handle === 'se') canvas.style.cursor = 'nwse-resize';
      else if (handle === 'ne' || handle === 'sw') canvas.style.cursor = 'nesw-resize';
      else if (inside) canvas.style.cursor = 'grab';
      else canvas.style.cursor = 'crosshair';
      return;
    }

    const drag = c.drag;
    if (c.mode === 'free') {
      if (drag.type === 'corner') {
        const srcX = (pos.x - L.ox) / L.scale + drag.offsetX;
        const srcY = (pos.y - L.oy) / L.scale + drag.offsetY;
        let x = clamp(srcX, 0, c.width);
        let y = clamp(srcY, 0, c.height);
        if (!e.altKey) {
          const snap = 8 / L.scale;
          const targetsX = [0, c.width];
          const targetsY = [0, c.height];
          for (let i = 0; i < 4; i++) {
            if (i === drag.index) continue;
            targetsX.push(c.corners[i][0]);
            targetsY.push(c.corners[i][1]);
          }
          let bestDist = snap + 1e-6;
          let best = null;
          for (const t of targetsX) {
            const d = Math.abs(x - t);
            if (d < bestDist) {
              bestDist = d;
              best = t;
            }
          }
          if (best !== null) x = clamp(best, 0, c.width);
          bestDist = snap + 1e-6;
          best = null;
          for (const t of targetsY) {
            const d = Math.abs(y - t);
            if (d < bestDist) {
              bestDist = d;
              best = t;
            }
          }
          if (best !== null) y = clamp(best, 0, c.height);
        }
        const candidate = c.corners.map((p, i) => (i === drag.index ? [x, y] : [p[0], p[1]]));
        // Reject folded / tiny quads by keeping the last valid shape.
        if (validFreeQuad(candidate, c.width, c.height, c.minArea)) c.corners = candidate;
      } else if (drag.type === 'move') {
        const dx = (e.clientX - drag.startClientX) / L.scale;
        const dy = (e.clientY - drag.startClientY) / L.scale;
        let minX = Infinity;
        let maxX = -Infinity;
        let minY = Infinity;
        let maxY = -Infinity;
        for (const [x, y] of drag.startCorners) {
          if (x < minX) minX = x;
          if (x > maxX) maxX = x;
          if (y < minY) minY = y;
          if (y > maxY) maxY = y;
        }
        const cdx = clamp(dx, -minX, c.width - maxX);
        const cdy = clamp(dy, -minY, c.height - maxY);
        c.corners = drag.startCorners.map(([x, y]) => [x + cdx, y + cdy]);
      }
      updateCropUI();
      drawCrop();
      scheduleCropPreview();
      return;
    }

    if (drag.type === 'move') {
      const dx = (e.clientX - drag.startX) / L.scale;
      const dy = (e.clientY - drag.startY) / L.scale;
      c.sx = clamp(drag.startSx + dx, 0, c.width - c.size);
      c.sy = clamp(drag.startSy + dy, 0, c.height - c.size);
    } else {
      const h = drag.handle;
      const px = (pos.x - L.ox) / L.scale;
      const py = (pos.y - L.oy) / L.scale;
      const dx = h.includes('w') ? drag.anchorX - px : px - drag.anchorX;
      const dy = h.includes('n') ? drag.anchorY - py : py - drag.anchorY;
      const maxW = h.includes('w') ? drag.anchorX : c.width - drag.anchorX;
      const maxH = h.includes('n') ? drag.anchorY : c.height - drag.anchorY;
      const maxAvail = Math.max(c.minSide, Math.min(maxW, maxH));
      const side = clamp(Math.max(dx, dy), c.minSide, maxAvail);
      c.size = side;
      c.sx = clamp(h.includes('w') ? drag.anchorX - side : drag.anchorX, 0, c.width - side);
      c.sy = clamp(h.includes('n') ? drag.anchorY - side : drag.anchorY, 0, c.height - side);
    }
    updateCropUI();
    drawCrop();
    scheduleCropPreview();
  }

  function endCropDrag(e) {
    const c = state.crop;
    if (!c || !c.drag) return;
    const canvas = ui['crop-canvas'];
    c.drag = null;
    canvas.classList.remove('dragging');
    canvas.style.cursor = '';
    if (e && e.pointerId !== undefined) {
      try {
        canvas.releasePointerCapture(e.pointerId);
      } catch (_) { /* ignore */ }
    }
    drawCrop();
    scheduleCropPreview();
  }

  function onCropWheel(e) {
    const c = state.crop;
    if (!c || c.mode !== 'free' || c.drag) return;
    e.preventDefault();
    const delta = clamp(Number(e.deltaY) || 0, -400, 400);
    const factor = Math.exp(-delta * 0.0014);
    if (scaleFreeQuad(c, factor)) {
      updateCropUI();
      drawCrop();
      scheduleCropPreview();
    }
  }

  function onCropKeyDown(e) {
    const c = state.crop;
    if (!c) return;
    const tag = (e.target && e.target.tagName) || '';
    if (tag === 'INPUT' || tag === 'BUTTON' || tag === 'TEXTAREA') return;

    if (c.mode === 'free') {
      const step = Math.max(1, Math.round(c.maxSide * (e.shiftKey ? 0.02 : 0.004)));
      let handled = true;
      if (e.key === 'Tab') {
        e.preventDefault();
        const dir = e.shiftKey ? -1 : 1;
        c.selectedCorner = c.selectedCorner < 0
          ? (dir > 0 ? 0 : 3)
          : (c.selectedCorner + dir + 4) % 4;
        updateCropUI();
        drawCrop();
        return;
      }
      if (e.key >= '1' && e.key <= '4') {
        c.selectedCorner = Number(e.key) - 1;
        updateCropUI();
        drawCrop();
        e.preventDefault();
        return;
      }
      const dx = e.key === 'ArrowLeft' ? -step : e.key === 'ArrowRight' ? step : 0;
      const dy = e.key === 'ArrowUp' ? -step : e.key === 'ArrowDown' ? step : 0;
      if (dx || dy) {
        if (c.selectedCorner >= 0) {
          const candidate = c.corners.map((p, i) => (
            i === c.selectedCorner
              ? [clamp(p[0] + dx, 0, c.width), clamp(p[1] + dy, 0, c.height)]
              : [p[0], p[1]]
          ));
          if (validFreeQuad(candidate, c.width, c.height, c.minArea)) c.corners = candidate;
        } else {
          translateFreeQuad(c, dx, dy);
        }
      } else if (e.key === '+' || e.key === '=') {
        scaleFreeQuad(c, 1.06);
      } else if (e.key === '-' || e.key === '_') {
        scaleFreeQuad(c, 1 / 1.06);
      } else {
        handled = false;
      }
      if (handled) {
        e.preventDefault();
        updateCropUI();
        drawCrop();
        scheduleCropPreview();
      }
      return;
    }

    const step = Math.max(1, Math.round(c.maxSide * (e.shiftKey ? 0.05 : 0.01)));
    let handled = true;
    if (e.key === 'ArrowLeft') c.sx = clamp(c.sx - step, 0, c.width - c.size);
    else if (e.key === 'ArrowRight') c.sx = clamp(c.sx + step, 0, c.width - c.size);
    else if (e.key === 'ArrowUp') c.sy = clamp(c.sy - step, 0, c.height - c.size);
    else if (e.key === 'ArrowDown') c.sy = clamp(c.sy + step, 0, c.height - c.size);
    else if (e.key === '+' || e.key === '=' || e.key === '-') {
      const delta = Math.max(1, Math.round(c.maxSide * 0.05)) * (e.key === '-' ? -1 : 1);
      resizeCropAroundCenter(c, c.size + delta);
    } else {
      handled = false;
    }
    if (handled) {
      e.preventDefault();
      updateCropUI();
      drawCrop();
      scheduleCropPreview();
    }
  }

  // --------------------------------------------------------------- export

  function cropToPngFile(c) {
    return new Promise((resolve, reject) => {
      const out = document.createElement('canvas');
      out.width = c.outputSize;
      out.height = c.outputSize;
      const ctx = out.getContext('2d');
      if (!ctx) {
        reject(new Error('Canvas not available.'));
        return;
      }
      const P = window.CrummyMaterialsPerspective;
      if (!P) {
        reject(new Error('Perspective transform is not available.'));
        return;
      }
      let cropMeta;
      if (c.mode === 'square') {
        const sx = clamp(Math.round(c.sx), 0, c.source.width - 1);
        const sy = clamp(Math.round(c.sy), 0, c.source.height - 1);
        const size = clamp(
          Math.round(c.size),
          1,
          Math.min(c.source.width - sx, c.source.height - sy)
        );
        ctx.fillStyle = '#808080';
        ctx.fillRect(0, 0, out.width, out.height);
        ctx.imageSmoothingEnabled = true;
        ctx.imageSmoothingQuality = 'high';
        ctx.drawImage(c.source.image, sx, sy, size, size, 0, 0, out.width, out.height);
        cropMeta = { mode: 'square', sx, sy, size, outputSize: c.outputSize };
      } else {
        const area = P.quadArea(c.corners);
        // Resize pass: warp the perspective crop once into a cached high-resolution
        // master (1024..2048), then let the 256/512/1024 size buttons resample it.
        const cacheSide = clamp(Math.ceil(Math.sqrt(area)), 1024, 2048);
        const cacheKey = JSON.stringify([c.source.url, c.corners.map(([x, y]) => [Math.round(x * 100) / 100, Math.round(y * 100) / 100])]);
        if (!state.freeWarpCache || state.freeWarpCache.key !== cacheKey) {
          const master = document.createElement('canvas');
          master.width = cacheSide;
          master.height = cacheSide;
          const mctx = master.getContext('2d');
          if (!mctx || !P.renderWarp(mctx, c.sampler, c.corners, cacheSide, cacheSide, 1)) {
            reject(new Error('Could not transform the crop.'));
            return;
          }
          state.freeWarpCache = { key: cacheKey, canvas: master };
        }
        ctx.imageSmoothingEnabled = true;
        ctx.imageSmoothingQuality = 'high';
        ctx.drawImage(state.freeWarpCache.canvas, 0, 0, out.width, out.height);
        cropMeta = {
          mode: 'free',
          corners: c.corners.map(([x, y]) => [
            Number(x.toFixed(2)),
            Number(y.toFixed(2)),
          ]),
          outputSize: c.outputSize,
        };
      }
      out.toBlob((blob) => {
        if (!blob) {
          reject(new Error('Could not export the reference crop.'));
          return;
        }
        const base = (c.source.name || 'reference').replace(/\.[^.]+$/, '') || 'reference';
        const suffix = c.mode === 'free' ? 'crop' : 'square';
        resolve({
          file: new File([blob], `${base}-${suffix}.png`, {
            type: 'image/png',
            lastModified: Date.now(),
          }),
          crop: cropMeta,
        });
      }, 'image/png');
    });
  }

  async function applyCrop() {
    const c = state.crop;
    if (!c || ui['crop-apply'].disabled) return;
    ui['crop-apply'].disabled = true;
    ui['crop-apply'].textContent = c.mode === 'free' ? 'Transforming…' : 'Cropping…';
    let result;
    try {
      result = await cropToPngFile(c);
    } catch (err) {
      ui['crop-apply'].disabled = false;
      ui['crop-apply'].innerHTML = c.mode === 'free' ? CROP_APPLY_FREE_HTML : CROP_APPLY_HTML;
      showFormError(
        err && err.message
          ? err.message
          : 'Could not crop that image. Try another PNG, JPG, or WebP.'
      );
      return;
    }
    if (state.crop !== c) return;

    const previousSource = state.referenceSource;
    const previousUrl = state.referenceUrl;
    const nextUrl = URL.createObjectURL(result.file);
    state.referenceSource = c.source;
    state.referenceCrop = result.crop;
    state.referenceFile = result.file;
    state.referenceUrl = nextUrl;
    state.cropOutputSize = c.outputSize;
    if (previousSource && previousSource !== c.source) URL.revokeObjectURL(previousSource.url);
    if (previousUrl) URL.revokeObjectURL(previousUrl);

    ui['reference-preview'].src = nextUrl;
    ui['reference-preview'].alt = c.mode === 'free'
      ? 'Transformed reference crop preview'
      : 'Square reference crop preview';
    ui['reference-name'].textContent = c.mode === 'free'
      ? `${c.source.name} · perspective crop → ${c.outputSize} × ${c.outputSize}`
      : `${c.source.name} · 1:1 crop → ${c.outputSize} × ${c.outputSize}`;
    ui['reference-name'].title = c.mode === 'free'
      ? `Transformed ${c.outputSize} × ${c.outputSize} px reference (source ${c.source.width} × ${c.source.height} px)`
      : `Square ${result.crop.size} × ${result.crop.size} px crop (source ${c.source.width} × ${c.source.height} px)`;
    ui['dropzone-empty'].hidden = true;
    ui['dropzone-preview'].hidden = false;
    if (isPhotoMaterialMode()) { state.photoPreviewMode = true; showPhotoPreviewView(); }
    closeCropEditor(true);
  }

  function bindControls() {
    document.addEventListener('studio:tool-changed', (e) => onStudioToolChanged(e.detail && e.detail.tool));
    // Prompt mode tabs
    ui['prompt-mode-tabs'].addEventListener('click', (e) => {
      const btn = e.target.closest('[data-prompt-mode]');
      if (btn) setPromptMode(btn.dataset.promptMode);
    });

    // Sample prompt chips
    SAMPLE_PROMPTS.forEach((text) => {
      const chip = el('button', 'chip', text);
      chip.type = 'button';
      chip.title = text;
      chip.addEventListener('click', () => {
        ui.prompt.value = text;
        setPromptMode('text');
        ui.prompt.focus();
      });
      ui['sample-chips'].appendChild(chip);
    });

    // Reference upload
    ui['reference-file'].addEventListener('change', () => {
      const file = ui['reference-file'].files && ui['reference-file'].files[0];
      if (file) handleReferenceFile(file);
    });
    ui['dropzone'].addEventListener('click', (e) => {
      if (e.target.closest('#clear-reference') || e.target.closest('#reference-edit')) return;
      ui['reference-file'].click();
    });
    ui['dropzone'].addEventListener('keydown', (e) => {
      if (e.target.closest('#clear-reference') || e.target.closest('#reference-edit')) return;
      if (e.key === 'Enter' || e.key === ' ') {
        e.preventDefault();
        ui['reference-file'].click();
      }
    });
    for (const type of ['dragenter', 'dragover']) {
      ui['dropzone'].addEventListener(type, (e) => {
        e.preventDefault();
        ui['dropzone'].classList.add('dragover');
      });
    }
    for (const type of ['dragleave', 'dragend', 'drop']) {
      ui['dropzone'].addEventListener(type, (e) => {
        e.preventDefault();
        ui['dropzone'].classList.remove('dragover');
      });
    }
    ui['dropzone'].addEventListener('drop', (e) => {
      const file = e.dataTransfer && e.dataTransfer.files ? e.dataTransfer.files[0] : null;
      if (file) handleReferenceFile(file);
    });
    ui['clear-reference'].addEventListener('click', (e) => {
      e.stopPropagation();
      clearReference();
    });
    ui['reference-edit'].addEventListener('click', (e) => {
      e.stopPropagation();
      editCrop();
    });

    // Reference crop editor
    ui['crop-close'].addEventListener('click', () => closeCropEditor(false));
    ui['crop-cancel'].addEventListener('click', () => closeCropEditor(false));
    ui['crop-apply'].addEventListener('click', applyCrop);
    ui['crop-mode-tabs'].addEventListener('click', (e) => {
      const btn = e.target.closest('[data-crop-mode]');
      if (btn) setCropMode(btn.dataset.cropMode);
    });
    ui['crop-output-tabs'].addEventListener('click', (e) => {
      const btn = e.target.closest('[data-crop-output]');
      if (btn) setCropOutputSize(Number(btn.dataset.cropOutput));
    });
    ui['crop-tile-toggle'].addEventListener('click', toggleCropTilePreview);
    ui['crop-center'].addEventListener('click', centerCrop);
    ui['crop-max'].addEventListener('click', maxCrop);
    ui['crop-free-center'].addEventListener('click', centerFreeCrop);
    ui['crop-free-full'].addEventListener('click', fullFreeCrop);
    ui['crop-free-reset'].addEventListener('click', resetFreeCrop);
    ui['crop-size'].addEventListener('input', () => {
      const c = state.crop;
      if (!c || c.mode !== 'square') return;
      const pct = Number(ui['crop-size'].value);
      if (!Number.isFinite(pct)) return;
      resizeCropAroundCenter(c, (c.maxSide * pct) / 100);
      updateCropUI();
      drawCrop();
      scheduleCropPreview();
    });
    ui['crop-dialog'].addEventListener('cancel', (e) => {
      e.preventDefault();
      closeCropEditor(false);
    });
    const cropCanvas = ui['crop-canvas'];
    cropCanvas.addEventListener('pointerdown', onCropPointerDown);
    cropCanvas.addEventListener('pointermove', onCropPointerMove);
    cropCanvas.addEventListener('pointerup', endCropDrag);
    cropCanvas.addEventListener('pointercancel', endCropDrag);
    cropCanvas.addEventListener('pointerleave', () => {
      if (state.crop && !state.crop.drag) cropCanvas.style.cursor = '';
    });
    cropCanvas.addEventListener('keydown', onCropKeyDown);
    cropCanvas.addEventListener('wheel', onCropWheel, { passive: false });
    window.addEventListener('resize', () => {
      if (!state.crop || !ui['crop-dialog'].open) return;
      resizeCropCanvas();
      drawCrop();
    });

    // Palette upload
    ui['palette-file'].addEventListener('change', () => {
      const file = ui['palette-file'].files && ui['palette-file'].files[0];
      if (file) handlePaletteFile(file);
    });
    ui['palette-drop'].addEventListener('click', (e) => {
      if (e.target.closest('#palette-remove')) return;
      ui['palette-file'].click();
    });
    ui['palette-drop'].addEventListener('keydown', (e) => {
      if (e.target.closest('#palette-remove')) return;
      if (e.key === 'Enter' || e.key === ' ') {
        e.preventDefault();
        ui['palette-file'].click();
      }
    });
    for (const type of ['dragenter', 'dragover']) {
      ui['palette-drop'].addEventListener(type, (e) => {
        e.preventDefault();
        ui['palette-drop'].classList.add('dragover');
      });
    }
    for (const type of ['dragleave', 'dragend', 'drop']) {
      ui['palette-drop'].addEventListener(type, (e) => {
        e.preventDefault();
        ui['palette-drop'].classList.remove('dragover');
      });
    }
    ui['palette-drop'].addEventListener('drop', (e) => {
      const file = e.dataTransfer && e.dataTransfer.files ? e.dataTransfer.files[0] : null;
      if (file) handlePaletteFile(file);
    });
    ui['palette-remove'].addEventListener('click', (e) => {
      e.stopPropagation();
      clearPalette();
    });
    ui['palette-scale'].addEventListener('input', onPaletteControlInput);
    ui['palette-strength'].addEventListener('input', onPaletteControlInput);
    ui['palette-pattern'].addEventListener('change', onPaletteControlInput);
    ui['palette-apply'].addEventListener('click', applyPaletteToMaterial);
    ui['palette-reset'].addEventListener('click', resetPaletteOnMaterial);

    // Negative prompt dirty tracking
    ui['negative-prompt'].addEventListener('input', () => {
      state.negativeDirty = true;
    });

    // Reference text guidance
    ui['reference-prompt'].addEventListener('input', updateGuidanceUI);
    ui['reference-strength'].addEventListener('input', updateGuidanceUI);

    // Mode tabs
    ui['mode-tabs'].addEventListener('click', (e) => {
      const btn = e.target.closest('[data-mode]');
      if (btn) setMode(btn.dataset.mode);
    });

    ui['generation-size-tabs'].addEventListener('click', (e) => {
      const btn = e.target.closest('[data-generation-size]');
      if (btn) setGenerationSize(Number(btn.dataset.generationSize));
    });
    // Output size (post-generation resize)
    ui['size-tabs'].addEventListener('click', (e) => {
      const btn = e.target.closest('[data-size]');
      if (btn) setSize(Number(btn.dataset.size));
    });

    // Guidance slider
    ui['guidance'].addEventListener('input', () => {
      ui['guidance-value'].textContent = Number(ui['guidance'].value).toFixed(1);
    });

    // Random seed
    ui['random-seed'].addEventListener('click', () => {
      ui.seed.value = String(Math.floor(Math.random() * 1000000));
    });

    // Submit
    ui['generate-btn'].addEventListener('click', submitJob);
    ui['generate-photo-btn'].addEventListener('click', submitJob);
    const presetLinked = new Set(['photo-seam', 'photo-band', 'photo-taper', 'photo-delight']);
    for (const id of PHOTO_SLIDER_IDS) {
      ui[id].addEventListener('input', () => {
        if (presetLinked.has(id)) markPhotoPresetCustom();
        updatePhotoSettingsLabels();
        updatePhotoOutputSummary();
        if (state.photoPreviewMode) schedulePhotoPreview();
      });
    }
    for (const id of ['photo-colorspace', 'photo-preserve-color', 'photo-align-seam']) {
      ui[id].addEventListener('change', () => {
        markPhotoPresetCustom();
        updatePhotoSettingsLabels();
        updatePhotoOutputSummary();
        if (state.photoPreviewMode) schedulePhotoPreview();
      });
    }
    ui['photo-seed'].addEventListener('input', () => {
      updatePhotoOutputSummary();
      if (state.photoPreviewMode) schedulePhotoPreview();
    });
    ui['photo-seed'].addEventListener('change', () => {
      ui['photo-seed'].value = String(photoSeed());
      updatePhotoOutputSummary();
      if (state.photoPreviewMode) schedulePhotoPreview(0);
    });
    ui['photo-seed-dice'].addEventListener('click', () => {
      ui['photo-seed'].value = String(Math.floor(Math.random() * 4294967296));
      updatePhotoOutputSummary();
      if (state.photoPreviewMode) schedulePhotoPreview(0);
    });
    ui['photo-preset'].addEventListener('change', () => applyPhotoPreset(ui['photo-preset'].value));
    ui['photo-auto-strength'].addEventListener('click', runPhotoAutoStrength);
    ui['photo-variants'].addEventListener('change', onPhotoVariantsChanged);
    ui['photo-reset-settings'].addEventListener('click', () => {
      setPhotoSettings(PHOTO_DEFAULT_SETTINGS);
      if (state.photoPreviewMode) schedulePhotoPreview(0);
    });
    ui['photo-tune-btn'].addEventListener('click', () => { if (isPhotoMaterialMode()) showPhotoPreviewView(true); });
    ui['photo-reapply-btn'].addEventListener('click', reapplyPhotoSettings);
    ui['photo-preview-back'].addEventListener('click', photoPreviewBack);
    ui['photo-preview-map'].addEventListener('change', () => { if (state.photoPreviewMode) schedulePhotoPreview(0); });
    ui['photo-preview-tile-toggle'].addEventListener('click', () => {
      const btn = ui['photo-preview-tile-toggle'];
      const on = btn.getAttribute('aria-pressed') !== 'true';
      btn.setAttribute('aria-pressed', on ? 'true' : 'false');
      btn.classList.toggle('active', on);
      btn.innerHTML = on ? '2 &times; 2' : '1 &times; 1';
      if (state.photoPreviewMode) schedulePhotoPreview(0);
    });
    for (const input of [ui.prompt, ui['negative-prompt']]) {
      input.addEventListener('keydown', (e) => {
        if ((e.ctrlKey || e.metaKey) && e.key === 'Enter') {
          e.preventDefault();
          submitJob();
        }
      });
    }

    // History
    ui['history-list'].addEventListener('click', (e) => {
      const item = e.target.closest('[data-job-id]');
      if (item) openJob(item.dataset.jobId);
    });
    ui['refresh-history'].addEventListener('click', refreshHistory);

    // Candidate grid
    ui['candidate-grid'].addEventListener('click', (e) => {
      const card = e.target.closest('.candidate-card');
      if (card) selectCandidate(Number(card.dataset.index));
    });

    // Map tabs + seam table rows
    ui['map-tabs'].addEventListener('click', (e) => {
      const btn = e.target.closest('[data-map]');
      if (btn) selectMap(btn.dataset.map);
    });
    ui['seam-table'].addEventListener('click', (e) => {
      const row = e.target.closest('[data-map]');
      if (row) selectMap(row.dataset.map);
    });

    // Tiling
    ui['tile-toggle'].addEventListener('click', toggleTiling);
    ui['map-tile'].addEventListener('click', toggleTiling);

    // Viewer mode tabs
    ui['viewer-mode-tabs'].addEventListener('click', (e) => {
      const btn = e.target.closest('[data-view]');
      if (btn) setView(btn.dataset.view);
    });

    // Point (unfiltered) texture sampling
    ui['filter-toggle'].addEventListener('click', () => setPointFilter(!state.pointFilter));

    // Viewer sliders
    ui['ctl-light'].addEventListener('input', () => {
      const v = Number(ui['ctl-light'].value);
      ui['ctl-light-val'].textContent = `${v > 0 ? '+' : ''}${v}°`;
      if (viewer) viewer.setControls({ lightDeg: v });
    });
    ui['ctl-height'].addEventListener('input', () => {
      const v = Number(ui['ctl-height'].value);
      ui['ctl-height-val'].textContent = `${v}%`;
      if (viewer) viewer.setControls({ relief: v / 100 });
    });
    ui['ctl-rough'].addEventListener('input', () => {
      const v = Number(ui['ctl-rough'].value);
      ui['ctl-rough-val'].textContent = `${v > 0 ? '+' : ''}${(v / 100).toFixed(2)}`;
      if (viewer) viewer.setControls({ rough: v / 100 });
    });

    // Resume polling promptly when the tab becomes visible again
    document.addEventListener('visibilitychange', () => {
      if (!document.hidden && state.activeJobId) {
        clearTimeout(state.pollTimer);
        pollJob(state.activeJobId);
      }
    });
  }

  // ------------------------------------------------------- WebGL PBR viewer

  const VERT_SRC = `#version 300 es
precision highp float;
layout(location = 0) in vec3 aPos;
layout(location = 1) in vec3 aNormal;
layout(location = 2) in vec3 aTangent;
layout(location = 3) in vec3 aBitangent;
layout(location = 4) in vec2 aUv;
uniform mat4 uProj;
uniform mat4 uView;
uniform sampler2D uHeight;
uniform float uRelief;
uniform float uDispScale;
out vec3 vWorldPos;
out vec3 vNormal;
out vec3 vTangent;
out vec3 vBitangent;
out vec2 vUv;
void main() {
  float h = texture(uHeight, aUv).r - 0.5;
  vec3 pos = aPos + normalize(aNormal) * h * uRelief * uDispScale;
  vWorldPos = pos;
  vNormal = aNormal;
  vTangent = aTangent;
  vBitangent = aBitangent;
  vUv = aUv;
  gl_Position = uProj * uView * vec4(pos, 1.0);
}`;

  const FRAG_SRC = `#version 300 es
precision highp float;
in vec3 vWorldPos;
in vec3 vNormal;
in vec3 vTangent;
in vec3 vBitangent;
in vec2 vUv;
uniform sampler2D uBaseColor;
uniform sampler2D uNormal;
uniform sampler2D uRoughness;
uniform sampler2D uMetallic;
uniform sampler2D uAO;
uniform vec3 uCamPos;
uniform vec3 uLightDir;
uniform float uRoughBias;
out vec4 outColor;

const float PI = 3.141592653589793;

vec3 fresnelSchlickRoughness(float cosTheta, vec3 F0, float roughness) {
  return F0 + (max(vec3(1.0 - roughness), F0) - F0) * pow(clamp(1.0 - cosTheta, 0.0, 1.0), 5.0);
}

vec3 directLight(vec3 N, vec3 V, vec3 L, vec3 radiance, vec3 albedo, float metal, float rough, vec3 F0) {
  float NdotL = max(dot(N, L), 0.0);
  if (NdotL <= 0.0) return vec3(0.0);
  float NdotV = max(dot(N, V), 1e-4);
  vec3 H = normalize(V + L);
  float NdotH = max(dot(N, H), 0.0);
  float HdotV = max(dot(H, V), 0.0);
  float a = rough * rough;
  float a2 = a * a;
  float d = NdotH * NdotH * (a2 - 1.0) + 1.0;
  float D = a2 / (PI * d * d + 1e-6);
  float r = rough + 1.0;
  float k = (r * r) / 8.0;
  float G = (NdotV / (NdotV * (1.0 - k) + k)) * (NdotL / (NdotL * (1.0 - k) + k));
  vec3 F = F0 + (1.0 - F0) * pow(clamp(1.0 - HdotV, 0.0, 1.0), 5.0);
  vec3 spec = D * G * F / (4.0 * NdotV * NdotL + 1e-4);
  vec3 kD = (1.0 - F) * (1.0 - metal);
  return (kD * albedo / PI + spec) * radiance * NdotL;
}

vec3 envColor(vec3 d, float rough) {
  float t = clamp(d.y * 0.5 + 0.5, 0.0, 1.0);
  vec3 sky = mix(vec3(0.42, 0.47, 0.56), vec3(1.05, 1.08, 1.14), smoothstep(0.46, 1.0, t));
  vec3 gnd = mix(vec3(0.07, 0.065, 0.06), vec3(0.30, 0.27, 0.24), smoothstep(0.0, 0.48, t));
  vec3 col = mix(gnd, sky, smoothstep(0.44, 0.54, t));
  vec3 kd = normalize(uLightDir);
  float sharp = mix(110.0, 2.0, rough);
  col += vec3(1.0, 0.94, 0.85) * pow(max(dot(d, kd), 0.0), sharp) * mix(16.0, 0.25, sqrt(rough)) * 0.42;
  vec3 rd = normalize(vec3(-kd.x, 0.3, -kd.z));
  col += vec3(0.42, 0.58, 0.95) * pow(max(dot(d, rd), 0.0), mix(26.0, 2.0, rough)) * mix(2.4, 0.12, sqrt(rough)) * 0.55;
  float band = exp(-pow((d.y - 0.08) / 0.11, 2.0));
  col += vec3(0.30, 0.32, 0.36) * band * (1.0 - rough * 0.7);
  return col;
}

void main() {
  vec3 albedo = pow(texture(uBaseColor, vUv).rgb, vec3(2.2));
  vec3 nm = texture(uNormal, vUv).xyz * 2.0 - 1.0;
  vec3 N = normalize(vNormal);
  vec3 T = normalize(vTangent);
  vec3 B = normalize(vBitangent);
  vec3 n = normalize(T * nm.x + B * nm.y + N * nm.z);
  float rough = clamp(texture(uRoughness, vUv).r + uRoughBias, 0.045, 1.0);
  float metal = clamp(texture(uMetallic, vUv).r, 0.0, 1.0);
  float ao = clamp(texture(uAO, vUv).r, 0.0, 1.0);
  vec3 V = normalize(uCamPos - vWorldPos);

  vec3 F0 = mix(vec3(0.04), albedo, metal);
  vec3 L = normalize(uLightDir);
  vec3 Lo = vec3(0.0);
  Lo += directLight(n, V, L, vec3(3.3, 3.12, 2.9), albedo, metal, rough, F0);
  vec3 L2 = normalize(vec3(-L.x * 0.9 + 0.25, 0.38, -L.z * 0.9 - 0.15));
  Lo += directLight(n, V, L2, vec3(0.55, 0.68, 0.95), albedo, metal, rough, F0);

  float NdotV = max(dot(n, V), 0.0);
  vec3 F = fresnelSchlickRoughness(NdotV, F0, rough);
  vec3 kD = (1.0 - F) * (1.0 - metal);
  vec3 diffuse = envColor(n, 1.0) * albedo * kD;
  vec3 R = reflect(-V, n);
  vec3 specular = envColor(R, rough) * F * mix(1.0, 0.55, rough);
  vec3 ambient = (diffuse + specular) * ao * 0.95;

  vec3 color = Lo + ambient;
  color = (color * (2.51 * color + 0.03)) / (color * (2.43 * color + 0.59) + 0.14);
  color = pow(clamp(color, 0.0, 1.0), vec3(1.0 / 2.2));
  outColor = vec4(color, 1.0);
}`;

  function mat4Perspective(fovy, aspect, near, far) {
    const f = 1 / Math.tan(fovy / 2);
    const nf = 1 / (near - far);
    return new Float32Array([
      f / aspect, 0, 0, 0,
      0, f, 0, 0,
      0, 0, (far + near) * nf, -1,
      0, 0, 2 * far * near * nf, 0,
    ]);
  }

  function mat4LookAt(eye, target, up) {
    let zx = eye[0] - target[0], zy = eye[1] - target[1], zz = eye[2] - target[2];
    const zl = Math.hypot(zx, zy, zz) || 1;
    zx /= zl; zy /= zl; zz /= zl;
    let xx = up[1] * zz - up[2] * zy, xy = up[2] * zx - up[0] * zz, xz = up[0] * zy - up[1] * zx;
    const xl = Math.hypot(xx, xy, xz) || 1;
    xx /= xl; xy /= xl; xz /= xl;
    const yx = zy * xz - zz * xy, yy = zz * xx - zx * xz, yz = zx * xy - zy * xx;
    return new Float32Array([
      xx, yx, zx, 0,
      xy, yy, zy, 0,
      xz, yz, zz, 0,
      -(xx * eye[0] + xy * eye[1] + xz * eye[2]),
      -(yx * eye[0] + yy * eye[1] + yz * eye[2]),
      -(zx * eye[0] + zy * eye[1] + zz * eye[2]),
      1,
    ]);
  }

  function norm3(v) {
    const l = Math.hypot(v[0], v[1], v[2]) || 1;
    return [v[0] / l, v[1] / l, v[2] / l];
  }

  // Interleaved vertex layout: pos(3) normal(3) tangent(3) bitangent(3) uv(2).
  function buildSphereMesh(lonSeg, latSeg) {
    const verts = new Float32Array((lonSeg + 1) * (latSeg + 1) * 14);
    let p = 0;
    for (let j = 0; j <= latSeg; j++) {
      const v = (j / latSeg) * Math.PI;
      const sv = Math.sin(v), cv = Math.cos(v);
      for (let i = 0; i <= lonSeg; i++) {
        const u = (i / lonSeg) * Math.PI * 2;
        const su = Math.sin(u), cu = Math.cos(u);
        const px = sv * cu, py = cv, pz = sv * su;
        const tx = -su, ty = 0, tz = cu;
        const bx = -cv * cu, by = sv, bz = -cv * su;
        verts[p++] = px; verts[p++] = py; verts[p++] = pz;
        verts[p++] = px; verts[p++] = py; verts[p++] = pz;
        verts[p++] = tx; verts[p++] = ty; verts[p++] = tz;
        verts[p++] = bx; verts[p++] = by; verts[p++] = bz;
        verts[p++] = (i / lonSeg) * 2;
        verts[p++] = 1 - j / latSeg;
      }
    }
    const row = lonSeg + 1;
    const indices = new Uint32Array(lonSeg * latSeg * 6);
    let q = 0;
    for (let j = 0; j < latSeg; j++) {
      for (let i = 0; i < lonSeg; i++) {
        const a = j * row + i, b = a + 1, c = a + row, d = c + 1;
        indices[q++] = a; indices[q++] = b; indices[q++] = c;
        indices[q++] = b; indices[q++] = d; indices[q++] = c;
      }
    }
    return { verts, indices };
  }

  function buildPlaneMesh(seg, tiles) {
    const verts = new Float32Array((seg + 1) * (seg + 1) * 14);
    let p = 0;
    for (let j = 0; j <= seg; j++) {
      const fy = j / seg;
      const y = -1 + 2 * fy;
      for (let i = 0; i <= seg; i++) {
        const fx = i / seg;
        const x = -1 + 2 * fx;
        verts[p++] = x; verts[p++] = y; verts[p++] = 0;
        verts[p++] = 0; verts[p++] = 0; verts[p++] = 1;
        verts[p++] = 1; verts[p++] = 0; verts[p++] = 0;
        verts[p++] = 0; verts[p++] = 1; verts[p++] = 0;
        verts[p++] = fx * tiles;
        verts[p++] = fy * tiles;
      }
    }
    const row = seg + 1;
    const indices = new Uint32Array(seg * seg * 6);
    let q = 0;
    for (let j = 0; j < seg; j++) {
      for (let i = 0; i < seg; i++) {
        const a = j * row + i, b = a + 1, c = a + row, d = c + 1;
        indices[q++] = a; indices[q++] = b; indices[q++] = c;
        indices[q++] = b; indices[q++] = d; indices[q++] = c;
      }
    }
    return { verts, indices };
  }

  function vCross(a, b) {
    return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
  }

  function vDot(a, b) {
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
  }

  // Rounded cube: six subdivided faces of a cube mapped through a smooth
  // cube-to-rounded-cube blend. Shared edge positions stay welded, so height
  // displacement cannot open cracks between faces.
  function buildCubeMesh(seg = 28, roundness = 0.22) {
    const faces = [
      { c: [1, 0, 0], u: [0, 0, 1], v: [0, 1, 0] },
      { c: [-1, 0, 0], u: [0, 0, -1], v: [0, 1, 0] },
      { c: [0, 1, 0], u: [1, 0, 0], v: [0, 0, -1] },
      { c: [0, -1, 0], u: [1, 0, 0], v: [0, 0, 1] },
      { c: [0, 0, 1], u: [1, 0, 0], v: [0, 1, 0] },
      { c: [0, 0, -1], u: [-1, 0, 0], v: [0, 1, 0] },
    ];
    const cubePoint = (face, u, v) => {
      const x = face.c[0] + u * face.u[0] + v * face.v[0];
      const y = face.c[1] + u * face.u[1] + v * face.v[1];
      const z = face.c[2] + u * face.u[2] + v * face.v[2];
      const len = Math.hypot(x, y, z) || 1;
      const k = (1 - roundness) + roundness / len;
      return [x * k, y * k, z * k];
    };
    const side = 0.96;
    const eps = 1e-3;
    const row = seg + 1;
    const verts = new Float32Array(faces.length * row * row * 14);
    let p = 0;
    faces.forEach((face) => {
      for (let j = 0; j <= seg; j++) {
        const v = -1 + 2 * j / seg;
        for (let i = 0; i <= seg; i++) {
          const u = -1 + 2 * i / seg;
          const pos = cubePoint(face, u, v);
          const pu = cubePoint(face, u + eps, v);
          const pv = cubePoint(face, u, v + eps);
          const T = norm3([(pu[0] - pos[0]) / eps, (pu[1] - pos[1]) / eps, (pu[2] - pos[2]) / eps]);
          let B = norm3([(pv[0] - pos[0]) / eps, (pv[1] - pos[1]) / eps, (pv[2] - pos[2]) / eps]);
          let N = norm3(vCross(T, B));
          if (vDot(N, face.c) < 0) {
            N = [-N[0], -N[1], -N[2]];
            B = [-B[0], -B[1], -B[2]];
          }
          verts[p++] = pos[0] * side; verts[p++] = pos[1] * side; verts[p++] = pos[2] * side;
          verts[p++] = N[0]; verts[p++] = N[1]; verts[p++] = N[2];
          verts[p++] = T[0]; verts[p++] = T[1]; verts[p++] = T[2];
          verts[p++] = B[0]; verts[p++] = B[1]; verts[p++] = B[2];
          verts[p++] = i / seg;
          verts[p++] = j / seg;
        }
      }
    });
    const faceVerts = row * row;
    const indices = new Uint32Array(faces.length * seg * seg * 6);
    let q = 0;
    for (let f = 0; f < faces.length; f++) {
      const base = f * faceVerts;
      for (let j = 0; j < seg; j++) {
        for (let i = 0; i < seg; i++) {
          const a = base + j * row + i;
          const b = a + 1;
          const c = a + row;
          const d = c + 1;
          indices[q++] = a; indices[q++] = b; indices[q++] = c;
          indices[q++] = b; indices[q++] = d; indices[q++] = c;
        }
      }
    }
    return { verts, indices };
  }

  function terrainHash(ix, iz) {
    let h = Math.imul(ix | 0, 374761393) + Math.imul(iz | 0, 668265263);
    h = Math.imul(h ^ (h >>> 13), 1274126177);
    h ^= h >>> 16;
    return (h >>> 0) / 4294967295;
  }

  function valueNoise2D(x, z) {
    const ix = Math.floor(x);
    const iz = Math.floor(z);
    const fx = x - ix;
    const fz = z - iz;
    const sx = fx * fx * (3 - 2 * fx);
    const sz = fz * fz * (3 - 2 * fz);
    const a = terrainHash(ix, iz);
    const b = terrainHash(ix + 1, iz);
    const c = terrainHash(ix, iz + 1);
    const d = terrainHash(ix + 1, iz + 1);
    return (a * (1 - sx) + b * sx) * (1 - sz) + (c * (1 - sx) + d * sx) * sz;
  }

  // Deterministic fractal noise + ridged crests; x,z are in [-1, 1].
  function terrainHeight(x, z) {
    const wx = x * 1.45 + 4.1;
    const wz = z * 1.45 - 2.7;
    let sum = 0;
    let amp = 1;
    let freq = 1.15;
    let norm = 0;
    for (let o = 0; o < 5; o++) {
      const n = valueNoise2D(wx * freq + o * 13.1, wz * freq - o * 7.7);
      sum += (n * 2 - 1) * amp;
      norm += amp;
      amp *= 0.52;
      freq *= 2.05;
    }
    const fbm = sum / norm;
    const ridge = 1 - Math.abs(valueNoise2D(wx * 0.82 + 19.3, wz * 0.82 - 8.4) * 2 - 1);
    const radial = Math.max(0, 1 - (x * x + z * z) * 0.55);
    const shaped = fbm * 0.68 + (ridge - 0.5) * 0.42 + (radial - 0.55) * 0.18;
    const rim = Math.max(Math.abs(x), Math.abs(z));
    const fade = 1 - Math.pow(Math.max(0, (rim - 0.72) / 0.28), 2) * 0.55;
    return shaped * 0.44 * fade;
  }

  // Noised terrain test shape: a displaced heightfield mesh with analytic
  // normals/tangents, UV-mapped with repeated tiles of the PBR material.
  function buildTerrainMesh(seg = 132) {
    const row = seg + 1;
    const tiles = 2.5;
    const half = 1.36;
    const eps = 1.5 / seg;
    const verts = new Float32Array(row * row * 14);
    let p = 0;
    for (let j = 0; j <= seg; j++) {
      const z = -1 + 2 * j / seg;
      for (let i = 0; i <= seg; i++) {
        const x = -1 + 2 * i / seg;
        const wx = x * half;
        const wz = z * half;
        const h = terrainHeight(x, z);
        const hx = (terrainHeight(x + eps, z) - terrainHeight(x - eps, z)) / (2 * eps * half);
        const hz = (terrainHeight(x, z + eps) - terrainHeight(x, z - eps)) / (2 * eps * half);
        const T = norm3([1, hx, 0]);
        let B = norm3([0, hz, 1]);
        let N = norm3(vCross(T, B));
        if (N[1] < 0) {
          N = [-N[0], -N[1], -N[2]];
          B = [-B[0], -B[1], -B[2]];
        }
        verts[p++] = wx; verts[p++] = h; verts[p++] = wz;
        verts[p++] = N[0]; verts[p++] = N[1]; verts[p++] = N[2];
        verts[p++] = T[0]; verts[p++] = T[1]; verts[p++] = T[2];
        verts[p++] = B[0]; verts[p++] = B[1]; verts[p++] = B[2];
        verts[p++] = (i / seg) * tiles;
        verts[p++] = (j / seg) * tiles;
      }
    }
    const indices = new Uint32Array(seg * seg * 6);
    let q = 0;
    for (let j = 0; j < seg; j++) {
      for (let i = 0; i < seg; i++) {
        const a = j * row + i;
        const b = a + 1;
        const c = a + row;
        const d = c + 1;
        indices[q++] = a; indices[q++] = b; indices[q++] = c;
        indices[q++] = b; indices[q++] = d; indices[q++] = c;
      }
    }
    return { verts, indices };
  }

  function loadImage(url) {
    return new Promise((resolve, reject) => {
      const img = new Image();
      img.decoding = 'async';
      img.onload = () => resolve(img);
      img.onerror = () => reject(new Error(`Could not load ${url}`));
      img.src = url;
    });
  }

  const TEX_KEYS = ['basecolor', 'normal', 'height', 'roughness', 'metallic', 'ao'];

  class MaterialViewer {
    constructor(canvas) {
      this.canvas = canvas;
      this.gl = null;
      this.ok = false;
      this.prog = null;
      this.uniform = {};
      this.vao = {};
      this.tex = {};
      this.aniso = null;
      this.view = 'sphere';
      this.yaw = 0.65; this.pitch = 0.22; this.dist = 3.75;
      this.tYaw = this.yaw; this.tPitch = this.pitch; this.tDist = this.dist;
      this.autoRotate = !(window.matchMedia && window.matchMedia('(prefers-reduced-motion: reduce)').matches);
      this.dragging = false;
      this.lastX = 0; this.lastY = 0;
      this.lastTime = 0;
      this.loadToken = 0;
      this.baseVersion = 0;
      this.controls = { lightDeg: 0, relief: 1, rough: 0 };
      this.pointFilter = false;
      this._frame = this._frame.bind(this);
      this._init();
    }

    _init() {
      const gl = this.canvas.getContext('webgl2', {
        antialias: true,
        alpha: true,
        premultipliedAlpha: true,
        powerPreference: 'high-performance',
      });
      if (!gl) return;
      this.gl = gl;
      try {
        const vs = this._compile(gl.VERTEX_SHADER, VERT_SRC);
        const fs = this._compile(gl.FRAGMENT_SHADER, FRAG_SRC);
        const prog = gl.createProgram();
        gl.attachShader(prog, vs);
        gl.attachShader(prog, fs);
        gl.linkProgram(prog);
        if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) {
          throw new Error(gl.getProgramInfoLog(prog) || 'Program link failed');
        }
        gl.deleteShader(vs);
        gl.deleteShader(fs);
        this.prog = prog;
      } catch (err) {
        console.error('PBR viewer shader error:', err);
        this.gl = null;
        return;
      }

      gl.useProgram(this.prog);
      for (const name of ['uProj', 'uView', 'uCamPos', 'uLightDir', 'uRoughBias', 'uRelief', 'uDispScale', 'uBaseColor', 'uNormal', 'uHeight', 'uRoughness', 'uMetallic', 'uAO']) {
        this.uniform[name] = gl.getUniformLocation(this.prog, name);
      }

      this.aniso = gl.getExtension('EXT_texture_filter_anisotropic');
      gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, true);

      this.vao.sphere = this._uploadMesh(buildSphereMesh(168, 84));
      this.vao.plane = this._uploadMesh(buildPlaneMesh(180, 3));
      this.vao.cube = this._uploadMesh(buildCubeMesh(28));
      this.vao.terrain = this._uploadMesh(buildTerrainMesh(132));
      this._buildTextures();
      this._bindEvents();
      this.ok = true;
      this.lastTime = performance.now();
      requestAnimationFrame(this._frame);
    }

    _compile(type, src) {
      const gl = this.gl;
      const sh = gl.createShader(type);
      gl.shaderSource(sh, src);
      gl.compileShader(sh);
      if (!gl.getShaderParameter(sh, gl.COMPILE_STATUS)) {
        const log = gl.getShaderInfoLog(sh) || 'Shader compile failed';
        gl.deleteShader(sh);
        throw new Error(log);
      }
      return sh;
    }

    _uploadMesh(mesh) {
      const gl = this.gl;
      const vao = gl.createVertexArray();
      gl.bindVertexArray(vao);
      const vbo = gl.createBuffer();
      gl.bindBuffer(gl.ARRAY_BUFFER, vbo);
      gl.bufferData(gl.ARRAY_BUFFER, mesh.verts, gl.STATIC_DRAW);
      const stride = 14 * 4;
      const layout = [[0, 3, 0], [1, 3, 12], [2, 3, 24], [3, 3, 36], [4, 2, 48]];
      for (const [loc, size, offset] of layout) {
        gl.enableVertexAttribArray(loc);
        gl.vertexAttribPointer(loc, size, gl.FLOAT, false, stride, offset);
      }
      const ibo = gl.createBuffer();
      gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, ibo);
      gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, mesh.indices, gl.STATIC_DRAW);
      gl.bindVertexArray(null);
      return { vao, count: mesh.indices.length };
    }

    _buildTextures() {
      const gl = this.gl;
      const fallback = {
        basecolor: [124, 118, 110, 255],
        normal: [128, 128, 255, 255],
        height: [128, 128, 128, 255],
        roughness: [185, 185, 185, 255],
        metallic: [0, 0, 0, 255],
        ao: [255, 255, 255, 255],
      };
      TEX_KEYS.forEach((key, unit) => {
        const tex = gl.createTexture();
        gl.activeTexture(gl.TEXTURE0 + unit);
        gl.bindTexture(gl.TEXTURE_2D, tex);
        gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, 1, 1, 0, gl.RGBA, gl.UNSIGNED_BYTE, new Uint8Array(fallback[key]));
        gl.generateMipmap(gl.TEXTURE_2D);
        this._applyTexParams();
        this.tex[key] = { tex, unit };
      });
      gl.useProgram(this.prog);
      gl.uniform1i(this.uniform.uBaseColor, 0);
      gl.uniform1i(this.uniform.uNormal, 1);
      gl.uniform1i(this.uniform.uHeight, 2);
      gl.uniform1i(this.uniform.uRoughness, 3);
      gl.uniform1i(this.uniform.uMetallic, 4);
      gl.uniform1i(this.uniform.uAO, 5);
    }

    _applyTexParams() {
      // Applied to the currently bound texture on the active unit.
      const gl = this.gl;
      if (this.pointFilter) {
        // Unfiltered/point sampling: nearest-neighbour at texel centres, no
        // mip blending, so individual texels read as crisp blocks when zoomed.
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
      } else {
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
      }
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.REPEAT);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.REPEAT);
      if (this.aniso) {
        const max = gl.getParameter(this.aniso.MAX_TEXTURE_MAX_ANISOTROPY_EXT) || 1;
        gl.texParameterf(
          gl.TEXTURE_2D,
          this.aniso.TEXTURE_MAX_ANISOTROPY_EXT,
          this.pointFilter ? 1 : Math.min(8, max)
        );
      }
    }

    _uploadTexture(key, img) {
      const gl = this.gl;
      const t = this.tex[key];
      gl.activeTexture(gl.TEXTURE0 + t.unit);
      gl.bindTexture(gl.TEXTURE_2D, t.tex);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, img);
      gl.generateMipmap(gl.TEXTURE_2D);
      this._applyTexParams();
    }

    setPointFilter(enabled) {
      this.pointFilter = !!enabled;
      if (!this.ok) return;
      const gl = this.gl;
      for (const key of TEX_KEYS) {
        const t = this.tex[key];
        gl.activeTexture(gl.TEXTURE0 + t.unit);
        gl.bindTexture(gl.TEXTURE_2D, t.tex);
        this._applyTexParams();
      }
    }

    async setMaps(maps) {
      if (!maps) return;
      const token = ++this.loadToken;
      if (!this.ok) return;
      const baseVersionAtStart = this.baseVersion;
      const spec = {
        basecolor: maps.basecolor,
        normal: maps.normal_opengl,
        height: maps.height,
        roughness: maps.roughness,
        metallic: maps.metallic,
        ao: maps.ao,
      };
      let images;
      try {
        images = await Promise.all(TEX_KEYS.map((key) => loadImage(spec[key])));
      } catch (err) {
        console.warn('Viewer could not load textures:', err);
        return;
      }
      if (token !== this.loadToken || !this.ok) return;
      TEX_KEYS.forEach((key, i) => {
        if (key === 'basecolor' && baseVersionAtStart !== this.baseVersion) return;
        this._uploadTexture(key, images[i]);
      });
    }

    setBaseColor(url) {
      if (!this.ok || !url) return;
      const token = ++this.baseVersion;
      loadImage(url).then((img) => {
        if (token !== this.baseVersion || !this.ok) return;
        this._uploadTexture('basecolor', img);
      }).catch((err) => {
        console.warn('Viewer could not load Base Color preview:', err);
      });
    }

    _clampTargets() {
      const cfg = VIEWER_VIEWS[this.view] || VIEWER_VIEWS.sphere;
      this.tPitch = Math.max(-cfg.lim, Math.min(cfg.lim, this.tPitch));
      this.tDist = Math.max(cfg.minDist, Math.min(cfg.maxDist, this.tDist));
    }

    setView(view) {
      const cfg = VIEWER_VIEWS[view];
      if (!cfg) return;
      this.view = view;
      this.tYaw = cfg.yaw; this.tPitch = cfg.pitch; this.tDist = cfg.dist;
      this._clampTargets();
      if (!this.autoRotate) this.yaw = this.tYaw;
    }

    setControls(partial) {
      Object.assign(this.controls, partial);
    }

    _bindEvents() {
      const c = this.canvas;
      c.addEventListener('pointerdown', (e) => {
        if (e.button !== undefined && e.button !== 0) return;
        this.dragging = true;
        this.lastX = e.clientX;
        this.lastY = e.clientY;
        c.classList.add('dragging');
        if (c.setPointerCapture) {
          try { c.setPointerCapture(e.pointerId); } catch (_) { /* ignore */ }
        }
      });
      c.addEventListener('pointermove', (e) => {
        if (!this.dragging) return;
        const dx = e.clientX - this.lastX;
        const dy = e.clientY - this.lastY;
        this.lastX = e.clientX;
        this.lastY = e.clientY;
        this.tYaw -= dx * 0.0075;
        this.tPitch += dy * 0.0065;
        this._clampTargets();
      });
      const end = (e) => {
        if (!this.dragging) return;
        this.dragging = false;
        c.classList.remove('dragging');
        if (c.releasePointerCapture) {
          try { c.releasePointerCapture(e.pointerId); } catch (_) { /* ignore */ }
        }
      };
      c.addEventListener('pointerup', end);
      c.addEventListener('pointercancel', end);
      c.addEventListener('wheel', (e) => {
        e.preventDefault();
        this.tDist *= Math.exp(e.deltaY * 0.0011);
        this._clampTargets();
      }, { passive: false });
      c.addEventListener('dblclick', () => this.setView(this.view));
    }

    _frame(now) {
      requestAnimationFrame(this._frame);
      const gl = this.gl;
      if (!gl) return;
      const dt = Math.min(0.05, Math.max(0, (now - this.lastTime) / 1000 || 0));
      this.lastTime = now;

      if (this.autoRotate && !this.dragging && this.view === 'sphere') {
        this.tYaw += dt * 0.14;
      }
      const k = 1 - Math.exp(-dt * 14);
      this.yaw += (this.tYaw - this.yaw) * k;
      this.pitch += (this.tPitch - this.pitch) * k;
      this.dist += (this.tDist - this.dist) * k;

      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      const cw = this.canvas.clientWidth;
      const ch = this.canvas.clientHeight;
      const w = Math.max(1, Math.round(cw * dpr));
      const h = Math.max(1, Math.round(ch * dpr));
      if (this.canvas.width !== w || this.canvas.height !== h) {
        this.canvas.width = w;
        this.canvas.height = h;
      }

      gl.viewport(0, 0, w, h);
      gl.clearColor(0, 0, 0, 0);
      gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
      if (cw === 0 || ch === 0) return;

      const cp = Math.cos(this.pitch), sp = Math.sin(this.pitch);
      const eye = [
        Math.sin(this.yaw) * cp * this.dist,
        sp * this.dist,
        Math.cos(this.yaw) * cp * this.dist,
      ];
      const proj = mat4Perspective((34 * Math.PI) / 180, w / h, 0.05, 60);
      const viewM = mat4LookAt(eye, [0, 0, 0], [0, 1, 0]);

      gl.useProgram(this.prog);
      gl.enable(gl.DEPTH_TEST);
      gl.depthFunc(gl.LEQUAL);
      gl.disable(gl.BLEND);
      const viewCfg = VIEWER_VIEWS[this.view] || VIEWER_VIEWS.sphere;
      if (viewCfg.cull) gl.enable(gl.CULL_FACE); else gl.disable(gl.CULL_FACE);
      gl.cullFace(gl.BACK);

      gl.uniformMatrix4fv(this.uniform.uProj, false, proj);
      gl.uniformMatrix4fv(this.uniform.uView, false, viewM);
      gl.uniform3f(this.uniform.uCamPos, eye[0], eye[1], eye[2]);
      const rad = -0.55 + (this.controls.lightDeg * Math.PI) / 180;
      const light = norm3([Math.sin(rad) * 0.85, 0.72, Math.cos(rad) * 0.85]);
      gl.uniform3f(this.uniform.uLightDir, light[0], light[1], light[2]);
      gl.uniform1f(this.uniform.uRoughBias, this.controls.rough);
      gl.uniform1f(this.uniform.uRelief, this.controls.relief);
      gl.uniform1f(this.uniform.uDispScale, viewCfg.disp);

      for (const key of TEX_KEYS) {
        const t = this.tex[key];
        gl.activeTexture(gl.TEXTURE0 + t.unit);
        gl.bindTexture(gl.TEXTURE_2D, t.tex);
      }
      const mesh = this.vao[this.view];
      gl.bindVertexArray(mesh.vao);
      gl.drawElements(gl.TRIANGLES, mesh.count, gl.UNSIGNED_INT, 0);
      gl.bindVertexArray(null);
    }
  }

  // ------------------------------------------------------------------ boot

  let viewer = null;

  function init() {
    bindControls();
    setMode('lcm');
    setGenerationSize(512);
    syncSizeUI(DEFAULT_SIZE);
    setPromptMode('text');
    setReferenceMode('ai');
    setPhotoSettings(PHOTO_DEFAULT_SETTINGS);
    updateGuidanceUI();
    renderPaletteUI();

    viewer = new MaterialViewer(ui['gl-canvas']);
    if (!viewer.ok) {
      ui['gl-fallback'].hidden = false;
      ui['gl-canvas'].hidden = true;
      ui['filter-toggle'].hidden = true;
    }
    setPointFilter(false);

    loadPhotoPresets();
    refreshHealth();
    refreshHistory();
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', init);
  } else {
    init();
  }
})();
