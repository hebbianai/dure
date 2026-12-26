import { createHash, createPublicKey, verify } from "node:crypto";
import fs from "node:fs";

// The check the release scripts run on every package they publish
// (scripts/lib/public-release-contract.mjs), for the CLI, which ships without
// scripts/. It also returns the signed comment's fields, so a caller can bind
// the signature to the file name it asked for. scripts/dure-cli-backend-install.test.mjs
// runs both on the same signatures.

/** The updater key every official Dure release signs its packages with. It is
 * the app's `plugins.updater.pubkey`; a contract test keeps the two equal. */
export const DURE_UPDATER_PUBLIC_KEY =
  "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDEyMUM5RjhGRDg0NDRDODkKUldTSlRFVFlqNThjRWdUS2lKMm5UaUUrOERvVUp0aE9Fc0JZVE9xY0hibDA3ajg2ekgyNjZBbDUK";

const TRUSTED_COMMENT_PREFIX = "trusted comment: ";

/** Digest of a regular file, read without following a link. */
export function hashFile(file, algorithm = "sha256") {
  const hash = createHash(algorithm);
  const fd = fs.openSync(file, fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW);
  try {
    if (!fs.fstatSync(fd).isFile()) throw new Error("release_asset_not_regular");
    const chunk = Buffer.alloc(64 * 1024);
    for (;;) {
      const count = fs.readSync(fd, chunk, 0, chunk.length, null);
      if (count === 0) break;
      hash.update(chunk.subarray(0, count));
    }
  } finally {
    fs.closeSync(fd);
  }
  return hash.digest("hex");
}

/** `timestamp:1\tfile:Dure.app.tar.gz` as `{ timestamp: "1", file: "Dure.app.tar.gz" }`. */
function trustedCommentFields(comment) {
  const fields = {};
  for (const field of comment.split("\t")) {
    const separator = field.indexOf(":");
    if (separator > 0) fields[field.slice(0, separator)] = field.slice(separator + 1);
  }
  return Object.freeze(fields);
}

/** `verifyUpdaterDigestSignature` of the bytes in `file`. */
export function verifyUpdaterSignature(file, encodedKey, encodedSignature) {
  return verifyUpdaterDigestSignature(hashFile(file, "blake2b512"), encodedKey, encodedSignature);
}

/**
 * Verify Tauri's base64-wrapped, prehashed minisign signature of the bytes
 * whose BLAKE2b-512 is `blake2b512` (hex), which is what it signs, and its
 * trusted comment. Returns the trusted comment's fields, such as the
 * signed `file` name, which only the key holder could have chosen.
 */
export function verifyUpdaterDigestSignature(blake2b512, encodedKey, encodedSignature) {
  const keyLines = Buffer.from(encodedKey, "base64")
    .toString("utf8")
    .trim()
    .split(/\r?\n/);
  const lines = Buffer.from(encodedSignature, "base64")
    .toString("utf8")
    .trim()
    .split(/\r?\n/);
  const key = Buffer.from(keyLines[1] ?? "", "base64");
  const signature = Buffer.from(lines[1] ?? "", "base64");
  const commentSignature = Buffer.from(lines[3] ?? "", "base64");
  if (
    keyLines.length !== 2 ||
    lines.length !== 4 ||
    key.length !== 42 ||
    signature.length !== 74 ||
    commentSignature.length !== 64 ||
    !["Ed", "ED"].includes(key.subarray(0, 2).toString()) ||
    signature.subarray(0, 2).toString() !== "ED" ||
    !key.subarray(2, 10).equals(signature.subarray(2, 10)) ||
    !lines[2].startsWith(TRUSTED_COMMENT_PREFIX)
  )
    throw new Error("release_signature_format_invalid");
  const publicKey = createPublicKey({
    key: Buffer.concat([
      Buffer.from("302a300506032b6570032100", "hex"),
      key.subarray(10),
    ]),
    format: "der",
    type: "spki",
  });
  const signed = signature.subarray(10);
  const comment = lines[2].slice(TRUSTED_COMMENT_PREFIX.length);
  if (
    !verify(
      null,
      Buffer.from(blake2b512, "hex"),
      publicKey,
      signed,
    ) ||
    !verify(
      null,
      Buffer.concat([signed, Buffer.from(comment)]),
      publicKey,
      commentSignature,
    )
  ) {
    throw new Error("release_updater_signature_invalid");
  }
  return trustedCommentFields(comment);
}
