import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import {
  backendHostLinksOrNone,
  backendHostLinksSource,
  parseBackendHostLinks,
  readBackendHostLinks,
  relinkBackendHost,
} from "../cli/lib/backend-host-links.mjs";
import { changeBackendHostLinks } from "../cli/lib/backend-profile-files.mjs";

// The cases the app's reader (crates/dure-app/backend-client host_links.rs) is
// held to as well.
const shared = JSON.parse(
  readFileSync(
    fileURLToPath(
      new URL("../crates/dure-app/backend-client/testdata/backend-hosts.json", import.meta.url),
    ),
    "utf8",
  ),
);

const hostsOf = (links) => [...links].map(([profileId, link]) => [profileId, link.hostId]);

describe("the backend Host links", () => {
  it("reads and refuses the shared catalogs as the app does", () => {
    expect(hostsOf(parseBackendHostLinks(JSON.stringify(shared.accepted.catalog)))).toEqual(
      shared.accepted.links,
    );
    for (const { name, catalog, source } of shared.refused) {
      expect(() => parseBackendHostLinks(source ?? JSON.stringify(catalog)), name).toThrow(
        expect.objectContaining({ code: "backend_transport_reference_unavailable" }),
      );
    }
    for (const { name, source, links } of shared.acceptedSources) {
      expect(hostsOf(parseBackendHostLinks(source)), name).toEqual(links);
    }
  });

  it("gives a Host one backend: the profile pinned for it last", () => {
    const links = parseBackendHostLinks(
      backendHostLinksSource(relinkBackendHost(new Map(), "remote-a", "ssh-a")),
    );

    const moved = relinkBackendHost(links, "remote-b", "ssh-a");

    expect(hostsOf(moved)).toEqual([["remote-b", "ssh-a"]]);
    expect(hostsOf(relinkBackendHost(moved, "remote-b", undefined))).toEqual([]);
    // A profile pinned for another Host leaves its first one.
    expect(hostsOf(relinkBackendHost(moved, "remote-b", "ssh-b"))).toEqual([
      ["remote-b", "ssh-b"],
    ]);
  });

  it("keeps what a later release wrote on the links it leaves alone", () => {
    const links = parseBackendHostLinks(JSON.stringify(shared.accepted.catalog));

    const written = JSON.parse(
      backendHostLinksSource(relinkBackendHost(links, "remote-c", "ssh-c")),
    ).links;

    expect(written).toEqual([
      ...shared.accepted.catalog.links,
      { profileId: "remote-c", hostId: "ssh-c" },
    ]);
    // A profile pinned again for its Host keeps its link as it was: the
    // change is the same when applied twice.
    const pinnedAgain = relinkBackendHost(links, "remote-b", shared.accepted.links[1][1]);
    expect(backendHostLinksSource(pinnedAgain)).toBe(backendHostLinksSource(links));
  });

  it("starts again from what is there when another CLI wrote the file meanwhile", () => {
    const root = mkdtempSync(join(tmpdir(), "dure-host-links-"));
    try {
      chmodSync(root, 0o700);
      let calls = 0;
      // The first time, another writer links remote-x while this one reads.
      const wrote = changeBackendHostLinks(root, (links) => {
        calls += 1;
        if (calls === 1) {
          writeFileSync(
            join(root, "backend-hosts.json"),
            backendHostLinksSource(relinkBackendHost(new Map(), "remote-x", "ssh-x")),
            { mode: 0o600 },
          );
        }
        return relinkBackendHost(links, "remote-a", "ssh-a");
      });

      expect(wrote).toBe(true);
      expect(hostsOf(readBackendHostLinks(root))).toEqual([
        ["remote-x", "ssh-x"],
        ["remote-a", "ssh-a"],
      ]);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("reads the links beside the command's profiles, and none from a file it can't read", () => {
    const root = mkdtempSync(join(tmpdir(), "dure-host-links-home-"));
    try {
      const environment = { DURE_HOME: root };
      expect(backendHostLinksOrNone({ environment })).toEqual(new Map());
      writeFileSync(
        join(root, "backend-hosts.json"),
        backendHostLinksSource(relinkBackendHost(new Map(), "remote-a", "ssh-a")),
        { mode: 0o600 },
      );
      expect(hostsOf(backendHostLinksOrNone({ environment }))).toEqual([["remote-a", "ssh-a"]]);
      writeFileSync(join(root, "backend-hosts.json"), "a later format", { mode: 0o600 });
      expect(backendHostLinksOrNone({ environment })).toEqual(new Map());
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("writes no catalog it or the app would refuse to read", () => {
    expect(() => backendHostLinksSource(relinkBackendHost(new Map(), "remote-a", "ssh.a"))).toThrow(
      expect.objectContaining({ code: "backend_transport_reference_unavailable" }),
    );
    // The app reads at most 64 KiB of any catalog beside the profiles.
    const crowded = new Map(
      Array.from({ length: 32 }, (_, index) => [
        `remote-${index}`,
        { profileId: `remote-${index}`, hostId: `ssh-${String(index).padStart(2040, "0")}` },
      ]),
    );
    expect(() => backendHostLinksSource(crowded)).toThrow(
      expect.objectContaining({ code: "backend_transport_reference_unavailable" }),
    );
  });
});
