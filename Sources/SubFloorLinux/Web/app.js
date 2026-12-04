// SubFloor for Linux: the web UI. Talks to the local SubFloor engine over /api/events (Server-Sent
// Events: state, spectrum, theme) and /api/cmd (JSON commands).
'use strict';

const $ = (id) => document.getElementById(id);
const dpr = () => window.devicePixelRatio || 1;

let S = null;                 // the latest state
let view = null;              // {start, end} Hz shown; null = the whole capture
let lastFrame = null;         // {a, b, bins: Uint8Array}
let floorDb = -120;           // the waterfall's low end, following the noise floor
let contrast = Number(localStorage.getItem('subfloor.contrast') || 65);
let lut = new Uint8ClampedArray(256 * 4);
let theme = {};
let hoverX = null;
let drag = null;
let clockBase = null;         // {utc, at}

// MARK: Commands

async function cmd(op, args = {}) {
  try {
    const r = await fetch('/api/cmd', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-SubFloor': '1' },
      body: JSON.stringify({ op, ...args }),
    });
    const j = await r.json().catch(() => ({}));
    if (!r.ok || j.ok === false) showNotice('error', j.error || `Command ${op} failed`);
  } catch (e) {
    showNotice('error', 'SubFloor is not responding.');
  }
}

// MARK: Formatting

function fmtMHz(hz) {
  const mhz = Math.floor(hz / 1e6);
  const rest = Math.round(hz - mhz * 1e6).toString().padStart(6, '0');
  return { hi: `${mhz}.${rest.slice(0, 3)}`, lo: ` ${rest.slice(3)}` };
}
function fmtHz(hz) {
  if (Math.abs(hz) >= 1e6) return (hz / 1e6).toFixed(Math.abs(hz) >= 1e8 ? 3 : 4) + ' MHz';
  if (Math.abs(hz) >= 1e3) return (hz / 1e3).toFixed(2) + ' kHz';
  return hz.toFixed(0) + ' Hz';
}
function fmtBytes(n) {
  if (n >= 1 << 30) return (n / (1 << 30)).toFixed(1) + ' GB';
  if (n >= 1 << 20) return (n / (1 << 20)).toFixed(1) + ' MB';
  return Math.max(1, Math.round(n / 1024)) + ' kB';
}
function fmtDuration(s) {
  s = Math.floor(s);
  const h = Math.floor(s / 3600), m = Math.floor((s % 3600) / 60), x = s % 60;
  return (h ? `${h}:${String(m).padStart(2, '0')}` : `${m}`) + `:${String(x).padStart(2, '0')}`;
}
/// "14.074" → MHz, "7200" → kHz, "14074000" → Hz; k/M/G suffixes as written.
function parseFreq(text) {
  const t = text.trim().replace(/[\s_,]/g, '').toLowerCase().replace(/hz$/, '');
  const m = t.match(/^([0-9]*\.?[0-9]+)([kmg]?)$/);
  if (!m) return null;
  let v = parseFloat(m[1]);
  if (m[2] === 'k') v *= 1e3; else if (m[2] === 'm') v *= 1e6; else if (m[2] === 'g') v *= 1e9;
  else if (v < 3000) v *= 1e6; else if (v < 3e6) v *= 1e3;
  return Math.round(v);
}

// MARK: Theme

function hexToRgb(h) {
  const v = parseInt((h || '#000000').slice(1), 16);
  return [(v >> 16) & 255, (v >> 8) & 255, v & 255];
}
function mixRgb(a, b, t) { return a.map((x, i) => x + (b[i] - x) * t); }

function applyTheme(t) {
  theme = t;
  const r = document.documentElement.style;
  for (const k of ['background', 'foreground', 'dim', 'accent', 'red', 'green', 'yellow', 'surface']) {
    const name = { background: 'bg', foreground: 'fg' }[k] || k;
    if (t[k]) r.setProperty(`--${name}`, t[k]);
  }
  r.setProperty('color-scheme', t.light ? 'light' : 'dark');
  // Waterfall palette: background → accent → yellow → red → white, as in the macOS app's colormap.
  const bg = hexToRgb(t.light ? '#10131c' : t.background);
  const stops = [
    [0.0, mixRgb(bg, [0, 0, 0], 0.35)],
    [0.25, mixRgb(bg, hexToRgb(t.accent), 0.35)],
    [0.5, hexToRgb(t.accent)],
    [0.72, hexToRgb(t.yellow)],
    [0.88, hexToRgb(t.red)],
    [1.0, [255, 245, 240]],
  ];
  for (let i = 0; i < 256; i++) {
    const x = i / 255;
    let k = 0;
    while (k < stops.length - 2 && x > stops[k + 1][0]) k++;
    const [x0, c0] = stops[k], [x1, c1] = stops[k + 1];
    const c = mixRgb(c0, c1, Math.min(1, Math.max(0, (x - x0) / (x1 - x0))));
    lut.set([c[0], c[1], c[2], 255], i * 4);
  }
  if (!lastFrame) clearWaterfall();
  drawOverlay(); drawAxis(); drawSpectrum();
}

// MARK: Layout

