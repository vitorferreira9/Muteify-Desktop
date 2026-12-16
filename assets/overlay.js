// The keys of the overlay shown over games; `ui::game` reads them.
document.addEventListener("error", (e) => { if (e.target.tagName === "IMG") e.target.classList.add("failed"); }, true);
document.addEventListener("contextmenu", (e) => e.preventDefault());
document.addEventListener("keydown", (e) => {
  const focused = document.activeElement;
  const typing = focused?.matches("input:not([type=range])");
  if (e.key === "Escape") {
    dioxus.send("close");
  } else if (typing) {
    return;
  } else if (e.key.length === 1 && e.key !== " " && !e.ctrlKey && !e.altKey && !e.metaKey) {
    // Typing goes to the search; the letter follows the focus.
    document.querySelector(".game-search input")?.focus();
  } else if (e.key === " " && !focused?.closest("button, [role=button]")) {
    e.preventDefault();
    dioxus.send("toggle");
  } else if (e.ctrlKey && e.key === "ArrowRight") {
    dioxus.send("next");
  } else if (e.ctrlKey && e.key === "ArrowLeft") {
    dioxus.send("previous");
  } else if ((e.key === "Enter" || e.key === " ") && focused?.getAttribute("role") === "button") {
    e.preventDefault();
    focused.click();
  }
});
await new Promise(() => {});
