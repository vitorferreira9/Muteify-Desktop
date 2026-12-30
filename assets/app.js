// Pointer gestures and keys that single events cannot describe. Each finished gesture is sent
// to Rust as one message; `ui::shell` reads them.
const send = (message) => dioxus.send(message);

// Covers that fail to load leave the generated gradient under them visible.
document.addEventListener("error", (e) => { if (e.target.tagName === "IMG") e.target.classList.add("failed"); }, true);
document.addEventListener("load", (e) => { if (e.target.tagName === "IMG") e.target.classList.remove("failed"); }, true);
document.addEventListener("contextmenu", (e) => { if (!e.target.closest("input, textarea, .code, .plain")) e.preventDefault(); });

const typing = () => {
  const el = document.activeElement;
  return el?.tagName === "TEXTAREA" || (el?.tagName === "INPUT" && el.type !== "range");
};
// Ctrl+Alt is AltGr to Windows, and where that types a symbol the page is told of neither key.
const altGr = (e) => e.getModifierState("AltGraph");
// A shortcut being recorded hears them as they were pressed.
document.addEventListener("keydown", (e) => {
  if (!e.isTrusted || !altGr(e) || (e.ctrlKey && e.altKey) || !e.target.closest?.("[data-recording]")) return;
  e.preventDefault();
  e.stopImmediatePropagation();
  const { key, code, shiftKey, metaKey } = e;
  e.target.dispatchEvent(new KeyboardEvent("keydown", { key, code, shiftKey, metaKey, ctrlKey: true, altKey: true, bubbles: true, cancelable: true }));
}, true);

// The keys held, as `overlay::shortcut` writes them.
const combination = (e) => {
  const key = /^[a-z]$/i.test(e.key) ? `Key${e.key.toUpperCase()}` : e.code || e.key;
  return [(e.ctrlKey || altGr(e)) && "Ctrl", (e.altKey || altGr(e)) && "Alt", e.shiftKey && "Shift", e.metaKey && "Super", key].filter(Boolean).join("+");
};
document.addEventListener("keydown", (e) => {
  // The settings are recording a shortcut.
  if (e.target.closest?.("[data-recording]")) return;
  const keys = combination(e);
  const action = window.shortcuts?.[keys];
  // In a field, AltGr types symbols and these keys move or erase.
  const text = typing() && (altGr(e) || /(Arrow\w+|Home|End|Insert|Delete)$/.test(keys));
  if (action && !text) {
    e.preventDefault();
    // Held down, only the volume goes on.
    if (!e.repeat || action.startsWith("volume")) send({ kind: "shortcut", id: action });
  } else if (e.key === "Escape" || (e.altKey && e.key === "ArrowLeft")) {
    e.preventDefault();
    send({ kind: "back" });
  } else if (e.altKey && e.key === "ArrowRight") {
    e.preventDefault();
    send({ kind: "forward" });
  } else if (e.ctrlKey && (e.key === "f" || e.key === "k")) {
    e.preventDefault();
    send({ kind: "search" });
  } else if (typing()) {
    return;
  } else if (e.key === "Delete") {
    send({ kind: "delete" });
  } else if (e.ctrlKey && e.key === "z") {
    send({ kind: "undo" });
  } else if (e.key === " " && !document.activeElement?.closest("button, [role=button]")) {
    e.preventDefault();
    send({ kind: "toggle" });
  } else if (e.ctrlKey && e.key === "ArrowRight") {
    send({ kind: "next" });
  } else if (e.ctrlKey && e.key === "ArrowLeft") {
    send({ kind: "previous" });
  } else if ((e.key === "Enter" || e.key === " ") && document.activeElement?.getAttribute("role") === "button") {
    e.preventDefault();
    const el = document.activeElement;
    // A song plays with a double click; with the keyboard, Enter is enough.
    if (el.matches(".song")) el.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
    else el.click();
  }
});
document.addEventListener("mouseup", (e) => {
  if (e.button === 3 || e.button === 4) {
    e.preventDefault();
    send({ kind: e.button === 3 ? "back" : "forward" });
  }
});
window.addEventListener("focus", () => send({ kind: "focus" }));

// The names of the columns get a background once the songs pass under them.
document.addEventListener("scroll", (e) => {
  const columns = e.target.querySelector?.(".columns");
  if (columns) columns.toggleAttribute("data-stuck", columns.getBoundingClientRect().top <= e.target.getBoundingClientRect().top);
}, { capture: true, passive: true });

// Where a menu opens: at the pointer, or under the control used with the keyboard.
document.addEventListener("pointerdown", (e) => { window.lastPoint = { x: e.clientX, y: e.clientY }; }, true);
document.addEventListener("keydown", (e) => {
  if (e.key !== "Enter" && e.key !== " ") return;
  const box = document.activeElement?.getBoundingClientRect();
  if (box) window.lastPoint = { x: box.left, y: box.bottom };
}, true);

let drag = null;
let swallowClick = false;
document.addEventListener("click", (e) => {
  if (!swallowClick) return;
  swallowClick = false;
  e.stopPropagation();
  e.preventDefault();
}, true);