const cv = { spectrum: $('spectrum'), axis: $('axis'), waterfall: $('waterfall'), overlay: $('overlay') };
const ctx = Object.fromEntries(Object.entries(cv).map(([k, c]) => [k, c.getContext('2d', { alpha: k === 'overlay' })]));
let L = { w: 0, specH: 0, axisH: 0, wfH: 0, h: 0 };

function layout() {
  const box = $('display').getBoundingClientRect();
  const s = dpr();
  const h = Math.max(100, box.height);
  const specH = Math.round(h * 0.3), axisH = 22, wfH = h - specH - axisH;
  const place = (c, top, height) => {
    c.style.top = `${top}px`; c.style.height = `${height}px`;
    const w = Math.round(box.width * s), hh = Math.round(height * s);
    if (c.width !== w || c.height !== hh) { c.width = w; c.height = hh; return true; }
    return false;
  };
  const wfResized = cv.waterfall.width !== Math.round(box.width * s) || cv.waterfall.height !== Math.round(wfH * s);
  place(cv.spectrum, 0, specH);
  place(cv.axis, specH, axisH);
  place(cv.waterfall, specH + axisH, wfH);
  place(cv.overlay, 0, h);
  L = { w: box.width, specH, axisH, wfH, h };
  if (wfResized) clearWaterfall();
  drawAxis(); drawSpectrum(); drawOverlay();
}
new ResizeObserver(layout).observe($('display'));

// MARK: Frequency ↔ pixels

function capture() {
  if (!S) return { start: 0, end: 1 };
  return { start: S.centerHz - S.source.rate / 2, end: S.centerHz + S.source.rate / 2 };
}
function shown() { return view || capture(); }
function xOf(hz) { const v = shown(); return (hz - v.start) / (v.end - v.start) * L.w; }
function hzAt(x) { const v = shown(); return v.start + x / L.w * (v.end - v.start); }

function setView(v) {
  const c = capture();
  if (v) {
    const width = Math.min(v.end - v.start, c.end - c.start);
    let start = Math.max(c.start, Math.min(v.start, c.end - width));
    v = { start, end: start + width };
    if (width >= (c.end - c.start) * 0.999) v = null;
    else if (width < 2000) return;
  }
  view = v;
  cmd('view', v ? { startHz: v.start, endHz: v.end } : {});
  drawAxis(); drawOverlay();
}
function zoom(factor, aroundHz) {
  const v = shown();
  const at = aroundHz ?? (S ? S.vfoHz : (v.start + v.end) / 2);
  const width = (v.end - v.start) * factor;
  const t = (at - v.start) / (v.end - v.start);
  setView({ start: at - width * t, end: at - width * t + width });
}

// MARK: Drawing

function levels(bins) {
  // The noise floor: a low percentile of the frame, smoothed.
  const sample = [];
  const step = Math.max(1, Math.floor(bins.length / 256));
  for (let i = 0; i < bins.length; i += step) sample.push(bins[i]);
  sample.sort((a, b) => a - b);
  const p = sample[Math.floor(sample.length * 0.2)] / 1.7 - 150;
  floorDb += (p - 6 - floorDb) * 0.08;
  return { lo: floorDb, hi: floorDb + contrast };
}

function onSpectrum(f) {
  const raw = atob(f.d);
  const bins = new Uint8Array(raw.length);
  for (let i = 0; i < raw.length; i++) bins[i] = raw.charCodeAt(i);
  const prev = lastFrame;
  lastFrame = { a: f.a, b: f.b, bins };
  const lv = levels(bins);
  scrollWaterfall(prev, lastFrame, lv);
  drawSpectrum(lv);
}

function clearWaterfall(x = 0, w = cv.waterfall.width) {
  const g = ctx.waterfall;
  g.fillStyle = `rgb(${lut[0]},${lut[1]},${lut[2]})`;
  g.fillRect(x, 0, w, cv.waterfall.height);
}

/// The view the waterfall's rows were painted in: a pan slides the history sideways to match, a zoom starts it over.
let wfView = null;

function scrollWaterfall(prev, f, lv) {
  const c = cv.waterfall, g = ctx.waterfall, W = c.width, H = c.height;
  if (!W || !H) return;
  const v = shown();
  if (wfView && (wfView.start !== v.start || wfView.end !== v.end)) {
    if (Math.abs((wfView.end - wfView.start) - (v.end - v.start)) < 1) {
      const dx = Math.round((wfView.start - v.start) / (v.end - v.start) * W);
      g.drawImage(c, dx, 0);
      if (dx > 0) clearWaterfall(0, dx); else if (dx < 0) clearWaterfall(W + dx, -dx);
    } else {
      clearWaterfall();
    }
  }
  wfView = { start: v.start, end: v.end };
  const rows = Math.max(1, Math.round(dpr()));
  g.drawImage(c, 0, 0, W, H - rows, 0, rows, W, H - rows);
  const img = g.createImageData(W, 1);
  const n = f.bins.length, span = lv.hi - lv.lo;
  // Pixel x covers [hzAt(x), hzAt(x+1)); the frame's bins cover [f.a, f.b).
  const binAt = (px) => (v.start + px / W * (v.end - v.start) - f.a) / (f.b - f.a) * n;
  for (let x = 0; x < W; x++) {
    const i0 = Math.floor(binAt(x)), i1 = Math.max(i0 + 1, Math.floor(binAt(x + 1)));
    let k = 0;
    if (i1 > 0 && i0 < n) {
      let m = 0;
      for (let i = Math.max(0, i0); i < i1 && i < n; i++) if (f.bins[i] > m) m = f.bins[i];
      const db = m / 1.7 - 150;
      k = Math.max(0, Math.min(255, Math.round((db - lv.lo) / span * 255)));
    }
    k *= 4;
    img.data[x * 4] = lut[k]; img.data[x * 4 + 1] = lut[k + 1]; img.data[x * 4 + 2] = lut[k + 2]; img.data[x * 4 + 3] = 255;
  }
  for (let r = 0; r < rows; r++) g.putImageData(img, 0, r);
}

