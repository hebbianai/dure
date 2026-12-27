// The `dure profiles` commands, which list, choose and test the backend
// profiles this CLI reaches, add and remove a server's, and turn on messages
// from the agents on one, in the command-help.mjs shape.

import { APP_SSH_HOST_ID_SOURCE, providerSignInNext } from "./app-ssh-hosts.mjs";

/** The `dure profiles` subcommands. */
export const PROFILES_COMMANDS = Object.freeze({
  command: "dure profiles",
  title: "dure profiles — list, choose and test backend profiles, add or remove a server's, and turn on messages from its agents",
  rows: [
    {
      name: "list",
      usage: ["dure profiles list [--json]"],
      summary: ["List the backend profiles independently of the app"],
    },
    {
      name: "show",
      usage: ["dure profiles show <ID> [--json]"],
      summary: ["Show profile ID"],
    },
    {
      name: "resolve",
      usage: ["dure profiles resolve [--backend ID] [--json]"],
      summary: ["Show the profile a command uses: --backend, else DURE_BACKEND_PROFILE, else the default"],
    },
    {
      name: "test",
      usage: ["dure profiles test [ID | --backend ID] [--json]"],
      summary: ["Check that the backend that profile reaches answers; without ID, the one resolve shows"],
    },
    {
      name: "add",
      usage: ["dure profiles add <ID> --host <APP_SSH_HOST_ID> [--json]"],
      summary: ["Pin a Dure backend already running on that host as profile ID"],
    },
    {
      name: "remove",
      usage: ["dure profiles remove <ID> [--json]"],
      summary: ["Remove profile ID and the host keys it pinned (needs no app)"],
    },
    {
      name: "messages",
      usage: ["dure profiles messages <ID> [on [--scope any] | off]"],
      summary: ["Show, give or withdraw your consent to messages from agents on that backend"],
    },
    {
      name: "messages",
      usage: ["dure profiles messages <A> relay <B> [on | off]"],
      summary: ["Show, give or withdraw your consent to relays from agents on A to agents on B"],
    },
    {
      name: "messages",
      usage: ["dure profiles messages --reset"],
      summary: ["Drop every consent to messages and every relay, and start the record of removed profiles again"],
    },
  ],
  notes: [
    { about: ["add"], text: APP_SSH_HOST_ID_SOURCE },
    { about: ["add"], text: providerSignInNext() },
    {
      about: ["messages"],
      text: `Messages records your consent that agents on the backend profile <ID> reaches may leave
messages for agents on this computer: by default only for the agents this
computer introduced to that backend (one that started a Run there with dure
run, or sent a message to an agent there with dure send), with --scope any for
any of yours. This computer's backend keeps the
consent, and it holds only while the profile points at the same host, port and
user and pins the same host key. While it holds, this computer's backend reads
the messages left for it there and puts each in the inbox of the agent it
names, as untrusted text from that backend's agent: it answers and approves
nothing. A Chat agent gets one only in a turn of its own, once no question or
approval waits for an answer. That backend may deliver 20 messages at once,
then one every 5 seconds and 500 a day; each of your agents gets at most 6 a
minute and 120 an hour from it. What comes faster waits its turn, and is not
lost. dure profiles messages <ID> names the agents that messages wait for and
how old the oldest is. Withdrawing consent takes back the messages that still
wait to start a Chat agent's turn.
Messages are on or off for the backend, not for one of its profiles: where two
profiles reach it and pin the same host keys, consent on either is enough, and
off on either turns them off.
On a Mac, this computer's backend asks you itself, at the system's prompt
(Touch ID or your password), naming the server's host, port and user, which of
your agents it opens up, and a code this command shows you once the prompt is
showing. Confirm only a prompt with that code. There an agent can't give consent through Dure's API
or CLI, and with nobody logged in at the screen nobody can. On Linux and
Windows, give it here in an interactive terminal outside any agent, by typing
the host. An agent that talks to the backend itself can send the host
too, so that only slows a hijacked local agent down. Anyone may withdraw
consent. Neither way stops a program running as you that rewrites Dure's own
files, reads its key file, or replaces its keychain item.

A relay lets agents on backend A message agents on backend B through this
computer, one way: B to A is a relay of its own. It is given as consent is
given, at this Mac's prompt or by typing B's host, only while messages from
both A and B are on, and only between two backends, never two profiles of one.
It covers every profile of the two: an agent may name any, and off turns it off.
An agent on A sends with dure send --to-client --via <B> <agent-id>; this
computer passes it to that agent through B's own delivery, as untrusted text
that names the agent on A, which answers and approves nothing. A relay from A
to B may pass 20 messages at once, then one every 5 seconds and 500 a day; each
agent on B gets at most 6 a minute and 120 an hour through relays. What comes
faster waits its turn. Once B has taken none for an agent for an hour, what
this computer held for it that long is reported to A as not delivered, as is
what is held when B or the relay is withdrawn. Withdrawing
A stops reading A: what A holds waits there until it expires, or until A is
turned on again, when it is reported not delivered. A relay reaches an agent at
most once while B's record of it lasts: this computer keeps what became of it as
soon as B answers, and B finds one it was given before.

Removing a profile with dure profiles remove drops its consent and every relay
to or from it, even while this computer's backend is down: added again under
the same ID, it starts with none. Should this computer's backend be unable to
read its record of removed profiles, no consent or relay holds until you run
dure profiles messages --reset, which drops them all so you give each again,
and forgets which agents this computer introduced to each backend.`,
    },
  ],
});
