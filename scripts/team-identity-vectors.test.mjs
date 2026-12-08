import { createHash } from "node:crypto";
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

  // Section 13 of the contract. Its author computed these without any of
  // Dure's code.
  it("agree with the contract's worked example", () => {
    const inputOf = (name) => vectors.signed.find((entry) => entry.case === name).input;
    const digest = (input) => createHash("sha256").update(Buffer.from(input, "hex")).digest("hex");
    const [commitment, code] = vectors.hashed;
    expect(commitment.input).toHaveLength(147 * 2);
    expect(commitment.digest).toBe(
      "4c397913f05c67cdfd5f5a6dcd1dd27d8d68deb70567a67f9804ddfc60ee28ea",
    );
    expect(code.digest).toBe("f1acf6c5b65f9f2ddcf3e9879a5c9ac782c1d785f1d2b6e602a0372f0ad1d0d5");
    expect(code.code).toBe("575597");
    expect(digest(inputOf("a top-level message"))).toBe(
      "7f075c97b89369ddc4a8dd1b7e3d499b3afd0d15151d3b486df7378640aef219",
    );
    expect(digest(inputOf("a reply that mentions nobody"))).toBe(
      "5de49a6624664fec2aaa6f3b502a510b3b7d0178a20aa4dd69eeeb3c3558ff47",
    );
    const sorted = inputOf("mentions are a set, sorted by their own bytes and not by what is written");
    expect(sorted.endsWith("0000000670726e2d61620000000570726e2d62")).toBe(true);
    expect(digest(sorted)).toBe("8f2a462a023a7446d022bfde9e54dc33c682b98ca9a8e90b26a50d035dc2ec86");
  });
});
