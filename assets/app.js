// Pointer gestures and keys that single events cannot describe. Each finished gesture is sent
// to Rust as one message; `ui::shell` reads them.
const send = (message) => dioxus.send(message);

// Covers that fail to load leave the generated gradient under them visible.
document.addEventListener("error", (e) => { if (e.target.tagName === "IMG") e.target.classList.add("failed"); }, true);
document.addEventListener("load", (e) => { if (e.target.tagName === "IMG") e.target.classList.remove("failed"); }, true);
document.addEventListener("contextmenu", (e) => { if (!e.target.closest("input, .code, .plain")) e.preventDefault(); });

const typing = () => {
  const el = document.activeElement;
  return el?.tagName === "INPUT" && el.type !== "range";
};
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" || (e.altKey && e.key === "ArrowLeft")) {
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
await new Promise(() => {});
