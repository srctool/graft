// S0-6 spike (ADR-31), throwaway: draws the commit graph on a <canvas> from windows of rows served by
// `graph_spike serve`, and measures scrolling. No framework, no build step.
'use strict';

const ROW_H = 24;
const LANE_W = 10;
const CHUNK = 200;          // rows per request, like the `count` of graft.graph
const MAX_CHUNKS = 120;     // rows kept in memory: 24,000
const PALETTE = ['#61afef', '#e06c75', '#98c379', '#e5c07b', '#c678dd', '#56b6c2', '#d19a66', '#be5046', '#7ec8e3', '#b5cea8', '#f78c6c', '#a9a1e1'];

const canvas = document.getElementById('c');
const scroller = document.getElementById('scroller');
const spacer = document.getElementById('spacer');
const info = document.getElementById('info');
const out = document.getElementById('out');
const ctx = canvas.getContext('2d');

let status = { rows: 0, widest: 1, authors: [], done: false };
let cssW = 0, cssH = 0;
const chunks = new Map();   // chunk index -> { rows, runs }
const inflight = new Set();
const fetchMs = [];         // latency of every window request
let missingRows = 0;        // rows drawn as placeholders, summed over frames
let drawn = 0;

function resize() {
  const dpr = window.devicePixelRatio || 1;
  cssW = window.innerWidth; cssH = window.innerHeight;
  canvas.width = Math.round(cssW * dpr); canvas.height = Math.round(cssH * dpr);
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  draw();
}

async function pollStatus() {
  status = await (await fetch('/status')).json();
  spacer.style.height = status.rows * ROW_H + 'px';
  info.textContent = `${status.rows.toLocaleString()} rows, ${status.widest} lanes wide, ` +
    (status.done ? 'loaded' : 'loading…') +
    ` | first rows ${status.firstRowsMs} ms, full ${status.fullMs} ms, rss ${status.rssMb} MB`;
  if (!status.done) setTimeout(pollStatus, 400); else { chunks.clear(); draw(); }
}

function request(c) {
  if (chunks.has(c) || inflight.has(c)) return;
  inflight.add(c);
  const t0 = performance.now();
  fetch(`/rows?from=${c * CHUNK}&count=${CHUNK}`).then(r => r.json()).then(data => {
    fetchMs.push(performance.now() - t0);
    inflight.delete(c);
    chunks.set(c, data);
    if (chunks.size > MAX_CHUNKS) chunks.delete(chunks.keys().next().value); // oldest first
    scheduleDraw();
  }).catch(() => inflight.delete(c));
}

function laneX(lane) { return 8 + lane * LANE_W + LANE_W / 2; }
function color(c) { return PALETTE[c % PALETTE.length]; }

