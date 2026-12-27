import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import {
  CERTIFICATE_FILE,
  DEVICES_FILE,
  SERVER_ID_FILE,
  certificateFingerprint,
  hostedByAnApp,
  pairScriptedPhone,
  readHubIdentity,
} from "./phone-hub-harness.mjs";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});

function identityDirectory() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "phone-hub-harness-"));
  roots.push(root);
  return root;
}

describe("phone hub harness", () => {
  // The phone pins `dure_hub_protocol::fingerprint::of_der`: `SHA256:` and the
  // unpadded standard base64 of the DER's digest, 43 characters.
  it("pins the certificate the way the phone does", () => {
    expect(certificateFingerprint(Buffer.from("machine a"))).toBe(
      "SHA256:Z8jCZP77WOdBRtkGlYEzMYheeB9a4i3rfgNr8QU3bKs",
    );
  });

  it("reads the identity the hub's host wrote", () => {
    const directory = identityDirectory();
    fs.writeFileSync(path.join(directory, SERVER_ID_FILE), "server-1\n");
    fs.writeFileSync(path.join(directory, CERTIFICATE_FILE), Buffer.from("machine a"));

    expect(readHubIdentity(directory)).toEqual({
      serverId: "server-1",
      fingerprint: "SHA256:Z8jCZP77WOdBRtkGlYEzMYheeB9a4i3rfgNr8QU3bKs",
    });
  });

  // The files and forms of `identity.rs` and the app's `autostart.rs`.
  it("leaves the identity and the record of an app that hosted its hub", () => {
    const directory = identityDirectory();
    hostedByAnApp(directory, { relay: "127.0.0.1:8787" });

    const read = (name) => fs.readFileSync(path.join(directory, name));
    const certificate = new crypto.X509Certificate(read(CERTIFICATE_FILE));
    const key = crypto.createPrivateKey({ key: read("hub-certificate-key.der"), format: "der", type: "pkcs8" });
    expect(certificate.checkPrivateKey(key)).toBe(true);
    const { serverId, fingerprint } = readHubIdentity(directory);
    expect(Buffer.from(serverId, "base64url")).toHaveLength(16);
    expect(fingerprint).toBe(certificateFingerprint(certificate.raw));
    expect(JSON.parse(read("hub-autostart.json"))).toEqual({
      hub_autostart_version: 1,
      address: "127.0.0.1",
      relay_endpoint: "127.0.0.1:8787",
    });
    expect(() => hostedByAnApp(directory, { relay: "127.0.0.1:8787" })).toThrow("EEXIST");
  });

  it("pairs a scripted phone beside the devices already paired", () => {
    const directory = identityDirectory();
    const first = pairScriptedPhone(directory, { label: "first" });
    const second = pairScriptedPhone(directory);

    const file = path.join(directory, DEVICES_FILE);
    const document = JSON.parse(fs.readFileSync(file, "utf8"));
    expect(document.hub_devices_version).toBe(1);
    expect(document.devices.map((device) => device.token)).toEqual([first.token, second.token]);
    expect(document.devices[0]).toEqual({
      device_id: first.deviceId,
      label: "first",
      token: first.token,
      answers_allowed_at_ms: expect.any(Number),
    });
    // A token is 32 random bytes, base64url without padding, as the hub mints.
    expect(Buffer.from(first.token, "base64url")).toHaveLength(32);
    expect(first.token).toMatch(/^[A-Za-z0-9_-]{43}$/);
    expect(fs.statSync(file).mode & 0o777).toBe(0o600);
  });

  it("refuses a registry of a version it does not know", () => {
    const directory = identityDirectory();
    fs.writeFileSync(
      path.join(directory, DEVICES_FILE),
      JSON.stringify({ hub_devices_version: 2, devices: [] }),
    );

    expect(() => pairScriptedPhone(directory)).toThrow(/version 2/);
  });
});
