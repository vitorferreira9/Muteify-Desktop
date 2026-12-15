// The window has no bar of its own from Windows: the empty parts of the top move it, and a
// double click there maximizes it. `ui::WindowControls` reads the messages.
const TOP = 64;
let grab = null;

const empty = (e) => {
  if (e.button !== 0 || e.clientY > TOP) return false;
  if (e.target.matches(".scrim")) return true;
  return !!e.target.closest("[data-window-bar]") && !e.target.closest("button, input, .search, [role=button]");
};
document.addEventListener("pointerdown", (e) => { grab = empty(e) ? { x: e.clientX, y: e.clientY } : null; }, true);
document.addEventListener("pointermove", (e) => {
  if (!grab) return;
  if (!(e.buttons & 1)) { grab = null; return; }
  if (Math.hypot(e.clientX - grab.x, e.clientY - grab.y) < 4) return;
  // Windows takes the pointer from here: no pointerup follows.
  grab = null;
  dioxus.send("drag");
}, true);
document.addEventListener("pointerup", () => { grab = null; }, true);
document.addEventListener("dblclick", (e) => { if (empty(e) && !e.target.matches(".scrim")) dioxus.send("maximize"); }, true);

// The buttons lose their colors while another window is in use. The player is a frame, which
// also takes the focus from this document without leaving the window.
const mark = () => document.documentElement.toggleAttribute("data-inactive", !document.hasFocus());
window.addEventListener("focus", mark);
window.addEventListener("blur", () => setTimeout(mark, 0));
mark();
await new Promise(() => {});
