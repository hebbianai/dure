import { describe, expect, it, vi } from "vitest";
import { readPastSwitch } from "../cli/lib/local-backend-profile.mjs";

const failure = (code) => Object.assign(new Error(code), { code });

describe("reading the local backend while another command switches it", () => {
  it.each(["backend_profiles_config_changed", "local_backend_catalog_changed", "local_backend_descriptor_changed"])(
    "reads again after %s, with the same options", async (code) => {
      const options = { explicitId: "local" };
      const read = vi.fn().mockRejectedValueOnce(failure(code)).mockResolvedValue("profile");
      await expect(readPastSwitch(read, options)).resolves.toBe("profile");
      expect(read.mock.calls).toEqual([[options], [options]]);
    });

  it("gives up with the last failure when it changes each time", async () => {
    const read = vi.fn().mockRejectedValue(failure("local_backend_descriptor_changed"));
    await expect(readPastSwitch(read)).rejects.toMatchObject({ code: "local_backend_descriptor_changed" });
    expect(read).toHaveBeenCalledTimes(3);
  });

  it.each([
    ["any other failure", "recovering", undefined],
    ["an activation", "local_backend_descriptor_changed", { activation: { allowDowngrade: false } }],
  ])("does not repeat %s", async (_, code, options) => {
    const read = vi.fn().mockRejectedValue(failure(code));
    await expect(readPastSwitch(read, options)).rejects.toMatchObject({ code });
    expect(read).toHaveBeenCalledTimes(1);
  });
});
