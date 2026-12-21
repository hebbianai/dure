import assert from "node:assert/strict";
import { copyFileSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { appWindowId, captureAppWindow } from "./lib/app-window-capture.mjs";
import { waitForQaLogReceipt } from "./lib/qa-log-receipt.mjs";

const proof = process.env.DURE_QA_WORK_FILE_LINKS_PROOF;
const evidence = process.env.DURE_QA_EVIDENCE_DIR;
const stateRoot = process.env.DURE_QA_STATE_ROOT;
const home = process.env.HOME;
assert.ok(proof && evidence && stateRoot && home, "Run through work-file-links-smoke.sh");
assert.ok(home.startsWith(`${stateRoot}/`), "QA HOME must stay inside its state root");

const PHASES = ["few-light", "few-dark", "many-light", "many-dark", "none-light", "none-dark"];
/** The files each answer names, in the order it names them. */
const LINKS = {
  few: ["~/briefs/review.md", "app/billing/invoice.ts:42"],
  many: [
    "app/billing/flags.ts:12", "app/billing/invoice.ts:42", "app/billing/invoice.test.ts",
    "app/billing/plans/annual.ts", "app/billing/plans/monthly.ts", "docs/billing/flags.md",
    "docs/billing/legacy.md", "scripts/migrate-flags.mjs", "config/billing.json:3", "~/notes/release.md",
  ],
  none: [],
};

function receipt(phase, timeoutMs = 240_000) {
  return waitForQaLogReceipt(`work-file-links-${phase}`, proof, {
    timeoutMs, failedName: "work-file-links-failed",
  });
}

/** Every path the answer names is a file link, set apart from its words by
 * weight (the palette is achromatic: a link's colour may be the text's); a
 * code block, a name alone and a web address are none. */
function verify(phase, facts) {
  const scene = phase.split("-")[0];
  assert.deepEqual(facts.links.map(({ text }) => text), LINKS[scene], `${phase}: the links`);
  for (const link of facts.links) {
    assert.ok(!link.inBlock, `${phase}: ${link.text} is a link inside a code block`);
    assert.ok(link.weight > link.messageWeight, `${phase}: ${link.text} reads as the words around it`);
  }
  // A file the person sent opens from its name, as a path does.
  assert.deepEqual(facts.sent, scene === "few" ? ["billing-brief.pdf"] : [], `${phase}: the sent files`);
  if (scene === "few") {
    assert.deepEqual(facts.links.map(({ code }) => code), [false, true], `${phase}: the code span`);
    assert.ok(facts.blocks.some((block) => block.includes("briefs/review.md")), `${phase}: the code block`);
  }
  if (scene === "none") {
    assert.equal(facts.webLinks, 1, `${phase}: the web address is not one web link`);
    for (const words of ["Node.js", "billing.annual", "/api/v1/plans", "db.local:5432", "docs/billing/*.md", "24/7"]) {
      assert.ok(facts.text.includes(words), `${phase}: ${words} is not shown as written`);
    }
  }
}

// A cold worktree spends minutes in Vite dependency reloads; the window
// exists once the probe has started.
await receipt("started", 480_000);
const windowId = appWindowId();
const reports = {};
const images = [];
const artifacts = process.env.DURE_QA_ARTIFACT_ROOT ?? "artifacts/qa";
const imageDir = join(artifacts, `work-file-links-${proof}`);
mkdirSync(imageDir, { recursive: true });
for (const phase of PHASES) {
  reports[phase] = await receipt(phase);
  const name = `${phase}.png`;
  // An off-screen WKWebView window composites after the DOM settles, and
  // the first time it draws at all, later still.
  await delay(images.length === 0 ? 5_000 : 1_000);
  captureAppWindow(windowId, join(evidence, name));
  copyFileSync(join(evidence, name), join(imageDir, name));
  images.push(name);
  writeFileSync(join(home, `work-file-links-captured-${phase}`), "");
}
await receipt("done");

const failures = [];
for (const phase of PHASES) {
  try {
    assert.equal(reports[phase].dark, phase.endsWith("-dark"), `${phase}: wrong theme`);
    verify(phase, reports[phase]);
  } catch (error) {
    failures.push(error.message);
  }
}
const report = { result: failures.length === 0 ? "passed" : "failed", failures, images, reports };
writeFileSync(join(evidence, "work-file-links.json"), JSON.stringify(report, null, 2));
writeFileSync(join(imageDir, "work-file-links.json"), JSON.stringify(report, null, 2));
assert.deepEqual(failures, [], JSON.stringify(failures));
console.log("PASS: Work file links in light and dark", { imageDir });
