// How ssh on Windows takes what Dure passes it. Server: Ubuntu in WSL on 127.0.0.1:2222. Throwaway keys.
import { spawn, spawnSync } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
const [home, user] = [process.env.USERPROFILE, "person"];
const FIXED = ["BatchMode=yes","StrictHostKeyChecking=yes","VerifyHostKeyDNS=no","CheckHostIP=no","UpdateHostKeys=no","PasswordAuthentication=no","KbdInteractiveAuthentication=no","GSSAPIAuthentication=no","HostbasedAuthentication=no","PreferredAuthentications=publickey","PubkeyAuthentication=yes","NumberOfPasswordPrompts=0","ConnectionAttempts=1","ClearAllForwardings=yes","PermitLocalCommand=no","LogLevel=ERROR","ServerAliveInterval=15","ServerAliveCountMax=3","ConnectTimeout=10"];
const SYSTEM = "C:\\Windows\\System32\\OpenSSH\\ssh.exe", GIT = "C:\\Program Files\\Git\\usr\\bin\\ssh.exe";
const base = join(home, "sshreach"); mkdirSync(base, { recursive: true });
const put = (folder) => { const d = join(base, folder); mkdirSync(d, { recursive: true }); for (const f of ["key", "known"]) copyFileSync(join(home, "from-server", f), join(d, f)); return d; };
const plain = put("plain");
const q = (s) => `"${s}"`;
function argv({ config = "none", global = "none", known = join(plain, "known"), key = join(plain, "key"), extra = [], command = "echo reached" }) {
  const out = ["-F", config, "-T"];
  for (const o of [...FIXED, `GlobalKnownHostsFile=${global}`, `UserKnownHostsFile=${known}`, ...(key === null ? ["IdentitiesOnly=no"] : ["IdentitiesOnly=yes", `IdentityFile=${key}`]), ...extra]) out.push("-o", o);
  return [...out, "-p", "2222", "-l", user, "127.0.0.1", command];
}
const said = (b) => JSON.stringify(b.toString().replaceAll(process.env.USERNAME, "<user>").trim().slice(0, 260));
function run(name, options, program = SYSTEM, more = {}) {
  const at = Date.now(), r = spawnSync(program, argv(options), { input: "", timeout: 30_000, windowsHide: true, ...more });
  console.log(`${r.status === 0 ? "ok  " : "FAIL"} ${name}: ${r.status ?? r.signal ?? r.error?.code} ${Date.now() - at} ms out ${said(r.stdout ?? "")} err ${said(r.stderr ?? "")}`);
  return r.status === 0;
}
const wait = (ms) => new Promise((r) => setTimeout(r, ms));

const version = spawnSync(SYSTEM, ["-V"]); console.log(said(version.stderr), said(spawnSync(GIT, ["-V"]).stderr));
// One connection: `talk` drives it and answers when all it expects has come.
function dial(program, command, stdin = "pipe") {
  const c = spawn(program, argv({ command }), { stdio: [stdin, "pipe", "pipe"], windowsHide: true });
  const at = { c, out: "", end: undefined };
  c.stdin.on("error", () => {}); c.stdout.on("data", (d) => { at.out += d; });
  at.closed = new Promise((r) => c.on("close", (code) => { at.end = code; r(); }));
  at.sees = async (text, ms) => { const from = Date.now(); while (!at.out.includes(text) && at.end === undefined && Date.now() - from < ms) await wait(10); return at.out.includes(text); };
  return at;
}
const PATTERNS = {
  "input closed at once": { command: "cat >/dev/null; echo answer", async talk(d) { d.c.stdin.end("request\n"); return await d.sees("answer", 6000) ? "" : "1"; } },
  "input left open": { command: "read l; echo got-$l; cat >/dev/null", async talk(d) { d.c.stdin.write("one\n"); return await d.sees("got-one", 6000) ? "" : "1"; } },
  "input left open, 8 turns": { command: "while read l; do echo got-$l; done", async talk(d) { for (let t = 1; t <= 8; t++) { d.c.stdin.write(`t${t}\n`); if (!await d.sees(`got-t${t}`, 6000)) return String(t); } return ""; } },
  "server talks alone": { command: "for t in 1 2 3 4; do echo got-t$t; sleep 0.3; done; cat >/dev/null", async talk(d) { for (let t = 1; t <= 4; t++) if (!await d.sees(`got-t${t}`, 6000)) return String(t); return ""; } },
};
async function measure(label, program, name, stdin, rounds) {
  const { command, talk } = PATTERNS[name]; let ok = 0; const bad = {};
  for (let round = 0; round < rounds; round++) await Promise.all(Array.from({ length: 8 }, async () => {
    const d = dial(program, command, stdin); const turn = await talk(d);
    if (!turn) ok++; else {
      const before = d.out.length; let cure = "nothing";
      if (d.end !== undefined) cure = `ended ${d.end}`;
      else if (!d.c.stdin.writableEnded) {
        d.c.stdin.write("\n"); await wait(1500); if (d.out.length > before) cure = "a further byte"; else { d.c.stdin.end(); await wait(1500); if (d.out.length > before) cure = "closing the input"; }
      }
      const key = `stuck at turn ${turn}, released by ${cure}`; bad[key] = (bad[key] ?? 0) + 1;
    }
    d.c.kill(); await d.closed;
  }));
  console.log(`== ${label}, ${name}: ${ok} of ${rounds * 8} fine ${JSON.stringify(bad)}`);
}

Object.assign(PATTERNS, {
  "command ends, nothing sent": { command: "echo refused; exit 3", async talk(d) { return await d.sees("refused", 5000) && (await Promise.race([d.closed.then(() => true), wait(5000)])) ? "" : d.out ? "end" : "1"; } },
  "command ends, request sent": { command: "echo refused; exit 3", async talk(d) { d.c.stdin.write("request\n"); return PATTERNS["command ends, nothing sent"].talk(d); } },
  "command reads, then ends": { command: "read l; echo refused; exit 3", async talk(d) { d.c.stdin.write("request\n"); return PATTERNS["command ends, nothing sent"].talk(d); } },
});
for (const name of Object.keys(PATTERNS).slice(4)) await measure("Windows' ssh", SYSTEM, name, "pipe", 50);
await measure("Windows' ssh", SYSTEM, "command ends, request sent", "overlapped", 25);
await measure("Git's ssh", GIT, "command ends, nothing sent", "pipe", 25);
process.exit(0);
