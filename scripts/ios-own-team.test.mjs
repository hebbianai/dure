import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "vitest";
import { ownTeamInvocation, signingOverride, xcconfigSettings } from "./ios-own-team.mjs";
import { APP_GROUP } from "./ios-push-signing.mjs";

const mobile = path.join(path.dirname(fileURLToPath(import.meta.url)), "../mobile/src-tauri");
const apple = path.join(mobile, "gen/apple");
const read = (file) => readFileSync(path.join(apple, file), "utf8");

test("reads the team and App ID from a local xcconfig", () => {
  const text = [
    "// my team",
    "DURE_DEVELOPMENT_TEAM = ABCDE12345 // the paid one",
    "DURE_BUNDLE_IDENTIFIER=com.example.dure;",
    "",
  ].join("\r\n");
  assert.deepEqual(signingOverride(text), { team: "ABCDE12345", bundleIdentifier: "com.example.dure" });
});

test("names every value a local xcconfig is missing or gets wrong", () => {
  assert.throws(
    () => signingOverride("// nothing yet\n"),
    /DURE_DEVELOPMENT_TEAM must be your ten-character Apple team ID; DURE_BUNDLE_IDENTIFIER must be an App ID of yours, such as com\.example\.dure$/,
  );
  assert.throws(
    () => signingOverride("DURE_DEVELOPMENT_TEAM = abc\nDURE_BUNDLE_IDENTIFIER = dure\n"),
    /team ID, not abc; .*, not dure$/,
  );
  assert.throws(
    () => signingOverride("DURE_DEVELOPMENT_TEAM = ABCDE12345\nDURE_BUNDLE_IDENTIFIER = com.example.$(USER)\n"),
    /not com\.example\.\$\(USER\)$/,
  );
});

test("hands Tauri the same team and App ID, before any arguments for cargo", () => {
  const { args, env } = ownTeamInvocation(
    ["dev", "My iPhone", "--", "--features", "x"],
    { team: "ABCDE12345", bundleIdentifier: "com.example.dure" },
    { PATH: "/usr/bin", TAURI_CONFIG: "{\"identifier\":\"inherited\"}", APPLE_DEVELOPMENT_TEAM: "8L5WFHS4F9" },
  );
  assert.deepEqual(args, [
    "--dir", "mobile", "tauri", "ios", "dev",
    "--config", "{\"identifier\":\"com.example.dure\"}",
    "My iPhone", "--", "--features", "x",
  ]);
  assert.deepEqual(env, { PATH: "/usr/bin", APPLE_DEVELOPMENT_TEAM: "ABCDE12345" });
  for (const argv of [[], ["init"], ["--config", "x"]]) {
    assert.throws(() => ownTeamInvocation(argv, { team: "ABCDE12345", bundleIdentifier: "com.example.dure" }, {}), /usage/);
  }
});

/**
 * Today's literal values, which 0.1.12 was signed with: its configuration and
 * the computers' tokens live in this App Group, so a build without
 * Signing.local.xcconfig must keep it exactly. The `#include?` line assigns
 * nothing, so these settings are Signing.xcconfig without the local file.
 */
test("without Signing.local.xcconfig the build keeps today's team, App IDs and App Group", () => {
  const settings = xcconfigSettings(read("Signing.xcconfig"));
  const resolve = (value) => value.replace(/\$\((\w+)\)/g, (_, name) => resolve(settings.get(name) ?? ""));
  assert.equal(resolve("$(DURE_DEVELOPMENT_TEAM)"), "8L5WFHS4F9");
  assert.equal(resolve("$(DURE_BUNDLE_IDENTIFIER)"), "dev.hebbian.ide.mobile");
  assert.equal(resolve("$(DURE_BUNDLE_IDENTIFIER).NotificationService"), "dev.hebbian.ide.mobile.NotificationService");
  assert.equal(resolve("$(DURE_APP_GROUP)"), "group.dev.hebbian.ide.mobile");
  assert.equal(APP_GROUP, "group.dev.hebbian.ide.mobile");
});

/** The app is Tauri's and the extension Signing.xcconfig's: their defaults must agree. */
test("Signing.xcconfig defaults to the team and App ID Tauri signs the app with", () => {
  const tauri = JSON.parse(readFileSync(path.join(mobile, "tauri.conf.json"), "utf8"));
  const signing = xcconfigSettings(read("Signing.xcconfig"));
  assert.equal(signing.get("DURE_DEVELOPMENT_TEAM"), tauri.bundle.iOS.developmentTeam);
  assert.equal(signing.get("DURE_BUNDLE_IDENTIFIER"), tauri.identifier);
  assert.equal(signing.get("DURE_APP_GROUP"), "group.$(DURE_BUNDLE_IDENTIFIER)");
  const shared = readFileSync(path.join(mobile, "src/shared_config.rs"), "utf8");
  assert.equal(shared.match(/pub const DEFAULT_APP_GROUP: &str = "([^"]+)";/)?.[1], `group.${tauri.identifier}`);

  assert.match(read("Signing.xcconfig"), /^#include\? "Signing\.local\.xcconfig"$/m);
  assert.match(read(".gitignore"), /^Signing\.local\.xcconfig$/m);
  const project = read("dure-mobile.xcodeproj/project.pbxproj");
  assert.equal(project.match(/baseConfigurationReference = \w+ \/\* Signing\.xcconfig \*\/;/g)?.length, 2);
  assert.equal(project.match(/DEVELOPMENT_TEAM = "\$\(DURE_DEVELOPMENT_TEAM\)";/g)?.length, 2);
  assert.equal(project.match(/PRODUCT_BUNDLE_IDENTIFIER = "\$\(DURE_BUNDLE_IDENTIFIER\)\.NotificationService";/g)?.length, 2);
  for (const file of [
    "dure-mobile_iOS/dure-mobile_iOS.entitlements",
    "NotificationService/NotificationService.entitlements",
    "dure-mobile_iOS/Info.plist",
    "NotificationService/Info.plist",
  ]) {
    assert.match(read(file), /<string>\$\(DURE_APP_GROUP\)<\/string>/, file);
  }
});