function drawSpectrum(lv) {
  const c = cv.spectrum, g = ctx.spectrum, W = c.width, H = c.height;
  if (!W || !H) return;
  const s = dpr();
  g.fillStyle = theme.background || '#0b1020';
  g.fillRect(0, 0, W, H);
  lv = lv || { lo: floorDb, hi: floorDb + contrast };
  const top = lv.hi + 10, bottom = lv.lo - 5;
  const y = (db) => (top - db) / (top - bottom) * H;
  // dB grid every 10 dB.
  g.strokeStyle = 'rgba(128,128,128,0.15)'; g.lineWidth = 1;
  g.fillStyle = theme.dim || '#6b7a93'; g.font = `${10 * s}px monospace`;
  for (let d = Math.ceil(bottom / 10) * 10; d < top; d += 10) {
    const yy = Math.round(y(d)) + 0.5;
    g.beginPath(); g.moveTo(0, yy); g.lineTo(W, yy); g.stroke();
    g.fillText(`${d}`, 4 * s, yy - 2 * s);
  }
  if (!lastFrame) return;
  const f = lastFrame, n = f.bins.length;
  const v = shown();
  const x0 = (f.a - v.start) / (v.end - v.start) * W, x1 = (f.b - v.start) / (v.end - v.start) * W;
  g.beginPath();
  g.moveTo(x0, H);
  for (let px = Math.max(0, Math.floor(x0)); px < Math.min(W, Math.ceil(x1)); px++) {
    const i0 = Math.floor((px - x0) / (x1 - x0) * n), i1 = Math.max(i0 + 1, Math.floor((px + 1 - x0) / (x1 - x0) * n));
    let m = 0;
    for (let i = Math.max(0, i0); i < i1 && i < n; i++) if (f.bins[i] > m) m = f.bins[i];
    g.lineTo(px, y(m / 1.7 - 150));
  }
  g.lineTo(Math.min(W, x1), H);
  g.closePath();
  const accent = theme.accent || '#5cd6ff';
  const grad = g.createLinearGradient(0, 0, 0, H);
  grad.addColorStop(0, accent + '66'); grad.addColorStop(1, accent + '08');
  g.fillStyle = grad; g.fill();
  g.strokeStyle = accent; g.lineWidth = Math.max(1, s); g.stroke();
}

function niceStep(span, target) {
  const raw = span / target, p = Math.pow(10, Math.floor(Math.log10(raw)));
  for (const m of [1, 2, 2.5, 5, 10]) if (raw <= m * p) return m * p;
  return 10 * p;
}

function drawAxis() {
  const c = cv.axis, g = ctx.axis, W = c.width, H = c.height;
  if (!W) return;
  const s = dpr();
  g.fillStyle = theme.background || '#0b1020'; g.fillRect(0, 0, W, H);
  g.strokeStyle = 'rgba(128,128,128,0.35)'; g.fillStyle = theme.dim || '#6b7a93';
  g.font = `${11 * s}px monospace`; g.textAlign = 'center'; g.textBaseline = 'middle';
  const v = shown(), step = niceStep(v.end - v.start, Math.max(2, L.w / 110));
  for (let hz = Math.ceil(v.start / step) * step; hz <= v.end; hz += step) {
    const x = Math.round(xOf(hz) * s) + 0.5;
    g.beginPath(); g.moveTo(x, 0); g.lineTo(x, 4 * s); g.stroke();
    const label = step >= 1e6 ? (hz / 1e6).toFixed(0) : step >= 1e3 ? (hz / 1e6).toFixed(step >= 1e5 ? 1 : step >= 1e4 ? 2 : 3) : (hz / 1e6).toFixed(6);
    g.fillText(label, x, H / 2 + 2 * s);
  }
}

