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
// - `hashed`: the same for the labels that are hashes, which nobody signs.
// - `refused`: texts that are not a key or not a credential.
// - `weakKeys`: keys that are well spelled and refused all the same (contract
//   1.1), because anyone can sign under them. `forged` is a signature that
//   plain Ed25519 takes for any message under `key`, and nobody made it.
// - `log`: the membership log of `organization`, whose root key is Mina's. It
//   holds from its first entry to its last.
// - `chained`: every other entry of a log that a case below reads. Such a log
//   is written as the hash of its newest entry, or as zeros when it is empty:
//   each entry names the hash of the one before it.
// - `entries`: one entry offered to an app that holds the first `held` of
//   `log`, what it finds, and what becomes of the entry: it `takes_effect`, it
//   is `passed_over`, the log `ends` before it, or the app has it (`held`).
// - `readings`: the app of `reader`, a person by id and key together, reads one log after another, each from its
//   first entry, and remembers what it has seen. The numbers of the last log
//   that `tookEffect`, who is `in` for it then, and who of them is an owner.
// - `messages`: a message served to an app that follows `log`, with the device
//   certificates it was given, and what it finds. `author` is whose message it
//   is when it verifies: an id and a key, because on another log a host can
//   give the id to someone else.
// - `hosted`: a command that a device (`from`) sends to a host whose log is
//   `log`, as it travels (8.2), after the host took the commands `before` it.
//   `refused` is what the host answers, or `null` when it takes it. Then
//   `kept` is what it serves of the signature with the message. With
//   `agentStarts`, the first message is an agent's, named so. Everyone the
//   log has is in both conversations, and has the device of `devices`.
// - `removals`: an entry served as the proof that `person` was removed, to the
//   app of that person, which follows `log` and read the logs `before` it
//   earlier. Whether the app has to drop its keys, for what it follows or for
//   the proof.
// - `invites`: an invite, read by an app like those, and whether an owner made
//   it.
// - `introductions`: what a host shows a joiner, and the inviter it proves.
// - `answers`: an answer to a join, and whether it is the inviter's.
// - `signatures`: every signature those documents carry, with the key that
//   really made it. A reader without Ed25519 can look them up here.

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
  minaDevice: "f5e5767cf153319517630f226876b86c8160cc583bc013744c6bf255f5cc0ee5",
  invite: "833fe62409237b9d62ec77587520911e9a759cec1d19755b7da901b96dca3d42",
  ...Object.fromEntries(
    ["ada", "adaDevice", "zoe", "zoeDevice"].map((name) => [
      name,
      hex(sha256(`dure-team vector key: ${name}`)),
    ]),
  ),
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
const tuple = (values) => Buffer.concat(values.map(part));
const set = (values) => tuple([...new Set(values)].map(text).sort(Buffer.compare));
// A message that nobody signs, as an agent's, has no device in its name. It has
// two parts and not three, so no name of the one kind reads as one of the other,
// whatever ids a host gives out.
const UNSIGNED_ROOT = "dure-team-unsigned-root:1";
const root = (name) => {
  if (name === null) return Buffer.alloc(0);
  const [principal, clientId] = [text(name.principal), text(name.clientId)];
  return name.device === undefined
    ? tuple([text(UNSIGNED_ROOT), tuple([principal, clientId])])
    : tuple([principal, text(name.device), clientId]);
};
const where = ({ place, head }) => [
  text(place.conversation),
  text(place.kind),
  text(place.visibility),
  set(place.parties),
  tuple([number(head.seq), raw(head.hash)]),
];
const entryPlace = (f, org) => [org, number(f.seq), raw(f.prev)];
const joiner = (f) => [
  text(f.principal),
  text(f.device),
  raw(f.personKey),
  raw(f.deviceKey),
  text(f.displayName),
  text(f.deviceKind),
  text(f.keystoreClass),
];
const change = (f, org) => [
  text(f.by),
  org,
  text(f.principal),
  ...where(f),
  root(f.threadRoot),
  text(f.device),
  text(f.clientId),
  number(f.revision),
];

// Each label with its fields, in the order the contract lists them.
const FIELDS = {
  "dure-team-dk1:1": (f, org) => [text(f.device), org, raw(f.host), raw(f.exported)],
  "dure-team-inv1:1": (f, org) => [text(f.invite), org, raw(f.host), raw(f.exported)],
  "dure-team-member:1": (f, org) => [
    ...entryPlace(f, org),
    text(f.by),
    text(f.principal),
    raw(f.personKey),
    text(f.role),
    text(f.handle),
    text(f.displayName),
  ],
  "dure-team-removal:1": (f, org) => [
    ...entryPlace(f, org),
    text(f.by),
    text(f.principal),
    raw(f.personKey),
    number(f.atMs),
  ],
  "dure-team-leave:1": (f, org) => [
    ...entryPlace(f, org),
    text(f.principal),
    raw(f.personKey),
    number(f.atMs),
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
    text(f.by),
    raw(f.key),
    text(f.role),
    set(f.conversations),
    number(f.expiresAtMs),
  ],
  "dure-team-join:1": (f, org) => [org, ...joiner(f)],
  "dure-team-join-answer:1": (f, org) => [
    org,
    raw(f.inviteKey),
    raw(f.commitment),
    ...joiner(f),
    raw(f.random),
  ],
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
    ...where(f),
    root(f.threadRoot),
    text(f.clientId),
    number(f.sentAtMs),
    sha256(text(f.body)),
    set(f.mentions),
  ],
  "dure-team-edit:1": (f, org) => [
    ...change(f, org),
    number(f.sentAtMs),
    number(f.editedAtMs),
    sha256(text(f.body)),
    set(f.mentions),
  ],
  "dure-team-delete:1": (f, org) => [...change(f, org), number(f.deletedAtMs)],
  "dure-team-join-commit:1": (f) => [
    raw(f.inviteKey),
    raw(f.personKey),
    raw(f.deviceKey),
    raw(f.random),
  ],
  "dure-team-join-code:1": (f, org) => [
    raw(f.host),
    org,
    raw(f.rootKey),
    raw(f.inviteKey),
    raw(f.personKey),
    raw(f.deviceKey),
    raw(f.random),
    raw(f.ownerRandom),
  ],
  // An entry with its signature. What the entry is signed over is one field.
  "dure-team-log-entry:1": (f, org) => [
    inputOf(`dure-team-${f.entry}:1`, f, org.toString("utf8")),
    raw(f.signature),
  ],
};
const HASHES = ["dure-team-join-commit:1", "dure-team-join-code:1", "dure-team-log-entry:1"];

const inputOf = (label, fields, organization, as = label) =>
  Buffer.concat([text(as), ...FIELDS[label](fields, text(organization))].map(part));

// The label that each signed case is also signed under: the next one that a
// key signs, whatever it covers itself.
const SIGNED_LABELS = Object.keys(FIELDS).filter((label) => !HASHES.includes(label));
const nextLabel = (label) =>
  SIGNED_LABELS[(SIGNED_LABELS.indexOf(label) + 1) % SIGNED_LABELS.length];

// --- People and what they sign ------------------------------------------------

const ORGANIZATION = "org-harbor";
const OTHER_ORGANIZATION = "org-quay";
const OTHER_KEY = publicKey("zoe");
const SENT_AT_MS = 1_796_700_000_000;
const HOST = hex(sha256("example host certificate"));
const OTHER_HOST = hex(sha256("another host certificate"));
const START = "00".repeat(32);

const person = (name) => `prn-${name}`;
const DISPLAY_NAMES = { mina: "Mina", ada: "Ada", theo: "Theo 테오", zoe: "Zoe" };

// What an entry changes, before it has its place in a log.
const admits = (by, name, role, overrides = {}) => ({
  entry: "member",
  by: person(by),
  principal: person(name),
  personKey: publicKey(name),
  role: `organization.${role}`,
  handle: name,
  displayName: DISPLAY_NAMES[name],
  ...overrides,
});
const removes = (by, name, overrides = {}) => ({
  entry: "removal",
  by: person(by),
  principal: person(name),
  personKey: publicKey(name),
  atMs: SENT_AT_MS,
  ...overrides,
});
const leaves = (name, overrides = {}) => ({
  entry: "leave",
  principal: person(name),
  personKey: publicKey(name),
  atMs: SENT_AT_MS,
  ...overrides,
});

