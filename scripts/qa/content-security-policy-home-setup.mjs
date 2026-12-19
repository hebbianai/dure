import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, realpathSync, writeFileSync } from "node:fs";
import path from "node:path";
import { withoutLocalGitOverrides } from "../lib/git-environment.mjs";
import { pdfFixture } from "./lib/pdf-fixture.mjs";
import { png } from "./lib/png-fixture.mjs";

// The files the Content Security Policy walk-through opens
// (src/qa/contentSecurityPolicy.tsx), written into the disposable HOME before
// the app starts: one Git checkout holding a Markdown page with a relative and
// a remote image, a static HTML page with inline styles and a script, an
// image, a PDF, a video when ffmpeg can draw one, and a design mockup, with
// one uncommitted change for Source Control.

const required = (name) => {
  const value = process.env[name]?.trim();
  if (!value) throw new Error(`${name} is required`);
  return value;
};

const home = realpathSync(required("HOME"));
if (home !== realpathSync(path.join(required("DURE_QA_STATE_ROOT"), "home"))) {
  throw new Error("Content Security Policy QA HOME escaped its isolated root");
}

const repo = path.join(home, "csp-walkthrough");
const write = (relative, content) => {
  const file = path.join(repo, relative);
  mkdirSync(path.dirname(file), { recursive: true });
  writeFileSync(file, content);
  return file;
};

const chart = png(640, 360, (x, y) => {
  const bars = [0.38, 0.72, 0.54, 0.88];
  const slot = Math.floor((x - 60) / 140);
  const top = 320 - (bars[slot] ?? 0) * 260;
  if (x >= 60 && slot < bars.length && (x - 60) % 140 < 90 && y >= top && y < 320) {
    return slot === 3 ? [64, 112, 220] : [150, 176, 232];
  }
  return y === 320 && x >= 40 && x < 600 ? [120, 124, 132] : [246, 247, 249];
});
const files = {
  markdown: write("README.md", [
    "# Walk-through",
    "",
    "A relative image is read beside the page; the badge lives on another host.",
    "",
    "![Usage chart](shots/chart.png)",
    "",
    "[![Build status](https://ci.example.com/badge.svg)](https://ci.example.com)",
    "",
    "| Surface | Policy |",
    "| --- | --- |",
    "| Files | img-src 'self' data: |",
    "",
    "```ts",
    "const policy = \"script-src 'self'\";",
    "```",
    "",
  ].join("\n")),
  image: write("shots/chart.png", chart),
  html: write("report.html", [
    "<!doctype html><html><head><title>Report</title>",
    "<style>body{font:15px system-ui;margin:24px}h1{color:rgb(64, 112, 220)}</style></head>",
    '<body><h1 style="letter-spacing:0.5px">Quarterly report</h1>',
    '<p>Inline styles apply; the script below never runs.</p><img src="shots/chart.png" alt="Chart" width="320">',
    "<script>document.body.dataset.ran = 'yes'</script></body></html>",
  ].join("")),
  pdf: write("brief.pdf", pdfFixture("Content Security Policy")),
  mockup: write("design/mockups/qa/Card/default.html", [
    '<div style="padding:24px"><div class="rounded-lg border border-border bg-card p-4 text-foreground">',
    '<p class="text-sm font-medium">Mockup card</p><p class="text-xs text-muted-foreground">App tokens, previewed theme</p>',
    "</div></div>",
  ].join("")),
};
const clip = path.join(repo, "clip.mp4");
const ffmpeg = spawnSync("ffmpeg", [
  "-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc=size=320x180:rate=8:duration=2",
  "-c:v", "libx264", "-pix_fmt", "yuv420p", "-movflags", "+faststart", clip,
], { encoding: "utf8", timeout: 60_000 });
if (ffmpeg.status === 0) files.video = clip;

const git = (...args) => execFileSync("git", [
  "-c", "user.name=CSP QA", "-c", "user.email=qa@example.test", ...args,
], { cwd: repo, env: withoutLocalGitOverrides(), encoding: "utf8", timeout: 20_000 });
write("CHANGELOG.md", "# Changes\n\n- First release\n");
git("init", "-q", "-b", "main");
git("add", ".");
git("commit", "-q", "-m", "Walk-through fixture");
write("CHANGELOG.md", "# Changes\n\n- First release\n- A content security policy\n");

writeFileSync(
  path.join(home, "content-security-policy-fixture.json"),
  JSON.stringify({ repo, files }, null, 2),
);
