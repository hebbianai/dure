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
  "few-talk-light", "few-talk-dark", "many-talk-light", "many-talk-dark", "many-talk-scrolled-dark",
  "empty-light", "empty-dark", "many-folded-dark", "ended-few-light",
  "ended-few-dark", "ended-many-light", "ended-many-dark", "pinned-light",
  "narrow-light", "narrow-dark",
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

/** The room a note that there is no conversation keeps below the rows. */
const NOTE_ROOM = 128;

/** The card with the detail's controls at its trailing edge, the managed
 * agents under a hairline, then the conversation with no label: the fold's
 * label on the rows' dots, the card not saying what the fold says, each
 * request on one line, the fold line and its rows at their own height up to
 * two fifths of the room below the header while a conversation shows below
 * (all of it but the note's lines while none does), and an end of the rows
 * that hides more fading. */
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
  assert.ok(shown.conversation.bottom <= facts.viewport.height + 0.5,
    `${phase}: the conversation is pushed off screen`);
  assert.ok(near(shown.bodyHeight, shown.conversation.bottom - bands.header.bottom, 1),
    `${phase}: the managed rows and the conversation do not share the room below the header`);
  const note = shown.transcript.none;
  assert.ok(shown.conversation.height >= (note ? NOTE_ROOM : shown.bodyHeight * 0.6) - 1,
    `${phase}: the conversation keeps ${shown.conversation.height}px of ${shown.bodyHeight}px`);
  assert.equal(shown.cardSaysManaged, false, `${phase}: the card repeats what it manages`);
  if (phase.includes("-talk-")) verifyEnded(phase, shown.transcript);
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
  const room = note ? shown.bodyHeight - NOTE_ROOM : shown.bodyHeight * 0.4;
  assert.ok(managed.rect.height <= room + 1,
    `${phase}: the managed part takes ${managed.rect.height}px, more than its ${room}px`);
  const { scroller } = managed;
  const hidden = scroller.scrollHeight - scroller.clientHeight;
  const atTop = scroller.scrollTop <= 1;
  if (hidden <= 1) {
    // Every row shows, at its own height, and nothing fades.
    assert.ok(near(managed.rect.height, scroller.scrollHeight + 35, 2),
      `${phase}: rows that fit take ${managed.rect.height}px for ${scroller.scrollHeight}px of rows`);
    assert.equal(scroller.moreBelow || scroller.moreAbove, false, `${phase}: rows that all show fade`);
    return;
  }
  // The rows fill their room and fade where more follow, so none is
  // silently left out.
  assert.ok(managed.rect.height >= room - 2, `${phase}: capped rows leave room unused`);
  assert.equal(scroller.moreBelow, scroller.scrollTop + scroller.clientHeight < scroller.scrollHeight - 1,
    `${phase}: the bottom does not say whether more rows follow`);
  assert.equal(scroller.moreAbove, !atTop, `${phase}: the top does not say whether rows are scrolled past`);
  assert.ok(scroller.mask.includes("gradient"), `${phase}: the capped rows paint no fade (${scroller.mask})`);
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
      : phase.startsWith("narrow-") ? verifyCard
        : verifyLayout;
    verify(phase, facts);
  } catch (error) {
    failures.push(error.message);
  }
}
const managedIn = (phase) => reports[phase].shown.managed;
const fits = ({ scroller }) => scroller.scrollHeight <= scroller.clientHeight + 1;
const five = managedIn("five-light");
const many = managedIn("many-light");
const folded = reports["many-folded-dark"];
const pinned = reports["pinned-light"];
try {
  // With no conversation below, a few and five agents all show at once.
  assert.equal(five.variants.length, 5, "The five-agent lead does not list five");
  assert.ok(fits(five), "The five-agent lead hides a row with room to spare");
  assert.equal(managedIn("few-light").variants.length, 3);
  assert.ok(fits(managedIn("few-light")), "The few-agent lead hides a row");
  assert.equal(many.variants.length, 12);
  assert.ok(!fits(many) && many.scroller.moreBelow, "Many agents do not scroll and fade within their room");
  // With a conversation below, a few still all show; many scroll and fade.
  assert.ok(fits(managedIn("few-talk-light")), "The few-agent lead hides a row above its conversation");
  const manyTalk = managedIn("many-talk-light");
  assert.ok(!fits(manyTalk) && manyTalk.scroller.moreBelow, "Many agents above a conversation do not scroll and fade");
  const scrolled = managedIn("many-talk-scrolled-dark").scroller;
  assert.ok(scrolled.moreAbove && !scrolled.moreBelow, "Scrolled to the last agent, the rows above do not fade");
  assert.ok(near(folded.headerBeforeFold, folded.headerAfterFold, 0.5), "Folding moved what is above it");
  assert.deepEqual(pinned.columns, ["qa-lead-five", "qa-solo"], "The pinned column is not beside the selection");
  assert.equal(pinned.beside?.managed ?? null, null, "The selection beside the pin shows a managed part");
} catch (error) {
  failures.push(error.message);
}

const report = { result: failures.length === 0 ? "passed" : "failed", failures, images, reports };
writeFileSync(join(evidence, "work-detail-layout.json"), JSON.stringify(report, null, 2));
writeFileSync(join(imageDir, "work-detail-layout.json"), JSON.stringify(report, null, 2));
assert.deepEqual(failures, [], JSON.stringify(failures));
console.log("PASS: Work detail shows its controls beside the card's first line, the managed agents under a hairline at their own height up to the room the conversation or its note leaves, fading where more follow, and the conversation, in light and dark, folded, pinned and at 22rem, an ended agent's last conversation read only, and closes columns down to the empty detail, through a control's tooltip on Esc", { imageDir });