function drawOverlay() {
  const c = cv.overlay, g = ctx.overlay, W = c.width, H = c.height;
  if (!W) return;
  const s = dpr();
  g.clearRect(0, 0, W, H);
  if (!S) return;
  const X = (hz) => xOf(hz) * s;
  // Modem box (dashed) while decoding.
  if (S.modem.mode && S.modem.active) {
    const [lo, hi] = S.modem.box;
    g.setLineDash([4 * s, 4 * s]); g.strokeStyle = (theme.yellow || '#ffb847') + 'aa'; g.lineWidth = s;
    g.strokeRect(X(lo) + 0.5, 1, X(hi) - X(lo), L.specH * s - 2);
    g.setLineDash([]);
  }
  // Passband and VFO.
  const [plo, phi] = S.passband;
  g.fillStyle = (theme.accent || '#5cd6ff') + '26';
  g.fillRect(X(plo), 0, Math.max(s, X(phi) - X(plo)), H);
  g.strokeStyle = theme.red || '#ff5c6c'; g.lineWidth = Math.max(1, s);
  const vx = Math.round(X(S.vfoHz)) + 0.5;
  g.beginPath(); g.moveTo(vx, 0); g.lineTo(vx, H); g.stroke();
  // Bookmarks as flags along the top.
  g.font = `${10 * s}px monospace`; g.textBaseline = 'top';
  const v = shown();
  let lastRight = -1e9;
  for (const b of S.bookmarks.filter((b) => b.hz >= v.start && b.hz <= v.end).sort((a, b) => a.hz - b.hz)) {
    const x = X(b.hz), w = g.measureText(b.name).width + 6 * s;
    const row = x < lastRight ? 1 : 0;
    if (row === 0) lastRight = x + w;
    const y = 2 * s + row * 14 * s;
    g.fillStyle = (theme.surface || '#131a2e') + 'dd'; g.fillRect(x, y, w, 13 * s);
    g.fillStyle = theme.green || '#4ddb78'; g.fillRect(x, y, Math.max(1, s), 13 * s);
    g.fillStyle = theme.foreground || '#d8e2f0'; g.fillText(b.name, x + 3 * s, y + 1.5 * s);
  }
  // Squelch level on the spectrum.
  if (S.squelch.enabled && lastFrame) {
    const top = floorDb + contrast + 10, bottom = floorDb - 5;
    const y = (top - S.squelch.db) / (top - bottom) * L.specH * s;
    g.strokeStyle = (theme.yellow || '#ffb847') + '88'; g.setLineDash([2 * s, 3 * s]);
    g.beginPath(); g.moveTo(X(plo), y); g.lineTo(X(phi), y); g.stroke(); g.setLineDash([]);
  }
  // The pointer.
  if (hoverX !== null) {
    g.strokeStyle = (theme.foreground || '#ffffff') + '55'; g.lineWidth = 1;
    g.beginPath(); g.moveTo(hoverX * s + 0.5, 0); g.lineTo(hoverX * s + 0.5, H); g.stroke();
  }
}

// MARK: State → UI

function setText(el, t) { if (el.textContent !== t) el.textContent = t; }
function setValue(el, v) { if (document.activeElement !== el && String(el.value) !== String(v)) el.value = v; }
function setOn(el, on) { el.classList.toggle('on', !!on); }

function onState(st) {
  const first = !S;
  const prevCenter = S && S.centerHz, prevRate = S && S.source.rate;
  S = st;
  clockBase = { utc: st.utc, at: performance.now() / 1000 };
  if (prevCenter !== undefined && (prevCenter !== st.centerHz || prevRate !== st.source.rate) && view) {
    // A retune: keep the zoom width, around the VFO.
    const width = view.end - view.start;
    setView({ start: st.vfoHz - width / 2, end: st.vfoHz + width / 2 });
  }
  setOn($('power'), st.running);
  $('power').classList.toggle('on', st.running);
  if ($('freqInput').hidden) {
    const f = fmtMHz(st.vfoHz);
    $('freqText').innerHTML = `${f.hi}<span class="lo">${f.lo}</span>`;
  }
  if (first || $('modes').childElementCount !== st.modes.length) {
    $('modes').innerHTML = '';
    for (const m of st.modes) {
      const b = document.createElement('button');
      b.textContent = m.toUpperCase(); b.dataset.mode = m;
      b.onclick = () => cmd('mode', { mode: m });
      $('modes').appendChild(b);
    }
  }
  for (const b of $('modes').children) b.classList.toggle('active', b.dataset.mode === st.mode);
  const bw = $('bw');
  bw.step = st.mode === 'wfm' ? 10000 : st.mode === 'nfm' ? 2500 : st.mode === 'am' ? 1000 : st.mode === 'cw' ? 50 : 100;
  bw.min = st.bandwidthRange[0]; bw.max = st.bandwidthRange[1];
  setValue(bw, Math.round(st.bandwidthHz));
  setValue($('agc'), st.agc);
  setOn($('sqlOn'), st.squelch.enabled);
  setValue($('sql'), Math.round(st.squelch.db));
  setText($('sqlText'), `${Math.round(st.squelch.db)}`);
  setOn($('nrOn'), st.nr.enabled);
  $('nrOn').disabled = !st.nr.available;
  setValue($('vol'), st.volume);
  const pct = Math.max(0, Math.min(100, (st.signalDb + 130) / 100 * 100));
  $('meterFill').style.width = `${st.running ? pct : 0}%`;
  $('meter').classList.toggle('open', st.squelch.enabled && st.signalDb > st.squelch.db);
  setText($('meterText'), st.running ? `${st.signalDb.toFixed(0)} dBFS` : '—');

  for (const kind of ['audio', 'iq']) {
    const r = st.recording[kind], b = document.querySelector(`button[data-rec="${kind}"]`);
    b.classList.toggle('on', r.on && !r.auto);
    b.classList.toggle('auto', r.on && r.auto);
    const label = kind === 'audio' ? 'Audio' : 'IQ';
    setText(b, r.on ? `■ ${label} ${fmtDuration(r.seconds)}` : `● ${label}`);
    b.title = r.on ? `Recording ${r.file || ''} (${fmtBytes(r.bytes)})` : (r.error ? `Last recording failed: ${r.error}` : `Record ${label} (starts ${Math.round(r.preRoll)} s ago)`);
  }
  setOn($('autoRec'), st.recording.auto);

  const src = $('source');
  src.className = 'pill ' + (st.running ? (st.source.kind === 'demo' ? 'demo' : 'live') : '');
  const shortName = { demo: 'Demo', file: 'IQ file', sdrplay: st.source.name }[st.source.kind] || st.source.name;
  setText(src, st.running ? `${shortName} · ${+(st.source.rate / 1e6).toFixed(2)} MS/s` : 'Stopped');
  src.title = `${st.source.name}${st.source.kind === 'file' ? ' — ' + st.source.file : ''}`;

  // Panels.
  renderDecodes(st);
  renderBookmarks(st);
  renderSettings(st);

  // Notice from the engine.
  if (st.notice) showNotice(st.notice.level, st.notice.text, true);
  else if (noticeFromEngine) hideNotice();

  drawOverlay();
  if (first) drawAxis();
}