// Drags a row of a [data-reorder] list.
document.addEventListener("pointerdown", (e) => {
  swallowClick = false;
  if (e.button !== 0 || e.target.closest("button, input")) return;
  const row = e.target.closest("[data-drag]");
  if (row) {
    const list = row.closest("[data-reorder]");
    const rows = [...list.querySelectorAll("[data-drag]")];
    const scroller = list.closest(".side-body, .screen");
    const from = rows.indexOf(row);
    drag = { row, list, rows, scroller, from, to: from, y: e.clientY, live: false, tops: rows.map((r) => r.offsetTop), start: scroller.scrollTop, id: e.pointerId };
  }
});

const place = () => {
  const d = drag;
  const dy = d.lastY - d.y + (d.scroller.scrollTop - d.start);
  d.row.style.transform = `translateY(${dy}px)`;
  const step = d.tops.length > 1 ? Math.abs(d.tops[1] - d.tops[0]) : 0;
  const top = d.tops[d.from] + dy;
  d.to = d.tops.reduce((best, t, i) => (Math.abs(t - top) < Math.abs(d.tops[best] - top) ? i : best), d.from);
  d.rows.forEach((r, i) => {
    if (r === d.row) return;
    const shift = i > d.from && i <= d.to ? -step : i < d.from && i >= d.to ? step : 0;
    r.style.transition = "transform .18s";
    r.style.transform = shift ? `translateY(${shift}px)` : "";
  });
};

const autoScroll = () => {
  if (!drag?.live) return;
  const box = drag.scroller.getBoundingClientRect();
  const speed = drag.lastY > box.bottom - 150 ? 10 : drag.lastY < box.top + 70 ? -10 : 0;
  if (speed) { drag.scroller.scrollTop += speed; place(); }
  requestAnimationFrame(autoScroll);
};

document.addEventListener("pointermove", (e) => {
  const d = drag;
  if (!d || e.pointerId !== d.id) return;
  d.lastY = e.clientY;
  if (!d.live) {
    if (Math.abs(e.clientY - d.y) < 6) return;
    d.live = true;
    d.row.classList.add("dragging");
    d.row.style.transition = "none";
    requestAnimationFrame(autoScroll);
  }
  place();
});

const settle = (rows) => rows.forEach((r) => {
  r.style.transition = "none";
  r.style.transform = "";
  r.classList.remove("dragging");
  requestAnimationFrame(() => { r.style.transition = ""; });
});

const finish = (e, cancelled) => {
  const d = drag;
  if (!d || e.pointerId !== d.id) return;
  drag = null;
  if (!d.live) return;
  // The release that ends a drag is not a click.
  swallowClick = true;
  setTimeout(() => { swallowClick = false; }, 50);
  if (cancelled || d.to === d.from) return settle(d.rows);
  // The dropped order stays on screen until the stored one is drawn.
  let timer = 0;
  const watch = new MutationObserver(() => done());
  const done = () => { watch.disconnect(); clearTimeout(timer); settle(d.rows); };
  watch.observe(d.list, { childList: true, subtree: true, characterData: true, attributeFilter: ["src"] });
  timer = setTimeout(done, 600);
  d.row.style.transform = `translateY(${d.tops[d.to] - d.tops[d.from]}px)`;
  send({ kind: "move", list: d.list.dataset.reorder, from: d.from, to: d.to });
};
document.addEventListener("pointerup", (e) => finish(e, false));
document.addEventListener("pointercancel", (e) => finish(e, true));

