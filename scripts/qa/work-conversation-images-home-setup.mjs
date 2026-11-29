import { mkdirSync, realpathSync, writeFileSync } from "node:fs";
import path from "node:path";
import { crc32, deflateSync } from "node:zlib";
import { claudeTranscriptPath, endedAgent } from "./lib/work-fixture-agents.mjs";

// The Work conversation images QA's agents and their Claude transcripts,
// written into the disposable HOME before the app starts. Each message holds
// what Claude Code records for a pasted image (an `[Image #N]` token, an
// image block and `imagePasteIds`), so the app reads them through its own
// transcript reader and image read. The images are drawn here; no real
// transcript content is used.

const required = (name) => {
  const value = process.env[name]?.trim();
  if (!value) throw new Error(`${name} is required`);
  return value;
};

const home = realpathSync(required("HOME"));
if (home !== realpathSync(path.join(required("DURE_QA_STATE_ROOT"), "home"))) {
  throw new Error("Work conversation images HOME escaped its isolated root");
}

/** A PNG of `width` × `height` whose pixel at (x, y) is `paint(x, y)`, an
 * RGB triple. */
function png(width, height, paint) {
  const rows = Buffer.alloc((width * 3 + 1) * height);
  for (let y = 0; y < height; y += 1) {
    const row = y * (width * 3 + 1);
    for (let x = 0; x < width; x += 1) {
      const [r, g, b] = paint(x, y);
      rows[row + 1 + x * 3] = r;
      rows[row + 2 + x * 3] = g;
      rows[row + 3 + x * 3] = b;
    }
  }
  const chunk = (type, data) => {
    const length = Buffer.alloc(4);
    length.writeUInt32BE(data.length);
    const tagged = Buffer.concat([Buffer.from(type, "ascii"), data]);
    const checksum = Buffer.alloc(4);
    checksum.writeUInt32BE(crc32(tagged));
    return Buffer.concat([length, tagged, checksum]);
  };
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width, 0);
  header.writeUInt32BE(height, 4);
  header.set([8, 2, 0, 0, 0], 8);
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", header),
    chunk("IDAT", deflateSync(rows)),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

/** A bar chart on a pale card: what a pasted screenshot of a dashboard
 * looks like at a glance. */
const chart = png(960, 540, (x, y) => {
  const bars = [0.42, 0.68, 0.55, 0.86, 0.73, 0.61];
  const slot = Math.floor((x - 80) / 135);
  const inBar = x >= 80 && slot < bars.length && (x - 80) % 135 < 90;
  const top = 480 - bars[slot] * 380;
  if (inBar && y >= top && y < 480) return slot === 3 ? [64, 112, 220] : [150, 176, 232];
  if (y === 480 && x >= 60 && x < 900) return [120, 124, 132];
  return [246, 247, 249];
});
/** A phone screen: a dark status bar, cards and a button. */
const phone = png(390, 844, (x, y) => {
  if (y < 60) return [20, 22, 28];
  const card = (y - 90) % 150;
  if (x > 20 && x < 370 && y > 90 && y < 690 && card < 120) return [42, 46, 56];
  if (x > 40 && x < 350 && y > 740 && y < 800) return [88, 140, 255];
  return [28, 30, 36];
});
/** A wide terminal strip. */
const wide = png(1600, 300, (x, y) => {
  const line = Math.floor(y / 24);
  const width = 300 + ((line * 397) % 1100);
  if (y % 24 > 6 && y % 24 < 18 && x > 24 && x < width) return line % 3 ? [180, 190, 200] : [120, 220, 140];
  return [18, 20, 24];
});
/** A small icon, shorter than a thumbnail. */
const icon = png(96, 64, (x, y) => (Math.hypot(x - 48, y - 32) < 26 ? [236, 120, 70] : [255, 255, 255]));
/** A diagram the composer saved, which the message references by path. */
const diagram = png(720, 480, (x, y) => {
  const box = (left, top) => x > left && x < left + 180 && y > top && y < top + 90;
  if (box(60, 60) || box(480, 60) || box(270, 330)) return [210, 222, 240];
  if ((y === 105 && x > 240 && x < 480) || (x === 360 && y > 150 && y < 330)) return [90, 96, 110];
  return [252, 252, 253];
});

const image = (media_type, data) => ({
  type: "image",
  source: { type: "base64", media_type, data: Buffer.isBuffer(data) ? data.toString("base64") : data },
});
const user = (text, images = [], imagePasteIds) => ({
  type: "user",
  timestamp: "2026-11-29T09:00:00Z",
  origin: { kind: "human" },
  message: { role: "user", content: images.length ? [{ type: "text", text }, ...images] : text },
  ...(imagePasteIds ? { imagePasteIds } : {}),
});
const answer = (text) => ({
  type: "assistant",
  timestamp: "2026-11-29T09:00:05Z",
  message: { role: "assistant", content: [{ type: "text", text }], stop_reason: "end_turn" },
});

const FEW = endedAgent(home, "qa-images-few", "Fix the dashboard chart", "claude");
const MANY = endedAgent(home, "qa-images-many", "Review the phone layouts", "claude");
const NONE = endedAgent(home, "qa-images-none", "Check the release notes", "claude");

const attachments = path.join(home, ".dure", "chat-attachments", "qa-images");
mkdirSync(attachments, { recursive: true, mode: 0o700 });
const diagramPath = path.join(attachments, "1-diagram.png");
writeFileSync(diagramPath, diagram, { mode: 0o600 });

const TRANSCRIPTS = new Map([
  [FEW, [
    user("[Image #1] the fourth bar should be the highlighted one, but the legend says otherwise. What is wrong?", [image("image/png", chart)], [1]),
    answer("The legend reads the series in reverse order. I flipped the mapping so the highlighted bar and its legend entry match."),
  ]],
  [MANY, [
    user("[Image #2] [Image #3] [Image #4] these three screens should share one header. Which one is off?", [
      image("image/png", phone), image("image/png", wide), image("image/png", icon),
    ], [2, 3, 4]),
    answer("The second one: the terminal strip uses the old header height. The phone screen and the icon already match."),
    user("[Image #5]", [image("image/png", chart)], [5]),
    answer("That is the chart from this morning, before the legend fix."),
    // One the app refuses (a type a view cannot show) and one whose bytes
    // do not decode: each leaves one quiet tile.
    user("[Image #6] [Image #7] two more from the old build", [
      image("image/tiff", chart), image("image/png", "bm90IGFuIGltYWdl"),
    ], [6, 7]),
    answer("Those did not come through; could you paste them again?"),
    user(`compare it with the diagram\n\nRead the attached image 1 before starting: ${diagramPath}`),
    answer("The diagram has the same three boxes; only the arrow into the bottom box is new."),
  ]],
  // A token whose image the record does not hold stays text.
  [NONE, [
    user("[Image #9] the release notes still list the old flag names"),
    answer("Updated: the notes now use the billing.* names."),
  ]],
]);
for (const [agent, records] of TRANSCRIPTS) {
  const file = claudeTranscriptPath(home, agent);
  mkdirSync(path.dirname(file), { recursive: true, mode: 0o700 });
  writeFileSync(
    file,
    records.map((record) => `${JSON.stringify({ ...record, sessionId: agent.conversationId })}\n`).join(""),
    { mode: 0o600 },
  );
}

writeFileSync(
  path.join(home, "work-conversation-images-fixture.json"),
  JSON.stringify({ agents: [FEW, MANY, NONE], few: FEW.id, many: MANY.id, none: NONE.id }),
  { mode: 0o600 },
);
