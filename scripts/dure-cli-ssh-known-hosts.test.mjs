import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import {
  fileKnownHostsLinesUnder,
  knownHostsName,
  readKnownHostsLines,
} from "../cli/lib/ssh-known-hosts.mjs";

const sshKeygenAvailable = spawnSync("ssh-keygen", ["-?"]).error === undefined;
const KEY = "AAAAC3NzaC1lZDI1NTE5AAAAIAEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEB";
const OTHER_KEY = "AAAAC3NzaC1lZDI1NTE5AAAAIAICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgIC";

const roots = [];

afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

function knownHostsFile(lines) {
  const root = mkdtempSync(join(tmpdir(), "dure-known-hosts-"));
  roots.push(root);
  const file = join(root, "known_hosts");
  writeFileSync(file, `${lines.join("\n")}\n`, { mode: 0o600 });
  return file;
}

describe("known_hosts names and lines", () => {
  it("names a host the way OpenSSH files it", () => {
    expect(knownHostsName("VM.Example.test", 22)).toBe("vm.example.test");
    expect(knownHostsName("vm.example.test", 2222)).toBe("[vm.example.test]:2222");
    expect(knownHostsName("2001:db8::5", 22)).toBe("2001:db8::5");
    expect(knownHostsName("2001:db8::5", 2222)).toBe("[2001:db8::5]:2222");
  });

  it("files each line under one name and keeps its marker, key and comment", () => {
    const found = [
      `vm-trust ssh-ed25519 ${KEY} accepted  by ssh`,
      `|1|c2FsdA==|aGFzaA== ssh-ed25519 ${KEY}`,
      `@revoked vm-trust,*.corp ssh-ed25519 ${OTHER_KEY}`,
    ];
    expect(
      fileKnownHostsLinesUnder(found, { from: "vm-trust", to: "[10.0.0.5]:2222" }),
    ).toEqual([
      `[10.0.0.5]:2222 ssh-ed25519 ${KEY} accepted by ssh`,
      `[10.0.0.5]:2222 ssh-ed25519 ${KEY}`,
      `@revoked [10.0.0.5]:2222 ssh-ed25519 ${OTHER_KEY}`,
    ]);
  });

  it("keeps a certificate authority only under the name its certificates were checked against", () => {
    const authority = `@cert-authority *.corp ssh-ed25519 ${OTHER_KEY} ca`;
    expect(
      fileKnownHostsLinesUnder([authority], { from: "vm.corp", to: "[10.0.0.5]:2222" }),
    ).toEqual([]);
    expect(
      fileKnownHostsLinesUnder([authority], { from: "vm.corp", to: "vm.corp" }),
    ).toEqual([`@cert-authority vm.corp ssh-ed25519 ${OTHER_KEY} ca`]);
  });

  it.skipIf(!sshKeygenAvailable)(
    "reads the lines that apply to a name, hashed and revoked ones included",
    () => {
      const plain = knownHostsFile([
        `vm-trust ssh-ed25519 ${KEY} mine`,
        `@revoked vm-trust ssh-ed25519 ${OTHER_KEY}`,
        `vm.example.test ssh-ed25519 ${OTHER_KEY}`,
      ]);
      const hashed = knownHostsFile([`vm-trust ssh-ed25519 ${KEY}`]);
      expect(spawnSync("ssh-keygen", ["-H", "-f", hashed]).status).toBe(0);

      expect(readKnownHostsLines("vm-trust", plain)).toEqual([
        `vm-trust ssh-ed25519 ${KEY} mine`,
        `@revoked vm-trust ssh-ed25519 ${OTHER_KEY}`,
      ]);
      const [line, ...rest] = readKnownHostsLines("vm-trust", hashed);
      expect(rest).toEqual([]);
      expect(line).toMatch(new RegExp(`^\\|1\\|\\S+ ssh-ed25519 ${KEY}$`));
      expect(readKnownHostsLines("absent.example.test", plain)).toEqual([]);
      expect(readKnownHostsLines("vm-trust", join(tmpdir(), "no-such-known-hosts"))).toEqual(
        [],
      );
    },
  );
});
