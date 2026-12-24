// Evaluated in Chromium's isolated world with side effects forbidden, for each
// live frame. Besides the viewport it reads two facts the pane tells the
// person: a video this browser can't play, and media playing with sound, which
// the pane doesn't carry. It never starts, stops or changes playback.
(() => {
  let unplayable = false;
  let sound = false;
  for (const tag of ["video", "audio"]) {
    const elements = document.getElementsByTagName(tag);
    for (let index = 0; index < Math.min(elements.length, 256); index++) {
      const element = elements[index];
      const code = element.error?.code;
      // MEDIA_ERR_DECODE (3) and MEDIA_ERR_SRC_NOT_SUPPORTED (4). An aborted
      // load (1) or a network failure (2) says nothing about this browser.
      // A video whose every <source> failed keeps no error: only its network
      // state, NETWORK_NO_SOURCE (3), says nothing it offers can play.
      if (
        tag === "video" &&
        (code === 3 || code === 4 || element.networkState === 3)
      )
        unplayable = true;
      if (
        !code &&
        !element.paused &&
        !element.ended &&
        !element.muted &&
        element.volume > 0
      )
        sound = true;
    }
  }
  return {
    density: window.devicePixelRatio,
    width: window.innerWidth,
    height: window.innerHeight,
    media: { unplayable, sound },
  };
})()
