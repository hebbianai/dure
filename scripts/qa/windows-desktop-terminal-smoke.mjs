// Opens a local terminal in the installed Windows app, runs a command in it and
// reads what it printed (#2515). Nothing else opens one on Windows: a compile
// check and a cold launch both pass while no terminal opens.
//
// It drives the running app's own window through WebView2's debugging port,
// given as the first argument. The Windows desktop workflow shows how to start
// the app with that port open.
import { execFileSync } from "node:child_process";
import { setTimeout as delay } from "node:timers/promises";
import { chromium } from "@playwright/test";

const port = process.argv[2];
if (!/^\d+$/.test(port ?? "")) {
  throw new Error("Give the debugging port the app's WebView2 was started with.");
}

const HOST_PROGRAM = "hmux-runtime.exe";
const hostProcesses = () =>
  execFileSync("tasklist.exe", ["/NH", "/FI", `IMAGENAME eq ${HOST_PROGRAM}`], { encoding: "utf8" });

/** What `observe` answers once it answers something. */
async function eventually(expected, observe, seconds = 30) {
  const deadline = Date.now() + seconds * 1000;
  for (;;) {
    const seen = await observe();
    if (seen) return seen;
    if (Date.now() >= deadline) throw new Error(`Not within ${seconds} seconds: ${expected}`);
    await delay(250);
  }
}

const browser = await eventually("the app's window answers on its debugging port", () =>
  chromium.connectOverCDP(`http://127.0.0.1:${port}`).catch(() => undefined),
);
const page = await eventually("the app has a window", () =>
  browser.contexts().flatMap((context) => context.pages())[0],
);
// What the app says about a terminal it could not open; its notice is gone by
// the time this gives up.
const errors = [];
page.on("console", (message) => {
  if (message.type() === "error") errors.push(message.text());
});
const terminal = page.locator('[data-testid="structured-terminal-viewport"]').last();
const screen = async () =>
  (await terminal.count()) > 0 ? (await terminal.innerText()).replaceAll("\u00a0", " ") : "";

try {
  await page.getByRole("button").first().waitFor();
  await page.keyboard.press("Control+P");
  await page.keyboard.type("Open new terminal");
  // The command itself: Enter runs whatever is on top while results load.
  await page.getByRole("option", { name: "Open new terminal" }).click();
  await eventually("a terminal shows its prompt", async () => (await screen()).includes(">"));

  await page.locator("textarea").last().focus();
  // The typed line differs from what it prints, so an echo of it does not pass.
  await page.keyboard.type("echo ran-on-%OS%");
  await page.keyboard.press("Enter");
  await eventually("the command's output shows", async () =>
    (await screen()).includes("ran-on-Windows_NT"),
  );
  // A Host left running would keep the installed files in use. The pane of an
  // ended shell stays, so its Host process tells.
  await page.keyboard.type("exit");
  await page.keyboard.press("Enter");
  await eventually("the terminal's Host ends with its shell", async () =>
    !hostProcesses().includes(HOST_PROGRAM),
  );
  console.log("a local terminal opened, ran a command and ended");
} catch (error) {
  console.error(`The window's errors:\n${errors.join("\n")}`);
  console.error(`The terminal's screen: ${JSON.stringify(await screen())}`);
  console.error(`Host processes: ${hostProcesses().trim()}`);
  throw error;
} finally {
  // Lets go of the app's window; the app keeps running.
  await browser.close();
}
