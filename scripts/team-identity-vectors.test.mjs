import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
  identityVectorsFile,
  signatureHolds,
} from "../crates/dure-app/team/testdata/make-identity-vectors.mjs";

// dure-team's tests/credentials.rs reads the same file. That crate has no
// cryptography and takes the file's word for who signed what, so this is where
// its signatures are checked with Ed25519.
const committed = readFileSync(
  new URL("../crates/dure-app/team/testdata/identity-v1.json", import.meta.url),
  "utf8",
);
const vectors = JSON.parse(committed);
const publicKey = (name) => vectors.keys[name].public;

describe("the team identity vectors", () => {
  it("are what their generator writes", () => {
    expect(committed).toBe(identityVectorsFile());
  });

  it("carry signatures that hold for the key that made them and for no other", () => {
    for (const { by, input, signature } of [...vectors.signed, ...vectors.signatures]) {
      for (const name of Object.keys(vectors.keys)) {
        expect(signatureHolds(publicKey(name), input, signature)).toBe(name === by);
      }
    }
  });

  it("carry no signature that holds for the same fields under another label", () => {
    for (const { by, input, signature, relabelled } of vectors.signed) {
      expect(signatureHolds(publicKey(by), relabelled.input, relabelled.signature)).toBe(true);
      expect(signatureHolds(publicKey(by), input, relabelled.signature)).toBe(false);
      expect(signatureHolds(publicKey(by), relabelled.input, signature)).toBe(false);
    }
  });

  it("show why the weak keys are refused: anyone signs anything under them", () => {
    const { refused, forged } = vectors.weakKeys;
    expect(refused).toContain(forged.key);
    // A signature (R, s) holds when s*B = R + h*A, and only h depends on what
    // is signed. This key A is the neutral point, so h*A adds nothing, and
    // R = B with s = 1 holds for every input. Node's newer OpenSSL refuses such
    // a key by itself; the backend's own check doesn't (`a_weak_key_never_reaches_the_check`).
    const one = `01${"00".repeat(31)}`;
    const base = `58${"66".repeat(31)}`;
    expect(forged.key).toBe(one);
    expect(forged.signature).toBe(base + one);
  });

  // Section 13 of the contract. Its author computed these without any of
  // Dure's code. The messages of that example are in tests/credentials.rs.
  it("agree with the contract's worked example", () => {
    const [commitment, code, entry] = vectors.hashed;
    expect(commitment.input).toHaveLength(171 * 2);
    expect(commitment.digest).toBe(
      "070983c862dcdb070e59c05611b5b636b5cc5db2a931732f6e57fe7fce91e2f4",
    );
    expect(code.input).toHaveLength(291 * 2);
    expect(code.digest).toBe("bda0b19e4bd3a369e7cf4b6f0f6f448bdf230f4452f2c80b306524d51daaee41");
    expect(code.code).toBe("195113");
    expect(entry.fields.signature).toBe(
      "0705d4fe3160173e980bd2d939c505e044730634ae7ffa802ce5616319bdab7a" +
        "f73cddcbc8749f118ba59ae84d313a85468d0aac8024a115a6513f0e06a0070c",
    );
    expect(entry.digest).toBe("6b5e3787535cd4c050fd8c8334b686d53131301cd304a44e3ee68a3830308300");
  });
});