// Drags a [data-shelf] of the library (a playlist or a folder) before or after another of its
// [data-group], or a playlist to a [data-folder]; an empty one takes it out of its folder.
let carry = null;
const over = (e) => {
  const el = document.elementFromPoint(e.clientX, e.clientY)?.closest(".library [data-folder], .library [data-shelf]");
  if (!el || el === carry.row) return null;
  const box = el.getBoundingClientRect();
  const at = (e.clientY - box.top) / box.height;
  const beside = carry.shelf && el.dataset.shelf && el.dataset.group === carry.group;
  // The middle of a folder takes the playlist in; its edges are the places around it.
  if (carry.playlist && el.dataset.folder !== undefined && (!beside || (at > 0.3 && at < 0.7))) return { el, how: "drop-on" };
  return beside ? { el, how: at < 0.5 ? "drop-before" : "drop-after" } : null;
};
const aim = (target) => {
  const old = carry.target;
  if (old?.el === target?.el && old?.how === target?.how) return;
  old?.el.classList.remove(old.how);
  target?.el.classList.add(target.how);
  carry.target = target;
};
const dropCarry = (cancelled) => {
  const c = carry;
  if (!c) return;
  const target = cancelled ? null : c.target;
  if (c.live) {
    aim(null);
    c.ghost.remove();
    c.row.classList.remove("carried");
    document.documentElement.removeAttribute("data-carrying");
    swallowClick = true;
    setTimeout(() => { swallowClick = false; }, 50);
  }
  carry = null;
  if (!target) return;
  const { folder, shelf } = target.el.dataset;
  if (target.how === "drop-on") send({ kind: "file", playlist: Number(c.playlist), folder: folder === "" ? null : Number(folder) });
  else send({ kind: "arrange", item: c.shelf, target: shelf, after: target.how === "drop-after" });
};
const scrollLibrary = () => {
  if (!carry?.live) return;
  const list = carry.row.closest(".lib-list");
  const box = list?.getBoundingClientRect();
  if (box && carry.x < box.right) {
    if (carry.y < box.top + 36) list.scrollTop -= 8;
    else if (carry.y > box.bottom - 36) list.scrollTop += 8;
  }
  requestAnimationFrame(scrollLibrary);
};
document.addEventListener("pointerdown", (e) => {
  if (e.button !== 0) return;
  const row = e.target.closest(".lib-list [data-playlist], .lib-list [data-shelf]");
  if (row) carry = { row, playlist: row.dataset.playlist, shelf: row.dataset.shelf, group: row.dataset.group, x: e.clientX, y: e.clientY, fromX: e.clientX, fromY: e.clientY, id: e.pointerId, live: false, target: null };
});
document.addEventListener("pointermove", (e) => {
  const c = carry;
  if (!c || e.pointerId !== c.id) return;
  if (!(e.buttons & 1)) return dropCarry(true);
  c.x = e.clientX;
  c.y = e.clientY;
  if (!c.live) {
    if (Math.hypot(c.x - c.fromX, c.y - c.fromY) < 6) return;
    c.live = true;
    const box = c.row.getBoundingClientRect();
    c.ghost = c.row.cloneNode(true);
    c.ghost.className = "track carry";
    for (const name of ["playlist", "shelf", "folder"]) delete c.ghost.dataset[name];
    c.ghost.style.width = `${box.width}px`;
    document.querySelector(".app").append(c.ghost);
    c.row.classList.add("carried");
    document.documentElement.setAttribute("data-carrying", "");
    requestAnimationFrame(scrollLibrary);
  }
  c.ghost.style.transform = `translate(${c.x + 12}px, ${c.y + 8}px)`;
  aim(over(e));
});
document.addEventListener("pointerup", (e) => { if (carry?.id === e.pointerId) dropCarry(false); });
document.addEventListener("pointercancel", (e) => { if (carry?.id === e.pointerId) dropCarry(true); });
window.addEventListener("blur", () => dropCarry(true));
// Before the keys above, so that Esc drops the playlist and does not also go back.
window.addEventListener("keydown", (e) => {
  if (e.key !== "Escape" || !carry?.live) return;
  e.stopPropagation();
  dropCarry(true);
}, true);

// Resizes the library and the side panel by the space between them and the page.
const SIZES = { library: [240, 480], panel: [260, 480] };
const COLLAPSE_UNDER = 170;
let sizing = null;
document.addEventListener("pointerdown", (e) => {
  const grip = e.button === 0 && e.target.closest("[data-grip]");
  if (!grip) return;
  e.preventDefault();
  const side = grip.dataset.grip;
  const body = grip.parentElement;
  const box = body.querySelector(side === "library" ? ".library" : ".side").getBoundingClientRect();
  grip.setPointerCapture(e.pointerId);
  const name = `--${side}-w`;
  sizing = { grip, side, body, name, before: body.style.getPropertyValue(name), mini: body.classList.contains("mini-lib"), from: e.clientX, width: box.width, id: e.pointerId, live: false };
});
document.addEventListener("pointermove", (e) => {
  const s = sizing;
  if (!s || e.pointerId !== s.id) return;
  const by = e.clientX - s.from;
  if (!s.live && Math.abs(by) < 3) return;
  s.live = true;
  s.grip.classList.add("on");
  const raw = s.width + (s.side === "library" ? by : -by);
  const [min, max] = SIZES[s.side];
  s.to = Math.round(Math.min(max, Math.max(min, raw)));
  s.collapse = s.side === "library" && raw < COLLAPSE_UNDER;
  if (s.side === "library") s.body.classList.toggle("mini-lib", s.collapse);
  s.body.style.setProperty(s.name, `${s.to}px`);
});
const endSizing = (e, cancelled) => {
  const s = sizing;
  if (!s || e.pointerId !== s.id) return;
  sizing = null;
  s.grip.classList.remove("on");
  if (!s.live) return;
  if (cancelled || s.collapse) {
    if (s.before) s.body.style.setProperty(s.name, s.before);
    else s.body.style.removeProperty(s.name);
  }
  if (cancelled) s.body.classList.toggle("mini-lib", s.mini);
  else if (s.collapse) send({ kind: "collapse" });
  else send({ kind: "resize", side: s.side, width: s.to });
};
document.addEventListener("pointerup", (e) => endSizing(e, false));
document.addEventListener("pointercancel", (e) => endSizing(e, true));
document.addEventListener("dblclick", (e) => {
  const side = e.target.closest("[data-grip]")?.dataset.grip;
  if (side) send({ kind: "resize", side, width: null });
});

await new Promise(() => {});
