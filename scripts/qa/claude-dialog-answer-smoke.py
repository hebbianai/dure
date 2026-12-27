"""A Claude Code dialog answered in a real Hmux Host's terminal leaves no unread input (#880).

Claude Code 2.1.332 opens "Make auto mode your default permission mode?" as it
starts when the person's settings ask before each command. No hook reports
that dialog; Claude reports it only through its program status (OSC 7501
`blocked`). The person answers it with Down and Enter, which starts no turn.
Once Claude reports itself at rest, the Host must stop holding that Enter as
unread input, because while it holds one it refuses every agent prompt: a send
from the Work detail and an inbox wake alike. A prompt the person submits at
Claude's own prompt must still wait for its provider report.

A fresh agent's brief sent while the dialog is open waits it out (#887): the
person's Down and Enter answer the dialog and use up nothing, so the brief is
written once, after Claude rests, as Claude's first prompt. Before that, a
lead's `dure enter`, `dure send`, `dure send-keys … Enter` (#887) and
`dure send-keys … 1`, a digit that picks an option on its own (#2201), to the
open dialog are refused with nothing written: the dialog stays open and the
account keeps its permission mode.

At the end a lead's `dure send` names two large picture files on lines of their
own (#4487). Claude 2.1.358 reads the files before it puts the message on its
line, and drops the Enter that arrives meanwhile. The Host writes that Enter
again, so the message starts one turn. A second `dure send`, 0 to 1000 ms after
the first, waits for that instead of joining the message on the line or going
before it (#4546). So do two messages of plain text, and all of them during a
turn as at rest.

Run with run-hmux-tests.mjs (DURE_QA_HMUX_BIN and DURE_QA_HMUX_RUNTIME) with
`claude` on PATH. Claude talks to a local stand-in for the Messages API, so no
credential is used. Provider reports come from this script in place of the
app's managed Claude endpoint, through the same Host broker. The first one,
Claude's SessionStart, is sent once Claude has drawn its dialog, the order the
app sees: the Host keeps the status Claude reported before it saw the agent
start (#901). Claude is launched as the session's provider, as the app does;
`--through-shell` runs it from a shell instead, where the Host keeps only what
Claude reported after its own probe.
"""
import argparse
import base64
import json
import os
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import re
import shutil
import struct
import subprocess
import tempfile
import threading
import time
import zlib

SESSION = 'claude-dialog-answer'
AGENT = 'release-tools-worker'
# send-keys takes a name only where a backend can say that it is unique.
AGENT_ID = f'{SESSION}-agent'
DURE_CLI = Path(__file__).resolve().parents[2] / 'cli' / 'dure.mjs'
WORKSPACE = 'claude-dialog-answer-workspace'
API_KEY = 'qa-no-real-provider-access'
OFFER = 'Make auto mode your default'
BRIEF = 'You are the release-tools worker. Say hi.'
# How long after the first of two messages the second is sent.
DISTANCES_MS = (0, 200, 500, 1000)
FENCE_KEYS = ('workspace_id', 'session_id', 'runner_principal', 'runner_instance',
              'channel_epoch', 'host_instance_id', 'terminal_epoch')


def wait(predicate, what, timeout=30):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = predicate()
        if result:
            return result
        time.sleep(.05)
    raise AssertionError(what)


def write_picture(path, width=2500, height=2500):
    """A picture of noise, about 18 MB, which Claude takes over a second to read."""
    def chunk(kind, data):
        return struct.pack('>I', len(data)) + kind + data + struct.pack('>I', zlib.crc32(kind + data))
    path.write_bytes(b'\x89PNG\r\n\x1a\n'
                     + chunk(b'IHDR', struct.pack('>IIBBBBB', width, height, 8, 2, 0, 0, 0))
                     + chunk(b'IDAT', zlib.compress(b''.join(b'\0' + os.urandom(3 * width) for _ in range(height)), 0))
                     + chunk(b'IEND', b''))


