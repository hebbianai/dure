import net from "node:net"; import { once } from "node:events"; import { randomBytes } from "node:crypto";
const pipe = "\\\\.\\pipe\\dure-" + randomBytes(16).toString("hex"); const t0 = Date.now(); const say = (...a) => console.log(Date.now() - t0, ...a);
setTimeout(() => { say("STUCK"); process.exit(1); }, 25_000).unref();
for (const mode of ["destroy at once", "destroy in setImmediate"]) {
  const waiting = new Set(); let accepted = 0, closed = 0;
  const server = net.createServer((socket) => {
    accepted += 1; waiting.add(socket); socket.on("data", () => {}); socket.on("error", (e) => say("server socket", e.code)); socket.on("close", () => { closed += 1; waiting.delete(socket); });
    if (waiting.size > 16) { const oldest = waiting.values().next().value; if (mode === "destroy at once") oldest.destroy(); else setImmediate(() => oldest.destroy()); }
  });
  server.listen(pipe); await once(server, "listening"); say(mode);
  const peers = [], gone = [];
  for (let n = 0; n < 20; n += 1) { const peer = net.createConnection(pipe); peer.on("error", (e) => say("peer", n, e.code)); peer.on("close", () => gone.push(n)); peer.resume(); peers.push(peer); await once(peer, "connect"); }
  say("connected", { accepted, closed, waiting: waiting.size, gone });
  for (let n = 0; n < 8; n += 1) { await new Promise((r) => setTimeout(r, 250)); }
  say("2 s later", { accepted, closed, waiting: waiting.size, gone });
  for (const peer of peers) peer.destroy(); for (const s of waiting) s.destroy();
  server.close(); await Promise.race([once(server, "close").then(() => say("server closed")), new Promise((r) => setTimeout(r, 5000)).then(() => say("server does not close", { waiting: waiting.size }))]);
}
