#!/usr/bin/env node
// Run through scripts/run-hmux-tests.mjs. Requires ffmpeg and the pinned Chromium.
// This measures native decoding/capture, not the Tauri pane or hardware GPU load.
import assert from "node:assert/strict";
import { execFile, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { once } from "node:events";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { promisify } from "node:util";
import { openCdp } from "./lib/browser-cdp.mjs";

const [chromium, output] = process.argv.slice(2);
const root = process.env.DURE_HMUX_TEST_STATE_ROOT;
assert.ok(
  chromium && output && root,
  "usage: run-hmux-tests.mjs -- node scripts/qa/browser-media-smoke.mjs <chromium> <evidence-directory>",
);
assert.ok(process.env.HMUX_DISCOVERY_ROOT.startsWith(`${root}/`));
const artifacts = resolve(output);
const home = join(root, "home");
await mkdir(home, { recursive: true });
await mkdir(artifacts, { recursive: true });
const environment = {
  PATH: process.env.PATH,
  LANG: "en_US.UTF-8",
  HOME: home,
  DURE_HOME: join(home, ".dure"),
  TMPDIR: root,
  HMUX_DISCOVERY_ROOT: process.env.HMUX_DISCOVERY_ROOT,
};
const execute = promisify(execFile);
const files = [
  {
    file: "h264-aac.mp4",
    video: "libx264",
    audio: "aac",
    options: ["-movflags", "+faststart"],
  },
  {
    file: "vp9-opus.webm",
    video: "libvpx-vp9",
    audio: "libopus",
    options: ["-deadline", "realtime", "-cpu-used", "8"],
  },
];
for (const media of files) {
  await execute(
    "ffmpeg",
    [
      "-v",
      "error",
      "-f",
      "lavfi",
      "-i",
      "testsrc2=size=640x360:rate=24",
      "-f",
      "lavfi",
      "-i",
      "anullsrc=r=48000:cl=stereo",
      "-t",
      "8",
      "-c:v",
      media.video,
      "-threads",
      "2",
      "-pix_fmt",
      "yuv420p",
      "-c:a",
      media.audio,
      ...media.options,
      join(root, media.file),
    ],
    { env: environment, timeout: 60_000 },
  );
}
const server = createServer(async (request, response) => {
  const url = new URL(request.url, "http://127.0.0.1");
  const media = files.find(({ file }) => url.pathname === `/${file}`);
  if (media) {
    response.setHeader(
      "Content-Type",
      media.file.endsWith("mp4") ? "video/mp4" : "video/webm",
    );
    response.end(await readFile(join(root, media.file)));
    return;
  }
  const file =
    files.find(({ file }) => file === url.searchParams.get("file"))?.file ??
    files[0].file;
  const autoplay = url.searchParams.get("mode") !== "click";
  const muted = url.searchParams.get("mode") === "muted";
  response.setHeader("Content-Type", "text/html; charset=utf-8");
  response.end(`<!doctype html><meta charset="utf-8"><title>Video playback fixture</title>
    <style>body{margin:0;background:#eee}button{display:block;width:640px;height:60px}video{display:block}</style>
    <button onclick="v.play().then(()=>window.playResult='ok',e=>window.playResult=e.name)">Play</button>
    <video id="v" controls loop width="640" height="360" src="/${file}" ${autoplay ? "autoplay" : ""} ${muted ? "muted" : ""}></video>
    <script>${autoplay ? "v.play().then(()=>window.playResult='ok',e=>window.playResult=e.name)" : "window.playResult=null"}</script>`);
});
server.listen(0, "127.0.0.1");
await once(server, "listening");
const child = spawn(
  resolve(chromium),
  [
    "--headless=new",
    "--remote-debugging-address=127.0.0.1",
    "--remote-debugging-port=0",
    `--user-data-dir=${home}/profile`,
    "--window-size=1280,720",
    "--disable-backgrounding-occluded-windows",
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-background-networking",
    "--disable-extensions",
    "--disable-sync",
    "--password-store=basic",
    "--use-mock-keychain",
    "about:blank",
  ],
  { env: environment, stdio: ["ignore", "ignore", "pipe"] },
);
const exited = once(child, "exit");
let stderr = "";
child.stderr.on("data", (data) => {
  stderr += data;
});
let cdp;
const evidence = {
  scope: "native Chromium decoding and capture; no Tauri viewer",
  cases: [],
  measurements: [],
};
try {
  for (
    let attempt = 0;
    !stderr.includes("DevTools listening on") && attempt < 100;
    attempt++
  )
    await delay(100);
  const endpoint = stderr.match(/DevTools listening on (ws:\/\/\S+)/)?.[1];
  assert.ok(endpoint, "Chromium must publish its owned endpoint");
  cdp = await openCdp(endpoint);
  evidence.version = await cdp.request("Browser.getVersion");
  const target = (await cdp.request("Target.getTargets")).targetInfos.find(
    (target) => target.type === "page",
  );
  const { sessionId } = await cdp.request("Target.attachToTarget", {
    targetId: target.targetId,
    flatten: true,
  });
  const request = (method, params = {}) =>
    cdp.request(method, params, sessionId);
  const evaluate = async (expression) =>
    (
      await request("Runtime.evaluate", {
        expression,
        returnByValue: true,
        awaitPromise: true,
      })
    ).result.value;
  await request("Page.enable");
  const expression = await readFile(
    new URL(
      "../../crates/dure-app/control-plane/src/browser_engine/runtime/capture/live_view.js",
      import.meta.url,
    ),
    "utf8",
  );
  const observe = async () => {
    const tree = await request("Page.getFrameTree");
    const isolated = await request("Page.createIsolatedWorld", {
      frameId: tree.frameTree.frame.id,
      worldName: "dure-media-proof",
    });
    const result = await request("Runtime.evaluate", {
      expression,
      contextId: isolated.executionContextId,
      returnByValue: true,
      throwOnSideEffect: true,
    });
    assert.equal(result.exceptionDetails, undefined, JSON.stringify(result));
    return result.result.value;
  };
  const read = () =>
    evaluate(`({
    mp4:document.createElement('video').canPlayType('video/mp4; codecs="avc1.42E01E, mp4a.40.2"'),
    webm:document.createElement('video').canPlayType('video/webm; codecs="vp9, opus"'),
    playResult:window.playResult, visibility:document.visibilityState,
    videos:Array.from(document.querySelectorAll('video')).map(v=>({
      readyState:v.readyState,currentTime:v.currentTime,error:v.error?.code??null,paused:v.paused,muted:v.muted,
      width:v.videoWidth,totalFrames:v.getVideoPlaybackQuality().totalVideoFrames,
      droppedFrames:v.getVideoPlaybackQuality().droppedVideoFrames
    }))})`);
  const navigate = async (file, mode) => {
    await request("Page.navigate", {
      url: `http://127.0.0.1:${server.address().port}/?file=${file}&mode=${mode}`,
    });
    await delay(1500);
    if (mode === "click") {
      for (const type of ["mousePressed", "mouseReleased"])
        await request("Input.dispatchMouseEvent", {
          type,
          x: 100,
          y: 25,
          button: "left",
          clickCount: 1,
        });
      await delay(500);
    }
  };
  const screenshot = () =>
    request("Page.captureScreenshot", {
      format: "jpeg",
      optimizeForSpeed: true,
    });
  for (const { file } of files)
    for (const mode of ["muted", "unmuted", "click"]) {
      await navigate(file, mode);
      const before = await read();
      await delay(1500);
      const after = await read();
      const observation = await observe();
      const hashes = new Set();
      let captures = 0;
      const start = performance.now();
      while (performance.now() - start < 2000) {
        const frame = await screenshot();
        hashes.add(createHash("sha256").update(frame.data).digest("hex"));
        captures++;
      }
      const result = {
        file,
        mode,
        before,
        after,
        observation,
        captures,
        distinctFrames: hashes.size,
        fps: captures / ((performance.now() - start) / 1000),
      };
      evidence.cases.push(result);
      if (file.endsWith("mp4") && before.mp4 === "") {
        assert.equal(after.videos[0].error, 4);
        assert.deepEqual(observation.mediaErrors, [4]);
      } else {
        assert.deepEqual(observation.mediaErrors, []);
        if (mode !== "unmuted") {
          assert.ok(after.videos[0].currentTime > before.videos[0].currentTime);
          assert.ok(hashes.size > 1);
        }
      }
      if (mode === "unmuted")
        assert.equal(before.playResult, "NotAllowedError");
      console.log(JSON.stringify(result));
    }
  // Identical workload with/without the new bounded native media observation.
  for (const moving of [false, true])
    for (const media of [false, true]) {
      await navigate("vp9-opus.webm", moving ? "muted" : "click");
      if (!moving) await evaluate("v.pause()");
      const tree = await request("Page.getFrameTree");
      const isolated = await request("Page.createIsolatedWorld", {
        frameId: tree.frameTree.frame.id,
        worldName: "dure-media-proof",
      });
      const before = await cdp.request("SystemInfo.getProcessInfo");
      const start = performance.now();
      let captures = 0;
      while (performance.now() - start < 5000) {
        await request("Runtime.evaluate", {
          expression: media
            ? expression
            : "({density:window.devicePixelRatio,width:window.innerWidth,height:window.innerHeight})",
          contextId: isolated.executionContextId,
          returnByValue: true,
          throwOnSideEffect: true,
        });
        await screenshot();
        captures++;
      }
      const seconds = (performance.now() - start) / 1000;
      const after = await cdp.request("SystemInfo.getProcessInfo");
      const cpu = after.processInfo.map((process) => ({
        type: process.type,
        percent:
          (100 *
            (process.cpuTime -
              (before.processInfo.find((old) => old.id === process.id)
                ?.cpuTime ?? process.cpuTime))) /
          seconds,
      }));
      evidence.measurements.push({
        moving,
        mediaObservation: media,
        fps: captures / seconds,
        cpu,
      });
    }
  // Regression: a page's main-world overrides must not forge the notice.
  await evaluate(
    "Object.defineProperty(HTMLMediaElement.prototype,'error',{get(){return {code:4}}});true",
  );
  assert.deepEqual((await observe()).mediaErrors, []);
  await request("Page.navigate", { url: "about:blank" });
  await delay(300);
  assert.deepEqual((await observe()).mediaErrors, []);
  if (process.env.DURE_BROWSER_MEDIA_PUBLIC_URL) {
    await request("Page.navigate", {
      url: process.env.DURE_BROWSER_MEDIA_PUBLIC_URL,
    });
    await delay(5000);
    evidence.publicPage = {
      url: process.env.DURE_BROWSER_MEDIA_PUBLIC_URL,
      state: await read(),
      observation: await observe(),
    };
  }
} catch (error) {
  evidence.error = String(error);
  process.exitCode = 1;
} finally {
  await writeFile(
    join(artifacts, "media.json"),
    `${JSON.stringify(evidence, null, 2)}\n`,
  );
  if (cdp) {
    await cdp.request("Browser.close").catch(() => {});
    cdp.close();
  } else child.kill("SIGTERM");
  const timer = setTimeout(() => {
    if (child.exitCode === null) child.kill("SIGTERM");
  }, 5000);
  try {
    await exited;
  } finally {
    clearTimeout(timer);
  }
  server.closeAllConnections();
  await new Promise((resolve) => server.close(resolve));
}
