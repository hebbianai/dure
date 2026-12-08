#!/usr/bin/env node
// Writes identity-v1.json beside this file: the test vectors of the team
// space's credentials, certificates and signatures (#1403).
//
// Run by hand after a change: `node crates/dure-app/team/testdata/make-identity-vectors.mjs`.
// Ed25519 signs the same bytes the same way every time, so the output is
// always the same, and scripts/team-identity-vectors.test.mjs holds the
// committed file to it. The inputs are built here from the contract's text
// (sections 1.3 to 8.1, linked from #1403) and from none of the Rust code
// that the file is there to check.
//
// What the file says:
// - `keys`: every key by name. The first five seeds are RFC 8032's own test
//   seeds (7.1). The others are the SHA-256 of "dure-team vector key: <name>".
// - `signed`: one or more cases for each label. `input` is what `by` signs
//   for `fields` in `organization`. For each field, `changed` lists other
//   values; with any one of them the signature must not verify, and neither
//   must it in `otherOrganization`. `relabelled` is `by`'s signature on the
//   same fields under another label, which must not verify here.
// - `hashed`: the same for the two labels that are hashes, which nobody signs.
// - `refused`: texts that are not a key or not a credential.
// - `chain`: a message with what is known of its author, and what checking
//   it from the owner's key down finds. `renewals`: a member certificate that
//   follows one already seen. `owners`: a certificate offered as the owner's.
// - `signatures`: every signature the chain's documents carry, with the key
//   that really made it. A reader without Ed25519 can look them up here.

