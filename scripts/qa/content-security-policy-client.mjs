// The desktop Content Security Policy walk-through (#1393), client half:
// captures each surface src/qa/contentSecurityPolicy.tsx shows, then reads the
// violations the dev server's report endpoint wrote to the QA log. Only the
// probe's two deliberate violations may be there. A script can't see into the
// PDF viewer, so the PDF page counts as drawn by its band's colour in the
// captures (#2654).

import assert from "node:assert/strict";
import { readFileSync, realpathSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { PDF_FIXTURE_MARK } from "./lib/pdf-fixture.mjs";
import { colorShare } from "./lib/png-pixels.mjs";
import { captureProbePhases } from "./lib/probe-phase-capture.mjs";
import { resolveQaLogPath, waitForQaLogReceipt } from "./lib/qa-log-receipt.mjs";

const PREFIX = "content-security-policy";
const CONTROLS = ["img-src blocked https://csp-control.invalid/blocked.png", "script-src blocked eval"];
// A capture in the display's colour space moves the band's sRGB colour by
// about 25 per channel (Display P3); the band fills several percent of the
// window when drawn and none of it when the frame is empty.
const PDF_MARK_TOLERANCE = 48;
const PDF_MARK_MIN_SHARE = 0.002;

const proof = process.env.DURE_QA_CONTENT_SECURITY_POLICY_PROOF;
const evidence = process.env.DURE_QA_EVIDENCE_DIR;
assert.ok(proof && evidence && process.env.DURE_QA_STATE_ROOT, "Run through content-security-policy-smoke.sh");
const home = realpathSync(process.env.HOME);
const fixture = JSON.parse(readFileSync(join(home, "content-security-policy-fixture.json"), "utf8"));
const surfaces = [
  "markdown", "html", "image", ...(fixture.files.video ? ["video"] : []), "pdf", "mockup",
  "terminal", "browser", "source-control", "chat", "settings", "feedback",
];

const { reports, images } = await captureProbePhases({
  prefix: PREFIX,
  proof,
  phases: ["light", "dark"].flatMap((theme) => surfaces.map((surface) => `${surface}-${theme}`)),
  home,
  evidence,
  imageDir: process.env.DURE_QA_CONTENT_SECURITY_POLICY_IMAGES ?? join(evidence, "images"),
});
const controls = await waitForQaLogReceipt(`${PREFIX}-controls`, proof, { failedName: `${PREFIX}-failed` });

const violations = () => readFileSync(resolveQaLogPath(), "utf8")
  .split("\n")
  .filter((line) => line.includes("[csp-violation]"));
const deadline = Date.now() + 30_000;
while (!CONTROLS.every((control) => violations().some((line) => line.includes(control)))) {
  assert.ok(Date.now() < deadline, `The deliberate violations were not reported:\n${violations().join("\n")}`);
  await delay(250);
}
const unexpected = violations().filter((line) => !CONTROLS.some((control) => line.includes(control)));
const pdfPageShare = Object.fromEntries(["light", "dark"].map((theme) => [
  theme, colorShare(readFileSync(join(evidence, `pdf-${theme}.png`)), PDF_FIXTURE_MARK, PDF_MARK_TOLERANCE),
]));
writeFileSync(join(evidence, `${PREFIX}.json`), JSON.stringify({
  surfaces, images, reports, controls, violations: violations(), pdfPageShare,
}, null, 2));

assert.equal(controls.evalBlocked, true, "eval ran under the policy");
for (const theme of ["light", "dark"]) {
  assert.equal(reports[`markdown-${theme}`].remoteImages, 0, "a remote Markdown image was fetched");
  assert.equal(reports[`html-${theme}`].scriptRan, null, "the HTML preview ran its script");
  assert.ok(pdfPageShare[theme] >= PDF_MARK_MIN_SHARE, `the PDF page was not drawn in ${theme}: ${pdfPageShare[theme]}`);
}
assert.deepEqual(unexpected, [], "the walk-through raised Content Security Policy violations");
process.stdout.write(`${PREFIX}: ${surfaces.length} surfaces in light and dark, no violations beyond the two deliberate ones\n`);