// MARK: Panels

function renderDecodes(st) {
  const sel = $('modemMode');
  if (sel.options.length !== st.modem.modes.length + 1) {
    sel.innerHTML = '<option value="">Modem off</option>' + st.modem.modes.map((m) => `<option value="${m.id}">${m.label}</option>`).join('');
  }
  setValue(sel, st.modem.mode || '');
  setOn($('modemAuto'), st.modem.auto);
  const hint = !st.modem.mode ? 'Pick a mode to decode every signal in the passband (CW, PSK31, FT8, WSPR). FT8: tune USB to 14.074 MHz.'
    : !st.modem.active ? 'The decoder is idle: the passband is outside the capture, or no part of it can be decoded.'
    : st.modem.live.length + st.modem.slots.length === 0 ? 'Listening…' : '';
  setText($('modemHint'), hint);
  const rows = [...st.modem.live, ...st.modem.slots];
  const key = JSON.stringify(rows.map((r) => [r.id, r.text, r.snr | 0, r.cursor]));
  const tb = $('decodes').tBodies[0];
  if (tb.dataset.key === key) return;
  tb.dataset.key = key;
  tb.innerHTML = '';
  for (const r of rows) {
    const tr = document.createElement('tr');
    if (r.cursor) tr.className = 'cursor'; else if (r.quiet) tr.className = 'quiet';
    const t = r.utc ? new Date(r.utc * 1000).toISOString().slice(11, 19) : '';
    tr.innerHTML = `<td class="t"></td><td class="f"></td><td class="m"></td><td class="s"></td><td class="x"></td>`;
    tr.children[0].textContent = t;
    tr.children[1].textContent = (r.hz / 1e6).toFixed(4);
    tr.children[2].textContent = r.mode + (r.submode ? ` ${r.submode}` : '');
    tr.children[3].textContent = `${Math.round(r.snr)}`;
    tr.children[4].textContent = r.text;
    tr.title = `${fmtHz(r.hz)} · audio ${Math.round(r.audioHz)} Hz`;
    if (!r.utc) tr.onclick = () => cmd('tune', { hz: Math.round(r.hz - passbandOffset(st.mode, st.bandwidthHz)) });
    tb.appendChild(tr);
  }
}

function renderBookmarks(st) {
  const q = $('bmFilter').value.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const list = st.bookmarks.filter((b) => q.every((w) => `${b.name} ${b.group} ${b.mode} ${(b.hz / 1e6).toFixed(4)}`.toLowerCase().includes(w)));
  const ul = $('bookmarks');
  const key = JSON.stringify(list) + q.join(' ');
  if (ul.dataset.key === key) return;
  ul.dataset.key = key;
  ul.innerHTML = '';
  for (const b of list.sort((a, c) => a.hz - c.hz)) {
    const li = document.createElement('li');
    li.innerHTML = '<span class="name"></span><span class="meta"></span><button class="x" title="Remove">×</button>';
    li.children[0].textContent = b.name;
    li.children[1].textContent = `${(b.hz / 1e6).toFixed(4)} ${b.mode.toUpperCase()}${b.group ? ' · ' + b.group : ''}`;
    li.onclick = () => cmd('bookmarkGo', { id: b.id });
    li.children[2].onclick = (e) => { e.stopPropagation(); cmd('bookmarkRemove', { id: b.id }); };
    ul.appendChild(li);
  }
}

