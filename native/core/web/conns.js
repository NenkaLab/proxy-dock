// The dashboard's connections: what is open through the cards now, filtered by words, one or all that are shown closed.
// Beside the statistics (the page loads this when it is opened); T, $, esc, icon, hdr, post and load are the page's.
// Sites and names come from outside: they are set as text, never as HTML.
"use strict";
(() => {
  const EVERY = 2000;
  // rows drawn at most (the rest are counted; the filter looks through all), and those over that keep their place
  const MOST = 200, MOST_OVER = 50;
  // after a touch the rows stay where they are for so long
  const STILL = 3000;

  let root = null, all = [], known = false, turn = 0, timer = 0, over = false, touched = 0, words = [];
  const rows = new Map();
  const el = (tag, cls, text) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text !== undefined) e.textContent = text;
    return e;
  };
  function size(n) {
    for (const u of ["B", "KB", "MB", "GB"]) {
      if (n < 1024) return (u == "B" ? n.toFixed(0) : n.toFixed(1)) + "\u00a0" + u;
      n /= 1024;
    }
    return n.toFixed(2) + "\u00a0TB";
  }
  const flow = (down, up, per) => `↓\u00a0${size(down)}${per}\u00a0↑\u00a0${size(up)}${per}`;
  function age(s) {
    s = Math.max(0, Math.floor(s));
    return s < 60 ? s + "s" : s < 3600 ? `${Math.floor(s / 60)}m ${s % 60}s` : `${Math.floor(s / 3600)}h ${Math.floor(s / 60) % 60}m`;
  }

  // ---- the list ----
  // (nothing moves under a pointer, a finger or the keyboard: what is over stays, paler, and new ones come last)
  const held = () => over || Date.now() - touched < STILL || !!$("#cn-list").querySelector(":focus-visible");
  function take(d) {
    known = true;
    const fresh = d.list.map(c => {
      const detail = [c.program, c.card_name, c.exit_name && "→ " + c.exit_name, c.rule == "final" ? "" : c.rule, c.who,
        flow(c.down, c.up, ""), age(d.now - c.start)].filter(Boolean).join(" · ");
      return { key: c.card + " " + c.id, card: c.card, id: c.id, udp: c.udp, target: c.target, detail,
        up: c.rate_up, down: c.rate_down, text: (c.target + " " + detail).toLowerCase(), over: false };
    });
    if (held()) {
      const now = new Map(fresh.map(c => [c.key, c]));
      all = all.map(c => {
        const n = now.get(c.key);
        now.delete(c.key);
        return n || { ...c, over: true, up: 0, down: 0 };
      });
      all.push(...now.values());
      if (all.filter(c => c.over).length > MOST_OVER) all = all.filter(c => !c.over);
    } else all = fresh;
    draw();
  }
  const shown = () => all.filter(c => words.every(w => c.text.includes(w)));
  function row(c) {
    let r = rows.get(c.key);
    if (!r) {
      const e = el("div", "row"), box = el("div", "grow"), b = el("button", "icon");
      e.setAttribute("role", "listitem");
      r = { e, kind: el("span", "cn-kind" + (c.udp ? " udp" : ""), c.udp ? "UDP" : "TCP"), name: el("div", "cn-name"),
        rate: el("div", "sub run"), sub: el("div", "sub"), b };
      b.type = "button";
      b.innerHTML = icon("close");
      b.setAttribute("aria-label", T.close_conn + " " + c.target);
      b.title = T.close_conn;
      b.onclick = () => close([c]);
      box.append(r.name, r.rate, r.sub);
      e.append(r.kind, box, b);
      rows.set(c.key, r);
    }
    const put = (e, t) => { if (e.textContent != t) e.textContent = t; };
    put(r.name, c.target);
    put(r.sub, c.detail);
    // (once there, its line stays: the rows below would jump)
    put(r.rate, c.up + c.down > 0 ? flow(c.down, c.up, "/s") : r.rate.textContent && "\u00a0");
    r.e.classList.toggle("over", c.over);
    // (not "disabled": the focus would be lost)
    r.b.setAttribute("aria-disabled", c.over);
    return r.e;
  }
  function draw() {
    const list = $("#cn-list"), some = shown(), open = some.filter(c => !c.over), sum = k => open.reduce((a, c) => a + c[k], 0);
    // (a row stays the same element: the one with the focus keeps it)
    some.slice(0, MOST).forEach((c, i) => {
      const e = row(c);
      if (list.children[i] != e) list.insertBefore(e, list.children[i] || null);
    });
    while (list.children.length > Math.min(some.length, MOST)) list.lastChild.remove();
    for (const [k, r] of rows) if (!r.e.isConnected) rows.delete(k);
    list.hidden = !some.length;
    $("#cn-more").textContent = some.length > MOST ? T.more.replace("{n}", some.length - MOST) : "";
    $("#cn-empty").textContent = some.length || !known ? "" : all.length ? T.no_match : T.no_conns;
    $("#cn-sum").textContent = !known ? "\u00a0" : T.conn_sum.replace("↓ ", "↓\u00a0").replace("↑ ", "↑\u00a0").replace("{n}", open.length)
      .replace("{total}", all.filter(c => !c.over).length).replace("{down}", size(sum("down"))).replace("{up}", size(sum("up")));
    $("#cn-all").disabled = !open.length;
  }

  // ---- closing ----
  async function close(list) {
    const cards = new Map();
    for (const c of list) if (!c.over) cards.set(c.card, [...(cards.get(c.card) || []), c.id]);
    for (const [card, ids] of cards) {
      // (a request holds 64 KB)
      for (let i = 0; i < ids.length; i += 1000) {
        try {
          const r = await post("do", { args: ["close-connections", card, ids.slice(i, i + 1000).join(",")] });
          if (r.status == 401) return load();
        } catch (e) { return; }
      }
    }
    clearTimeout(timer);
    timer = setTimeout(ask, 1200);
  }

  // ---- asking ----
  async function ask() {
    const mine = ++turn, here = root;
    clearTimeout(timer);
    let wait = EVERY;
    if (!document.hidden) {
      try {
        const r = await fetch("conns", { cache: "no-store", headers: hdr(), credentials: "same-origin" });
        if (mine != turn || !here.isConnected) return;
        if (r.status == 401) return load();
        // (without sign-in anyone with the address could read which sites are open: not told)
        const off = r.status == 403;
        $("#cn-off").hidden = !off;
        $("#cn-on").hidden = off;
        if (r.ok) {
          const d = await r.json();
          if (mine != turn || !here.isConnected) return;
          // (the app makes the list from the first question on: there in a second)
          if (d.list) take(d); else wait = 400;
        }
      } catch (e) { /* (the page says that RouteDock does not answer) */ }
    }
    if (mine == turn && here.isConnected) timer = setTimeout(ask, wait);
  }
  document.addEventListener("visibilitychange", () => { if (!document.hidden && root && root.isConnected) ask(); });

  // (it ends by itself when the page puts something else in its place)
  window.openConns = into => {
    root = into;
    all = [];
    words = [];
    known = over = false;
    touched = 0;
    rows.clear();
    root.innerHTML = `<div class="list cn-off" id="cn-off" hidden>${esc(T.conns_off)}</div><div id="cn-on">
      <input type="text" id="cn-find" autocomplete="off" autocapitalize="none" spellcheck="false" placeholder="${esc(T.conn_filter)}" aria-label="${esc(T.conn_filter)}">
      <div class="cn-head"><div class="sub grow" id="cn-sum">\u00a0</div><button type="button" class="tonal" id="cn-all" disabled>${esc(T.close_shown)}</button></div>
      <div class="list" id="cn-list" role="list" aria-label="${esc(T.conns)}" hidden></div>
      <div class="sub cn-note" id="cn-empty"></div><div class="sub cn-note" id="cn-more"></div></div>`;
    $("#cn-find").oninput = e => { words = e.target.value.toLowerCase().split(/\s+/).filter(Boolean); draw(); };
    $("#cn-all").onclick = () => close(shown());
    const list = $("#cn-list");
    list.onpointerenter = e => { if (e.pointerType == "mouse") over = true; };
    list.onpointerleave = () => { over = false; };
    for (const t of ["touchstart", "touchmove"]) list.addEventListener(t, () => { touched = Date.now(); }, { passive: true });
    ask();
  };
})();
