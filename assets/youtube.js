// Runs inside the frame of YouTube's player, which only takes whole percents of volume: its
// lowest, 1%, is still loud on many headphones. `player.html` sends here the fraction that is
// missing, and the sound gets both. Without it the volume is only less fine.
if (location.hostname === "www.youtube.com" && location.pathname.startsWith("/embed/")) {
  const native = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, "volume");
  const asked = new Map();
  let fine = 1;
  Object.defineProperty(HTMLMediaElement.prototype, "volume", {
    ...native,
    get() { return asked.get(this) ?? native.get.call(this); },
    set(value) {
      native.set.call(this, value * fine);
      asked.set(this, value);
    },
  });
  addEventListener("message", ({ source, data }) => {
    if (source !== parent || typeof data?.muteifyFine !== "number") return;
    fine = Math.min(1, Math.max(0, data.muteifyFine));
    for (const media of document.querySelectorAll("video, audio")) media.volume = media.volume;
  });
}