function renderSettings(st) {
  setValue($('srcKind'), st.source.chosen);
  $('srcFileRow').hidden = $('srcKind').value !== 'file';
  setValue($('srcPath'), st.source.file);
  setValue($('srcCenter'), st.source.fileCenterHz);
  setText($('srcNote'), st.source.sdrplayBuilt ? '' : 'This build has no SDRplay support: run scripts/linux/install.sh --with-sdrplay to add it.');
  setValue($('lna'), st.sdrplay.lna); setText($('lnaText'), `${st.sdrplay.lna}`);
  setValue($('gr'), st.sdrplay.gr); setText($('grText'), `${st.sdrplay.gr} dB`);
  $('hwAgc').checked = st.sdrplay.agc; $('biasT').checked = st.sdrplay.biasT;
  setValue($('ppm'), st.sdrplay.ppm);
  const fft = $('fft');
  if (fft.options.length !== st.spectrum.sizes.length) fft.innerHTML = st.spectrum.sizes.map((n) => `<option>${n}</option>`).join('');
  setValue(fft, st.spectrum.fftSize);
  setValue($('fps'), st.spectrum.fps); setText($('fpsText'), `${Math.round(st.spectrum.fps)}`);
  setValue($('avg'), st.spectrum.averaging);
  setValue($('contrast'), contrast); setText($('contrastText'), `${contrast} dB`);
  setValue($('nrStrength'), st.nr.strength);
  setValue($('cwPitch'), Math.round(st.cwPitchHz));
  setValue($('audioFormat'), st.recording.audioFormat);
  setValue($('iqFormat'), st.recording.iqFormat);
  setValue($('preRoll'), st.recording.preRoll); setText($('preRollText'), `${Math.round(st.recording.preRoll)} s`);
  setText($('flacNote'), st.recording.flac ? `Saved in ${st.recording.folder}` : 'FLAC and Apple Lossless need the flac and ffmpeg tools: sudo pacman -S flac ffmpeg');
  setText($('recFolder'), st.recording.folder);
}

async function loadRecordings() {
  try {
    const r = await (await fetch('/api/recordings')).json();
    const ul = $('recordings');
    ul.innerHTML = '';
    for (const f of r.files) {
      const li = document.createElement('li');
      li.innerHTML = '<span class="name"></span><span class="meta"></span>';
      li.children[0].textContent = f.name.replace(/^SubFloor_/, '');
      li.children[1].textContent = fmtBytes(f.bytes);
      li.title = `${f.name}\n${new Date(f.modified * 1000).toLocaleString()}`;
      if (!/\.sigmf-data$/.test(f.name) && !/_IQ_/.test(f.name)) {
        li.onclick = () => {
          for (const x of ul.children) x.classList.remove('playing');
          li.classList.add('playing');
          $('player').src = '/recordings/' + encodeURIComponent(f.name);
          $('player').play();
        };
      } else {
        li.title += '\n(IQ: play it as a source from Settings)';
      }
      ul.appendChild(li);
    }
    if (!r.files.length) ul.innerHTML = '<li class="hint">No recordings yet. R records audio, I records IQ.</li>';
  } catch (e) { /* the next refresh tries again */ }
}

function passbandOffset(mode, bw) {
  if (mode === 'usb') return 100 + bw / 2;
  if (mode === 'lsb') return -(100 + bw / 2);
  return 0;
}

// MARK: Notices

let noticeFromEngine = false;
function showNotice(level, text, fromEngine = false) {
  noticeFromEngine = fromEngine;
  const n = $('notice');
  n.className = level; n.hidden = false;
  setText($('noticeText'), text);
  if (!fromEngine) { clearTimeout(showNotice.t); showNotice.t = setTimeout(hideNotice, 6000); }
}
function hideNotice() { $('notice').hidden = true; noticeFromEngine = false; }
$('noticeClose').onclick = () => { hideNotice(); cmd('dismissNotice'); };

// MARK: Controls

$('power').onclick = () => cmd('toggle');
$('bw').onchange = (e) => cmd('bandwidth', { hz: Number(e.target.value) });
$('agc').onchange = (e) => cmd('agc', { speed: e.target.value });
$('sqlOn').onclick = () => cmd('squelch', { enabled: !S.squelch.enabled });
$('sql').oninput = (e) => { setText($('sqlText'), e.target.value); cmd('squelch', { db: Number(e.target.value) }); };
$('nrOn').onclick = () => cmd('nr', { enabled: !S.nr.enabled });
$('vol').oninput = (e) => cmd('volume', { value: Number(e.target.value) });
for (const b of document.querySelectorAll('button[data-rec]')) {
  b.onclick = () => { const r = S.recording[b.dataset.rec]; cmd('record', { kind: b.dataset.rec, on: !(r.on && !r.auto) }); };
}
$('autoRec').onclick = () => cmd('autoRecord', { on: !S.recording.auto });
$('panelBtn').onclick = () => document.body.classList.toggle('nopanel');

for (const t of document.querySelectorAll('.tab')) {
  t.onclick = () => selectTab(t.dataset.tab);
}
let recTimer = null;
function selectTab(name) {
  for (const t of document.querySelectorAll('.tab')) t.classList.toggle('active', t.dataset.tab === name);
  for (const p of document.querySelectorAll('.pane')) p.hidden = p.id !== `tab-${name}`;
  clearInterval(recTimer);
  if (name === 'recordings') { loadRecordings(); recTimer = setInterval(loadRecordings, 5000); }
  document.body.classList.remove('nopanel');
}

