import { describe, expect, it } from "vitest";
import { sshKeyStorageNotice } from "./sshKeyNotice";

const IPHONE =
  "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile/15E148";
const ANDROID = "Mozilla/5.0 (Linux; Android 16; SM-S928N Build/BP2A; wv) AppleWebKit/537.36";

describe("sshKeyStorageNotice", () => {
  it("names the Keychain on an iPhone, and that the key is not in the Secure Enclave", () => {
    const notice = sshKeyStorageNotice(IPHONE);
    expect(notice).toMatch(/Keychain.*software key.*Secure Enclave/);
    expect(notice).not.toMatch(/Keystore|Android|plain/);
  });

  it("names the sealed file on Android, and that the key is not in the Keystore", () => {
    const notice = sshKeyStorageNotice(ANDROID);
    expect(notice).toMatch(/sealed with a Keystore key.*software key.*Keystore/);
    expect(notice).not.toMatch(/Keychain|Secure Enclave|iPhone|plain/);
  });
});
