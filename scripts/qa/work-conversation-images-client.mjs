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
/** A thumbnail's caps: 8rem tall, 4rem to 16rem wide. Several images of
 * one message share the height; a message's only image keeps its aspect. */
const THUMBNAIL_HEIGHT = 128;
const THUMBNAIL_MIN_WIDTH = 64;
const THUMBNAIL_MAX_WIDTH = 256;
/** A line of text, which is all a note about images that cannot show takes. */
const LINE_HEIGHT = 24;

function receipt(phase, timeoutMs = 240_000) {
  return waitForQaLogReceipt(`work-conversation-images-${phase}`, proof, {
    timeoutMs, failedName: "work-conversation-images-failed",
  });
}

const near = (value, target, slack = 0.5) => Math.abs(value - target) <= slack;

/** Each image in view sits in a hairline-bordered, rounded frame inside its
 * bubble and opens the viewer. Several in one message share one height and
 * keep their aspect unless the width clamp crops them (cover); a message's
 * only image keeps its aspect within the caps. Pictures with no words have
 * no fill around them; images that cannot show take one line. */
function verifyImages(phase, facts) {
  for (const image of facts.thumbnails) {
    const name = `${phase}: ${image.alt}`;
    assert.ok(image.loaded, `${name} did not load`);
    assert.equal(image.border, "1px", `${name} has no hairline`);
    assert.notEqual(image.radius, "0px", `${name} has square corners`);
    assert.ok(image.withinBubble, `${name} spills out of its bubble`);
    assert.ok(image.opens, `${name} does not open`);
    assert.equal(image.opacity, 1, `${name} is dimmed with its message`);
    if (image.siblings > 1) {
      assert.ok(near(image.height, THUMBNAIL_HEIGHT), `${name} is ${image.height}px tall in a row`);
      assert.ok(image.width >= THUMBNAIL_MIN_WIDTH - 0.5 && image.width <= THUMBNAIL_MAX_WIDTH + 0.5,
        `${name} is ${image.width}px wide`);
      const natural = THUMBNAIL_HEIGHT * image.naturalRatio;
      if (natural >= THUMBNAIL_MIN_WIDTH && natural <= THUMBNAIL_MAX_WIDTH) {
        assert.ok(Math.abs(image.ratio - image.naturalRatio) / image.naturalRatio < 0.03, `${name} lost its aspect`);
      } else {
        assert.equal(image.fit, "cover", `${name} is clamped without cropping`);
      }
    } else {
      assert.ok(image.height <= THUMBNAIL_HEIGHT + 0.5, `${name} is ${image.height}px tall`);
      assert.ok(image.width <= THUMBNAIL_MAX_WIDTH + 0.5, `${name} is ${image.width}px wide`);
      assert.ok(Math.abs(image.ratio - image.naturalRatio) / image.naturalRatio < 0.03,
        `${name} lost its aspect (${image.ratio} for ${image.naturalRatio})`);
    }
    if (image.frame === "pictures") {
      assert.equal(image.fill, "rgba(0, 0, 0, 0)", `${name}: a message of only pictures has a fill`);
    }
  }
  for (const line of facts.unavailable) {
    assert.ok(line.height <= LINE_HEIGHT, `${phase}: the unavailable note is ${line.height}px tall`);
  }
  assert.ok(facts.bubbles.every((text) => !/\[Image #[1-7]\]/u.test(text)),
    `${phase}: a shown image's token is still in the text (${facts.bubbles})`);
  assert.ok(facts.card && !/\[Image #|Read the attached image/u.test(facts.card),
    `${phase}: the card's summary shows image tokens or a file reference (${facts.card})`);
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
    assert.deepEqual([facts.thumbnails.length, facts.unavailable.length], [0, 0], `${phase}: a token with no image shows one`);
    assert.ok(facts.bubbles.some((text) => text.includes("[Image #9]")), `${phase}: the unmatched token left the text`);
    return;
  }
  verifyImages(phase, facts);
  if (phase.startsWith("few")) {
    assert.equal(facts.thumbnails.length, 1, `${phase}: the pasted image does not show`);
    assert.ok(facts.card.includes("Asked: the fourth bar"), `${phase}: the card asks ${facts.card}`);
  } else if (phase.startsWith("many-top")) {
    const [phone, strip, icon, chart] = facts.thumbnails;
    assert.ok(phone && strip && icon, `${phase}: the three pasted images do not show`);
    assert.ok([strip, icon].every(({ top, height }) => top === phone.top && near(height, phone.height)),
      `${phase}: the pasted images do not form one even row`);
    assert.ok(near(strip.width, THUMBNAIL_MAX_WIDTH) && near(phone.width, THUMBNAIL_MIN_WIDTH),
      `${phase}: the strip and the phone are not clamped (${strip.width}, ${phone.width})`);
    if (chart) assert.equal(chart.frame, "pictures", `${phase}: the image-only message keeps its bubble`);
  } else {
    assert.equal(facts.unavailable.length, 1, `${phase}: the images that cannot show are not one line`);
    assert.equal(facts.unavailable[0].text, "2 images unavailable");
    assert.ok(facts.thumbnails.some(({ alt }) => alt === "1-diagram.png"), `${phase}: the composer's file reference does not show`);
    assert.ok(facts.card.includes("Asked: compare it with the diagram"), `${phase}: the card asks ${facts.card}`);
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