const memberDevice = (name, overrides = {}) => ({
  principal: person(name),
  device: `mdev-${name}1`,
  deviceKey: publicKey(`${name}Device`),
  deviceKind: "desktop",
  keystoreClass: "os_bound",
  ...overrides,
});
const invitation = (overrides = {}) => ({
  by: person("mina"),
  key: publicKey("invite"),
  role: "organization.member",
  conversations: ["cnv-general", "cnv-b", "cnv-ab", "cnv-b"],
  expiresAtMs: SENT_AT_MS + 86_400_000,
  ...overrides,
});

const THEO_ASKS = {
  principal: person("theo"),
  device: "mdev-theo1",
  personKey: publicKey("theo"),
  deviceKey: publicKey("theoDevice"),
  displayName: DISPLAY_NAMES.theo,
  deviceKind: "desktop",
  keystoreClass: "os_bound",
};
const THEO_COMMITS = {
  inviteKey: publicKey("invite"),
  personKey: publicKey("theo"),
  deviceKey: publicKey("theoDevice"),
  random: "11".repeat(32),
};
const OWNER_RANDOM = "22".repeat(32);
const THEO_JOINS = {
  inviteKey: publicKey("invite"),
  commitment: hex(sha256(inputOf("dure-team-join-commit:1", THEO_COMMITS, ORGANIZATION))),
  ...THEO_ASKS,
};

// --- Everything that is signed besides the label cases ----------------------------

// Every signature is kept once, with the key that made it.
const signatures = [];
const signed = (label, fields, by) => {
  const input = hex(inputOf(label, fields, ORGANIZATION));
  const known = signatures.find((made) => made.by === by && made.input === input);
  if (known) return known.signature;
  const signature = signWith(by, Buffer.from(input, "hex"));
  signatures.push({ by, input, signature });
  return signature;
};
const document = (label, fields, by) => ({ ...fields, signature: signed(label, fields, by) });
const device = (fields, by) => document("dure-team-device:1", fields, by);

const entryHash = (entry) => hex(sha256(inputOf("dure-team-log-entry:1", entry, ORGANIZATION)));
const headOf = (log) =>
  log.length === 0
    ? { seq: 0, hash: START }
    : { seq: log.length, hash: entryHash(log[log.length - 1]) };
/** `change` as the entry after `log`, or at another place, signed by `by`. */
const entryAfter = (log, change, by, place = {}) => {
  const head = headOf(log);
  const { entry, ...fields } = change;
  const whole = { entry, seq: head.seq + 1, prev: head.hash, ...fields, ...place };
  return document(`dure-team-${entry}:1`, whole, by);
};

// Two owners write it. Theo comes with entry 3 and leaves with entry 5. Ada is
// removed with entry 6.
const LOG = [
  [admits("mina", "mina", "owner"), "mina"],
  [admits("mina", "ada", "owner"), "mina"],
  [admits("ada", "theo", "member"), "ada"],
  [admits("mina", "zoe", "viewer"), "mina"],
  [leaves("theo"), "theo"],
  [removes("mina", "ada"), "mina"],
  [leaves("zoe"), "zoe"],
].reduce((log, [change, by]) => [...log, entryAfter(log, change, by)], []);
const held = (count) => LOG.slice(0, count);
// Every entry of a log that a case names, once.
const CHAINED = new Map();
/** A log as a case writes it: the hash of its newest entry. */
const headHash = (log) => {
  for (const entry of log) CHAINED.set(entryHash(entry), entry);
  return headOf(log).hash;
};

// --- Messages ------------------------------------------------------------------------

const GENERAL = {
  conversation: "cnv-general",
  kind: "channel",
  visibility: "open",
  parties: [],
};
const DIRECT = {
  conversation: "cnv-dm-7",
  kind: "dm",
  visibility: "private",
  parties: [person("theo"), person("mina")],
};
const ROOT = { principal: person("mina"), device: "mdev-mina1", clientId: "c-0042" };
const AGENT_ROOT = { principal: "prn-bot", clientId: "c-0007" };
const named = {
  principal: person("theo"),
  device: "mdev-theo1",
  clientId: "c-0001",
  place: GENERAL,
  head: headOf(held(4)),
  threadRoot: null,
};
const message = (overrides = {}) => ({
  ...named,
  sentAtMs: SENT_AT_MS,
  body: "Shipping at 3.\nOK?",
  mentions: [person("mina"), person("ada")],
  by: "mdev-theo1",
  revision: 0,
  ...overrides,
});
const edit = (overrides = {}) =>
  message({ revision: 1, editedAtMs: SENT_AT_MS + 60_000, ...overrides });
const deletion = (overrides = {}) => ({
  ...named,
  by: "mdev-theo1",
  revision: 2,
  deletedAtMs: SENT_AT_MS + 120_000,
  ...overrides,
});

// --- One or more cases for each label --------------------------------------------

const otherName = (name) => [
  null,
  { ...name, principal: person("zoe") },
  { ...name, device: "mdev-mina2" },
  { ...name, clientId: "c-0043" },
];
const otherNamed = {
  principal: [person("zoe")],
  device: ["mdev-theo2"],
  clientId: ["c-0002"],
  place: [
    { ...GENERAL, conversation: "cnv-random" },
    { ...GENERAL, visibility: "private" },
    { ...DIRECT, conversation: GENERAL.conversation },
  ],
  head: [headOf(held(3)), { ...named.head, seq: 3 }, { ...named.head, hash: START }],
  threadRoot: [ROOT],
  by: ["mdev-theo2"],
};
const otherContent = {
  sentAtMs: [SENT_AT_MS + 1],
  body: ["Shipping at 3.\r\nOK?", "Shipping at 4.\nOK?"],
  mentions: [[], [person("mina")], [person("mina"), person("ada"), person("zoe")]],
};
const otherMessage = { ...otherNamed, ...otherContent, revision: [1] };
const otherEntry = {
  // A change no build knows yet.
  entry: ["promotion"],
  seq: [4],
  prev: [START],
  principal: [person("zoe")],
  personKey: [OTHER_KEY],
};
const otherJoiner = {
  principal: [person("zoe")],
  device: ["mdev-theo2"],
  personKey: [OTHER_KEY],
  deviceKey: [OTHER_KEY],
  displayName: ["Theo"],
  deviceKind: ["phone"],
  keystoreClass: ["os_unbound"],
};
const fieldsOf = ({ signature: _, ...fields }) => fields;

