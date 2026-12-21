"use strict";

const player = document.querySelector("#demo-video");
const tabs = [...document.querySelectorAll("[data-clip]")];
const description = document.querySelector("#clip-description");
const download = document.querySelector("#video-download");
const error = document.querySelector("#video-error");
const caption = player.querySelector("track");
const clips = {
  source: {
    url: "media/source-clip.mp4?v=library",
    label: "Silent source clip",
    description: "Silent source clip before the new script was added.",
  },
  result: {
    url: "media/video-twin.mp4?v=library",
    label: "Video Twin result",
    description: "CivicAvatar output with OmniVoice and LatentSync.",
  },
};

const showError = () => {
  error.hidden = false;
};

player.addEventListener("error", showError);
player.querySelector("source").addEventListener("error", showError);

let captionMode = caption.track.mode;

for (const button of tabs) {
  button.addEventListener("click", () => {
    if (button.getAttribute("aria-pressed") === "true") return;
    const clip = clips[button.dataset.clip];
    const resume = !player.paused;
    player.pause();
    error.hidden = true;
    if (button.dataset.clip === "result") {
      player.append(caption);
      caption.track.mode = captionMode;
    } else {
      captionMode = caption.track.mode;
      caption.track.mode = "disabled";
      caption.remove();
    }

    for (const tab of tabs) tab.setAttribute("aria-pressed", String(tab === button));
    player.setAttribute("aria-label", clip.label);
    description.textContent = clip.description;
    download.href = clip.url;
    player.src = clip.url;
    player.load();
    if (resume) player.play().catch(() => {});
  });
}