class Messages(BaseHTTPRequestHandler):
    """Answers every request at once with one short text message."""
    prompts = []
    replies = 0
    # A turn lasts while this is clear.
    answers = threading.Event()
    answers.set()

    def log_message(self, *_):
        pass

    def send(self, status, content_type, body):
        self.send_response(status)
        self.send_header('content-type', content_type)
        self.send_header('content-length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        raw = self.rfile.read(int(self.headers.get('content-length') or 0))
        if self.path.startswith('/v1/messages/count_tokens'):
            return self.send(200, 'application/json', b'{"input_tokens":1}')
        if not self.path.startswith('/v1/messages') or self.headers.get('x-api-key') != API_KEY:
            return self.send(200, 'application/json', b'{}')
        body = json.loads(raw or b'{}')
        if body.get('tools'):
            Messages.prompts.append(json.dumps(body.get('messages', [])))
            Messages.answers.wait(60)
        Messages.replies += 1
        message = {'id': f'msg_fixture_{Messages.replies}', 'type': 'message', 'role': 'assistant',
                   'model': body.get('model'), 'content': [], 'stop_reason': None,
                   'stop_sequence': None, 'usage': {'input_tokens': 1, 'output_tokens': 1}}
        text = 'Noted.'
        if not body.get('stream'):
            done = {**message, 'content': [{'type': 'text', 'text': text}], 'stop_reason': 'end_turn'}
            return self.send(200, 'application/json', json.dumps(done).encode())
        events = [('message_start', {'message': message}),
                  ('content_block_start', {'index': 0, 'content_block': {'type': 'text', 'text': ''}}),
                  ('content_block_delta', {'index': 0, 'delta': {'type': 'text_delta', 'text': text}}),
                  ('content_block_stop', {'index': 0}),
                  ('message_delta', {'delta': {'stop_reason': 'end_turn', 'stop_sequence': None},
                                     'usage': {'output_tokens': 1}}),
                  ('message_stop', {})]
        stream = ''.join(f'event: {kind}\ndata: {json.dumps({"type": kind, **data})}\n\n'
                         for kind, data in events)
        self.send(200, 'text/event-stream', stream.encode())


def main(through_shell):
    state_root = Path(os.environ['DURE_HMUX_TEST_STATE_ROOT']).resolve(strict=True)
    assert state_root.name.startswith('dure-hmux-test.')
    cli = str(Path(os.environ['DURE_QA_HMUX_BIN']).resolve(strict=True))
    runtime = str(Path(os.environ['DURE_QA_HMUX_RUNTIME']).resolve(strict=True))
    claude = str(Path(shutil.which('claude') or 'claude').resolve(strict=True))
    root = state_root / 'claude-dialog-answer'
    home = root / 'home'
    project = home / 'release-tools'
    (home / '.claude').mkdir(parents=True, mode=0o700)
    project.mkdir(mode=0o700)
    (project / 'README.md').write_text('# Release tools\n')
    # Claude starts without first-run questions, and asks before each command.
    state = json.dumps({
        'hasCompletedOnboarding': True, 'theme': 'light', 'autoUpdates': False,
        'customApiKeyResponses': {'approved': [API_KEY[-20:]], 'rejected': []},
        'projects': {str(project): {'hasTrustDialogAccepted': True,
                                    'hasCompletedProjectOnboarding': True, 'allowedTools': []}},
    })
    (home / '.claude.json').write_text(state)
    (home / '.claude' / '.claude.json').write_text(state)
    (home / '.claude' / 'settings.json').write_text(json.dumps({'permissions': {'defaultMode': 'default'}}))
    server = ThreadingHTTPServer(('127.0.0.1', 0), Messages)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    env = {'PATH': os.environ.get('PATH', os.defpath), 'TERM': 'xterm-256color', 'LANG': 'en_US.UTF-8',
           'HOME': str(home), 'DURE_HOME': str(root / 'dure'), 'TMPDIR': str(root),
           'HMUX_DISCOVERY_ROOT': os.environ['HMUX_DISCOVERY_ROOT'],
           'DURE_HMUX_TEST_STATE_ROOT': str(state_root),
           'ANTHROPIC_API_KEY': API_KEY, 'ANTHROPIC_BASE_URL': f'http://127.0.0.1:{server.server_port}',
           'CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC': '1', 'DISABLE_AUTOUPDATER': '1'}
    evidence = Path(tempfile.mkdtemp(prefix='dure-claude-dialog-answer-evidence-', dir=state_root.parent))
    print(json.dumps({'evidence': str(evidence)}), flush=True)

    def command(*arguments):
        result = subprocess.run([cli, '--discovery-root', env['HMUX_DISCOVERY_ROOT'], '--json', *arguments],
                                env=env, cwd=root, capture_output=True, text=True, timeout=20)
        assert result.returncode == 0, result.stdout + result.stderr
        return json.loads(result.stdout)

    def broker(name, body):
        encoded = json.dumps(body).encode()
        done = subprocess.run([runtime, '--no-autostart', f'internal-hmux-managed-{name}'],
                              input=len(encoded).to_bytes(4, 'big') + encoded,
                              env=env, cwd=root, capture_output=True, timeout=20)
        assert done.returncode == 0, done.stderr.decode()
        receipt = json.loads(done.stdout[4:])
        assert receipt['state'] == 'completed', receipt
        return receipt

    def snapshot():
        taken = command('session', 'snapshot', SESSION, '--workspace', WORKSPACE)
        screen = base64.b64decode(taken['data']).decode('utf8', 'replace')
        screen = re.sub(r'\x1b\[[0-9;?]*[ -/]*[@-~]', ' ', screen)
        state = taken['agentRuntimeState'] or {}
        return {'controllerInputPending': taken['controllerInputPending'],
                'semanticIdleMs': taken['semanticIdleMs'], 'runtimeSource': state.get('source'),
                'activity': state.get('activity'), 'attention': state.get('attention'),
                'programStatus': (state.get('program_status') or {}).get('state'),
                'offerOnScreen': OFFER in re.sub(r'\s+', ' ', screen)}

    broker('create', {'schema': 'hmux-managed-create-v1', 'schemaVersion': 1, 'idempotencyKey': SESSION,
                      'sessionId': SESSION, 'workspaceId': WORKSPACE, 'providerId': 'claude',
                      'permissionMode': 'default', 'providerCwd': str(project),
                      'command': ['/bin/sh', '-c', 'exec "$0"', claude] if through_shell else [claude],
                      'initialRows': 30, 'initialColumns': 100})
    session = command('session', 'show', SESSION, '--workspace', WORKSPACE)
    fence = {key: session[key] for key in FENCE_KEYS}
    # The session as the app registers it, so `dure` addresses Claude by name.
    dure_home = Path(env['DURE_HOME'])
    dure_home.mkdir(mode=0o700)
    (dure_home / 'agents.json').write_text(json.dumps({'version': 4, 'agents': [{
        'id': AGENT_ID, 'name': AGENT, 'project': project.name, 'provider': 'claude',
        'sessionId': SESSION, 'runtimeBinding': {
            'schemaVersion': 1, 'runtime': 'hmux_managed_v1', 'source': 'local', 'hostId': 'local',
            'sessionId': SESSION, 'workspaceId': WORKSPACE, 'stopFence': {
                'runnerPrincipal': fence['runner_principal'], 'runnerInstance': fence['runner_instance'],
                'channelEpoch': str(fence['channel_epoch']), 'hostInstanceId': fence['host_instance_id'],
                'terminalEpoch': fence['terminal_epoch']}}}]}))

    def report(activity):
        report = {'request_id': f'claude-dialog-answer-{activity}-{time.monotonic_ns()}', 'identity_only': False,
                  'activity': activity, 'attention': 'none', 'turn_completed': False}
        if activity == 'working':
            report['working_ttl_ms'] = '86400000'
        broker('agent-state-report', {'schema': 'hmux-managed-agent-state-report-v1', 'schemaVersion': 1,
                                      'expectedFence': fence, 'report': report})

    def press(*keys):
        """Keys in the agent's terminal, one write per call, as a person types them."""
        command('send-keys', '-t', SESSION, '--workspace', WORKSPACE,
                '--expected-fence-json', json.dumps(fence), *keys)

    def dure(*arguments):
        """A lead's `dure` command to Claude, through this checkout's CLI and Hmux."""
        done = subprocess.run(['node', str(DURE_CLI), *arguments],
                              env={**env, 'DURE_APP_CHANNEL': 'stable', 'DURE_HMUX_BIN': cli},
                              cwd=root, capture_output=True, text=True, timeout=60)
        return {'exit': done.returncode, 'draftPending': 'hmux_input_draft_pending' in done.stderr,
                'output': (done.stdout + done.stderr)[-400:]}

    def account_mode():
        return json.loads((home / '.claude' / 'settings.json').read_text())['permissions'].get('defaultMode')

    def send_brief(outcome):
        """A fresh agent's brief through the Host's agent-prompt admission, as the app's spawn sends it."""
        result = subprocess.run([cli, '--discovery-root', env['HMUX_DISCOVERY_ROOT'], '--json', 'command-input',
                                 '--target', SESSION, '--workspace', WORKSPACE,
                                 '--expected-fence-json', json.dumps(fence), '--text', BRIEF,
                                 '--fresh-agent-prompt-ms', '20000'],
                                env=env, cwd=root, capture_output=True, text=True, timeout=30)
        try:
            outcome['result'] = json.loads(result.stdout)
        except json.JSONDecodeError:
            outcome['result'] = {'exit': result.returncode, 'stdout': result.stdout, 'stderr': result.stderr}

    steps = {}
    try:
        # Claude reports its dialog as it draws it, ahead of its SessionStart.
        # Process inspection may see the agent start before or after that.
        wait(lambda: snapshot()['offerOnScreen'], 'Claude did not draw its auto-mode offer')
        time.sleep(.5)
        steps['beforeFirstReport'] = snapshot()
        report('waiting')  # Claude's SessionStart, as the app's endpoint reports it.
        try:
            steps['dialogOpen'] = wait(lambda: (taken if (taken := snapshot())['programStatus'] == 'blocked'
                                                and taken['offerOnScreen'] else None),
                                       'no dialog reported open', 5)
        except AssertionError:
            raise AssertionError({'failure': 'the Host dropped the dialog Claude reported as it started',
                                  'steps': {**steps, 'afterFirstReport': snapshot()}}) from None
        # A lead's Enter and message wait for the person instead of answering it.
        steps['leadWhileDialogOpen'] = {'enter': dure('enter', AGENT, '--draft-wait', '1'),
                                        'send': dure('send', AGENT, '--draft-wait', '1', 'Status?'),
                                        'send-keys': dure('send-keys', AGENT_ID, '--draft-wait', '1', 'Enter'),
                                        # A digit chooses its option without Enter.
                                        'send-keys digit': dure('send-keys', AGENT_ID, '--draft-wait', '1', '1'),
                                        'accountMode': account_mode(), **snapshot()}
        # The brief waits out the dialog instead of being typed into it.
        brief = {}
        sender = threading.Thread(target=send_brief, args=(brief,), daemon=True)
        sender.start()
        time.sleep(1.5)
        steps['briefWhileDialogOpen'] = {'waiting': sender.is_alive(), 'apiPrompts': len(Messages.prompts),
                                         **snapshot()}
        # Keep manual mode: Down to the second option, then Enter, at a
        # person's pace (Claude drops an Enter that follows Down too closely).
        press('Down')
        time.sleep(.5)
        press('Enter')
        wait(lambda: snapshot()['programStatus'] not in (None, 'blocked'),
             'Claude did not report its dialog closed', 10)
        sender.join(25)
        steps['brief'] = brief.get('result')
        deadline = time.monotonic() + 20
        while not Messages.prompts and time.monotonic() < deadline:
            time.sleep(.05)
        first = json.loads(Messages.prompts[0]) if Messages.prompts else []
        user_texts = [block.get('text', '') if isinstance(block, dict) else str(block)
                      for message in first if message.get('role') == 'user'
                      for block in (message['content'] if isinstance(message['content'], list)
                                    else [message['content']])]
        # Claude adds its own context to the first message as <system-reminder>
        # blocks; anything else the user turn carries came through the terminal.
        typed = [text for text in user_texts if not text.lstrip().startswith('<system-reminder>')]
        steps['firstPrompt'] = {'briefTimes': sum(text.count(BRIEF) for text in user_texts),
                                'typedUserText': [text[:200] for text in typed],
                                'promptsSoFar': len(Messages.prompts)}
        steps['dialogAnswered'] = snapshot()
        report('working')  # Claude's UserPromptSubmit for the brief.
        time.sleep(2)
        report('waiting')  # Its Stop, once Claude answered.
        # A prompt the person submits at Claude's own prompt waits for its
        # provider report, even after Claude says its turn is done.
        press('-l', 'Say hi.')
        time.sleep(.5)
        press('Enter')
        time.sleep(3)
        steps['promptBeforeReport'] = snapshot()
        report('working')  # Claude's UserPromptSubmit.
        steps['promptAfterReport'] = snapshot()

        steps['accountModeAtEnd'] = account_mode()

        # A message whose Enter Claude drops while it reads the pictures.
        report('waiting')  # Its Stop.
        pictures = [project / 'before.png', project / 'after.png']
        for picture in pictures:
            write_picture(picture)

        def user_texts(prompt):
            """What each block of the user's messages says, and how many pictures they carry."""
            blocks = [block for message in json.loads(prompt) if message['role'] == 'user'
                      for block in (message['content'] if isinstance(message['content'], list)
                                    else [{'type': 'text', 'text': message['content']}])]
            return ([block['text'] for block in blocks if block.get('type') == 'text'],
                    sum(block.get('type') == 'image' for block in blocks))

        def sends_two(kind, distance_ms, during_turn):
            """Two messages, the second sent `distance_ms` after the first; what became of each."""
            case = f"{kind} {distance_ms}{' during a turn' if during_turn else ''}"
            first, following = f'{case}: compare these', f'{case}: then report'
            lines = [first, *map(str, pictures), 'Name', 'each', 'difference.'] if kind == 'pictures' else [first]
            pictures_before = user_texts(Messages.prompts[-1])[1]
            if during_turn:
                Messages.answers.clear()
                turns_before = len(Messages.prompts)
                dure('send', AGENT, f'{case}: say hi')
                wait(lambda: len(Messages.prompts) > turns_before, f'{case}: no turn began')
                report('working')
                time.sleep(1)
            prompts_before = len(Messages.prompts)
            started = time.monotonic()
            sends = [{}, {}]

            def send(index, text):
                time.sleep(index * distance_ms / 1000)
                sends[index].update(dure('send', AGENT, text))
                sends[index]['doneMs'] = round((time.monotonic() - started) * 1000)

            senders = [threading.Thread(target=send, args=(index, text), daemon=True)
                       for index, text in enumerate(('\n'.join(lines), following))]
            for sender in senders:
                sender.start()
            if during_turn:
                for sender in senders:
                    sender.join(40)
                # Longer than the Host waits before it presses Enter.
                time.sleep(5)
                Messages.answers.set()
            seen_after = None
            reported = 0
            deadline = time.monotonic() + 40
            while time.monotonic() < deadline:
                # Claude's own reports: each prompt it takes, and the end of its turn.
                if reported < len(Messages.prompts) - prompts_before:
                    report('working')
                    report('waiting')
                    reported += 1
                texts, images = user_texts(Messages.prompts[-1])
                if seen_after is None and any(first in text for text in texts):
                    seen_after = round((time.monotonic() - started) * 1000)
                if any(first in text for text in texts) and any(following in text for text in texts) and (
                        not any(sender.is_alive() for sender in senders)):
                    break
                time.sleep(.05)
            time.sleep(1)
            texts, images = user_texts(Messages.prompts[-1])
            return {'case': case, 'kind': kind, 'duringTurn': during_turn, 'sends': sends, 'firstSeenMs': seen_after,
                    'first': sum(first in text for text in texts),
                    'next': sum(following in text for text in texts),
                    'joined': any(first in text and following in text for text in texts),
                    'inOrder': next((first in text for text in texts if first in text or following in text), None),
                    'distanceMs': distance_ms,
                    'pictures': images - pictures_before}

        steps['twoMessages'] = [sends_two(kind, distance, during_turn) for during_turn in (False, True)
                                for kind in ('pictures', 'text') for distance in DISTANCES_MS]

        failures = []
        for two in steps['twoMessages']:
            case = f"two messages ({two['case']})"
            if any(sent.get('exit') != 0 for sent in two['sends']):
                failures.append(f'{case}: one was refused')
            if (two['first'], two['next'], two['joined']) != (1, 1, False):
                failures.append(f'{case} did not reach Claude as one each')
            # Sent at once, either may be the first.
            if two['distanceMs'] and not two['inOrder']:
                failures.append(f'{case}: the second went before the first')
            if two['kind'] == 'text' and any(sent.get('doneMs', 0) > two['distanceMs'] + 2000 for sent in two['sends']):
                failures.append(f'{case}: one waited long for the other')
            if two['kind'] == 'pictures':
                if two['pictures'] != 2:
                    failures.append(f'{case}: the first came without both pictures')
                # During a turn Claude shows what it took only once the turn ends.
                if not two['duringTurn'] and (two['firstSeenMs'] or 0) < 2500:
                    failures.append(f'{case}: Claude took the first at once, so nothing shows the Host pressing Enter')
        if steps['dialogOpen']['attention'] != 'none':
            failures.append('a provider report announced the dialog')
        lead = steps['leadWhileDialogOpen']
        for name in ('enter', 'send', 'send-keys', 'send-keys digit'):
            if lead[name]['exit'] == 0 or not lead[name]['draftPending']:
                failures.append(f'dure {name} was not refused while the dialog was open')
        if lead['programStatus'] != 'blocked' or not lead['offerOnScreen'] or lead['accountMode'] != 'default':
            failures.append("a lead's dure enter, dure send or dure send-keys answered the dialog")
        if steps['accountModeAtEnd'] != 'default':
            failures.append("the account's permission mode changed")
        waiting = steps['briefWhileDialogOpen']
        if not waiting['waiting'] or waiting['apiPrompts']:
            failures.append('the brief did not wait while the dialog was open')
        if waiting['programStatus'] != 'blocked' or not waiting['offerOnScreen']:
            failures.append('the dialog was not still open and reported while the brief waited')
        if steps['dialogAnswered']['offerOnScreen']:
            failures.append('the dialog stayed on screen after the answer')
        if not (steps['brief'] or {}).get('ok'):
            failures.append('the brief was not written after the dialog closed: the answer used it up '
                            'or the Host still held the Enter that answered the dialog')
        if steps['firstPrompt']['briefTimes'] != 1 or steps['firstPrompt']['typedUserText'] != [BRIEF]:
            failures.append("Claude's first prompt is not the brief alone, exactly once")
        if steps['promptBeforeReport']['controllerInputPending'] is not True:
            failures.append("the person's prompt stopped waiting before its provider report")
        if steps['promptAfterReport']['controllerInputPending'] is not False:
            failures.append("the provider report did not acknowledge the person's prompt")
        result = {'ok': not failures, 'failures': failures, 'realCredentialsUsed': False,
                  'launch': 'through_shell' if through_shell else 'direct',
                  'claudeVersion': subprocess.run([claude, '--version'], capture_output=True, text=True,
                                                  env=env, timeout=20).stdout.strip(),
                  'steps': steps, 'apiPrompts': len(Messages.prompts)}
        (evidence / 'result.json').write_text(json.dumps(result, indent=2) + '\n')
        print(json.dumps(result), flush=True)
        assert not failures, failures
    finally:
        command('kill', SESSION, '--workspace', WORKSPACE, '--expected-fence-json', json.dumps(fence),
                '--runtime', runtime)
        server.shutdown()


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--through-shell', action='store_true',
                        help='run Claude from a shell instead of as the provider itself')
    main(parser.parse_args().through_shell)