const SIGNED = [
  {
    case: "a device opens a session; its id holds a dot",
    label: "dure-team-dk1:1",
    by: "theoDevice",
    fields: { device: "mdev-theo.1", host: HOST, exported: "33".repeat(32) },
    changed: { device: ["mdev-theo.2"], host: [OTHER_HOST], exported: ["34".repeat(32)] },
    token: "dk1.mdev-theo.1.",
  },
  {
    case: "an invited person opens a session",
    label: "dure-team-inv1:1",
    by: "invite",
    fields: { invite: "inv-7f3a", host: HOST, exported: "33".repeat(32) },
    changed: { invite: ["inv-7f3b"], host: [OTHER_HOST], exported: ["34".repeat(32)] },
    token: "inv1.inv-7f3a.",
  },
  {
    case: "the creator's certificate of themselves",
    label: "dure-team-member:1",
    by: "mina",
    fields: fieldsOf(LOG[0]),
    changed: {
      ...otherEntry,
      prev: [entryHash(LOG[0])],
      by: [person("ada")],
      role: ["organization.member"],
      handle: ["mina-2"],
      displayName: ["Mina K."],
    },
  },
  {
    case: "an owner lets someone in",
    label: "dure-team-member:1",
    by: "ada",
    fields: fieldsOf(LOG[2]),
    changed: {
      ...otherEntry,
      by: [person("mina")],
      role: ["organization.viewer", "organization.owner"],
      handle: ["theo-2"],
      displayName: ["Theo"],
    },
  },
  {
    case: "an owner takes someone out",
    label: "dure-team-removal:1",
    by: "mina",
    fields: fieldsOf(LOG[5]),
    changed: {
      ...otherEntry,
      entry: ["leave", "promotion"],
      by: [person("theo")],
      atMs: [SENT_AT_MS + 1],
    },
  },
  {
    case: "someone leaves",
    label: "dure-team-leave:1",
    by: "theo",
    fields: fieldsOf(LOG[4]),
    changed: { ...otherEntry, atMs: [SENT_AT_MS + 1] },
  },
  ...[
    ["a person says a device is theirs", {}],
    [
      "a class and a kind no build knows yet are signed as they are written",
      { deviceKind: "watch", keystoreClass: "os_enclave" },
    ],
  ].map(([name, overrides]) => ({
    case: name,
    label: "dure-team-device:1",
    by: "theo",
    fields: memberDevice("theo", overrides),
    changed: {
      principal: [person("zoe")],
      device: ["mdev-theo2"],
      deviceKey: [OTHER_KEY],
      deviceKind: ["phone"],
      keystoreClass: ["os_unbound"],
    },
  })),
  {
    case: "an owner says what an invite gives; its conversations are a set",
    label: "dure-team-invite:1",
    by: "mina",
    fields: invitation(),
    changed: {
      by: [person("ada")],
      key: [OTHER_KEY],
      role: ["organization.viewer"],
      conversations: [[], ["cnv-general", "cnv-b"]],
      expiresAtMs: [SENT_AT_MS + 86_400_001],
    },
  },
  {
    case: "a joiner asks with the invite's key",
    label: "dure-team-join:1",
    by: "invite",
    fields: THEO_ASKS,
    changed: otherJoiner,
  },
  {
    case: "the inviting owner's device answers a join",
    label: "dure-team-join-answer:1",
    by: "minaDevice",
    fields: { ...THEO_JOINS, random: OWNER_RANDOM },
    changed: {
      ...otherJoiner,
      inviteKey: [OTHER_KEY],
      commitment: [START],
      random: ["23".repeat(32)],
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
    changed: { ...otherMessage, threadRoot: otherName(ROOT), mentions: [[person("mina")]] },
  },
  {
    case: "a reply to an agent's message, which nobody signed",
    label: "dure-team-message:1",
    by: "theoDevice",
    fields: message({ threadRoot: AGENT_ROOT, mentions: [] }),
    changed: {
      ...otherMessage,
      threadRoot: [
        null,
        { ...AGENT_ROOT, principal: "prn-bot2" },
        { ...AGENT_ROOT, clientId: "c-0008" },
        { ...AGENT_ROOT, device: "mdev-theo1" },
        { principal: UNSIGNED_ROOT, device: AGENT_ROOT.principal, clientId: AGENT_ROOT.clientId },
      ],
      mentions: [[person("mina")]],
    },
  },
  {
    case: "mentions are a set, sorted by their own bytes and not by what is written",
    label: "dure-team-message:1",
    by: "theoDevice",
    fields: message({ mentions: ["prn-b", "prn-ab", "prn-b"] }),
    changed: otherMessage,
  },
  {
    case: "a message in a direct conversation",
    label: "dure-team-message:1",
    by: "theoDevice",
    fields: message({ place: DIRECT, mentions: [] }),
    changed: {
      ...otherMessage,
      place: [
        { ...DIRECT, conversation: "cnv-dm-8" },
        { ...DIRECT, parties: [person("theo"), person("zoe")] },
        { ...DIRECT, kind: "channel", parties: [] },
        { ...GENERAL, conversation: DIRECT.conversation },
      ],
      mentions: [[person("mina")]],
    },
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
  {
    case: "a deletion of a reply",
    label: "dure-team-delete:1",
    by: "theoDevice",
    fields: deletion({ threadRoot: ROOT }),
    changed: {
      ...otherNamed,
      threadRoot: otherName(ROOT),
      revision: [0, 1],
      deletedAtMs: [SENT_AT_MS + 120_001],
    },
  },
];

const otherCommitted = {
  inviteKey: [OTHER_KEY],
  personKey: [OTHER_KEY],
  deviceKey: [OTHER_KEY],
  random: ["12".repeat(32)],
};
const HASHED = [
  {
    case: "what a joiner commits to",
    label: "dure-team-join-commit:1",
    fields: THEO_COMMITS,
    changed: otherCommitted,
  },
  {
    case: "the six digits both people compare",
    label: "dure-team-join-code:1",
    fields: {
      ...THEO_COMMITS,
      host: HOST,
      rootKey: publicKey("mina"),
      ownerRandom: OWNER_RANDOM,
    },
    changed: {
      ...otherCommitted,
      host: [OTHER_HOST],
      rootKey: [OTHER_KEY],
      ownerRandom: ["23".repeat(32)],
    },
  },
  {
    case: "the hash of the first entry, which the second names",
    label: "dure-team-log-entry:1",
    fields: LOG[0],
    changed: {
      ...otherEntry,
      prev: [entryHash(LOG[0])],
      by: [person("ada")],
      role: ["organization.member"],
      handle: ["mina-2"],
      displayName: ["Mina K."],
      signature: [LOG[1].signature],
    },
  },
];

// Every encoding of a point of small order, with either sign, and numbers that
// are not reduced.
const WEAK_KEYS = [
  `01${"00".repeat(31)}`,
  `ec${"ff".repeat(30)}7f`,
  "00".repeat(32),
  "26e8958fc2b227b045c3f489f2ef98f0d5dfac05d3c63339b13802886d53fc05",
  "c7176a703d4dd84fba3c0b760d10670f2a2053fa2c39ccc64ec7fd7792ac037a",
  `ed${"ff".repeat(30)}7f`,
  `ee${"ff".repeat(30)}7f`,
  `${"ff".repeat(31)}7f`,
].flatMap((key) => {
  const signed = Buffer.from(key, "hex");
  signed[31] |= 0x80;
  return [key, hex(signed)];
});
// With the key of order one, what is checked is only that S times the base
// point is R. S is one here, so R is the base point.
const FORGED = { key: WEAK_KEYS[0], signature: `58${"66".repeat(31)}01${"00".repeat(31)}` };

// --- What an app finds -----------------------------------------------------------------

const offered = (name, count, change, by, result, place = {}, after = held(count)) => ({
  case: name,
  held: count,
  entry: entryAfter(after, change, by, place),
  result,
});
// What else Mina might have signed as entry 4.
const FORK = [...held(3), entryAfter(held(3), removes("mina", "theo"), "mina")];
const WITHOUT_AUTHORITY = ["not_an_owner", "already_in", "not_in", "last_owner", "themselves"];
const becomesOf = (result) => {
  if (result === "verified") return "takes_effect";
  if (result === "held") return "held";
  return WITHOUT_AUTHORITY.includes(result) ? "passed_over" : "ends";
};
const OFFERED = [
  offered(
    "a later entry",
    4,
    admits("ada", "mina", "member", {
      principal: "prn-new",
      personKey: publicKey("theoDevice"),
    }),
    "ada",
    "verified",
  ),
  offered("a number that was skipped", 4, removes("mina", "ada"), "mina", "out_of_order", {
    seq: 6,
  }),
  { case: "an entry the log has", held: 4, entry: LOG[3], result: "held" },
  { case: "another entry where the log has one", held: 4, entry: FORK[3], result: "out_of_order" },
  offered("number zero", 4, removes("mina", "ada"), "mina", "out_of_order", { seq: 0 }),
  offered("another entry before it", 4, removes("mina", "ada"), "mina", "other_history", {
    prev: entryHash(LOG[2]),
  }),
  offered("the next entry of a fork", 4, leaves("ada"), "ada", "other_history", {}, FORK),
  offered("the same, further back", 6, leaves("ada"), "ada", "other_history", {}, FORK),
  {
    case: "a certificate for a key under which anyone can sign",
    held: 3,
    entry: {
      ...entryAfter(held(3), admits("mina", "zoe", "member"), "mina"),
      personKey: WEAK_KEYS[0],
    },
    result: "unknown_change",
  },
  offered(
    "a first entry for another key than the root's",
    0,
    admits("ada", "ada", "owner"),
    "ada",
    "not_the_root",
  ),
  offered(
    "a first entry without the owner's role",
    0,
    admits("mina", "mina", "member"),
    "mina",
    "not_the_root",
  ),
  offered(
    "a first entry that someone else makes",
    0,
    admits("ada", "mina", "owner"),
    "mina",
    "not_the_root",
  ),
  offered(
    "a first entry the root key did not sign",
    0,
    admits("mina", "mina", "owner"),
    "ada",
    "signature",
  ),
  offered("a first entry that lets nobody in", 0, leaves("mina"), "mina", "not_the_root"),
  offered(
    "a certificate by a member who is no owner",
    3,
    admits("theo", "zoe", "member"),
    "theo",
    "not_an_owner",
  ),
  offered(
    "a certificate by someone the log never had",
    3,
    admits("zoe", "zoe", "member"),
    "zoe",
    "signature",
  ),
  offered(
    "a certificate by an owner removed two entries earlier",
    7,
    admits("ada", "zoe", "member", {
      principal: "prn-new",
      personKey: publicKey("theoDevice"),
    }),
    "ada",
    "not_an_owner",
  ),
  offered(
    "a certificate one owner signs in another's name",
    3,
    admits("mina", "zoe", "member"),
    "ada",
    "signature",
  ),
  offered(
    "a certificate an owner's device signs",
    3,
    admits("mina", "zoe", "member"),
    "minaDevice",
    "signature",
  ),
  offered(
    "a second certificate for someone who is in",
    3,
    admits("mina", "theo", "owner"),
    "mina",
    "already_in",
  ),
  offered(
    "an id that someone who left had",
    5,
    admits("mina", "theo", "member", { personKey: publicKey("theoDevice") }),
    "mina",
    "already_in",
  ),
  offered(
    "a key that someone who left had",
    5,
    admits("mina", "theo", "member", { principal: "prn-new" }),
    "mina",
    "already_in",
  ),
  offered(
    "a removal by a member who is no owner",
    3,
    removes("theo", "ada"),
    "theo",
    "not_an_owner",
  ),
  offered(
    "a removal one owner signs in another's name",
    3,
    removes("mina", "theo"),
    "ada",
    "signature",
  ),
  offered("a removal of someone the log never had", 3, removes("mina", "zoe"), "mina", "not_in"),
  offered("a removal of someone who left", 5, removes("mina", "theo"), "mina", "not_in"),
  offered(
    "a removal that names another key",
    3,
    removes("mina", "theo", { personKey: OTHER_KEY }),
    "mina",
    "not_in",
  ),
  offered("an owner removes themselves", 3, removes("mina", "mina"), "mina", "themselves"),
  offered("a leave the owner signs for someone", 3, leaves("theo"), "mina", "signature"),
  offered("a leave of someone who left", 5, leaves("theo"), "theo", "not_in"),
  offered("the last owner leaves", 6, leaves("mina"), "mina", "last_owner"),
  offered("an owner leaves and another stays", 3, leaves("mina"), "mina", "verified"),
  offered(
    "the longest name",
    3,
    admits("mina", "zoe", "member", { displayName: "é".repeat(40) }),
    "mina",
    "verified",
  ),
  offered(
    "a name a byte longer",
    3,
    admits("mina", "zoe", "member", { displayName: `${"é".repeat(40)}x` }),
    "mina",
    "too_long",
  ),
  {
    case: "a change no build knows yet",
    held: 3,
    entry: { ...entryAfter(held(3), removes("mina", "theo"), "mina"), entry: "promotion" },
    result: "unknown_change",
  },
];

const ENTRIES = OFFERED.map((entry) => ({ ...entry, then: becomesOf(entry.result) }));

// --- What an app that has seen something does with another log -----------------------

/** The log after `base` with each change, signed by whom it names second. */
const branch = (base, changes) =>
  changes.reduce((log, [change, by]) => [...log, entryAfter(log, change, by)], base);
const EVE = { principal: "prn-eve", handle: "eve", displayName: "Eve" };
const admitsEve = (by, role = "member") =>
  admits(by, "ada", role, { ...EVE, personKey: publicKey("adaDevice") });
const me = (name) => ({ principal: person(name), personKey: publicKey(name) });
const reading = (name, reader, logs, tookEffect, people, owners) => ({
  case: name,
  reader: me(reader),
  logs: logs.map(headHash),
  tookEffect,
  in: people.map(person),
  owners: owners.map(person),
});
// Ids are the host's, so it can give one to two people on two branches.
const ANOTHER_THEO = { principal: person("theo"), personKey: publicKey("theoDevice") };
const ANOTHER_ADA = { principal: person("ada"), personKey: publicKey("adaDevice") };
const NEW_PERSON = { principal: "prn-new", handle: "new", displayName: "New" };
const ZED = { principal: person("ada"), personKey: publicKey("zoeDevice") };
const withOwnerEve = branch(held(3), [[admitsEve("mina", "owner"), "mina"]]);
const zedWent = branch(held(1), [
  [admits("mina", "ada", "member", ZED), "mina"],
  [leaves("ada", ZED), "zoeDevice"],
]);
const adaRemovesEve = branch(withOwnerEve, [
  [removes("ada", "adaDevice", { principal: EVE.principal }), "ada"],
]);
// Bob is a new owner, whom the host gives the id that Zed had on a side branch.
const BOB = { principal: "prn-bob", handle: "bob", displayName: "Bob" };
const zedWasBob = branch(withOwnerEve, [
  [admits("eve", "zoeDevice", "member", { ...BOB, displayName: "Zed" }), "adaDevice"],
  [leaves("zoeDevice", { principal: BOB.principal }), "zoeDevice"],
]);
const bobRemovesEve = branch(withOwnerEve, [
  [admits("mina", "invite", "owner", BOB), "mina"],
  [removes("bob", "adaDevice", { principal: EVE.principal }), "invite"],
]);
// Ada removes Theo on a side branch, and Mina removes Ada on the real log.
const adaRemovesTheo = branch(held(3), [[removes("ada", "theo"), "ada"]]);
const minaRemovesAda = branch(held(4), [[removes("mina", "ada"), "mina"]]);
const minaRemovesTheo = branch(held(4), [[removes("mina", "theo"), "mina"]]);
const removedByAda = branch(held(4), [
  [removes("ada", "theo"), "ada"],
  [removes("mina", "ada"), "mina"],
]);
const eveRemovesTheo = [removes("eve", "theo"), "adaDevice"];
const passedOver = branch(held(3), [[admitsEve("mina"), "mina"], eveRemovesTheo]);
const withEve = branch(held(4), [[admitsEve("ada"), "ada"]]);
const newOwner = branch(held(1), [
  [admits("mina", "ada", "owner", { principal: "prn-new", handle: "new" }), "mina"],
  [admits("mina", "zoe", "member"), "mina"],
]);
const READINGS = [
  reading("the whole log", "mina", [LOG], [1, 2, 3, 4, 5, 6, 7], ["mina"], ["mina"]),
  reading("the same log twice", "mina", [LOG, LOG], [1, 2, 3, 4, 5, 6, 7], ["mina"], ["mina"]),
  reading(
    "a log that ends earlier",
    "mina",
    [held(6), held(4)],
    [1, 2, 3, 4],
    ["mina", "zoe"],
    ["mina"],
  ),
  reading(
    "someone who never saw the owner go follows what she signs",
    "zoe",
    [branch(held(4), [[admitsEve("ada"), "ada"]])],
    [1, 2, 3, 4, 5],
    ["ada", "eve", "mina", "theo", "zoe"],
    ["ada", "mina"],
  ),
  reading(
    "someone who saw her go does not, and what she did before that stands",
    "zoe",
    [held(6), branch(held(4), [[admitsEve("ada"), "ada"]])],
    [1, 2, 3, 4],
    ["mina", "zoe"],
    ["mina"],
  ),
  reading(
    "nor what someone signs whom she then let in as an owner",
    "zoe",
    [
      held(6),
      branch(held(4), [
        [admitsEve("ada", "owner"), "ada"],
        [removes("eve", "mina"), "adaDevice"],
        [removes("eve", "zoe"), "adaDevice"],
      ]),
    ],
    [1, 2, 3, 4],
    ["mina", "zoe"],
    ["mina"],
  ),
  reading(
    "she does not remove the reader",
    "zoe",
    [held(6), branch(held(4), [[removes("ada", "zoe"), "ada"]])],
    [1, 2, 3, 4],
    ["mina", "zoe"],
    ["mina"],
  ),
  reading(
    "her removal takes effect when it is signed again where it was lost",
    "zoe",
    [held(6), branch(held(4), [[removes("mina", "ada"), "mina"]])],
    [1, 2, 3, 4, 5],
    ["mina", "zoe"],
    ["mina"],
  ),
  reading(
    "she removes nobody, the reader included, at a lower number too",
    "zoe",
    [
      held(6),
      branch(held(4), [
        [removes("ada", "zoe"), "ada"],
        [removes("ada", "mina"), "ada"],
      ]),
      branch(held(2), [[removes("ada", "mina"), "ada"]]),
    ],
    [1, 2],
    ["mina"],
    ["mina"],
  ),
  reading(
    "someone who went is not let in again by the key they had",
    "zoe",
    [
      held(5),
      branch(held(2), [
        [admits("mina", "theo", "member", { principal: "prn-new", handle: "new" }), "mina"],
        [admits("mina", "zoe", "member"), "mina"],
      ]),
    ],
    [1, 2, 4],
    ["ada", "mina", "zoe"],
    ["ada", "mina"],
  ),
  reading(
    "someone else may get the id of someone who went",
    "zoe",
    [
      held(5),
      branch(held(2), [
        [admits("mina", "theo", "member", ANOTHER_THEO), "mina"],
        [admits("mina", "zoe", "member"), "mina"],
      ]),
    ],
    [1, 2, 3, 4],
    ["ada", "mina", "theo", "zoe"],
    ["ada", "mina"],
  ),
  reading(
    "the reader does not count as gone by what it has seen",
    "theo",
    [held(5), held(4)],
    [1, 2, 3, 4],
    ["ada", "mina", "theo", "zoe"],
    ["ada", "mina"],
  ),
  reading(
    "what was passed over once is passed over again",
    "zoe",
    [held(6), withEve, withEve],
    [1, 2, 3, 4],
    ["mina", "zoe"],
    ["mina"],
  ),
  reading(
    "someone seen removed does not leave either",
    "zoe",
    [held(6), branch(held(4), [[leaves("ada"), "ada"]])],
    [1, 2, 3, 4],
    ["mina", "zoe"],
    ["mina"],
  ),
  reading(
    "a key that went does not sign under another id",
    "zoe",
    [
      newOwner,
      branch(held(2), [[removes("mina", "ada"), "mina"]]),
      branch(newOwner, [[removes("new", "zoe"), "ada"]]),
    ],
    [1, 2, 3],
    ["mina", "zoe"],
    ["mina"],
  ),
  reading(
    "two people who had one id are both remembered",
    "zoe",
    [
      held(4),
      branch(held(2), [
        [admits("mina", "theo", "member", ANOTHER_THEO), "mina"],
        [removes("mina", "theo", ANOTHER_THEO), "mina"],
      ]),
      branch(held(4), [[removes("mina", "theo"), "mina"]]),
      branch(held(2), [
        [admits("mina", "theoDevice", "member", NEW_PERSON), "mina"],
        [admits("mina", "theo", "member", { ...NEW_PERSON, principal: "prn-newer" }), "mina"],
        [admits("mina", "zoe", "member"), "mina"],
      ]),
    ],
    [1, 2, 5],
    ["ada", "mina", "zoe"],
    ["ada", "mina"],
  ),
  reading(
    "someone who had the reader's id does not come back by their key",
    "ada",
    [
      branch(held(1), [
        [admits("mina", "ada", "owner", ANOTHER_ADA), "mina"],
        [removes("mina", "ada", ANOTHER_ADA), "mina"],
      ]),
      branch(held(2), [
        [admits("mina", "adaDevice", "member", NEW_PERSON), "mina"],
        [admits("mina", "zoe", "member"), "mina"],
      ]),
    ],
    [1, 2, 4],
    ["ada", "mina", "zoe"],
    ["ada", "mina"],
  ),
  reading(
    "someone else who had the reader's id and went is not the reader",
    "ada",
    [
      branch(held(1), [
        [admits("mina", "ada", "owner", ANOTHER_ADA), "mina"],
        [removes("mina", "ada", ANOTHER_ADA), "mina"],
      ]),
      held(4),
    ],
    [1, 2, 3, 4],
    ["ada", "mina", "theo", "zoe"],
    ["ada", "mina"],
  ),
  reading(
    "someone who had the reader's id and went signs nothing new",
    "ada",
    [
      branch(held(1), [
        [admits("mina", "ada", "owner", ANOTHER_ADA), "mina"],
        [removes("mina", "ada", ANOTHER_ADA), "mina"],
      ]),
      branch(held(1), [
        [admits("mina", "ada", "owner", ANOTHER_ADA), "mina"],
        [admits("ada", "zoe", "member"), "adaDevice"],
      ]),
    ],
    [1, 2],
    ["mina"],
    ["mina"],
  ),
  reading(
    "the reader's own leave does not keep out someone else who gets that id",
    "theo",
    [held(5), branch(held(2), [[admits("mina", "theo", "member", ANOTHER_THEO), "mina"]])],
    [1, 2, 3],
    ["ada", "mina", "theo"],
    ["ada", "mina"],
  ),
  reading(
    "the reader's own key does not count as gone, whatever id it had",
    "theo",
    [
      branch(held(2), [
        [admits("mina", "theo", "member", NEW_PERSON), "mina"],
        [removes("mina", "theo", { principal: NEW_PERSON.principal }), "mina"],
      ]),
      branch(held(2), [
        [admits("mina", "zoe", "member"), "mina"],
        [admits("mina", "theo", "member", NEW_PERSON), "mina"],
      ]),
    ],
    [1, 2, 3, 4],
    ["ada", "mina", "new", "zoe"],
    ["ada", "mina"],
  ),
  reading(
    "an owner still signs after someone else with her id went",
    "theo",
    [withOwnerEve, zedWent, branch(adaRemovesEve, [eveRemovesTheo])],
    [1, 2, 3, 4, 5],
    ["ada", "mina", "theo"],
    ["ada", "mina"],
  ),
  reading(
    "a new owner signs though someone else who had his id went before",
    "theo",
    [withOwnerEve, zedWasBob, branch(bobRemovesEve, [eveRemovesTheo])],
    [1, 2, 3, 4, 5, 6],
    ["ada", "bob", "mina", "theo"],
    ["ada", "bob", "mina"],
  ),
  reading(
    "the reader is still in after their key went under another id",
    "theo",
    [
      branch(held(2), [
        [admits("mina", "theo", "member", NEW_PERSON), "mina"],
        [removes("mina", "theo", { principal: NEW_PERSON.principal }), "mina"],
      ]),
      held(4),
    ],
    [1, 2, 3, 4],
    ["ada", "mina", "theo", "zoe"],
    ["ada", "mina"],
  ),
  reading(
    "the reader's own leave is not remembered, under another id either",
    "theo",
    [held(5), branch(held(2), [[admits("mina", "theo", "member", NEW_PERSON), "mina"]])],
    [1, 2, 3],
    ["ada", "mina", "new"],
    ["ada", "mina"],
  ),
  reading(
    "a creator who went does not found the organization again",
    "zoe",
    [
      branch(held(4), [[leaves("mina"), "mina"]]),
      branch(
        [],
        [
          [admits("mina", "mina", "owner", { handle: "mina-2" }), "mina"],
          [admits("mina", "zoe", "member"), "mina"],
        ],
      ),
    ],
    [],
    [],
    [],
  ),
  reading(
    "what an owner did to someone else before she went stands when it is read again",
    "zoe",
    [removedByAda, removedByAda],
    [1, 2, 3, 4, 5, 6],
    ["mina", "zoe"],
    ["mina"],
  ),
  reading(
    "a removal without authority was never seen",
    "mina",
    [branch(held(4), [[removes("theo", "zoe"), "theo"]]), held(4)],
    [1, 2, 3, 4],
    ["ada", "mina", "theo", "zoe"],
    ["ada", "mina"],
  ),
  reading(
    "the id and the key of a certificate that was passed over are used",
    "mina",
    [
      branch(held(3), [
        [admits("theo", "zoe", "member"), "theo"],
        [admits("mina", "zoe", "member"), "mina"],
        [admits("mina", "zoe", "member", { principal: "prn-new", handle: "new" }), "mina"],
        [admits("mina", "zoe", "member", { personKey: publicKey("zoeDevice") }), "mina"],
      ]),
    ],
    [1, 2, 3],
    ["ada", "mina", "theo"],
    ["ada", "mina"],
  ),
];

const THEOS_DEVICE = device(memberDevice("theo"), "theo");
const served = (fields, by) => {
  const { by: signer, revision, editedAtMs, deletedAtMs, ...rest } = fields;
  const form = deletedAtMs === undefined ? (revision === 0 ? "message" : "edit") : "delete";
  const times = { editedAtMs, deletedAtMs };
  return {
    message: rest,
    signature: {
      by: signer,
      revision,
      // Only the one that applies is written.
      ...Object.fromEntries(Object.entries(times).filter(([, at]) => at !== undefined)),
      value: signed(`dure-team-${form}:1`, fields, by),
    },
  };
};
const read = (
  name,
  result,
  { message: shown, signature },
  { held: count = 4, log = held(count), devices = [THEOS_DEVICE] } = {},
) => {
  const isAuthor = ({ entry, principal }) => entry === "member" && principal === shown.principal;
  const author = ({ principal, personKey }) => ({ author: { principal, personKey } });
  return {
    case: name,
    log: headHash(log),
    devices,
    message: shown,
    signature,
    result,
    ...(result === "verified" ? author(log.find(isAuthor)) : {}),
  };
};
const SAID = served(message(), "theoDevice");
const DIRECTLY = served(message({ place: DIRECT, mentions: [] }), "theoDevice");
const TO_AN_AGENT = served(message({ threadRoot: AGENT_ROOT, mentions: [] }), "theoDevice");
const EDITED = served(edit(), "theoDevice");
const DELETED = served(deletion(), "theoDevice");
const changed = ({ message: shown, signature }, message, version = {}) => ({
  message: { ...shown, ...message },
  signature: { ...signature, ...version },
});
const zoesDevice = device(memberDevice("zoe", { device: "mdev-theo1" }), "zoe");
const theosOther = device(
  memberDevice("theo", { device: "mdev-theo2", deviceKey: publicKey("adaDevice") }),
  "theo",
);
const FORKED = { seq: 4, hash: entryHash(LOG[2]) };

// On another log the host gave Theo's id, and his device's, to someone else.
const anotherLog = branch(held(2), [[admits("mina", "theo", "member", ANOTHER_THEO), "mina"]]);
const anotherDevice = device(
  memberDevice("theo", { deviceKey: publicKey("adaDevice") }),
  "theoDevice",
);

const MESSAGES = [
  read("a member's message", "verified", SAID),
  read("a member's edit", "verified", EDITED),
  read("a member's deletion", "verified", DELETED),
  read(
    "an edit of that message by someone who got its author's id on another log",
    "verified",
    served(edit({ head: headOf(anotherLog) }), "adaDevice"),
    { log: anotherLog, devices: [anotherDevice] },
  ),
  read(
    "the author's message, with the certificate of someone who had both ids first",
    "verified",
    SAID,
    {
      devices: [anotherDevice, THEOS_DEVICE],
    },
  ),
  read(
    "the other person's message, with the author's certificate first",
    "verified",
    served(message({ head: headOf(anotherLog) }), "adaDevice"),
    { log: anotherLog, devices: [THEOS_DEVICE, anotherDevice] },
  ),
  read("the author's message, with the other person's certificate last", "verified", SAID, {
    devices: [THEOS_DEVICE, anotherDevice],
  }),
  read(
    "a deletion of it by them",
    "verified",
    served(deletion({ head: headOf(anotherLog) }), "adaDevice"),
    { log: anotherLog, devices: [anotherDevice] },
  ),
  read("a message in a direct conversation", "verified", DIRECTLY),
  read("a reply to an agent's message", "verified", TO_AN_AGENT),
  read("the same, shown on its own", "signature", changed(TO_AN_AGENT, { threadRoot: null })),
  read(
    "the same, shown in a person's thread",
    "signature",
    changed(TO_AN_AGENT, { threadRoot: ROOT }),
  ),
  read(
    "the same, shown in the thread of another message of the agent's",
    "signature",
    changed(TO_AN_AGENT, { threadRoot: { ...AGENT_ROOT, clientId: "c-0008" } }),
  ),
  read(
    "an owner's own message",
    "verified",
    served(
      message({ principal: person("mina"), device: "mdev-mina1", by: "mdev-mina1" }),
      "minaDevice",
    ),
    { devices: [device(memberDevice("mina"), "mina")] },
  ),
  read(
    "an author whose own entry is the newest one they name",
    "verified",
    served(message({ head: headOf(held(3)) }), "theoDevice"),
  ),
  read("a message of someone who has left since, from before that", "verified", SAID, { held: 7 }),
  read(
    "the same with a time from after they left: a signed time decides nothing",
    "verified",
    served(message({ sentAtMs: SENT_AT_MS + 86_400_000 }), "theoDevice"),
    { held: 7 },
  ),
  read("a message that names a later entry than the app has", "ahead_of_log", SAID, { held: 3 }),
  read(
    "a message that names another entry at a number the app has",
    "other_history",
    served(message({ head: FORKED }), "theoDevice"),
  ),
  read("the same, and nobody signed it", "signature", changed(SAID, { head: FORKED })),
  read(
    "an author who was not in yet at the entry it names",
    "not_in_then",
    served(message({ head: headOf(held(2)) }), "theoDevice"),
  ),
  read(
    "an author who had left at the entry it names",
    "not_in_then",
    served(message({ head: headOf(held(5)) }), "theoDevice"),
    { held: 7 },
  ),
  read(
    "a message that names no entry",
    "other_history",
    served(message({ head: headOf([]) }), "theoDevice"),
  ),
  read(
    "an author the log never had",
    "unknown_author",
    served(
      message({
        principal: person("zoe"),
        device: "mdev-zoe1",
        by: "mdev-zoe1",
        head: headOf(held(3)),
      }),
      "zoeDevice",
    ),
    { held: 3, devices: [device(memberDevice("zoe"), "zoe")] },
  ),
  read(
    "a device the author has no certificate for",
    "unknown_device",
    served(message({ device: "mdev-theo2", by: "mdev-theo2" }), "theoDevice"),
  ),
  read(
    "an edit of a message that a device nobody certified posted",
    "unknown_device",
    served(edit({ device: "mdev-theo2" }), "theoDevice"),
  ),
  read(
    "an edit from the author's other device",
    "verified",
    served(edit({ by: "mdev-theo2" }), "adaDevice"),
    { devices: [THEOS_DEVICE, theosOther] },
  ),
  read("a device certificate another person signed", "device", SAID, {
    devices: [device(memberDevice("theo"), "zoe")],
  }),
  read("a device certificate the device signed for itself", "device", SAID, {
    devices: [device(memberDevice("theo"), "theoDevice")],
  }),
  read("two people's devices with one id: the author's counts", "verified", SAID, {
    devices: [zoesDevice, THEOS_DEVICE],
  }),
  read(
    "two people's devices with one id: the other person's does not",
    "signature",
    served(message(), "zoeDevice"),
    { devices: [zoesDevice, THEOS_DEVICE] },
  ),
  read(
    "a message served as another person's",
    "unknown_device",
    changed(SAID, { principal: person("zoe") }),
  ),
  read("a message signed with the person key", "signature", served(message(), "theo")),
  read("a body the host changed", "signature", changed(SAID, { body: "Shipping at 4.\nOK?" })),
  read(
    "a message served in another channel",
    "signature",
    changed(SAID, { place: { ...GENERAL, conversation: "cnv-random" } }),
  ),
  read(
    "a message of an open channel served in a private one",
    "signature",
    changed(SAID, { place: { ...GENERAL, visibility: "private" } }),
  ),
  read(
    "a direct message served in a channel",
    "signature",
    changed(DIRECTLY, { place: { ...DIRECT, kind: "channel", parties: [] } }),
  ),
  read(
    "a direct message served to another pair",
    "signature",
    changed(DIRECTLY, { place: { ...DIRECT, parties: [person("theo"), person("zoe")] } }),
  ),
  read(
    "a direct message between two others",
    "no_form",
    served(
      message({ place: { ...DIRECT, parties: [person("mina"), person("zoe")] } }),
      "theoDevice",
    ),
  ),
  read(
    "a direct message with one party twice",
    "no_form",
    served(
      message({ place: { ...DIRECT, parties: [person("theo"), person("theo")] } }),
      "theoDevice",
    ),
  ),
  read(
    "a message as posted that claims the time of an edit",
    "no_form",
    changed(SAID, {}, { editedAtMs: SENT_AT_MS }),
  ),
  read("an edit without its time", "no_form", changed(SAID, {}, { revision: 1 })),
  read(
    "a deletion that still says something",
    "no_form",
    changed(DELETED, { sentAtMs: SENT_AT_MS, body: "Shipping at 3.", mentions: [] }),
  ),
  read(
    "a deletion with the time of an edit",
    "no_form",
    changed(DELETED, {}, { editedAtMs: SENT_AT_MS }),
  ),
];

// --- What a host takes ----------------------------------------------------------------

const MINAS_DEVICE = device(memberDevice("mina"), "mina");
/** `fields` as a device sends them, signed by `by`. `at` is the message it
 * changes or replies to, and `instead` what the command says in their place. */
const sends = (fields, by, { at = 1, ...instead } = {}) => {
  const { message: shown, signature } = served(fields, by);
  const { by: device, revision, editedAtMs, deletedAtMs, value } = signature;
  const { conversation } = shown.place;
  const { body, mentions, clientId, sentAtMs } = shown;
  const word = { log: shown.head, signature: value };
  const forms = {
    post: {
      body,
      mentions,
      clientId,
      sentAtMs,
      ...(shown.threadRoot && { thread: at }),
    },
    edit: { seq: at, body, revision, editedAtMs },
    delete: { seq: at, revision, deletedAtMs },
  };
  const form = deletedAtMs !== undefined ? "delete" : editedAtMs !== undefined ? "edit" : "post";
  return {
    from: { principal: shown.principal, device },
    command: { do: form, conversation, ...forms[form], ...word, ...instead },
    kept: {
      device: shown.device,
      ...(form === "delete" ? {} : { sentAtMs }),
      log: shown.head,
      signature,
    },
  };
};
const hosted = (
  name,
  refused,
  { kept, ...sent },
  { log = held(4), before = [], agentStarts } = {},
) => ({
  case: name,
  log: headHash(log),
  ...(agentStarts && { agentStarts }),
  before: before.map(({ from, command }) => ({ from, command })),
  ...sent,
  refused,
  ...(refused === null ? { kept } : {}),
});
const unsigned = (what) => ({ refused: "invalid_signature", why: what });
const POSTED = sends(message(), "theoDevice");
const MINA_STARTS = sends(
  message({ ...ROOT, by: ROOT.device, body: "Ready?", mentions: [] }),
  "minaDevice",
);
const reply = (overrides = {}) =>
  message({ clientId: "c-0002", threadRoot: ROOT, mentions: [], ...overrides });
const TO_THE_AGENT = sends(reply({ threadRoot: AGENT_ROOT }), "theoDevice");
const theoIsRemoved = branch(held(4), [[removes("ada", "theo"), "ada"]]);

const HOSTED = [
  hosted("a post", null, POSTED),
  hosted(
    "a post in a direct conversation",
    null,
    sends(message({ place: DIRECT, mentions: [] }), "theoDevice"),
  ),
  hosted("a reply", null, sends(reply(), "theoDevice"), {
    before: [MINA_STARTS],
  }),
  hosted("a reply to an agent's message", null, TO_THE_AGENT, { agentStarts: AGENT_ROOT }),
  hosted(
    "a reply to an agent's message, sent on its own",
    unsigned("message"),
    { ...TO_THE_AGENT, command: { ...TO_THE_AGENT.command, thread: undefined } },
    { agentStarts: AGENT_ROOT },
  ),
  hosted(
    "a post signed on its own, sent as a reply to an agent's message",
    unsigned("message"),
    sends(message({ mentions: [] }), "theoDevice", { thread: 1 }),
    { agentStarts: AGENT_ROOT },
  ),
  hosted("an edit", null, sends(edit(), "theoDevice"), { before: [POSTED] }),
  hosted("a deletion of what was edited", null, sends(deletion(), "theoDevice"), {
    before: [POSTED, sends(edit(), "theoDevice")],
  }),
  hosted(
    "a head from before the newest entry, when the author was in",
    null,
    sends(message({ head: headOf(held(3)) }), "theoDevice"),
  ),
  hosted("a post without a signature", unsigned("message"), {
    ...POSTED,
    command: Object.fromEntries(
      Object.entries(POSTED.command).filter(([name]) => name !== "signature"),
    ),
  }),
  hosted("a forged post", unsigned("message"), sends(message(), "zoeDevice")),
  hosted("a post signed with the person key", unsigned("message"), sends(message(), "theo")),
  hosted(
    "another text than was signed",
    unsigned("message"),
    sends(message(), "theoDevice", { body: "Shipping at 4." }),
  ),
  hosted(
    "a post signed for another channel",
    unsigned("message"),
    sends(message({ place: { ...GENERAL, conversation: "cnv-design" } }), "theoDevice", {
      conversation: GENERAL.conversation,
    }),
  ),
  hosted(
    "a post signed for a private channel, in an open one",
    unsigned("message"),
    sends(message({ place: { ...GENERAL, visibility: "private" } }), "theoDevice"),
  ),
  hosted(
    "a direct message, in a channel",
    unsigned("message"),
    sends(message({ place: DIRECT, mentions: [] }), "theoDevice", {
      conversation: GENERAL.conversation,
    }),
  ),
  hosted(
    "a reply signed for another thread",
    unsigned("message"),
    sends(reply({ threadRoot: { ...ROOT, clientId: "c-0043" } }), "theoDevice"),
    { before: [MINA_STARTS] },
  ),
  hosted(
    "a stale head, from before the author came",
    unsigned("message"),
    sends(message({ head: headOf(held(2)) }), "theoDevice"),
  ),
  hosted(
    "a head the host does not have yet",
    { refused: "log_out_of_order", why: { seq: 3 } },
    POSTED,
    { log: held(3) },
  ),
  hosted(
    "a head of another history",
    { refused: "log_conflict", why: headOf(held(4)) },
    sends(message({ head: FORKED }), "theoDevice"),
  ),
  hosted("a removed author", { refused: "revoked", why: { proof: theoIsRemoved[4] } }, POSTED, {
    log: theoIsRemoved,
  }),
  hosted("a forged edit", unsigned("edit"), sends(edit(), "zoeDevice"), {
    before: [POSTED],
  }),
  hosted(
    "another text than was signed for the edit",
    unsigned("edit"),
    sends(edit(), "theoDevice", { body: "Never mind." }),
    { before: [POSTED] },
  ),
  hosted(
    "an edit that skips a version",
    { refused: "edit_out_of_order", why: { revision: 0 } },
    sends(edit({ revision: 2 }), "theoDevice"),
    { before: [POSTED] },
  ),
  hosted("a forged deletion", unsigned("delete"), sends(deletion({ revision: 1 }), "zoeDevice"), {
    before: [POSTED],
  }),
  hosted(
    "a deletion of a version that is no longer the newest",
    { refused: "edit_out_of_order", why: { revision: 1 } },
    sends(deletion({ revision: 1 }), "theoDevice"),
    { before: [POSTED, sends(edit(), "theoDevice")] },
  ),
];

const proof = (name, log, gone, entry, result, before = []) => ({
  case: name,
  before: before.map(headHash),
  log: headHash(typeof log === "number" ? held(log) : log),
  person: me(gone),
  proof: entry,
  result,
});
const adaRemovesZoe = entryAfter(held(4), removes("ada", "zoe"), "ada");
const anotherTheo = branch(held(2), [
  [admits("ada", "theo", "member", ANOTHER_THEO), "ada"],
  [removes("ada", "theo", ANOTHER_THEO), "ada"],
]);
const signedAgain = branch(held(2), [
  [admits("mina", "theo", "member"), "mina"],
  [removes("mina", "theo"), "mina"],
]);
// The host went back to entry 3. Someone else was let in, and Theo was removed.
const removedElsewhere = branch(held(3), [
  [admitsEve("mina"), "mina"],
  [removes("ada", "theo"), "ada"],
]);
const REMOVALS = [
  proof("an owner's removal, next in the log", 5, "ada", LOG[5], true),
  proof("the same, with entries between that the app was not shown", 3, "ada", LOG[5], false),
  proof("a removal the log already has", 6, "ada", LOG[5], true),
  proof("a removal by an owner", 4, "zoe", adaRemovesZoe, true),
  proof("the same, by an owner the app has seen go", 4, "zoe", adaRemovesZoe, false, [held(6)]),
  proof("one's own leave, which a host may have kept", 4, "theo", LOG[4], false),
  proof("the same, once it is in the log", 5, "theo", LOG[4], false),
  proof(
    "the removal of someone else whom a host gave the same id, in the log",
    anotherTheo,
    "theo",
    anotherTheo[3],
    false,
    [held(4)],
  ),
  proof("the same, as a proof", anotherTheo.slice(0, 3), "theo", anotherTheo[3], false, [held(4)]),
  proof(
    "a removal of the person's key under another id",
    4,
    "theo",
    entryAfter(held(4), removes("mina", "theo", { principal: NEW_PERSON.principal }), "mina"),
    false,
  ),
  proof(
    "a removal after the person was let in again where the log had lost them",
    held(2),
    "theo",
    signedAgain[3],
    false,
    [held(4)],
  ),
  proof("the same, once the app has read that log", signedAgain, "theo", signedAgain[3], true, [
    held(4),
  ]),
  proof(
    "a removal with the next number that follows another entry than the newest",
    4,
    "theo",
    removedElsewhere[4],
    false,
  ),
  proof(
    "the same, once the app follows the log the host went back to",
    removedElsewhere,
    "theo",
    removedElsewhere[4],
    true,
    [held(4)],
  ),
  proof(
    "a removal by an owner who was removed by one whose id someone else had",
    adaRemovesEve,
    "theo",
    branch(adaRemovesEve, [eveRemovesTheo])[5],
    false,
    [withOwnerEve, zedWent],
  ),
  proof(
    "a removal by an owner whom a new owner removed, who has an id that went",
    bobRemovesEve,
    "theo",
    branch(bobRemovesEve, [eveRemovesTheo])[6],
    false,
    [withOwnerEve, zedWasBob],
  ),
  proof(
    "a removal in a side branch to which the host goes back, by an owner who went since",
    adaRemovesTheo,
    "theo",
    adaRemovesTheo[3],
    false,
    [held(4), adaRemovesTheo, minaRemovesAda],
  ),
  proof(
    "the same branch when its owner has not gone",
    adaRemovesTheo,
    "theo",
    adaRemovesTheo[3],
    true,
    [held(4)],
  ),
  proof(
    "a removal by an owner who is removed after it, in one log",
    branch(adaRemovesTheo, [[removes("mina", "ada"), "mina"]]),
    "theo",
    LOG[0],
    true,
    [held(3)],
  ),
  proof(
    "a removal that the app read in a side branch, offered as a proof",
    branch(held(3), [[admits("ada", "zoe", "member"), "ada"]]),
    "theo",
    minaRemovesTheo[4],
    false,
    [held(3), minaRemovesTheo],
  ),
  proof(
    "a removal that was passed over in a side branch, by someone who is an owner here",
    branch(held(3), [[admitsEve("mina", "owner"), "mina"]]),
    "theo",
    passedOver[4],
    false,
    [held(3), passedOver],
  ),
  proof("someone else's removal", 5, "zoe", LOG[5], false),
  proof("someone else's removal, to the owner who signed it", 5, "mina", LOG[5], false),
  proof(
    "a removal someone who is no owner signed",
    4,
    "ada",
    entryAfter(held(4), removes("theo", "ada"), "theo"),
    false,
  ),
  proof(
    "a removal the owner it names did not sign",
    4,
    "theo",
    entryAfter(held(4), removes("mina", "theo"), "ada"),
    false,
  ),
  proof(
    "a removal that names another key",
    4,
    "theo",
    entryAfter(held(4), removes("mina", "theo", { personKey: OTHER_KEY }), "mina"),
    false,
  ),
  proof(
    "a removal at a number the log has, which is another entry there",
    4,
    "theo",
    entryAfter(held(3), removes("mina", "theo"), "mina"),
    false,
  ),
  proof(
    "one's own removal",
    4,
    "mina",
    entryAfter(held(4), removes("mina", "mina"), "mina"),
    false,
  ),
  proof("a certificate", 4, "theo", LOG[2], false),
];

const invite = (fields = invitation(), by = "mina") => document("dure-team-invite:1", fields, by);
const ADAS_INVITE = invite(invitation({ by: person("ada") }), "ada");
const invited = (name, log, statement, result, before = []) => ({
  case: name,
  reader: me("zoe"),
  before: before.map(headHash),
  log: headHash(log),
  invite: statement,
  result,
});
const INVITES = [
  invited("an owner's invite", held(4), ADAS_INVITE, true),
  invited("the creator's invite", held(4), invite(), true),
  invited("an invite by someone who is not in yet", held(1), ADAS_INVITE, false),
  invited("an invite by an owner the log has as removed", held(6), ADAS_INVITE, false),
  invited("an invite by an owner the app has seen go", held(4), ADAS_INVITE, false, [held(6)]),
  invited("an invite by an owner whose id someone else had", held(4), ADAS_INVITE, true, [
    held(4),
    zedWent,
  ]),
  invited(
    "an invite by a member who is no owner",
    held(4),
    invite(invitation({ by: person("theo") }), "theo"),
    false,
  ),
  invited("an invite the owner it names did not sign", held(4), invite(invitation(), "ada"), false),
];
const introduced = (name, owners, statement, inviter, inviteKey = publicKey("invite")) => ({
  case: name,
  owners,
  invite: statement,
  inviteKey,
  inviter,
});
const INTRODUCTIONS = [
  introduced("the creator invites", [LOG[0]], invite(), person("mina")),
  introduced("an owner the creator let in invites", [LOG[0], LOG[1]], ADAS_INVITE, person("ada")),
  ...["ada", "mina"].map((by) =>
    introduced(
      `a third owner whom ${by === "ada" ? "the second" : "the creator"} let in invites`,
      [LOG[0], LOG[1], entryAfter(held(2), admits(by, "zoe", "owner"), by)],
      invite(invitation({ by: person("zoe") }), "zoe"),
      person("zoe"),
    ),
  ),
  introduced("nobody", [], invite(), null),
  introduced("a list that does not begin with the root", [LOG[1]], ADAS_INVITE, null),
  introduced(
    "an owner signed by nobody before them",
    [LOG[0], entryAfter(held(1), admits("zoe", "ada", "owner"), "zoe")],
    ADAS_INVITE,
    null,
  ),
  introduced(
    "an owner whose certificate another key signed",
    [LOG[0], entryAfter(held(1), admits("mina", "ada", "owner"), "ada")],
    ADAS_INVITE,
    null,
  ),
  introduced(
    "a member who is no owner",
    [LOG[0], LOG[1], LOG[2]],
    invite(invitation({ by: person("theo") }), "theo"),
    null,
  ),
  introduced("an invite that the last owner did not make", [LOG[0], LOG[1]], invite(), null),
  introduced(
    "an invite that the last owner signed in another's name",
    [LOG[0], LOG[1]],
    invite(invitation(), "ada"),
    null,
  ),
  introduced(
    "an invite in the name of an owner who did not sign it",
    [LOG[0]],
    invite(invitation(), "ada"),
    null,
  ),
  introduced("an invite with another key than the link's", [LOG[0]], invite(), null, OTHER_KEY),
  introduced("an entry that is no certificate", [LOG[0], LOG[5]], invite(), null),
];

const answered = (name, result, overrides = {}) => {
  const { by, certificate, signer, join, random } = {
    by: "mina",
    certificate: MINAS_DEVICE,
    signer: "minaDevice",
    join: THEO_JOINS,
    random: OWNER_RANDOM,
    ...overrides,
  };
  return {
    case: name,
    // What the joiner's own app knows, whatever was answered.
    join: THEO_JOINS,
    inviter: fieldsOf(LOG[0]),
    answer: {
      by: person(by),
      device: certificate,
      random,
      signature: signed("dure-team-join-answer:1", { ...join, random: OWNER_RANDOM }, signer),
    },
    result,
  };
};
const ANSWERS = [
  answered("the inviter's answer", true),
  answered("an answer to another commitment", false, {
    join: { ...THEO_JOINS, commitment: START },
  }),
  answered("an answer to another name", false, { join: { ...THEO_JOINS, displayName: "Theo" } }),
  answered("an answer with another random than was signed", false, { random: "23".repeat(32) }),
  answered("another owner's answer", false, {
    by: "ada",
    certificate: device(memberDevice("ada"), "ada"),
    signer: "adaDevice",
  }),
  answered("the inviter's answer in another owner's name", false, { by: "ada" }),
  answered("a device the inviter certified as another owner's", false, {
    certificate: device(memberDevice("ada"), "mina"),
    signer: "adaDevice",
  }),
  answered("another owner's device in the inviter's name", false, {
    certificate: device(memberDevice("ada"), "ada"),
    signer: "adaDevice",
  }),
  answered("a device the inviter did not certify", false, {
    certificate: device(memberDevice("mina", { deviceKey: publicKey("adaDevice") }), "ada"),
    signer: "adaDevice",
  }),
  answered("an answer the person key signed", false, { signer: "mina" }),
];

// --- The file --------------------------------------------------------------------------

const identityVectors = () => {
  const about =
    "Team credentials, the membership log and signatures, v1 (#1403), written by make-identity-vectors.mjs. See that file for what each part means.";
  const keys = Object.fromEntries(
    Object.entries(SEEDS).map(([name, seed]) => [name, { seed, public: publicKey(name) }]),
  );
  const cases = SIGNED.map(({ token, ...entry }) => {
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
  const signature = cases[0].signature;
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
    rootKey: publicKey("mina"),
    keys,
    signed: cases,
    hashed,
    refused,
    weakKeys: { refused: WEAK_KEYS, forged: FORGED },
    log: LOG,
    chained: [...CHAINED.values()].filter((entry) => !LOG.includes(entry)),
    entries: ENTRIES,
    readings: READINGS,
    messages: MESSAGES,
    devices: [MINAS_DEVICE, THEOS_DEVICE],
    hosted: HOSTED,
    removals: REMOVALS,
    introductions: INTRODUCTIONS,
    invites: INVITES,
    answers: ANSWERS,
    signatures,
  };
};

/** The text of the file. */
export const identityVectorsFile = () => `${JSON.stringify(identityVectors(), null, 2)}\n`;

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const target = new URL("./identity-v1.json", import.meta.url);
  writeFileSync(target, identityVectorsFile());
  console.log(`wrote ${target.pathname}`);
}