$('modemMode').onchange = (e) => cmd('modem', { mode: e.target.value || null });
$('modemAuto').onclick = () => cmd('modemAuto', { on: !S.modem.auto });
$('modemClear').onclick = () => cmd('modemClear');
$('bmAdd').onclick = () => { cmd('bookmarkAdd', { name: $('bmName').value }); $('bmName').value = ''; };
$('bmName').onkeydown = (e) => { if (e.key === 'Enter') $('bmAdd').click(); };
$('bmFilter').oninput = () => S && renderBookmarks(S);
$('openFolder').onclick = () => fetch('/api/open-folder', { method: 'POST', headers: { 'X-SubFloor': '1' } });

$('srcKind').onchange = () => { $('srcFileRow').hidden = $('srcKind').value !== 'file'; };
$('srcApply').onclick = () => {
  const kind = $('srcKind').value;
  const args = { kind };
  if (kind === 'file') { args.path = $('srcPath').value; const c = Number($('srcCenter').value); if (c > 0) args.centerHz = c; }
  cmd('source', args);
};
$('lna').oninput = (e) => cmd('sdrplay', { lna: Number(e.target.value) });
$('gr').oninput = (e) => cmd('sdrplay', { gr: Number(e.target.value) });
$('hwAgc').onchange = (e) => cmd('sdrplay', { agc: e.target.checked });
$('biasT').onchange = (e) => cmd('sdrplay', { biasT: e.target.checked });
$('ppm').onchange = (e) => cmd('sdrplay', { ppm: Number(e.target.value) });
$('fft').onchange = (e) => cmd('spectrum', { fftSize: Number(e.target.value) });
$('fps').oninput = (e) => cmd('spectrum', { fps: Number(e.target.value) });
$('avg').oninput = (e) => cmd('spectrum', { averaging: Number(e.target.value) });
$('contrast').oninput = (e) => { contrast = Number(e.target.value); localStorage.setItem('subfloor.contrast', contrast); setText($('contrastText'), `${contrast} dB`); };
$('nrStrength').oninput = (e) => cmd('nr', { strength: Number(e.target.value) });
$('cwPitch').onchange = (e) => cmd('cwPitch', { hz: Number(e.target.value) });
$('audioFormat').onchange = (e) => cmd('recordingFormat', { audio: e.target.value });
$('iqFormat').onchange = (e) => cmd('recordingFormat', { iq: e.target.value });
$('preRoll').oninput = (e) => cmd('recordingFormat', { preRoll: Number(e.target.value) });
$('quit').onclick = () => { fetch('/api/quit', { method: 'POST', headers: { 'X-SubFloor': '1' } }); setTimeout(() => window.close(), 300); };

// Frequency entry.
function editFrequency() {
  const input = $('freqInput');
  input.hidden = false; $('freqText').hidden = true;
  input.value = S ? (S.vfoHz / 1e6).toFixed(6) : '';
  input.focus(); input.select();
}
function endEdit(commit) {
  const input = $('freqInput');
  if (input.hidden) return;
  if (commit) {
    const hz = parseFreq(input.value);
    if (hz) cmd('tune', { hz }); else showNotice('warning', `Not a frequency: ${input.value}`);
  }
  input.hidden = true; $('freqText').hidden = false;
}
$('freq').onclick = () => { if ($('freqInput').hidden) editFrequency(); };
$('freqInput').onkeydown = (e) => {
  if (e.key === 'Enter') endEdit(true);
  else if (e.key === 'Escape') endEdit(false);
  e.stopPropagation();
};
$('freqInput').onblur = () => endEdit(false);

// MARK: Spectrum interaction

const display = $('display');
function snapTune(hz) {
  const step = { cw: 10, usb: 100, lsb: 100, am: 1000, nfm: 2500, wfm: 100000 }[S.mode] || 100;
  return Math.round((hz - passbandOffset(S.mode, S.bandwidthHz)) / step) * step;
}
display.addEventListener('mousemove', (e) => {
  const r = display.getBoundingClientRect();
  hoverX = e.clientX - r.left;
  if (drag) {
    const dx = hoverX - drag.x;
    if (Math.abs(dx) > 3) drag.moved = true;
    if (drag.moved && view) {
      const hzPerPx = (drag.view.end - drag.view.start) / L.w;
      setViewLocal({ start: drag.view.start - dx * hzPerPx, end: drag.view.end - dx * hzPerPx });
    }
  }
  const h = $('hover');
  h.hidden = false;
  h.textContent = fmtHz(hzAt(hoverX));
  h.style.left = `${Math.min(hoverX + 10, r.width - 110)}px`;
  h.style.top = `${Math.max(4, e.clientY - r.top - 24)}px`;
  drawOverlay();
});
display.addEventListener('mouseleave', () => { hoverX = null; $('hover').hidden = true; drawOverlay(); });
display.addEventListener('mousedown', (e) => {
  if (e.button !== 0) return;
  drag = { x: e.clientX - display.getBoundingClientRect().left, view: shown(), moved: false };
});
window.addEventListener('mouseup', (e) => {
  if (!drag) return;
  const d = drag; drag = null;
  if (!S) return;
  const x = e.clientX - display.getBoundingClientRect().left;
  if (!d.moved) {
    if (x >= 0 && x <= L.w) cmd('tune', { hz: snapTune(hzAt(x)) });
  } else if (view) {
    setView(view);   // send the panned view
  } else {
    // At full span a drag moves the radio.
    const hzPerPx = (d.view.end - d.view.start) / L.w;
    cmd('center', { hz: Math.round(S.centerHz - (x - d.x) * hzPerPx) });
  }
});
function setViewLocal(v) {
  const c = capture(), width = v.end - v.start;
  const start = Math.max(c.start, Math.min(v.start, c.end - width));
  view = { start, end: start + width };
  drawAxis(); drawOverlay();
}
display.addEventListener('wheel', (e) => {
  e.preventDefault();
  if (!S) return;
  if (e.ctrlKey || e.shiftKey) {
    zoom(e.deltaY > 0 ? 1.25 : 0.8, hzAt(e.clientX - display.getBoundingClientRect().left));
  } else {
    cmd('nudge', { steps: e.deltaY > 0 ? -1 : 1 });
  }
}, { passive: false });
display.addEventListener('dblclick', () => setView(null));

