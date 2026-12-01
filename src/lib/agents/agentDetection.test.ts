import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { providerFromCommand } from "@/lib/agents/providers";
import { PROVIDERS, type Provider } from "@/types";

/** The executables the process sampler looks for, by provider id. The
 *  sampler's own table is held to the same vector by a Rust test, so the app
 *  never sees an agent it cannot name, nor names one the sampler never finds. */
const SAMPLER_EXECUTABLES = "crates/hebbian-process-sampler/testdata/agent-executables-v1.json";

function samplerExecutables(): Record<string, string[]> {
  const vector = JSON.parse(readFileSync(SAMPLER_EXECUTABLES, "utf8")) as {
    schemaVersion: number;
    providers: Record<string, string[]>;
  };
  expect(vector.schemaVersion).toBe(1);
  return vector.providers;
}

/** What the app recognises for one provider: its launch command's first word
 *  plus `detectNames`. */
function appExecutables(provider: Provider): string[] {
  const spec = PROVIDERS[provider];
  return [...new Set([spec.cmd.split(" ")[0], ...(spec.detectNames ?? [])])].sort();
}

describe("process name to provider", () => {
  it("knows the same providers and executables as the sampler", () => {
    const app = Object.fromEntries(
      (Object.keys(PROVIDERS) as Provider[]).map((provider) => [provider, appExecutables(provider)]),
    );
    const sampler = Object.fromEntries(
      Object.entries(samplerExecutables()).map(([provider, names]) => [provider, [...names].sort()]),
    );
    expect(app).toEqual(sampler);
  });

  it("maps every sampled executable and provider id to that provider", () => {
    for (const [provider, names] of Object.entries(samplerExecutables())) {
      expect(providerFromCommand(provider), provider).toBe(provider);
      for (const name of names) {
        expect(providerFromCommand(name), name).toBe(provider);
      }
    }
  });

  it("maps the executable names confirmed in each CLI's documentation", () => {
    // The package name and the executable differ for these; a mistake here
    // misses detection entirely.
    expect(providerFromCommand("agy")).toBe("antigravity");
    expect(providerFromCommand("kilo")).toBe("kilocode");
    expect(providerFromCommand("omp")).toBe("oh-my-pi");
    expect(providerFromCommand("cn")).toBe("continue");
    expect(providerFromCommand("crush")).toBe("charm");
    expect(providerFromCommand("qwen")).toBe("qwen-code");
    expect(providerFromCommand("vibe")).toBe("mistral-vibe");
    expect(providerFromCommand("acli")).toBe("rovo-dev");
    expect(providerFromCommand("cursor-agent")).toBe("cursor");
    expect(PROVIDERS.kiro.cmd).toBe("kiro-cli");
  });

  it("reads only the file name of an absolute path", () => {
    expect(providerFromCommand("/opt/homebrew/bin/opencode")).toBe("opencode");
  });

  it("does not map shells or unknown processes", () => {
    expect(providerFromCommand("zsh")).toBeNull();
    expect(providerFromCommand("ssh")).toBeNull();
    expect(providerFromCommand("")).toBeNull();
  });
});
