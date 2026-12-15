import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import {
  backendHostLinksSource,
  parseBackendHostLinks,
  relinkBackendHost,
} from "../cli/lib/backend-host-links.mjs";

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
    for (const { name, catalog } of shared.refused) {
      expect(() => parseBackendHostLinks(JSON.stringify(catalog)), name).toThrow(
        expect.objectContaining({ code: "backend_transport_reference_unavailable" }),
      );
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
    // A profile pinned again starts its link afresh.
    const pinnedAgain = JSON.parse(
      backendHostLinksSource(relinkBackendHost(links, "remote-b", shared.accepted.links[1][1])),
    ).links;
    expect(pinnedAgain.at(-1)).toEqual({
      profileId: "remote-b",
      hostId: shared.accepted.links[1][1],
    });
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
