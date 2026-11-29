import { spawn } from "node:child_process";
import { createServer as createHttpServer } from "node:http";
import { createServer as createTcpServer } from "node:net";
import { afterEach, describe, expect, it } from "vitest";
import { loopbackFetch } from "../cli/lib/loopback-fetch.mjs";

const appControlClientUrl = new URL("../cli/lib/app-control-client.mjs", import.meta.url).href;
const servers = [];

afterEach(async () => {
  await Promise.all(servers.splice(0).map((server) => new Promise((resolve) => server.close(resolve))));
});

function listen(server) {
  servers.push(server);
  return new Promise((resolve) => {
    server.listen(0, "127.0.0.1", () => resolve(server.address().port));
  });
}

async function closedPort() {
  const server = createTcpServer();
  const port = await new Promise((resolve) => server.listen(0, "127.0.0.1", () => resolve(server.address().port)));
  await new Promise((resolve) => server.close(resolve));
  return port;
}

function runNode(source, args) {
  return new Promise((resolve) => {
    const child = spawn(process.execPath, ["--input-type=module", "-e", source, ...args], {
      stdio: ["ignore", "pipe", "pipe"],
    });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk) => { stdout += chunk; });
    child.stderr.on("data", (chunk) => { stderr += chunk; });
    child.on("close", (code) => resolve({ code, stdout, stderr }));
  });
}

describe("loopbackFetch", () => {
  it("sends the request and streams the response as fetch does", async () => {
    let received;
    const port = await listen(createHttpServer((request, response) => {
      let body = "";
      request.on("data", (chunk) => { body += chunk; });
      request.on("end", () => {
        received = { method: request.method, url: request.url, headers: request.headers, body };
        response.writeHead(201, { "Content-Type": "application/json", "X-Fixture": "yes" });
        response.end(JSON.stringify({ ok: true }));
      });
    }));

    const response = await loopbackFetch(`http://127.0.0.1:${port}/hmux/input`, {
      method: "POST",
      headers: { Authorization: "Bearer fixture-token", "Content-Type": "application/json" },
      body: JSON.stringify({ text: "héllo" }),
    });

    expect(received).toMatchObject({
      method: "POST",
      url: "/hmux/input",
      headers: {
        authorization: "Bearer fixture-token",
        "content-type": "application/json",
        "content-length": String(Buffer.byteLength(JSON.stringify({ text: "héllo" }))),
      },
      body: JSON.stringify({ text: "héllo" }),
    });
    expect(response).toBeInstanceOf(Response);
    expect(response).toMatchObject({ status: 201, ok: true });
    expect(response.headers.get("x-fixture")).toBe("yes");
    expect(typeof response.body.getReader).toBe("function");
    await expect(response.json()).resolves.toEqual({ ok: true });
  });

  it("resolves a bodiless status with an empty body", async () => {
    const port = await listen(createHttpServer((_request, response) => {
      response.writeHead(204);
      response.end();
    }));

    const response = await loopbackFetch(`http://127.0.0.1:${port}/ping`);

    expect(response.status).toBe(204);
    expect(response.body).toBeNull();
  });

  it("rejects a refused connection with fetch's error and the socket cause", async () => {
    const port = await closedPort();

    const error = await loopbackFetch(`http://127.0.0.1:${port}/ping`).catch((failure) => failure);

    expect(error).toBeInstanceOf(TypeError);
    expect(error.message).toBe("fetch failed");
    expect(error.cause).toMatchObject({ code: "ECONNREFUSED" });
  });

  it("rejects with the abort reason, before and during the body", async () => {
    const port = await listen(createHttpServer((request, response) => {
      if (request.url === "/headers-only") {
        response.writeHead(200, { "Content-Type": "application/json" });
        response.write("{");
      }
    }));

    await expect(
      loopbackFetch(`http://127.0.0.1:${port}/silent`, { signal: AbortSignal.timeout(20) }),
    ).rejects.toMatchObject({ name: "TimeoutError" });

    const controller = new AbortController();
    const response = await loopbackFetch(`http://127.0.0.1:${port}/headers-only`, {
      signal: controller.signal,
    });
    const reader = response.body.getReader();
    await reader.read();
    controller.abort();
    await expect(reader.read()).rejects.toBeDefined();
  });

  it("turns an app connection closed before the first write into a typed failure, not a crash", async () => {
    // The app accepts and resets each connection. The client holds Node's
    // fetch connect callback long enough for that reset to arrive first, as
    // a loaded machine does. On macOS, Node 24's fetch then threw
    // setTypeOfService EINVAL from a socket event and the process died.
    const port = await listen(createTcpServer((socket) => socket.resetAndDestroy()));
    const child = `
      import diagnostics from "node:diagnostics_channel";
      import { requestAppControl } from ${JSON.stringify(appControlClientUrl)};
      diagnostics.subscribe("undici:client:connected", () => {
        Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 300);
      });
      const error = await requestAppControl({
        descriptor: { port: Number(process.argv[1]), token: "fixture-token" },
        path: "/hmux/stop",
      }).catch((failure) => failure);
      process.stdout.write(JSON.stringify({ code: error?.code, cause: error?.cause?.message }));
    `;

    const result = await runNode(child, [String(port)]);

    expect(result.stderr).not.toContain("setTypeOfService");
    expect(result.code).toBe(0);
    expect(JSON.parse(result.stdout)).toEqual({ code: "client_request_failed", cause: "fetch failed" });
  });
});
