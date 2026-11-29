import assert from "node:assert/strict";
import { copyFileSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { appWindowId, captureAppWindow } from "./lib/app-window-capture.mjs";
import { waitForQaLogReceipt } from "./lib/qa-log-receipt.mjs";

const proof = process.env.DURE_QA_WORK_DETAIL_PROOF;
const evidence = process.env.DURE_QA_EVIDENCE_DIR;
const stateRoot = process.env.DURE_QA_STATE_ROOT;
const home = process.env.HOME;
assert.ok(proof && evidence && stateRoot && home, "Run through work-detail-layout-smoke.sh");
assert.ok(home.startsWith(`${stateRoot}/`), "QA HOME must stay inside its state root");

const LAYOUT_PHASES = [
  "five-light", "five-dark", "few-light", "few-dark", "many-light", "many-dark",
  "empty-light", "empty-dark", "many-folded-dark", "ended-few-light",
  "ended-few-dark", "ended-many-light", "ended-many-dark", "ended-many-copy-dark",
  "transcript-light", "transcript-dark", "pinned-light", "narrow-light", "narrow-dark",
];
const COLUMN_PHASES = [
  "columns-light", "columns-dark", "closed-by-esc-dark", "empty-detail-light", "empty-detail-dark",
];
const PHASES = [...LAYOUT_PHASES, ...COLUMN_PHASES];

function receipt(phase, timeoutMs = 240_000) {
  return waitForQaLogReceipt(`work-detail-layout-${phase}`, proof, {
    timeoutMs, failedName: "work-detail-layout-failed",
  });
}

const near = (value, target, slack = 1) => Math.abs(value - target) <= slack;

/** The card with the detail's controls at its trailing edge, the managed
 * agents under a hairline, then the conversation with no label: the fold's
 * label on the rows' dots, the card not saying what the fold says, each
 * request on one line, the fold line and its rows within a third of the
 * detail, the rows ending on a whole row. */
function verifyLayout(phase, facts) {
  const shown = facts.shown;
  const { bands } = shown;
  assert.ok(bands.controls, `${phase}: the detail has no controls`);
  assert.equal(bands.controls.ownLine, false, `${phase}: the controls take a line of their own`);
  assert.ok(near(bands.header.bottom, bands.card.bottom + 12, 1),
    `${phase}: the header ends ${bands.header.bottom - bands.card.bottom}px below the card`);
  const above = shown.managed ? shown.managed.rect.bottom : bands.header.bottom;
  assert.ok(shown.conversation && near(shown.conversation.top, above, 0.5),
    `${phase}: the conversation starts ${shown.conversation?.top - above}px below what is above it`);
  assert.ok(shown.conversation.bottom <= facts.viewport.height + 0.5 && shown.conversation.height > 200,
    `${phase}: the conversation is pushed off screen`);
  assert.equal(shown.cardSaysManaged, false, `${phase}: the card repeats what it manages`);
  if (phase.startsWith("empty") || phase.startsWith("ended")) {
    assert.equal(shown.managed, null, `${phase}: an agent that manages nobody shows a managed part`);
    assert.equal(facts.displayState, "exited", `${phase}: the agent reads ${facts.displayState}, not Exited`);
    verifyEnded(phase, shown.transcript);
    return;
  }
  const managed = shown.managed;
  assert.ok(managed, `${phase}: no managed part`);
  assert.equal(managed.borderTop, "1px", `${phase}: no hairline above the managed agents`);
  if (!facts.managedOpen) {
    assert.equal(managed.open, false);
    assert.deepEqual(managed.variants, [], `${phase}: a folded list still shows rows`);
    return;
  }
  assert.equal(managed.open, true);
  assert.ok(managed.variants.every((variant) => variant === "compact"), `${phase}: a row is not compact`);
  assert.ok(near(managed.rowDotLeft, managed.labelLeft),
    `${phase}: the rows' dots stand at ${managed.rowDotLeft}, the labels at ${managed.labelLeft}`);
  for (const activity of managed.activities) {
    assert.ok(activity, `${phase}: a row lost what it was asked`);
    assert.equal(activity.clamp, "1", `${phase}: a request is not clamped to one line`);
    assert.ok(near(activity.height, activity.lineHeight), `${phase}: a request takes more than one line`);
  }
  assert.ok(managed.rect.height <= shown.detailHeight * 0.35 + 1,
    `${phase}: the managed part takes more than a third of the detail`);
  if (managed.scroller.scrollHeight > managed.scroller.clientHeight + 1) {
    assert.ok(managed.rowBottoms.some((bottom) => near(bottom, managed.scroller.clientHeight)),
      `${phase}: the capped rows end inside a row (${managed.scroller.clientHeight} of ${managed.rowBottoms})`);
  }
}

/** An ended agent, which reads Exited through the real observer, shows its
 * last conversation with its last message in view, no composer, nothing
 * reported failed and one line saying the session ended; one whose history
 * is gone (the solo agent) says it has no record, as before. */
function verifyEnded(phase, transcript) {
  assert.equal(transcript.composer, false, `${phase}: an ended agent offers a composer`);
  assert.equal(transcript.alert, false, `${phase}: the conversation reports a failure`);
  if (phase.startsWith("empty")) {
    assert.equal(transcript.none, true, `${phase}: a gone history does not say there is no record`);
    return;
  }
  assert.equal(transcript.none, false, `${phase}: the ended conversation says there is no record`);
  assert.ok(transcript.endedLine?.startsWith("This session ended"),
    `${phase}: no line says the session ended (${transcript.endedLine})`);
  assert.ok(transcript.shows.length > 0 && transcript.shows.every(Boolean),
    `${phase}: the conversation misses a message (${transcript.shows})`);
  assert.equal(transcript.lastVisible, true, `${phase}: the last message is out of view`);
  // Its turns completed quickly: no footer row, and each copy control
  // overlays its answer's own row, so turns sit one block gap (plus the
  // text's leading) apart; a footer row once put them 55px apart.
  assert.equal(transcript.footers, 0, `${phase}: a quiet completed turn has a footer row`);
  assert.ok(transcript.copies.length > 0 && transcript.copies.every(({ overlay, inRow }) => overlay && inRow),
    `${phase}: a copy control takes room of its own (${JSON.stringify(transcript.copies)})`);
  assert.ok(transcript.copies.every(({ clear }) => clear),
    `${phase}: a copy control lies over text or a control (${JSON.stringify(transcript.copies)})`);
  assert.ok(transcript.turnGaps.length > 0 && transcript.turnGaps.every((gap) => gap <= 32),
    `${phase}: turns stand ${transcript.turnGaps} px apart`);
}

/** The real transcript with turns a native transcript cannot show: the
 * quick turn's copy control in its answer's gutter, the two turns with a
 * footer (worked 2m 30s, failed) each ending that footer's row with theirs,
 * and nothing a person reads or clicks under any of them. */
function verifyPanel(phase, facts) {
  const { footers, copies } = facts.panel;
  assert.equal(footers, 2, `${phase}: ${footers} footer rows, not 2`);
  assert.equal(copies.length, 3, `${phase}: ${copies.length} copy controls, not 3`);
  const [quick, ...withFooter] = copies;
  assert.ok(quick.overlay && quick.inRow && !quick.inFooter,
    `${phase}: the quick turn's copy control is not in its answer's row (${JSON.stringify(quick)})`);
  assert.ok(withFooter.every(({ inFooter, overlay }) => inFooter && !overlay),
    `${phase}: a footer's copy control is not in its row (${JSON.stringify(withFooter)})`);
  assert.ok(copies.every(({ clear, opacity }) => clear && opacity === "1"),
    `${phase}: a copy control lies over text or a control (${JSON.stringify(copies)})`);
}

/** A pinned card at the column's least width with five controls and a diff
 * badge: the controls stand beside its first line only, which ends before
 * them, and the lines below run the card's full width. */
function verifyCard(phase, facts) {
  const { card } = facts;
  assert.ok(near(card.columnWidth, 352, 1), `${phase}: the column is ${card.columnWidth}px, not 22rem`);
  assert.equal(card.controls, 5, `${phase}: ${card.controls} controls, not 5`);
  assert.equal(card.badge, true, `${phase}: the card shows no diff badge`);
  assert.ok(card.firstLineEnd <= card.controlsStart - 4 + 0.5,
    `${phase}: the first line ends at ${card.firstLineEnd}, the controls start at ${card.controlsStart}`);
  assert.ok(card.belowEnds.length > 0 && card.belowEnds.every((end) => near(end, card.linesEnd, 1)),
    `${phase}: a line below the first ends at ${card.belowEnds}, not ${card.linesEnd}`);
  assert.ok(card.titleWidth >= 48, `${phase}: the title has ${card.titleWidth}px`);
}

/** Every column ends its controls with the one that closes it, at its
 * card's trailing inset; a pinned one moves among the others and closes
 * by unpinning, the selection's pins or closes. Esc from a control closes
 * the selection's column, and each close gives focus back to the list: to
 * the closed Ended fold that holds the row, or to the row once it shows. */
function verifyColumns(phase, facts) {
  const { labels, controls } = facts;
  const actions = (key) => controls[key].actions.map(({ label, disabled }) => (disabled ? `${label} (off)` : label));
  for (const [key, control] of Object.entries(controls)) {
    const last = control.actions.at(-1);
    assert.ok(last && [labels.unpin, labels.close].includes(last.label), `${phase}: ${key} does not end with its close control`);
    // The header's 12px inset, then the card's own 8px.
    assert.ok(near(control.lastRight, control.columnRight - 20, 2),
      `${phase}: ${key}'s close stands at ${control.lastRight}, its column ends at ${control.columnRight}`);
  }
  if (phase.startsWith("columns")) {
    assert.deepEqual(facts.columns, ["qa-lead-five", "qa-lead-few", "qa-lead-many"]);
    assert.deepEqual(actions("qa-lead-five"), [`${labels.moveLeft} (off)`, labels.moveRight, labels.unpin]);
    assert.deepEqual(actions("qa-lead-few"), [labels.moveLeft, `${labels.moveRight} (off)`, labels.unpin]);
    assert.deepEqual(actions("qa-lead-many"), [labels.pin, labels.close]);
  } else if (phase === "closed-by-esc-dark") {
    // A keyboard-focused control shows its tooltip: the first Esc closes
    // the tooltip and leaves the column, the next closes the column.
    const { afterFirst } = facts.escPath;
    assert.equal(afterFirst.tooltipOpen, false, `${phase}: the first Esc left the tooltip open`);
    assert.deepEqual(afterFirst.columns, ["qa-lead-five", "qa-lead-few", "qa-lead-many"],
      `${phase}: the first Esc, which closed the tooltip, also closed a column`);
    assert.deepEqual(facts.columns, ["qa-lead-five", "qa-lead-few"], `${phase}: Esc did not close the selection's column`);
    assert.ok(facts.focusedFold?.startsWith(`${labels.ended} · `),
      `${phase}: focus did not return to the closed Ended fold holding the row (${facts.focusedFold}, ${facts.focusedRow})`);
  } else {
    assert.deepEqual(facts.columns, [], `${phase}: a column is left after closing both pins`);
    assert.equal(facts.empty, true, `${phase}: the empty detail does not show`);
    assert.equal(facts.focusedRow, "qa-lead-few", `${phase}: focus did not return to the last closed row`);
  }
}

// A cold worktree spends minutes in Vite dependency reloads; the window
// exists once the probe has started.
await receipt("started", 480_000);
const windowId = appWindowId();
const images = [];
const reports = {};
const artifacts = process.env.DURE_QA_ARTIFACT_ROOT ?? "artifacts/qa";
const imageDir = join(artifacts, `work-detail-layout-${proof}`);
mkdirSync(imageDir, { recursive: true });
for (const phase of PHASES) {
  const facts = await receipt(phase);
  reports[phase] = facts;
  const name = `${phase}.png`;
  // An off-screen WKWebView window composites after the DOM settles; a
  // theme switch can still be on its way to the window's backing store.
  await delay(1_000);
  captureAppWindow(windowId, join(evidence, name));
  copyFileSync(join(evidence, name), join(imageDir, name));
  images.push(name);
  writeFileSync(join(home, `work-detail-captured-${phase}`), "");
}
await receipt("done");

const failures = [];
for (const phase of PHASES) {
  try {
    const facts = reports[phase];
    assert.equal(facts.dark, phase.includes("dark"), `${phase}: wrong theme`);
    const verify = COLUMN_PHASES.includes(phase) ? verifyColumns
      : phase.startsWith("transcript-") ? verifyPanel
        : phase.startsWith("narrow-") ? verifyCard
          : verifyLayout;
    verify(phase, facts);
  } catch (error) {
    failures.push(error.message);
  }
}
const shownCopy = reports["ended-many-copy-dark"].shown.transcript;
const five = reports["five-light"].shown.managed;
const many = reports["many-light"].shown.managed;
const folded = reports["many-folded-dark"];
const pinned = reports["pinned-light"];
try {
  assert.equal(five.variants.length, 5, "The five-agent lead does not list five");
  assert.equal(reports["few-light"].shown.managed.variants.length, 2);
  assert.equal(many.variants.length, 12);
  assert.ok(many.scroller.scrollHeight > many.scroller.clientHeight, "Many agents do not scroll within their cap");
  assert.ok(near(folded.headerBeforeFold, folded.headerAfterFold, 0.5), "Folding moved what is above it");
  assert.deepEqual(pinned.columns, ["qa-lead-five", "qa-solo"], "The pinned column is not beside the selection");
  assert.equal(shownCopy.copies.at(-1).opacity, "1", "The shown copy control is not visible");
  assert.deepEqual(shownCopy.turnGaps, reports["ended-many-dark"].shown.transcript.turnGaps,
    "Showing a copy control moved the conversation");
  assert.equal(pinned.beside?.managed ?? null, null, "The selection beside the pin shows a managed part");
} catch (error) {
  failures.push(error.message);
}

const report = { result: failures.length === 0 ? "passed" : "failed", failures, images, reports };
writeFileSync(join(evidence, "work-detail-layout.json"), JSON.stringify(report, null, 2));
writeFileSync(join(imageDir, "work-detail-layout.json"), JSON.stringify(report, null, 2));
assert.deepEqual(failures, [], JSON.stringify(failures));
console.log("PASS: Work detail shows its controls at the card's edge, the managed agents under a hairline and the conversation with no footer rows for quiet turns, in light and dark, folded and pinned, an ended agent's last conversation read only, and closes columns down to the empty detail", { imageDir });
