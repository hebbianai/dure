import assert from "node:assert/strict";
import { copyFileSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { appWindowId, captureAppWindow } from "./lib/app-window-capture.mjs";
import { waitForQaLogReceipt } from "./lib/qa-log-receipt.mjs";

const proof = process.env.DURE_QA_WORK_CONVERSATION_IMAGES_PROOF;
const stage = process.env.DURE_QA_WORK_CONVERSATION_IMAGES_STAGE ?? "after";
const evidence = process.env.DURE_QA_EVIDENCE_DIR;
const stateRoot = process.env.DURE_QA_STATE_ROOT;
const home = process.env.HOME;
assert.ok(proof && evidence && stateRoot && home, "Run through work-conversation-images-smoke.sh");
assert.ok(home.startsWith(`${stateRoot}/`), "QA HOME must stay inside its state root");

const CONVERSATION_PHASES = [
  "few-light", "few-dark", "many-light", "many-dark",
  "many-top-light", "many-top-dark", "none-light", "none-dark",
];
const VIEWER_PHASES = stage === "before" ? [] : ["viewer-light", "viewer-dark"];
const PHASES = [...CONVERSATION_PHASES, ...VIEWER_PHASES];
/** The tallest a thumbnail grows, 8rem, and the widest, twice that. */
const THUMBNAIL_HEIGHT = 128;
const THUMBNAIL_WIDTH = 256;

function receipt(phase, timeoutMs = 240_000) {
  return waitForQaLogReceipt(`work-conversation-images-${phase}`, proof, {
    timeoutMs, failedName: "work-conversation-images-failed",
  });
}

/** Each image in view keeps its aspect ratio within a hairline-bordered,
 * rounded frame no taller than a thumbnail, inside its bubble, and opens
 * the viewer; a tile stands in for one that cannot show. */
function verifyImages(phase, facts) {
  for (const image of facts.thumbnails) {
    assert.ok(image.loaded, `${phase}: ${image.alt} did not load`);
    assert.ok(image.height <= THUMBNAIL_HEIGHT + 0.5, `${phase}: ${image.alt} is ${image.height}px tall`);
    // The frame's hairline sits outside the image.
    assert.ok(image.width <= THUMBNAIL_WIDTH - 2 + 0.5, `${phase}: ${image.alt} is ${image.width}px wide`);
    assert.ok(Math.abs(image.ratio - image.naturalRatio) / image.naturalRatio < 0.03,
      `${phase}: ${image.alt} lost its aspect ratio (${image.ratio} for ${image.naturalRatio})`);
    assert.equal(image.border, "1px", `${phase}: ${image.alt} has no hairline`);
    assert.notEqual(image.radius, "0px", `${phase}: ${image.alt} has square corners`);
    assert.ok(image.withinBubble, `${phase}: ${image.alt} spills out of its bubble`);
    assert.ok(image.opens, `${phase}: ${image.alt} does not open`);
  }
  for (const tile of facts.tiles) {
    assert.equal(tile.busy, false, `${phase}: a tile is still loading`);
    assert.ok(Math.abs(tile.height - THUMBNAIL_HEIGHT) <= 0.5, `${phase}: a tile is ${tile.height}px tall`);
  }
  assert.ok(facts.bubbles.every((text) => !/\[Image #[1-7]\]/u.test(text)),
    `${phase}: a shown image's token is still in the text (${facts.bubbles})`);
}

function verify(phase, facts) {
  if (phase.startsWith("viewer")) {
    assert.equal(facts.viewer.title, "Image #1", `${phase}: the viewer names ${facts.viewer.title}`);
    assert.ok(facts.viewer.zoomIn, `${phase}: the viewer has no zoom controls`);
    assert.ok(facts.viewer.imageWidth > facts.viewer.viewport.width / 3,
      `${phase}: the viewer shows the image at ${facts.viewer.imageWidth}px`);
    return;
  }
  if (phase.startsWith("none")) {
    assert.deepEqual([facts.thumbnails.length, facts.tiles.length], [0, 0], `${phase}: a token with no image shows one`);
    assert.ok(facts.bubbles.some((text) => text.includes("[Image #9]")), `${phase}: the unmatched token left the text`);
    return;
  }
  verifyImages(phase, facts);
  if (phase.startsWith("few")) {
    assert.equal(facts.thumbnails.length, 1, `${phase}: the pasted image does not show`);
  } else if (phase.startsWith("many-top")) {
    assert.ok(facts.thumbnails.length >= 3, `${phase}: the three pasted images do not show`);
    const [phone, strip, icon] = facts.thumbnails;
    assert.equal(phone.top, strip.top, `${phase}: the pasted images do not share a row`);
    assert.ok(Math.abs(icon.height - 64) <= 0.5, `${phase}: a small image is not shown at its own size`);
  } else {
    assert.equal(facts.tiles.length, 2, `${phase}: the two images that cannot show leave ${facts.tiles.length} tiles`);
    assert.ok(facts.thumbnails.some(({ alt }) => alt === "1-diagram.png"), `${phase}: the composer's file reference does not show`);
  }
}

// A cold worktree spends minutes in Vite dependency reloads; the window
// exists once the probe has started.
await receipt("started", 480_000);
const windowId = appWindowId();
const reports = {};
const images = [];
const artifacts = process.env.DURE_QA_ARTIFACT_ROOT ?? "artifacts/qa";
const imageDir = join(artifacts, `work-conversation-images-${stage}-${proof}`);
mkdirSync(imageDir, { recursive: true });
for (const phase of PHASES) {
  reports[phase] = await receipt(phase);
  const name = `${stage}-${phase}.png`;
  // An off-screen WKWebView window composites after the DOM settles.
  await delay(1_000);
  captureAppWindow(windowId, join(evidence, name));
  copyFileSync(join(evidence, name), join(imageDir, name));
  images.push(name);
  writeFileSync(join(home, `work-conversation-images-captured-${phase}`), "");
}
await receipt("done");

const failures = [];
for (const phase of PHASES) {
  try {
    assert.equal(reports[phase].dark, phase.endsWith("-dark"), `${phase}: wrong theme`);
    if (stage !== "before") verify(phase, reports[phase]);
  } catch (error) {
    failures.push(error.message);
  }
}
const report = { stage, result: failures.length === 0 ? "passed" : "failed", failures, images, reports };
writeFileSync(join(evidence, "work-conversation-images.json"), JSON.stringify(report, null, 2));
writeFileSync(join(imageDir, "work-conversation-images.json"), JSON.stringify(report, null, 2));
assert.deepEqual(failures, [], JSON.stringify(failures));
console.log(`PASS: Work conversation images (${stage}) in light and dark`, { imageDir });
