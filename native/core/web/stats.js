// The dashboard's Statistics tab: traffic as a graph (uPlot), live or over a longer time, and what each card used this
// month. Loaded by the page (webui.rs) when the tab is opened; T, $, esc, hdr and load are the page's.
// Names are the user's own: they are set as text, never as HTML.
"use strict";
(() => {
  const RANGES = ["live", "hour", "day", "month"];
  // seconds in one point, and how often it is asked for (ms)
  const SECS = { live: 1, hour: 60, day: 3600, month: 86400 };
  const EVERY = { live: 1000, hour: 10000, day: 10000, month: 10000 };
  // more lines than there are colours: the smallest are drawn as one
  const COLORS = 8;
  const POINTS = 60;

  let root = null, data = null, plot = null, shape = "", lines = [], top_ = 1024, timer = 0, turn = 0;
  const kept = (k, d) => sessionStorage.getItem("pd_st_" + k) || d;
  const at = { range: kept("range", "live"), mode: Number(kept("mode", 0)), key: kept("key", "") };
  if (!RANGES.includes(at.range)) at.range = "live";
  if (![0, 1, 2].includes(at.mode)) at.mode = 0;
  const keep = () => { for (const k in at) sessionStorage.setItem("pd_st_" + k, at[k]); };

  const el = (tag, cls, text) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text !== undefined) e.textContent = text;
    return e;
  };
  const css = name => getComputedStyle(document.documentElement).getPropertyValue(name).trim();

  // ---- figures, as the app says them ----
  function size(n) {
    for (const u of ["B", "KB", "MB", "GB"]) {
      if (n < 1024) return (u == "B" ? n.toFixed(0) : n.toFixed(1)) + "\u00a0" + u;
      n /= 1024;
    }
    return n.toFixed(2) + "\u00a0TB";
  }
  const rate = n => size(n) + "/s";
  const both = p => `↓\u00a0${size(p[1])}  ↑\u00a0${size(p[0])}`;
  const ago = n => n ? T.ago[RANGES.indexOf(at.range)].replace("{n}", n) : T.now;
  // a round top over the peak (at least 1 KB/s), so its four parts are round too
  function roundTop(peak) {
    peak = Math.max(peak, 1024);
    let unit = 1;
    while (peak / unit >= 1024 && unit < 1024 ** 4) unit *= 1024;
    const step = peak / unit / 4, mag = 10 ** Math.floor(Math.log10(step));
    const m = [1, 2, 2.5, 5, 10].find(m => m * mag >= step * (1 - 1e-9)) || 10;
    return 4 * m * mag * unit;
  }
  // the points named under the graph: back from now by a round step
  function named(n) {
    const last = n - 1, step = [1, 2, 5, 10, 15, 30].find(s => last / s <= 4) || 60, out = [];
    for (let i = last; i >= 0; i -= step) out.unshift(i);
    return out;
  }

  // ---- the lines ----
  function hue(c) {
    const [r, g, b] = [1, 3, 5].map(i => parseInt(c.slice(i, i + 2), 16));
    const most = Math.max(r, g, b), d = Math.max(most - Math.min(r, g, b), 1);
    return 60 * (most == r ? (g - b) / d : most == g ? (b - r) / d + 2 : (r - g) / d + 4);
  }
  const near = (a, b) => { const d = (hue(a) - hue(b) + 720) % 360; return Math.min(d, 360 - d) < 25; };
  const sum = v => v.reduce((a, b) => a + b, 0);
  function source() { return data.cards.find(c => c.id == at.key) || data.all; }
  function makeLines() {
    const secs = SECS[at.range];
    if (at.mode == 0) {
      const v = source().values;
      const of = i => v.length ? v.map(p => p[i] / secs) : Array(POINTS).fill(0);
      return [{ name: T.down, color: css("--s1"), values: of(1), wash: true },
              { name: T.up, color: css("--s2"), values: of(0), wash: true }];
    }
    const cards = at.mode == 1;
    const sources = cards ? data.cards : data.exits;
    const given = c => /^#[0-9a-f]{6}$/i.test(c || "") ? c : "";
    // the colours to give out: those that look like one the user gave only when the others are used up
    const theirs = sources.map(s => given(s.color)).filter(Boolean);
    const slots = Array.from({ length: COLORS }, (_, i) => css("--s" + (i + 1)));
    const alike = c => theirs.some(t => near(c, t));
    const give = [...slots.filter(c => !alike(c)), ...slots.filter(alike)];
    let own = 0;
    let all = sources.map(s => ({ name: s.name, color: given(s.color), place: given(s.color) ? -1 : own++ % give.length,
      on: cards && at.range == "live" && s.running, values: s.values.map(p => (cards ? p[0] + p[1] : p) / secs) }))
      .filter(l => l.values.length && (l.on || l.values.some(v => v > 0)));
    if (all.length > COLORS) {
      const least = [...all].sort((a, b) => sum(b.values) - sum(a.values)).slice(COLORS - 1);
      const n = Math.max(...least.map(l => l.values.length));
      all = all.filter(l => !least.includes(l));
      all.push({ name: T.other, color: css("--dim"), values: Array.from({ length: n }, (_, i) => sum(least.map(l => l.values[i] || 0))) });
    }
    // (a colour goes by the place in the list, so it stays when others come and go; the next one only where two shown
    // would have the same)
    const used = new Set();
    for (const l of all.filter(l => !l.color)) {
      const next = give.map((_, k) => (l.place + k) % give.length).find(k => !used.has(k)) ?? l.place;
      used.add(next);
      l.color = give[next];
    }
    return all;
  }

  // ---- the graph ----
  const count = () => lines.length ? lines[0].values.length : 0;
  function draw() {
    lines = makeLines();
    const peak = Math.max(0, ...lines.flatMap(l => l.values));
    top_ = roundTop(peak);
    const r = RANGES.indexOf(at.range);
    $("#st-title").textContent = T.stat_titles[r];
    $("#st-peak").textContent = lines.length ? T.peak.replace("{fmt_rate}", rate(peak)) : "\u00a0";
    $("#st-empty").textContent = lines.length ? "" : r ? T.quiet : at.mode == 1 ? T.no_card : T.quiet_minute;
    const box = $("#st-chart");
    box.setAttribute("aria-label", T.stat_titles[r] + ". " +
      (lines.map(l => `${l.name}: ${rate(l.values[l.values.length - 1] || 0)}`).join(", ") || $("#st-empty").textContent));
    const xs = Array.from({ length: count() }, (_, i) => i);
    const table = [xs, ...lines.map(l => l.values)];
    // (made again only when its lines are others: else the point under the finger would be lost each second)
    const now = JSON.stringify([at.range, xs.length, lines.map(l => [l.name, l.color])]);
    if (plot && now == shape) {
      plot.setData(table);
    } else {
      if (plot) plot.destroy();
      plot = lines.length ? new uPlot(options(box.clientWidth), table, box) : null;
      shape = now;
      if (plot) touch(plot);
    }
    tip();
    legend();
    values();
  }
  function options(width) {
    const font = "12px system-ui,-apple-system,'Segoe UI',sans-serif", dim = css("--dim"), grid = css("--line") + "99";
    const widest = (u, v) => {
      u.ctx.save();
      u.ctx.font = font;
      const w = Math.max(0, ...(v || []).map(s => u.ctx.measureText(s).width));
      u.ctx.restore();
      return Math.ceil(w) + 12;
    };
    return {
      width, height: 220, padding: [10, 24, 0, 0], legend: { show: false },
      cursor: { y: false, drag: { x: false, y: false }, points: { size: 10, width: 2, stroke: () => css("--card"), fill: (_, i) => lines[i - 1].color } },
      scales: { x: { time: false, range: () => [0, Math.max(count() - 1, 1)] }, y: { range: () => [0, top_] } },
      axes: [
        { stroke: dim, font, grid: { show: false }, ticks: { show: false }, gap: 6, size: 28,
          splits: () => named(count()), values: (_, s) => s.map(i => ago(count() - 1 - i)) },
        { stroke: dim, font, grid: { stroke: grid, width: 1 }, ticks: { show: false }, gap: 6, size: widest,
          splits: () => [0, 1, 2, 3, 4].map(k => k * top_ / 4), values: (_, s) => s.map(v => rate(v).replace(".0\u00a0", "\u00a0")) },
      ],
      series: [{}, ...lines.map(l => ({ stroke: l.color, width: 2, fill: l.wash ? l.color + "1a" : undefined,
        points: { show: false } }))],
      hooks: { setCursor: [tip] },
    };
  }
  // a finger along the graph reads it as the pointer does (up and down still scrolls the page)
  function touch(u) {
    const move = e => {
      const b = u.over.getBoundingClientRect(), t = e.touches[0];
      u.setCursor({ left: Math.min(Math.max(t.clientX - b.left, 0), b.width), top: 0 });
    };
    u.over.style.touchAction = "pan-y";
    u.over.addEventListener("touchstart", move, { passive: true });
    u.over.addEventListener("touchmove", move, { passive: true });
  }
  function keys(e) {
    const n = count();
    if (!plot || !["ArrowLeft", "ArrowRight", "Home", "End", "Escape"].includes(e.key)) return;
    e.preventDefault();
    if (e.key == "Escape") return plot.setCursor({ left: -10, top: -10 });
    const i = plot.cursor.idx ?? n;
    const to = { ArrowLeft: i - 1, ArrowRight: i + 1, Home: 0, End: n - 1 }[e.key];
    plot.setCursor({ left: plot.valToPos(Math.min(Math.max(to, 0), n - 1), "x"), top: 0 });
  }
  const key = color => { const k = el("span", "st-key"); k.style.background = color; return k; };
  // the point under the pointer: when it was, and what each line was then
  function tip() {
    const t = $("#st-tip"), i = plot ? plot.cursor.idx : null;
    if (!t) return;
    t.hidden = i == null || plot.cursor.left < 0;
    if (t.hidden) return;
    t.replaceChildren(el("div", "sub", ago(count() - 1 - i)), ...lines.map(l => {
      const row = el("div", "st-row");
      row.append(key(l.color), el("b", "", rate(l.values[i] || 0)), el("span", "sub", l.name));
      return row;
    }));
    const box = $("#st-chart"), x = plot.over.offsetLeft + plot.valToPos(i, "x");
    const right = x + 12 + t.offsetWidth <= box.clientWidth;
    t.style.left = Math.max(0, right ? x + 12 : x - 12 - t.offsetWidth) + "px";
  }
  function legend() {
    $("#st-legend").replaceChildren(...lines.map(l => {
      const e = el("span", "st-row");
      e.append(key(l.color), el("span", "", l.name));
      if (at.range == "live") e.append(el("b", "", rate(l.values[l.values.length - 1] || 0)));
      return e;
    }));
  }
  // the graph's values as a table, the latest first (filled in only while it is open)
  function values() {
    const d = $("#st-table");
    d.hidden = !lines.length;
    if (!d.open || !lines.length) return;
    const table = el("table"), head = el("tr"), n = count();
    head.append(el("th", "", T.time), ...lines.map(l => el("th", "", l.name)));
    table.append(head);
    for (let i = n - 1; i >= 0; i--) {
      const tr = el("tr");
      tr.append(el("td", "", ago(n - 1 - i)), ...lines.map(l => el("td", "", rate(l.values[i] || 0))));
      table.append(tr);
    }
    const box = d.querySelector(".scroll"), y = box.scrollTop;
    box.replaceChildren(table);
    box.scrollTop = y;
  }

  // ---- the figures and the month ----
  function figures() {
    const s = at.mode == 0 ? source() : data.all;
    $("#st-today").textContent = both(s.today);
    $("#st-month").textContent = both(s.month);
    // (written again only when it changed: a list someone has open would close)
    const pick = $("#st-source"), names = JSON.stringify(data.cards.map(c => [c.id, c.name]));
    if (pick.dataset.names != names) {
      pick.dataset.names = names;
      pick.replaceChildren(new Option(T.total, ""), ...data.cards.map(c => new Option(c.name, c.id)));
    }
    if (document.activeElement != pick) pick.value = data.cards.some(c => c.id == at.key) ? at.key : "";
    $("#st-source-row").hidden = at.mode != 0;
  }
  function month() {
    $("#st-cards-title").hidden = !data.cards.length;
    $("#st-cards").replaceChildren(...data.cards.map(c => {
      const row = el("div", "row"), box = el("div", "grow"), line = el("div", "st-line"), used = c.month[0] + c.month[1];
      line.append(el("span", "name grow", c.name), el("span", "st-num", size(used)));
      box.append(line, el("div", "sub", both(c.month)));
      if (c.limit > 0) {
        const part = used / c.limit, bar = el("div", "st-bar" + (part >= 1 ? " full" : "")), fill = el("div");
        fill.style.width = Math.min(part, 1) * 100 + "%";
        bar.append(fill);
        box.append(bar, el("div", "sub", `${T.limit}: ${size(c.limit)} · ${Math.floor(part * 100)}%`));
      }
      row.append(box);
      return row;
    }));
  }

  // ---- the tab ----
  function group(id, label, names, now, pick) {
    const g = el("div", "st-seg");
    g.id = id;
    g.setAttribute("role", "group");
    g.setAttribute("aria-label", label);
    names.forEach((name, i) => {
      const b = el("button", "", name);
      b.type = "button";
      b.setAttribute("aria-pressed", i == now);
      b.onclick = () => {
        [...g.children].forEach((x, k) => x.setAttribute("aria-pressed", k == i));
        pick(i);
        keep();
      };
      g.append(b);
    });
    return g;
  }
  function build() {
    root.innerHTML = `<div id="st-pick"></div>
      <div id="st-source-row" class="field langrow"><label for="st-source">${esc(T.source)}</label><select id="st-source"></select></div>
      <div class="st-tiles"><div class="list st-tile"><div class="sub">${esc(T.today)}</div><div id="st-today">\u00a0</div></div>
      <div class="list st-tile"><div class="sub">${esc(T.this_month)}</div><div id="st-month">\u00a0</div></div></div>
      <div class="list st-card"><div class="name" id="st-title"></div><div class="sub" id="st-peak">\u00a0</div>
      <div id="st-chart" role="figure" tabindex="0"><div id="st-empty" class="sub"></div><div id="st-tip" hidden></div></div>
      <div id="st-legend"></div>
      <details id="st-table" hidden><summary>${esc(T.as_table)}</summary><div class="scroll" tabindex="0"></div></details></div>
      <h2 id="st-cards-title" hidden>${esc(T.cards)} · ${esc(T.this_month)}</h2><div class="list" id="st-cards"></div>`;
    $("#st-title").textContent = T.stat_titles[RANGES.indexOf(at.range)];
    $("#st-pick").append(
      group("st-range", T.time, T.ranges, RANGES.indexOf(at.range), i => { at.range = RANGES[i]; ask(); }),
      group("st-mode", T.kind, T.modes, at.mode, i => { at.mode = i; show(); }));
    $("#st-source").onchange = e => { at.key = e.target.value; keep(); e.target.blur(); show(); };
    $("#st-table").ontoggle = () => { if (data) values(); };
    $("#st-chart").onkeydown = keys;
  }
  // (what is there is for another time while a new one is on its way: it stays, paler)
  function show() {
    const fits = data && data.range == at.range;
    $("#st-chart").classList.toggle("old", !fits);
    if (!fits) return;
    figures();
    draw();
    month();
  }
  async function ask() {
    const mine = ++turn, here = root, range = at.range;
    clearTimeout(timer);
    let wait = EVERY[range];
    if (!document.hidden) {
      try {
        const r = await fetch("stats/" + range, { cache: "no-store", headers: hdr(), credentials: "same-origin" });
        if (mine != turn || !here.isConnected) return;
        if (r.status == 401) return load();
        const d = r.ok ? await r.json() : {};
        if (mine != turn || !here.isConnected) return;
        // (the app makes them from the first question on: there in a second)
        if (d.range == range) { data = d; show(); } else wait = 400;
      } catch (e) { /* (the page says that RouteDock does not answer) */ }
    } else show();
    if (mine == turn && here.isConnected) timer = setTimeout(ask, wait);
  }

  const again = () => { if (root && root.isConnected && data) { shape = ""; show(); } };
  matchMedia("(prefers-color-scheme:dark)").addEventListener("change", again);
  addEventListener("resize", () => { if (plot && root.isConnected) plot.setSize({ width: $("#st-chart").clientWidth, height: 220 }); });
  document.addEventListener("visibilitychange", () => { if (!document.hidden && root && root.isConnected) ask(); });

  // (it ends by itself when the page puts something else in its place)
  window.openStats = into => {
    if (plot) plot.destroy();
    plot = null;
    shape = "";
    root = into;
    build();
    if (data) show();
    ask();
  };
})();
