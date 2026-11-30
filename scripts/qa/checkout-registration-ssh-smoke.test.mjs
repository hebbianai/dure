import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { expect, test } from "vitest";
import { parse } from "yaml";

const qa = path.dirname(fileURLToPath(import.meta.url));
const read = (name) => fs.readFileSync(path.join(qa, name), "utf8");
const guest = parse(read("checkout-registration-lima.yaml"));
const smoke = read("checkout-registration-ssh-smoke.mjs");

test("pins the guest image, Lima version and bounded VM resources", () => {
  expect(guest).toMatchObject({
    minimumLimaVersion: "1.2.1",
    vmType: "vz",
    arch: "aarch64",
    images: [
      {
        location:
          "https://cloud-images.ubuntu.com/releases/noble/release-20260725/ubuntu-24.04-server-cloudimg-arm64.img",
        arch: "aarch64",
        digest:
          "sha256:2eaec7286c49fdea713dddabcf5012cafa7097a658e916acb48f4bc5fdc8e419",
      },
    ],
    cpus: 4,
    memory: "4GiB",
    disk: "20GiB",
    mounts: [],
  });
});

test("runs the x86_64 checkout helper through Rosetta on the ARM64 guest", () => {
  expect(guest.rosetta).toEqual({ enabled: true, binfmt: true });
  expect(smoke).toContain('"x86_64-unknown-linux-musl"');
});

test("starts this guest with the Lima version it pins", () => {
  expect(smoke).toContain('"scripts/qa/checkout-registration-lima.yaml"');
  expect(smoke).toContain(`"limactl version ${guest.minimumLimaVersion}"`);
});