import { createHash, createPrivateKey, createPublicKey, sign, verify } from "node:crypto";
import { writeFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

const sha256 = (bytes) => createHash("sha256").update(bytes).digest();
const hex = (bytes) => Buffer.from(bytes).toString("hex");

// --- Keys -----------------------------------------------------------------

// A seed and a public key as DER, which is how node reads them.
const SEED_PREFIX = Buffer.from("302e020100300506032b657004220420", "hex");
const PUBLIC_PREFIX = Buffer.from("302a300506032b6570032100", "hex");

const SEEDS = {
  mina: "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60",
  theo: "4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb",
  theoDevice: "c5aa8df43f9f837bedb7442f31dcb7b166d38535076f094b85ce3a2e0b4458f7",
  invite: "f5e5767cf153319517630f226876b86c8160cc583bc013744c6bf255f5cc0ee5",
  minaDevice: "833fe62409237b9d62ec77587520911e9a759cec1d19755b7da901b96dca3d42",
  zoe: hex(sha256("dure-team vector key: zoe")),
  zoeDevice: hex(sha256("dure-team vector key: zoeDevice")),
};

const privateKey = (name) =>
  createPrivateKey({
    key: Buffer.concat([SEED_PREFIX, Buffer.from(SEEDS[name], "hex")]),
    format: "der",
    type: "pkcs8",
  });
const publicKey = (name) =>
  hex(
    createPublicKey(privateKey(name))
      .export({ format: "der", type: "spki" })
      .subarray(PUBLIC_PREFIX.length),
  );
const signWith = (name, input) => hex(sign(null, input, privateKey(name)));

/** Whether `signature` is Ed25519's for the public key `key` over `input`, all hex. */
export const signatureHolds = (key, input, signature) =>
  verify(
    null,
    Buffer.from(input, "hex"),
    createPublicKey({
      key: Buffer.concat([PUBLIC_PREFIX, Buffer.from(key, "hex")]),
      format: "der",
      type: "spki",
    }),
    Buffer.from(signature, "hex"),
  );

// --- The signing input (contract 1.3) ---------------------------------------

const part = (bytes) => {
  const length = Buffer.alloc(4);
  length.writeUInt32BE(bytes.length);
  return Buffer.concat([length, bytes]);
};
const text = (value) => Buffer.from(value, "utf8");
const raw = (value) => Buffer.from(value, "hex");
const number = (value) => {
  const bytes = Buffer.alloc(8);
  bytes.writeBigUInt64BE(BigInt(value));
  return bytes;
};
const flag = (value) => Buffer.from([value ? 1 : 0]);
const tuple = (values) => Buffer.concat(values.map((value) => part(text(value))));
const set = (values) => {
  const unique = [...new Set(values)].map(text).sort(Buffer.compare);
  return Buffer.concat(unique.map(part));
};
const root = (name) =>
  name === null ? Buffer.alloc(0) : tuple([name.principal, name.device, name.clientId]);

// Each label with its fields, in the order the contract lists them.
const FIELDS = {
  "dure-team-dk1:1": (f, org) => [text(f.device), org, raw(f.host), raw(f.exported)],
  "dure-team-inv1:1": (f, org) => [text(f.invite), org, raw(f.host), raw(f.exported)],
  "dure-team-member:1": (f, org) => [
    org,
    text(f.principal),
    raw(f.personKey),
    text(f.role),
    text(f.handle),
    text(f.displayName),
    number(f.serial),
  ],
  "dure-team-device:1": (f, org) => [
    org,
    text(f.principal),
    text(f.device),
    raw(f.deviceKey),
    text(f.deviceKind),
    text(f.keystoreClass),
  ],
  "dure-team-invite:1": (f, org) => [
    org,
    raw(f.key),
    text(f.role),
    set(f.conversations),
    number(f.expiresAtMs),
  ],
  "dure-team-join:1": (f, org) => [
    org,
    text(f.principal),
    text(f.device),
    raw(f.personKey),
    raw(f.deviceKey),
    text(f.displayName),
    text(f.deviceKind),
    text(f.keystoreClass),
  ],
  "dure-team-removal:1": (f, org) => [org, text(f.principal), raw(f.personKey), number(f.atMs)],
  "dure-team-leave:1": (f, org) => [org, text(f.principal), raw(f.personKey), number(f.atMs)],
  "dure-team-attest:1": (f, org) => [
    text(f.device),
    org,
    text(f.clientId),
    sha256(text(f.command)),
    flag(f.presence),
  ],
  "dure-team-message:1": (f, org) => [
    text(f.by),
    org,
    text(f.principal),
    text(f.conversation),
    root(f.threadRoot),
    text(f.clientId),
    number(f.sentAtMs),
    sha256(text(f.body)),
    set(f.mentions),
  ],
  "dure-team-edit:1": (f, org) => [
    text(f.by),
    org,
    text(f.principal),
    text(f.conversation),
    root(f.threadRoot),
    text(f.device),
    text(f.clientId),
    number(f.revision),
    number(f.sentAtMs),
    number(f.editedAtMs),
    sha256(text(f.body)),
    set(f.mentions),
  ],
  "dure-team-join-commit:1": (f) => [
    text(f.invite),
    raw(f.personKey),
    raw(f.deviceKey),
    raw(f.random),
  ],
  "dure-team-join-code:1": (f, org) => [
    raw(f.host),
    org,
    raw(f.ownerKey),
    text(f.invite),
    raw(f.personKey),
    raw(f.deviceKey),
    raw(f.random),
    raw(f.hostRandom),
  ],
};

const inputOf = (label, fields, organization, as = label) =>
  Buffer.concat([text(as), ...FIELDS[label](fields, text(organization))].map(part));

// The label that each signed case is also signed under: the next one that a
// key signs, whatever it covers itself.
const SIGNED_LABELS = Object.keys(FIELDS).filter((label) => !label.startsWith("dure-team-join-"));
const nextLabel = (label) =>
  SIGNED_LABELS[(SIGNED_LABELS.indexOf(label) + 1) % SIGNED_LABELS.length];

// --- People and what they sign ------------------------------------------------

const ORGANIZATION = "org-harbor";
const OTHER_ORGANIZATION = "org-quay";
const OTHER_KEY = publicKey("zoe");
const SENT_AT_MS = 1_796_700_000_000;
const HOST = hex(sha256("example host certificate"));

const PRINCIPALS = { mina: "prn-mina", theo: "prn-theo", zoe: "prn-zoe" };
const member = (name, overrides = {}) => ({
  principal: PRINCIPALS[name],
  personKey: publicKey(name),
  role: "organization.member",
  handle: name,
  displayName: { mina: "Mina", theo: "Theo 테오", zoe: "Zoe" }[name],
  serial: 1,
  ...overrides,
});
const memberDevice = (name, overrides = {}) => ({
  principal: PRINCIPALS[name],
  device: `mdev-${name}1`,
  deviceKey: publicKey(`${name}Device`),
  deviceKind: "desktop",
  keystoreClass: "os_bound",
  ...overrides,
});
const departed = (statement, name, atMs) => ({
  statement,
  principal: PRINCIPALS[name],
  personKey: publicKey(name),
  atMs,
});
const ROOT = { principal: "prn-mina", device: "mdev-mina1", clientId: "c-0042" };
const message = (overrides = {}) => ({
  principal: "prn-theo",
  device: "mdev-theo1",
  clientId: "c-0001",
  conversation: "cnv-general",
  threadRoot: null,
  sentAtMs: SENT_AT_MS,
  body: "Shipping at 3.\nOK?",
  mentions: ["prn-mina", "prn-ada"],
  by: "mdev-theo1",
  revision: 0,
  ...overrides,
});
const edit = (overrides = {}) =>
  message({ revision: 1, editedAtMs: SENT_AT_MS + 60_000, ...overrides });

// --- One or more cases for each label --------------------------------------------

const otherName = (name) => [
  null,
  { ...name, principal: "prn-zoe" },
  { ...name, device: "mdev-mina2" },
  { ...name, clientId: "c-0043" },
];
const otherMessage = {
  principal: ["prn-zoe"],
  device: ["mdev-theo2"],
  clientId: ["c-0002"],
  conversation: ["cnv-random"],
  threadRoot: [ROOT],
  sentAtMs: [SENT_AT_MS + 1],
  body: ["Shipping at 3.\r\nOK?", "Shipping at 4.\nOK?"],
  mentions: [[], ["prn-mina"], ["prn-mina", "prn-ada", "prn-zoe"]],
  by: ["mdev-theo2"],
  revision: [1],
};

const SIGNED = [
  {
    case: "a device opens a session; its id holds a dot",
    label: "dure-team-dk1:1",
    by: "theoDevice",
    fields: { device: "mdev-theo.1", host: HOST, exported: "33".repeat(32) },
    changed: {
      device: ["mdev-theo.2"],
      host: [hex(sha256("another host certificate"))],
      exported: ["34".repeat(32)],
    },
    token: "dk1.mdev-theo.1.",
  },
  {
    case: "an invited person opens a session",
    label: "dure-team-inv1:1",
    by: "invite",
    fields: { invite: "inv-7f3a", host: HOST, exported: "33".repeat(32) },
    changed: {
      invite: ["inv-7f3b"],
      host: [hex(sha256("another host certificate"))],
      exported: ["34".repeat(32)],
    },
    token: "inv1.inv-7f3a.",
  },
  {
    case: "the owner makes someone a member",
    label: "dure-team-member:1",
    by: "mina",
    fields: member("theo"),
    changed: {
      principal: ["prn-zoe"],
      personKey: [OTHER_KEY],
      role: ["organization.viewer", "organization.owner"],
      handle: ["theo-2"],
      displayName: ["Theo"],
      serial: [2],
    },
  },
  {
    case: "a person says a device is theirs",
    label: "dure-team-device:1",
    by: "theo",
    fields: memberDevice("theo"),
    changed: {
      principal: ["prn-zoe"],
      device: ["mdev-theo2"],
      deviceKey: [OTHER_KEY],
      deviceKind: ["phone"],
      keystoreClass: ["os_unbound"],
    },
  },
  {
    case: "a class and a kind no build knows yet are signed as they are written",
    label: "dure-team-device:1",
    by: "theo",
    fields: memberDevice("theo", { deviceKind: "watch", keystoreClass: "os_enclave" }),
    changed: {
      principal: ["prn-zoe"],
      device: ["mdev-theo2"],
      deviceKey: [OTHER_KEY],
      deviceKind: ["desktop"],
      keystoreClass: ["os_bound"],
    },
  },
  {
    case: "the owner says what an invite gives; its conversations are a set",
    label: "dure-team-invite:1",
    by: "mina",
    fields: {
      key: publicKey("invite"),
      role: "organization.member",
      conversations: ["cnv-general", "cnv-b", "cnv-ab", "cnv-b"],
      expiresAtMs: SENT_AT_MS + 86_400_000,
    },
    changed: {
      key: [OTHER_KEY],
      role: ["organization.viewer"],
      conversations: [[], ["cnv-general", "cnv-b"]],
      expiresAtMs: [SENT_AT_MS + 86_400_001],
    },
  },
  {
    case: "a joiner shows the owner their keys",
    label: "dure-team-join:1",
    by: "invite",
    fields: {
      principal: "prn-theo",
      device: "mdev-theo1",
      personKey: publicKey("theo"),
      deviceKey: publicKey("theoDevice"),
      displayName: "Theo 테오",
      deviceKind: "desktop",
      keystoreClass: "os_bound",
    },
    changed: {
      principal: ["prn-zoe"],
      device: ["mdev-theo2"],
      personKey: [OTHER_KEY],
      deviceKey: [OTHER_KEY],
      displayName: ["Theo"],
      deviceKind: ["phone"],
      keystoreClass: ["os_unbound"],
    },
  },
  {
    case: "the owner removes someone",
    label: "dure-team-removal:1",
    by: "mina",
    fields: departed("removal", "theo", SENT_AT_MS),
    changed: {
      statement: ["leave"],
      principal: ["prn-zoe"],
      personKey: [OTHER_KEY],
      atMs: [SENT_AT_MS + 1],
    },
  },
  {
    case: "someone leaves",
    label: "dure-team-leave:1",
    by: "theo",
    fields: departed("leave", "theo", SENT_AT_MS),
    changed: {
      statement: ["removal"],
      principal: ["prn-zoe"],
      personKey: [OTHER_KEY],
      atMs: [SENT_AT_MS + 1],
    },
  },
  ...[true, false].map((presence) => ({
    case: `a device sends a command, its person ${presence ? "there" : "not asked for"}`,
    label: "dure-team-attest:1",
    by: "minaDevice",
    fields: {
      device: "mdev-mina1",
      clientId: "c-0100",
      command: '{"frame":"command","requires":[],"document":{"do":"leave","conversation":"cnv-b"}}',
      presence,
    },
    changed: {
      device: ["mdev-mina2"],
      clientId: ["c-0101"],
      // The same document, spelled another way.
      command: [
        '{"frame":"command","requires":[],"document":{"conversation":"cnv-b","do":"leave"}}',
      ],
      presence: [!presence],
    },
  })),
  {
    case: "a top-level message",
    label: "dure-team-message:1",
    by: "theoDevice",
    fields: message(),
    changed: otherMessage,
  },
  {
    case: "a reply that mentions nobody",
    label: "dure-team-message:1",
    by: "theoDevice",
    fields: message({ threadRoot: ROOT, mentions: [] }),
    changed: { ...otherMessage, threadRoot: otherName(ROOT), mentions: [["prn-mina"]] },
  },
  {
    case: "mentions are a set, sorted by their own bytes and not by what is written",
    label: "dure-team-message:1",
    by: "theoDevice",
    fields: message({ mentions: ["prn-b", "prn-ab", "prn-b"] }),
    changed: otherMessage,
  },
  {
    case: "an edit of a reply",
    label: "dure-team-edit:1",
    by: "theoDevice",
    fields: edit({ threadRoot: ROOT, body: "Shipping at 4." }),
    changed: {
      ...otherMessage,
      threadRoot: otherName(ROOT),
      body: ["Shipping at 3."],
      revision: [0, 2],
      editedAtMs: [SENT_AT_MS + 60_001],
    },
  },
];

const JOINER = {
  invite: "inv-7f3a",
  personKey: publicKey("theo"),
  deviceKey: publicKey("theoDevice"),
  random: "11".repeat(32),
};
const otherJoiner = {
  invite: ["inv-7f3b"],
  personKey: [OTHER_KEY],
  deviceKey: [OTHER_KEY],
  random: ["12".repeat(32)],
};
const HASHED = [
  {
    case: "what a joiner commits to",
    label: "dure-team-join-commit:1",
    fields: JOINER,
    changed: otherJoiner,
  },
  {
    case: "the six digits both people compare",
    label: "dure-team-join-code:1",
    fields: {
      ...JOINER,
      host: HOST,
      ownerKey: publicKey("mina"),
      hostRandom: "22".repeat(32),
    },
    changed: {
      ...otherJoiner,
      host: [hex(sha256("another host certificate"))],
      ownerKey: [OTHER_KEY],
      hostRandom: ["23".repeat(32)],
    },
  },
];

// --- The chain from the owner's key to a message -----------------------------------

const buildChain = () => {
  const signatures = [];
  const signed = (label, fields, by) => {
    const input = inputOf(label, fields, ORGANIZATION);
    const signature = signWith(by, input);
    const made = { by, input: hex(input), signature };
    if (!signatures.some((known) => known.by === by && known.input === made.input)) {
      signatures.push(made);
    }
    return signature;
  };
  const document = (label, fields, by) => ({ ...fields, signature: signed(label, fields, by) });
  const certificate = (fields, by = "mina") => document("dure-team-member:1", fields, by);
  const device = (fields, by) => document("dure-team-device:1", fields, by);
  const gone = (statement, atMs, by) =>
    document(`dure-team-${statement}:1`, departed(statement, "theo", atMs), by);
  const posted = (fields, by) => {
    const label = fields.revision === 0 ? "dure-team-message:1" : "dure-team-edit:1";
    const { by: device, revision, editedAtMs, ...written } = fields;
    const version = editedAtMs === undefined ? {} : { editedAtMs };
    return {
      message: written,
      signature: { by: device, revision, ...version, value: signed(label, fields, by) },
    };
  };

  const theo = certificate(member("theo"));
  const theosDevice = device(memberDevice("theo"), "theo");
  const zoesDevice = (fields) => device(memberDevice("zoe", fields), "zoe");
  const usual = { member: theo, devices: [theosDevice], departure: null };
  const said = posted(message(), "theoDevice");
  const edited = posted(edit(), "theoDevice");

  const owners = posted(
    message({ principal: "prn-mina", device: "mdev-mina1", by: "mdev-mina1" }),
    "minaDevice",
  );
  const minas = certificate(member("mina", { role: "organization.owner" }));

  const chain = [
    { case: "a member's message", ...usual, ...said, result: "verified" },
    { case: "a member's edit", ...usual, ...edited, result: "verified" },
    {
      case: "the owner's own message",
      member: minas,
      devices: [device(memberDevice("mina"), "mina")],
      departure: null,
      ...owners,
      result: "verified",
    },
    {
      case: "a member certificate its own person signed",
      ...usual,
      member: certificate(member("theo"), "theo"),
      ...said,
      result: "member",
    },
    {
      case: "the owner's role on another key",
      ...usual,
      member: certificate(member("theo", { role: "organization.owner" })),
      ...said,
      result: "owner_role",
    },
    {
      case: "the owner's key with another role",
      member: certificate(member("mina")),
      devices: [device(memberDevice("mina"), "mina")],
      departure: null,
      ...owners,
      result: "owner_role",
    },
    {
      case: "a message that names another author",
      ...usual,
      ...posted(message({ principal: "prn-zoe" }), "theoDevice"),
      result: "other_author",
    },
    {
      case: "a device the author has no certificate for, beside one they have",
      ...usual,
      ...posted(message({ device: "mdev-theo2", by: "mdev-theo2" }), "theoDevice"),
      result: "unknown_device",
    },
    {
      case: "an edit of a message that a device nobody certified posted",
      ...usual,
      ...posted(edit({ device: "mdev-theo2" }), "theoDevice"),
      result: "unknown_device",
    },
    {
      case: "an edit from the author's other device",
      ...usual,
      devices: [
        theosDevice,
        device(memberDevice("theo", { device: "mdev-theo2", deviceKey: publicKey("zoeDevice") }), "theo"),
      ],
      ...posted(edit({ by: "mdev-theo2" }), "zoeDevice"),
      result: "verified",
    },
    {
      case: "a device certificate another person signed",
      ...usual,
      devices: [device(memberDevice("theo"), "zoe")],
      ...said,
      result: "device",
    },
    {
      case: "a device certificate the device signed for itself",
      ...usual,
      devices: [device(memberDevice("theo"), "theoDevice")],
      ...said,
      result: "device",
    },
    {
      case: "two people's devices with one id: the author's counts",
      ...usual,
      devices: [zoesDevice({ device: "mdev-theo1" }), theosDevice],
      ...said,
      result: "verified",
    },
    {
      case: "two people's devices with one id: the other person's does not",
      ...usual,
      devices: [zoesDevice({ device: "mdev-theo1" }), theosDevice],
      ...posted(message(), "zoeDevice"),
      result: "message",
    },
    {
      case: "a message signed with the person key",
      ...usual,
      ...posted(message(), "theo"),
      result: "message",
    },
    {
      case: "a body the host changed",
      ...usual,
      ...said,
      message: { ...said.message, body: "Shipping at 4.\nOK?" },
      result: "message",
    },
    {
      case: "a message as posted that claims the time of an edit",
      ...usual,
      ...said,
      signature: { ...said.signature, editedAtMs: SENT_AT_MS },
      result: "version",
    },
    {
      case: "an edit without its time",
      ...usual,
      ...said,
      signature: { ...said.signature, revision: 1 },
      result: "version",
    },
    ...[
      ["removal", "mina"],
      ["leave", "theo"],
    ].flatMap(([statement, by]) => [
      {
        case: `a message from just before a ${statement}`,
        ...usual,
        departure: gone(statement, SENT_AT_MS, by),
        ...said,
        result: "verified",
      },
      {
        case: `a message from after a ${statement}`,
        ...usual,
        departure: gone(statement, SENT_AT_MS - 1, by),
        ...said,
        result: "after_departure",
      },
      {
        case: `an edit from after a ${statement}`,
        ...usual,
        departure: gone(statement, SENT_AT_MS, by),
        ...edited,
        result: "after_departure",
      },
      {
        case: `an edit dated before a ${statement} of a message sent after it`,
        ...usual,
        departure: gone(statement, SENT_AT_MS - 1, by),
        ...posted(edit({ editedAtMs: SENT_AT_MS - 1 }), "theoDevice"),
        result: "after_departure",
      },
    ]),
    {
      case: "a removal the owner did not sign",
      ...usual,
      departure: gone("removal", SENT_AT_MS, "zoe"),
      ...said,
      result: "departure",
    },
    {
      case: "a leave the owner signed for someone",
      ...usual,
      departure: gone("leave", SENT_AT_MS, "mina"),
      ...said,
      result: "departure",
    },
  ];

  const second = certificate(member("theo", { serial: 2, displayName: "Theo B." }));
  const renewals = [
    { case: "the same certificate again", known: theo, next: theo, result: "verified" },
    { case: "a later certificate", known: theo, next: second, result: "verified" },
    {
      case: "a lower serial after a higher one",
      known: second,
      next: theo,
      result: "older_certificate",
    },
    {
      case: "the same serial with other words",
      known: theo,
      next: certificate(member("theo", { handle: "theo-2" })),
      result: "conflict",
    },
    {
      case: "a second key for one person",
      known: theo,
      next: certificate(member("theo", { serial: 2, personKey: OTHER_KEY })),
      result: "conflict",
    },
    {
      case: "a later certificate the owner did not sign",
      known: theo,
      next: certificate(member("theo", { serial: 2 }), "theo"),
      result: "member",
    },
  ];
  const offered = [
    { case: "the owner's certificate", certificate: minas, result: "verified" },
    { case: "another member's certificate", certificate: theo, result: "not_the_owner" },
    {
      case: "an owner's certificate that its own person signed",
      certificate: certificate(member("zoe", { role: "organization.owner" }), "zoe"),
      result: "member",
    },
  ];
  return { chain, renewals, owners: offered, signatures };
};

// --- The file --------------------------------------------------------------------------

const identityVectors = () => {
  const about =
    "Team credentials, certificates and signatures, v1 (#1403), written by make-identity-vectors.mjs. See that file for what each part means.";
  const keys = Object.fromEntries(
    Object.entries(SEEDS).map(([name, seed]) => [name, { seed, public: publicKey(name) }]),
  );
  const signed = SIGNED.map(({ token, ...entry }) => {
    const input = inputOf(entry.label, entry.fields, ORGANIZATION);
    const signature = signWith(entry.by, input);
    const travels = token === undefined ? {} : { token: `${token}${signature}` };
    const label = nextLabel(entry.label);
    const other = inputOf(entry.label, entry.fields, ORGANIZATION, label);
    const relabelled = { label, input: hex(other), signature: signWith(entry.by, other) };
    return { ...entry, input: hex(input), signature, ...travels, relabelled };
  });
  const hashed = HASHED.map((entry) => {
    const input = inputOf(entry.label, entry.fields, ORGANIZATION);
    const digest = sha256(input);
    const code =
      entry.label === "dure-team-join-code:1"
        ? { code: String(digest.readBigUInt64BE(0) % 1_000_000n).padStart(6, "0") }
        : {};
    return { ...entry, input: hex(input), digest: hex(digest), ...code };
  });

  const key = publicKey("theo");
  const signature = signed[0].signature;
  const refused = {
    keys: ["", key.toUpperCase(), key.slice(2), `${key}00`, `${key.slice(1)}g`, ` ${key.slice(1)}`],
    tokens: [
      `dk2.mdev-theo1.${signature}`,
      `DK1.mdev-theo1.${signature}`,
      `dk1.${signature}`,
      `dk1..${signature}`,
      `dk1.device_theo1.${signature}`,
      `dk1.mdev-theo 1.${signature}`,
      `dk1.mdev-theo1.${signature.toUpperCase()}`,
      `dk1.mdev-theo1.${signature.slice(2)}`,
      `dk1.mdev-theo1.${signature}00`,
      `inv1..${signature}`,
    ],
  };
  return {
    about,
    organization: ORGANIZATION,
    otherOrganization: OTHER_ORGANIZATION,
    keys,
    signed,
    hashed,
    refused,
    ...buildChain(),
  };
};

/** The text of the file. */
export const identityVectorsFile = () => `${JSON.stringify(identityVectors(), null, 2)}\n`;

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const target = new URL("./identity-v1.json", import.meta.url);
  writeFileSync(target, identityVectorsFile());
  console.log(`wrote ${target.pathname}`);
}
