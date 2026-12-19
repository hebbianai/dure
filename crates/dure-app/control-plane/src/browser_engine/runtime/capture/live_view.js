// Evaluated in Chromium's isolated world with side effects forbidden. Read only
// native media errors; a paused video is not evidence of a decoding failure.
(() => {
  const mediaErrors = [];
  const videos = document.getElementsByTagName("video");
  for (let index = 0; index < Math.min(videos.length, 256); index++) {
    const code = videos[index].error?.code;
    if (code) mediaErrors.push(code);
  }
  return {
    density: window.devicePixelRatio,
    width: window.innerWidth,
    height: window.innerHeight,
    mediaErrors,
  };
})()