// MARK: Keys

document.addEventListener('keydown', (e) => {
  if (!S) return;
  const t = e.target;
  if (t && (t.tagName === 'INPUT' || t.tagName === 'SELECT' || t.tagName === 'TEXTAREA') && t.type !== 'range' && t.type !== 'checkbox') return;
  if (e.ctrlKey || e.metaKey || e.altKey) return;
  const k = e.key;
  const modes = S.modes;
  const bwStep = { am: 1000, nfm: 2500, wfm: 10000, usb: 100, lsb: 100, cw: 50 }[S.mode];
  const act = {
    ' ': () => cmd('toggle'),
    'f': editFrequency, 'F': editFrequency,
    'ArrowLeft': () => cmd('nudge', { steps: -1 }),
    'ArrowRight': () => cmd('nudge', { steps: 1 }),
    'ArrowDown': () => cmd('nudge', { steps: -10 }),
    'ArrowUp': () => cmd('nudge', { steps: 10 }),
    'm': () => cmd('mode', { mode: modes[(modes.indexOf(S.mode) + 1) % modes.length] }),
    'M': () => cmd('mode', { mode: modes[(modes.indexOf(S.mode) + modes.length - 1) % modes.length] }),
    '[': () => cmd('bandwidth', { hz: S.bandwidthHz - bwStep }),
    ']': () => cmd('bandwidth', { hz: S.bandwidthHz + bwStep }),
    'q': () => cmd('squelch', { enabled: !S.squelch.enabled }),
    'n': () => cmd('nr', { enabled: !S.nr.enabled }),
    '-': () => cmd('volume', { value: Math.max(0, S.volume - 0.05) }),
    '=': () => cmd('volume', { value: Math.min(1, S.volume + 0.05) }),
    '+': () => cmd('volume', { value: Math.min(1, S.volume + 0.05) }),
    'r': () => { const r = S.recording.audio; cmd('record', { kind: 'audio', on: !(r.on && !r.auto) }); },
    'i': () => { const r = S.recording.iq; cmd('record', { kind: 'iq', on: !r.on }); },
    'a': () => cmd('autoRecord', { on: !S.recording.auto }),
    'b': () => cmd('bookmarkAdd', {}),
    'd': () => {
      const ids = [null, ...S.modem.modes.map((m) => m.id)];
      cmd('modem', { mode: ids[(ids.indexOf(S.modem.mode) + 1) % ids.length] });
    },
    'z': () => zoom(0.5), 'x': () => zoom(2), '0': () => setView(null),
    'Tab': () => document.body.classList.toggle('nopanel'),
    '?': () => selectTab('settings'),
    'Escape': hideNotice,
  }[k];
  if (act) { e.preventDefault(); act(); }
});

// MARK: Clock

setInterval(() => {
  if (!clockBase) return;
  const utc = clockBase.utc + performance.now() / 1000 - clockBase.at;
  setText($('utc'), new Date(utc * 1000).toISOString().slice(11, 19) + 'Z');
}, 250);

// MARK: Events

function connect() {
  const es = new EventSource('/api/events');
  es.addEventListener('state', (e) => onState(JSON.parse(e.data)));
  es.addEventListener('spectrum', (e) => onSpectrum(JSON.parse(e.data)));
  es.addEventListener('theme', (e) => applyTheme(JSON.parse(e.data)));
  es.onopen = () => {
    if (noticeFromEngine === 'lost') hideNotice();
    // The server streams one view for every window: make it this window's.
    cmd('view', view ? { startHz: view.start, endHz: view.end } : {});
  };
  es.onerror = () => {
    showNotice('error', 'Lost SubFloor. Reconnecting…', true);
    noticeFromEngine = 'lost';
  };
}
applyTheme({ background: '#0b1020', foreground: '#d8e2f0', dim: '#6b7a93', accent: '#5cd6ff', red: '#ff5c6c', green: '#4ddb78', yellow: '#ffb847', surface: '#131a2e' });
layout();
connect();