function draw() {
  const t0 = performance.now();
  ctx.clearRect(0, 0, cssW, cssH);
  const top = scroller.scrollTop;
  const first = Math.max(0, Math.floor(top / ROW_H));
  const last = Math.min(status.rows - 1, Math.ceil((top + cssH) / ROW_H));
  if (status.rows === 0) return;
  const graphW = 16 + Math.min(status.widest, 40) * LANE_W;
  const y = i => i * ROW_H - top;
  const wanted = new Set();
  for (let c = Math.floor(first / CHUNK); c <= Math.floor(last / CHUNK); c++) wanted.add(c);
  // Prefetch one chunk ahead and behind.
  wanted.add(Math.floor(first / CHUNK) - 1); wanted.add(Math.floor(last / CHUNK) + 1);
  for (const c of wanted) if (c >= 0 && c * CHUNK < status.rows) request(c);

  ctx.save();
  ctx.beginPath(); ctx.rect(0, 0, graphW, cssH); ctx.clip();
  ctx.lineWidth = 2;
  // Lines that pass through lanes: one vertical stroke per run and chunk.
  for (let c = Math.floor(first / CHUNK); c <= Math.floor(last / CHUNK); c++) {
    const data = chunks.get(c); if (!data) continue;
    for (const [lane, a, b, col] of data.runs) {
      if (lane >= 40) continue;
      const from = Math.max(a, first, c * CHUNK), to = Math.min(b, last, (c + 1) * CHUNK - 1);
      if (from > to) continue;
      ctx.strokeStyle = color(col);
      ctx.beginPath(); ctx.moveTo(laneX(lane), y(from)); ctx.lineTo(laneX(lane), y(to) + ROW_H); ctx.stroke();
    }
  }
  // Edges and nodes.
  for (let c = Math.floor(first / CHUNK); c <= Math.floor(last / CHUNK); c++) {
    const data = chunks.get(c); if (!data) continue;
    for (const row of data.rows) {
      if (row.i < first || row.i > last) continue;
      const yt = y(row.i), ym = yt + ROW_H / 2, yb = yt + ROW_H;
      for (const [kind, from, to, col] of row.e) {
        if (from >= 40 && to >= 40) continue;
        ctx.strokeStyle = color(col);
        ctx.beginPath();
        if (kind === 0) { ctx.moveTo(laneX(from), yt); ctx.lineTo(laneX(to), ym); }
        else { ctx.moveTo(laneX(from), ym); ctx.lineTo(laneX(to), yb); }
        ctx.stroke();
      }
      if (row.lane < 40) {
        ctx.fillStyle = color(row.color);
        ctx.beginPath(); ctx.arc(laneX(row.lane), ym, 4, 0, 6.2832); ctx.fill();
      }
    }
  }
  ctx.restore();

  // Text columns.
  ctx.font = '12px system-ui, sans-serif'; ctx.textBaseline = 'middle';
  const xs = graphW + 8, xh = Math.max(xs + 420, cssW - 330), xa = xh + 64, xd = xa + 110;
  let missing = 0;
  for (let i = first; i <= last; i++) {
    const data = chunks.get(Math.floor(i / CHUNK));
    const row = data && data.rows[i - Math.floor(i / CHUNK) * CHUNK];
    const ym = y(i) + ROW_H / 2;
    if (!row) {
      missing++;
      ctx.fillStyle = '#3e4451'; ctx.fillRect(xs, ym - 4, 160 + (i % 7) * 30, 8);
      continue;
    }
    ctx.fillStyle = '#abb2bf'; ctx.fillText(row.s, xs, ym, xh - xs - 8);
    ctx.fillStyle = '#7f848e';
    ctx.fillText(row.h.slice(0, 8), xh, ym);
    ctx.fillText(status.authors[row.a] || '', xa, ym, 100);
    ctx.fillText(new Date(row.t * 1000).toISOString().slice(0, 10), xd, ym);
  }
  missingRows += missing;
  drawn++;
  return performance.now() - t0;
}

let scheduled = false;
function scheduleDraw() {
  if (scheduled) return; scheduled = true;
  requestAnimationFrame(() => { scheduled = false; draw(); });
}
scroller.addEventListener('scroll', scheduleDraw, { passive: true });
window.addEventListener('resize', resize);

// ------------------------------------------------------------------ measurements
function pct(sorted, p) { return sorted[Math.min(sorted.length - 1, Math.floor(sorted.length * p))]; }
function summary(xs) {
  const s = [...xs].sort((a, b) => a - b);
  if (!s.length) return null;
  const f = v => Math.round(v * 100) / 100;
  return { n: s.length, p50: f(pct(s, .5)), p95: f(pct(s, .95)), p99: f(pct(s, .99)), max: f(s[s.length - 1]) };
}

