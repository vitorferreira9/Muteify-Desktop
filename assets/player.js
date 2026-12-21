// The two things that make sound: YouTube's player, in its own page, and an audio element for
// songs kept offline. Takes commands from `player::controller` and answers with its events.
const server = await dioxus.recv();
const host = document.querySelector(".player-host");
const audio = new Audio();
audio.preload = "auto";
let frame, loaded = false, waiting = [], token = 0, local = false, volume = 1;

function build() {
  frame?.remove();
  loaded = false;
  waiting = [{ op: "volume", value: volume }];
  frame = document.createElement("iframe");
  frame.allow = "autoplay; encrypted-media";
  frame.title = "YouTube";
  frame.tabIndex = -1;
  frame.onload = () => {
    loaded = true;
    waiting.splice(0).forEach((c) => frame.contentWindow.postMessage(c, "*"));
  };
  frame.src = server + "/player.html";
  host.append(frame);
}
const youtube = (c) => loaded ? frame.contentWindow.postMessage(c, "*") : waiting.push(c);
const tell = (event) => dioxus.send({ token, ...event });
const start = () => audio.play().catch((e) => { if (e.name === "NotSupportedError") tell({ event: "error", code: 0 }); });

addEventListener("message", ({ source, data }) => {
  if (source !== frame.contentWindow || !data?.muteify || local) return;
  const { muteify, ...event } = data;
  dioxus.send(event);
});

for (const [name, event] of [["playing", "playing"], ["pause", "paused"], ["waiting", "buffering"], ["ended", "ended"]]) {
  // An audio element also says it paused when it ends.
  audio.addEventListener(name, () => { if (local && !(name === "pause" && audio.ended)) tell({ event }); });
}
for (const name of ["timeupdate", "pause"]) audio.addEventListener(name, () => {
  if (local && !audio.ended && (!audio.paused || name === "pause")) tell({ event: "time", at: audio.currentTime, duration: audio.duration || 0 });
});
audio.addEventListener("error", () => { if (local) tell({ event: "error", code: 0 }); });

function leaveFile() {
  if (!local) return;
  local = false;
  audio.pause();
  audio.removeAttribute("src");
  audio.load();
}

build();
for (;;) {
  const c = await dioxus.recv();
  if (c.op === "rebuild") build();
  else if (c.op === "volume") { volume = audio.volume = c.value; youtube(c); }
  else if (c.op === "video") { leaveFile(); token = c.token; youtube(c); }
  else if (c.op === "file") {
    youtube({ op: "pause" });
    local = true;
    token = c.token;
    audio.src = `${server}/audio/${c.track}#t=${c.start}`;
    if (c.play) start();
  }
  else if (c.op === "stop") { leaveFile(); youtube(c); }
  else if (!local) youtube(c);
  else if (c.op === "play") start();
  else if (c.op === "pause") audio.pause();
  else if (c.op === "seek") audio.currentTime = c.to;
  else if (c.op === "rate") audio.playbackRate = c.value;
}