// Scrolls programmatically for `seconds`, drawing synchronously in each animation frame, and records the time
// between frames and the cost of each draw. `rowsPerFrame` is the scroll speed.
function bench(name, rowsPerFrame, seconds) {
  return new Promise(resolve => {
    chunks.clear(); fetchMs.length = 0; missingRows = 0; drawn = 0;
    const total = status.rows * ROW_H, max = total - cssH;
    let pos = 0, last = null; const frames = [], draws = []; let framesWithBlank = 0, wrapped = 0;
    const start = performance.now();
    function frame(now) {
      if (last !== null) frames.push(now - last);
      last = now;
      pos += rowsPerFrame * ROW_H; if (pos > max) { pos = 0; wrapped++; }
      scroller.scrollTop = pos;
      const before = missingRows;
      draws.push(draw());
      if (missingRows > before) framesWithBlank++;
      if (now - start < seconds * 1000) requestAnimationFrame(frame);
      else {
        const slow = frames.filter(f => f > 1000 / 60 * 1.5).length;
        resolve({
          name, rowsPerFrame, seconds, rowsScrolled: Math.round(pos / ROW_H) + wrapped * status.rows,
          frameMs: summary(frames), drawMs: summary(draws), fetchMs: summary(fetchMs),
          framesOver25ms: slow, frames: frames.length, framesWithBlankRows: framesWithBlank,
          fps: Math.round(frames.length / ((now - start) / 1000) * 10) / 10,
        });
      }
    }
    requestAnimationFrame(frame);
  });
}

// The same scroll, without waiting for animation frames. A background page (hidden Browser pane) gets about one
// frame per second, which says nothing about drawing cost. Here each step sets the scroll position, draws, and if
// rows are still missing waits for their windows, then records how long the step took: the time a frame would
// need if the display asked for one at once. It does not measure the compositor.
function benchSteps(name, rowsPerFrame, steps) {
  return new Promise(resolve => {
    chunks.clear(); fetchMs.length = 0; missingRows = 0; drawn = 0;
    const max = status.rows * ROW_H - cssH;
    let pos = 0, n = 0, wrapped = 0, blank = 0; const stepMs = [], drawMs = [];
    function step() {
      if (n++ === steps) {
        const over = stepMs.filter(x => x > 1000 / 60).length;
        return resolve({ name, rowsPerFrame, steps, wrapped, stepMs: summary(stepMs), drawMs: summary(drawMs),
          fetchMs: summary(fetchMs), stepsOver16_7ms: over, stepsWithBlankRows: blank });
      }
      const t0 = performance.now();
      pos += rowsPerFrame * ROW_H; if (pos > max) { pos = 0; wrapped++; }
      scroller.scrollTop = pos;
      let before = missingRows, d = draw(); drawMs.push(d);
      if (missingRows === before) { stepMs.push(performance.now() - t0); return setTimeout(step, 0); }
      blank++;
      (function wait() {
        before = missingRows; draw();
        if (missingRows === before) { stepMs.push(performance.now() - t0); setTimeout(step, 0); }
        else setTimeout(wait, 1);
      })();
    }
    step();
  });
}

// Jumps to a random place, as a scrollbar drag does, and times how long until every visible row has data.
function jumps(count) {
  return new Promise(resolve => {
    const waits = []; let n = 0;
    function jump() {
      if (n++ === count) return resolve({ name: 'jumps', jumps: count, untilRowsVisibleMs: summary(waits) });
      const t0 = performance.now();
      scroller.scrollTop = Math.floor(Math.random() * (status.rows - 100)) * ROW_H;
      draw();
      (function wait() {
        const before = missingRows; const d = draw();
        if (missingRows === before) { waits.push(performance.now() - t0); setTimeout(jump, 100); }
        else setTimeout(wait, 1);
      })();
    }
    jump();
  });
}

async function run(which) {
  out.textContent = `running ${which}…`;
  let result;
  if (which === 'flick') result = await bench('flick', 40, 10);
  else if (which === 'steady') result = await bench('steady', 3, 10);
  else if (which === 'flick-steps') result = await benchSteps('flick-steps', 40, 3000);
  else if (which === 'steady-steps') result = await benchSteps('steady-steps', 3, 3000);
  else result = await jumps(40);
  window.__results = window.__results || {}; window.__results[which] = result;
  out.textContent = JSON.stringify(result, null, 1);
  return result;
}
window.runBench = run;
for (const k of ['flick', 'steady', 'jump']) document.getElementById('b-' + k).onclick = () => run(k === 'jump' ? 'jumps' : k);

resize();
pollStatus();
