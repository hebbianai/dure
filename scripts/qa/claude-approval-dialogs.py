"""Does the installed Claude Code still draw its approval dialogs as Dure reads them?

Dure answers an approval or a question from a card only while the terminal
shows the dialog its adapter describes (dure-provider-hooks, native_approval.rs
and native_question.rs), so a reworded dialog has to be answered in the
terminal until the adapter knows it, and shows a question only while the
program names the dialog as the adapter does. This records the dialogs of the Claude Code on PATH, and
what it draws while one does not have the keys, and replays them through the
Host's terminal and the adapter (hmux-runtime, tests/claude_approval_dialogs.rs).
It also checks, in default and in bypass mode, that Claude takes a person's
answer to its questions from a waiting hook (`ANSWERED`), which needs no Rust.

    python3 scripts/qa/claude-approval-dialogs.py            record and check
    python3 scripts/qa/claude-approval-dialogs.py --update   keep the recordings
                                                             as the test's own
    python3 scripts/qa/claude-approval-dialogs.py CASE...    only these; answer
                                                             cases alone run no
                                                             Rust test

Claude runs in a disposable HOME against a local stand-in for the Messages API,
so no credential is used. --record-only DIR writes the recordings and runs no
test and no answer case. Update them on Linux, where the disposable paths are short, or on macOS
with TMPDIR=/tmp: a Bash dialog shows no path, so only the header and the
event's `cwd` show the longer /private/tmp.
"""
import argparse
import base64
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import fcntl
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import pty
import re
import select
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time

REPOSITORY = Path(__file__).resolve().parents[2]
# What the Host's terminal answers when the program asks whether it takes
# status reports (OSC 7501), and what kind of terminal it is.
ANSWERS = {b'\x1b]7501;?\x07': b'\x1b]7501;?\x07', b'\x1b[c': b'\x1b[?62;22c'}
KEPT = REPOSITORY / 'hmux/crates/hmux-runtime/tests/claude_approval_dialogs'
API_KEY = 'qa-no-real-provider-access'
ROWS = 32
PROMPT = 'Run the release checks.'
AGENT_PROMPT = 'Check the other side.'
LONG = 'git log --oneline  # ' + ' '.join(f'word{n}' for n in range(12)) + ' 가나다 라마바 사아자 차카타'
# Commands Claude's own safety check asks about, also in bypass mode: it cannot
# tell what `rm -f *` removes after a `cd`. Nothing approves them here.
SAFETY = 'cd build && rm -f *'
SAFETY_LONG = f'{SAFETY} && scp -q release-host:/srv/releases/latest/artifacts.tar.gz . && tar -xzf artifacts.tar.gz && ls -la'
# Bypass mode with no `ask` rule, as it has none. Like any case without one,
# its second option is pressed to see what it saves: in a safety check that is
# No, which saves nothing.
BYPASS = {'mode': 'bypassPermissions', 'ask': []}


def bash(command):
    return 'Bash', {'command': command, 'description': 'A release check'}


def ask(*questions):
    return 'AskUserQuestion', {'questions': list(questions)}


DATABASE = {'question': 'Which database should the service use?', 'header': 'Database', 'multiSelect': False,
            'options': [{'label': 'PostgreSQL', 'description': "Relational, with the team's tooling"},
                        {'label': 'SQLite', 'description': 'One file, no server to run'}]}
CHECKS = {'question': 'Which checks should run before the release?', 'header': 'Checks', 'multiSelect': True,
          'options': [{'label': 'Lint', 'description': 'Style and static checks'},
                      {'label': 'Unit  tests', 'description': 'The fast suite'},
                      {'label': 'End to end', 'description': 'The browser suite'}]}
# A question and descriptions that take more than one row of a narrow pane.
LONG_DATABASE = {**DATABASE, 'question': 'Which database should the service use for the release pipeline and the '
                                         'nightly reports that run after it?',
                 'options': [{'label': 'PostgreSQL', 'description': "Relational, with the team's tooling, the "
                                                                     'replicas and the nightly backups'},
                             {'label': 'SQLite', 'description': 'One file, no server to run'},
                             {'label': 'DuckDB', 'description': 'Columns'}]}


def in_project(name, **fields):
    return lambda project: {'file_path': str(project / name), **fields}


# name: (the tool call, columns, what else). `before` are keys the person
# pressed before a background agent asks, `after` ones into the dialog. `beside`
# is what another agent asks at the same time; either may come first. Every
# case but those with `ask: []` has a rule that Claude asks before it runs a
# command, so its dialog has Yes and No. Without one, the second option may
# save rules: the recording keeps the ones pressing `2` saved, and `offers`
# says the Host offers "Always allow" with them.
CASES = {
    'command': (bash('npm run build'), 100, {}),
    'lines': (bash('set -e\n\nfor n in 1 2; do\n  echo "$n"\ndone'), 100, {}),
    'wrapped-line': (bash(LONG), 60, {}),
    'long-word': (bash('echo ' + 'word' * 20 + ' end'), 60, {}),
    'long-word-on-its-line': (bash('echo\n ' + 'word' * 20 + ' end'), 60, {}),
    'agent': (bash('npm run build'), 100, {'before': []}),
    'two-agents': (bash('npm run build'), 100, {'before': [], 'beside': bash('npm run test')}),
    'create': (('Write', in_project('release notes/a-file-name-too-long-for-one-row.txt', content='one\n')), 44, {}),
    'overwrite': (('Write', in_project('README.md', content='two\n')), 100, {'reads': True}),
    'edit': (('Edit', in_project('README.md', old_string='one', new_string='two')), 100, {'reads': True}),
    'read': (('Read', {'file_path': '/etc/hosts'}), 100, {}),
    'fetch': (('WebFetch', {'url': 'http://example.com/a', 'prompt': 'Read it'}), 100, {}),
    # Without a rule, a command's second option saves one, which the Host
    # reads only where it stands on one row.
    'always': (bash('npm run build'), 100, {'ask': [], 'offers': True}),
    'always-wrapped': (bash('./scripts/release-checks-for-every-platform.sh --flag'), 60, {'ask': []}),
    'always-two-commands': (bash('npm run lint; npm test'), 100, {'ask': []}),
    # The program reports the same dialog, but it does not have the keys.
    'message-being-typed': (bash('npm run build'), 100, {'before': [b'hello'], 'takes': False}),
    'menu': (bash('npm run build'), 100, {'before': [b'/model', b'\r'], 'takes': False}),
    'transcript': (bash('npm run build'), 100, {'before': [b'\x0f'], 'takes': False}),
    'amended': (bash('npm run build'), 100, {'after': [b'\t'], 'takes': False}),
    'taller-than-the-screen': (bash('\n'.join(f'echo {n}' for n in range(40))), 100, {'takes': False}),
    # Claude's safety checks, the only requests in bypass mode, by the main
    # conversation and by a background agent. Their dialog says why under the
    # request, in bypass mode beside the time after which Claude refuses on
    # its own (#2704).
    'safety-check': (bash(SAFETY), 100, {}),
    'safety-check-agent': (bash(SAFETY), 100, {'before': []}),
    'safety-check-bypass': (bash(SAFETY), 100, BYPASS),
    'safety-check-agent-bypass': (bash(SAFETY), 100, {**BYPASS, 'before': []}),
    'safety-check-wrapped': (bash(SAFETY_LONG), 100, {}),
    'safety-check-wrapped-agent': (bash(SAFETY_LONG), 100, {'before': []}),
    'safety-check-wrapped-bypass': (bash(SAFETY_LONG), 100, BYPASS),
    'safety-check-wrapped-agent-bypass': (bash(SAFETY_LONG), 100, {**BYPASS, 'before': []}),
    # Its own questions, which a card shows while the program names their dialog,
    # by the first question also once the person moved on to the next. An
    # option's number answers a question alone that takes one option, and
    # only while the pointer is still on the first.
    'question': (ask(DATABASE), 100, {}),
    'question-wrapped': (ask(LONG_DATABASE), 60, {}),
    'question-moved': (ask(DATABASE), 100, {'takes': False, 'after': [b'\x1b[B']}),
    # A plan, reviewed with its own options in plan mode.
    'plan': (('ExitPlanMode', {'plan': '# Release\n\n1. Run the checks.\n2. Tag the release.'}), 100,
             {'mode': 'plan', 'takes': False}),
    'questions': (ask(CHECKS, DATABASE), 60, {'takes': False, 'after': [b'\x1b[C']}),
}

LABELS = ['Fast, cheap', 'Say "hi"', '1,000 rows', 'C:\\가, D:\\나']
SEVERAL = {'question': 'Which of these fit?', 'header': 'Several', 'multiSelect': True,
           'options': [{'label': label, 'description': 'As it says'} for label in LABELS]}
ONE = {**SEVERAL, 'question': 'Which one fits best?', 'header': 'One', 'multiSelect': False}
RIGHT, ENTER = b'\x1b[C', b'\r'

# Questions Claude asks twice while its hook waits: the person answers the
# first time, the hook the second, and both tool results must be the same.
# name: (the questions, the keys that answer them, the answers those keys give,
# what Claude does, what else). An answer is the one label chosen or the
# person's own words, or a list where several can be chosen. With anything
# else, no hook answers in time, and the person answers the second time too:
# `late` is another answer, given by the first hook, which still waits; the
# second one ends `silent`, or with a `bare` allow without answers, or at the
# `timeout`, in seconds, that Claude gives it.
ANSWERED = {
    'one-choice': (ask(DATABASE), [b'2'], ['SQLite'], "takes a hook's answer to one question", {}),
    'several-questions': (ask(DATABASE, CHECKS, ONE), [b'2', b'1', b'3', RIGHT, b'1', b'1'],
                          ['SQLite', ['Lint', 'End to end'], 'Fast, cheap'],
                          "takes a hook's answers to several questions", {}),
    # Ticked out of their order, which the answer keeps.
    'labels': (ask(SEVERAL), [b'4', b'2', b'1', b'3', RIGHT, ENTER], [[LABELS[3], LABELS[1], LABELS[0], LABELS[2]]],
               "takes a hook's several choices whose labels have a comma or a quote", {}),
    'own-words': (ask(DATABASE, CHECKS),
                  [b'3', b'None, use "DuckDB"', ENTER, b'1', b'4', b'Smoke, "both"', ENTER, ENTER, b'1'],
                  ['None, use "DuckDB"', ['Lint', 'Smoke, "both"']], "takes the person's own words from a hook", {}),
    'late-answer': (ask(DATABASE), [b'1'], ['PostgreSQL'],
                    "ignores a hook's answer to a question the person already answered", {'late': ['SQLite']}),
    'hook-without-answer': (ask(DATABASE), [b'2'], ['SQLite'],
                            'lets the person answer after its hook ended without an answer', {'silent': True}),
    'hook-timeout': (ask(DATABASE), [b'2'], ['SQLite'],
                     'lets the person answer after its hook ran out of time', {'timeout': 5}),
    'allow-without-answers': (ask(DATABASE), [b'2'], ['SQLite'],
                              'keeps a question open that its hook allowed without answers', {'bare': True}),
}


def spelled(answer):
    """An answer as Claude's own dialog writes it into `answers`.

    One choice, and own words alone, stand as they are, whatever is in them.
    Several choices are one string: joined with ", " in the order the person
    ticked them, their own words last. In it a label, or the own words, that
    has a double quote or a comma with a space after it is written as a JSON
    string, with characters outside ASCII as they are. A comma without a space
    after it, a backslash or an apostrophe alone needs no quotes. The label is
    the one Claude asked with: its dialog draws white space as one space, and
    then no longer knows such a label as its own.
    """
    if isinstance(answer, str):
        return answer
    return ', '.join(json.dumps(label, ensure_ascii=False) if '"' in label or ', ' in label else label
                     for label in answer)


def allowed(tool_input, answers=None):
    """What a PermissionRequest hook prints to allow a question, with `answers` or without.

    Answers go into Claude's own input. That input without answers is no bare
    allow: Claude then closes the question as one the person did not answer.
    """
    decision = {'behavior': 'allow'}
    if answers is not None:
        texts = [question['question'] for question in tool_input['questions']]
        given = dict(zip(texts, map(spelled, answers), strict=True))
        decision['updatedInput'] = {**tool_input, 'answers': given}
    return json.dumps({'hookSpecificOutput': {'hookEventName': 'PermissionRequest', 'decision': decision}})


class StandIn(ThreadingHTTPServer):
    """Answers the main turn with the case's tool call, `times` over, or with
    a background agent that makes it once `agent_may_ask`."""
    daemon_threads = True

    def __init__(self, call, reads, agents, project, times=1):
        super().__init__(('127.0.0.1', 0), Reply)
        self.call, self.reads, self.agents, self.project, self.times = call, reads, agents, project, times
        # What the tools gave in the main turn.
        self.results = []
        self.agent_may_ask = threading.Event()
        self.count = 0

    def blocks(self, body):
        texts, results, answers = [], 0, []
        for message in body.get('messages', []):
            content = message['content']
            for block in content if isinstance(content, list) else [{'type': 'text', 'text': content}]:
                results += block.get('type') == 'tool_result'
                if block.get('type') == 'tool_result':
                    answers.append(json.dumps(block.get('content')))
                if block.get('type') == 'text' and message['role'] == 'user':
                    texts.append(block['text'])
        said = '\n'.join(texts)
        if not body.get('tools'):
            return []
        # Claude Code 2.1.353 shows a plan from the file it names, not from
        # the tool's input: write it there, then ask again.
        plan_file = re.search(r'there is no file at (\S+\.md)\.', ' '.join(answers))
        if plan_file and self.call[0] == 'ExitPlanMode' and PROMPT in said:
            steps = [('Write', {'file_path': plan_file.group(1), 'content': self.call[1]['plan']}), self.call]
            return steps[results - 1:results]
        if AGENT_PROMPT in said and PROMPT not in said:
            if results:
                return []
            self.agent_may_ask.wait(60)
            return [next(call for number, call in enumerate(self.agents) if f'{AGENT_PROMPT} {number}' in said)]
        if PROMPT not in said:
            return []
        self.results = [json.loads(answer) for answer in answers]
        if results >= self.reads + self.times:
            return []
        if self.agents:
            return [('Agent', {'description': 'Check it', 'prompt': f'{AGENT_PROMPT} {number}',
                               'subagent_type': 'general-purpose', 'run_in_background': True})
                    for number in range(len(self.agents))]
        if results < self.reads:
            return [('Read', {'file_path': str(self.project / 'README.md')})]
        return [self.call]


class Reply(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def send(self, content_type, body):
        try:
            self.send_response(200)
            self.send_header('content-type', content_type)
            self.send_header('content-length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        except (BrokenPipeError, ConnectionResetError):
            pass

    def do_GET(self):
        self.send('application/json', b'{}')

    def do_POST(self):
        raw = self.rfile.read(int(self.headers.get('content-length') or 0))
        if 'count_tokens' in self.path:
            return self.send('application/json', b'{"input_tokens":1}')
        if not self.path.startswith('/v1/messages'):
            return self.send('application/json', b'{}')
        body = json.loads(raw or b'{}')
        server = self.server
        calls = server.blocks(body)
        server.count += 1
        number = server.count
        content = [{'type': 'tool_use', 'id': f'toolu_{number}', 'name': name, 'input': tool_input}
                   for name, tool_input in calls] or [{'type': 'text', 'text': 'Noted.'}]
        stop = 'tool_use' if calls else 'end_turn'
        usage = {'input_tokens': 1, 'output_tokens': 1}
        message = {'id': f'msg_{number}', 'type': 'message', 'role': 'assistant', 'model': body.get('model'),
                   'content': [], 'stop_reason': None, 'stop_sequence': None, 'usage': usage}
        if not body.get('stream'):
            return self.send('application/json', json.dumps({**message, 'content': content, 'stop_reason': stop}).encode())
        events = [('message_start', {'message': message})]
        for index, block in enumerate(content):
            if block['type'] == 'text':
                start, delta = {**block, 'text': ''}, {'type': 'text_delta', 'text': block['text']}
            else:
                start = {**block, 'input': {}}
                delta = {'type': 'input_json_delta', 'partial_json': json.dumps(block['input'])}
            events += [('content_block_start', {'index': index, 'content_block': start}),
                       ('content_block_delta', {'index': index, 'delta': delta}),
                       ('content_block_stop', {'index': index})]
        events += [('message_delta', {'delta': {'stop_reason': stop, 'stop_sequence': None}, 'usage': usage}),
                   ('message_stop', {})]
        self.send('text/event-stream', ''.join(
            f'event: {kind}\ndata: {json.dumps({"type": kind, **data})}\n\n' for kind, data in events).encode())


class Claude:
    """The installed Claude Code in a terminal of its own."""

    def __init__(self, executable, root, project, columns, api, mode='default', ask=('Bash',), hook_timeout=None):
        home = root / 'home'
        self.root = root
        (home / '.claude').mkdir(parents=True)
        self.hooks = root / 'hooks.jsonl'
        self.hooks.touch()
        state = json.dumps({
            'hasCompletedOnboarding': True, 'theme': 'light', 'autoUpdates': False,
            'customApiKeyResponses': {'approved': [API_KEY[-20:]], 'rejected': []},
            'hasSeenAutoDefaultNudge': True, 'autoModeOptInDismissed': True,
            'hasResetAutoModeOptInForDefaultOffer': True, 'bypassPermissionsModeAccepted': True,
            'projects': {str(project): {'hasTrustDialogAccepted': True,
                                        'hasCompletedProjectOnboarding': True, 'allowedTools': []}}})
        (home / '.claude.json').write_text(state)
        (home / '.claude' / '.claude.json').write_text(state)
        # One write each, as two agents can ask at once.
        keep = f"""printf '%s\\n' "$(cat)" >> '{self.hooks}'"""
        if hook_timeout:
            # The hook of the nth question then waits for the file `answer-n`,
            # and prints it. It also ends when the case and its files are gone.
            keep += f"""; n=$(($(wc -l < '{self.hooks}'))); echo $$ > '{root}/hook-'$n
                while [ -e '{self.hooks}' ] && [ ! -e '{root}/answer-'$n ]; do sleep .05; done
                cat '{root}/answer-'$n"""
        (home / '.claude' / 'settings.json').write_text(json.dumps({
            'permissions': {'defaultMode': mode, **({'ask': list(ask)} if ask else {})},
            'skipDangerousModePermissionPrompt': True,
            'hooks': {'PermissionRequest': [{'hooks': [{'type': 'command', 'command': keep,
                                                         'timeout': hook_timeout or 5}]}]}}))
        environment = {
            'PATH': os.environ.get('PATH', os.defpath), 'TERM': 'xterm-256color', 'LANG': 'en_US.UTF-8',
            'HOME': str(home), 'TMPDIR': str(root), 'ANTHROPIC_API_KEY': API_KEY,
            'ANTHROPIC_BASE_URL': f'http://127.0.0.1:{api.server_port}',
            'CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC': '1', 'DISABLE_AUTOUPDATER': '1'}
        size = struct.pack('HHHH', ROWS, columns, 0, 0)
        self.process, self.terminal = pty.fork()
        if self.process == 0:
            fcntl.ioctl(0, termios.TIOCSWINSZ, size)
            os.chdir(project)
            os.execve(executable, ['claude'], environment)
        self.output = b''
        self.asked = dict.fromkeys(ANSWERS, 0)

    def read(self, seconds):
        """Reads what it draws for `seconds`."""
        until = time.monotonic() + seconds
        while select.select([self.terminal], [], [], max(0, until - time.monotonic()))[0]:
            self.output += os.read(self.terminal, 65536)
            for question, answer in ANSWERS.items():
                asked = self.output.count(question)
                os.write(self.terminal, answer * (asked - self.asked[question]))
                self.asked[question] = asked

    def wait(self, condition, what):
        deadline = time.monotonic() + 60
        while not condition():
            if time.monotonic() > deadline:
                raise AssertionError(f'{what}; the screen ends with {self.output[-600:]!r}')
            self.read(.05)

    def status(self):
        """What the program last reported of itself."""
        reports = re.findall(rb'\x1b\]7501;([^\x07\x1b]*)', self.output)
        return next((report for report in reversed(reports) if b':id=' not in report), b'')

    def asked_for(self):
        """The requests its hook reported."""
        return [json.loads(line) for line in self.hooks.read_text().splitlines(True) if line.endswith('\n')]

    def hook_waits(self, number):
        """Whether the hook of the question with this number still runs."""
        try:
            os.kill(int((self.root / f'hook-{number}').read_text()), 0)
        except ProcessLookupError:
            return False
        return True

    def hook_says(self, number, text):
        """Has that hook print `text` and end."""
        whole = self.root / 'whole'
        whole.write_text(text)
        whole.rename(self.root / f'answer-{number}')

    def press(self, keys):
        for key in keys:
            os.write(self.terminal, key)
            self.read(.5)

    def close(self):
        try:
            os.killpg(self.process, signal.SIGKILL)
        except ProcessLookupError:
            pass
        os.waitpid(self.process, 0)
        os.close(self.terminal)


@contextmanager
def prompted(case, executable, call, columns, rest, times=1, hook_timeout=None):
    """Claude in a disposable home, given the prompt that makes it call `call`."""
    root = Path(tempfile.mkdtemp(prefix='dure-qa-')).resolve()
    try:
        project = root / 'project'
        project.mkdir()
        (project / 'README.md').write_text('one\n')
        tool, tool_input = call
        call = (tool, tool_input(project) if callable(tool_input) else tool_input)
        agents = [call, *([rest['beside']] if 'beside' in rest else [])] if 'before' in rest else []
        api = StandIn(call, int(rest.get('reads', False)), agents, project, times)
        threading.Thread(target=api.serve_forever, daemon=True).start()
        claude = Claude(executable, root, project, columns, api, rest.get('mode', 'default'), rest.get('ask', ['Bash']),
                        hook_timeout)
        try:
            claude.wait(lambda: '❯'.encode() in claude.output, f'{case}: Claude did not come to its prompt')
            claude.read(1.5)
            claude.press([PROMPT.encode(), b'\r'])
            yield claude, api
        finally:
            claude.close()
            api.shutdown()
    finally:
        shutil.rmtree(root, ignore_errors=True)


def answered(case, mode, executable):
    """Runs one case of `ANSWERED`; says what Claude no longer does, or None."""
    questions, keys, answers, does, hook = ANSWERED[case]
    rest = BYPASS if mode == BYPASS['mode'] else {'mode': mode}
    broken = f'{case} ({mode}): Claude no longer {does}'
    by_hand = f'{case} ({mode}): Claude no longer lets the person answer while its hook waits'

    def opened(number, what):
        claude.wait(lambda: len(claude.asked_for()) == number and (claude.root / f'hook-{number}').exists()
                    and len(api.results) == number - 1 and b'kind=question' in claude.status(), what)
        claude.read(1)

    def result(number, what):
        claude.wait(lambda: len(api.results) >= number, what)
        return api.results[number - 1]

    try:
        with prompted(case, executable, questions, 100, rest, times=2,
                      hook_timeout=hook.get('timeout', 600)) as (claude, api):
            opened(1, f'{case} ({mode}): Claude no longer shows its question while its hook waits')
            event = claude.asked_for()[0]
            assert event['permission_mode'] == mode, f'{case}: Claude runs in {event["permission_mode"]} mode, not {mode}'
            claude.press(keys)
            person = result(1, by_hand)
            for question, answer in zip(questions[1]['questions'], answers, strict=True):
                text = f'"{question["question"]}"="{spelled(answer)}"'
                assert text in person, (f"{case} ({mode}): Claude's own dialog no longer writes these answers as "
                                        f'`spelled` does; it has no {text} in {person!r}')
            opened(2, f'{case} ({mode}): Claude no longer asks again after an answer')
            if hook:
                ends = 1 if 'late' in hook else 2
                if 'timeout' not in hook:
                    # Else nobody would read what it says, and the case prove nothing.
                    assert claude.hook_waits(ends), f'{case} ({mode}): Claude ended its hook before it could answer'
                    says = '' if 'silent' in hook else allowed(event['tool_input'], hook.get('late'))
                    claude.hook_says(ends, says)
                claude.wait(lambda: not claude.hook_waits(ends), f'{case} ({mode}): Claude did not end its hook')
                # Nothing tells that Claude read the hook's end and left the
                # question open, so give it time to do otherwise.
                claude.read(1)
                assert len(api.results) == 1, f'{broken}; without the person it took {api.results[1]!r}'
                claude.press(keys)
            else:
                claude.hook_says(2, allowed(event['tool_input'], answers))
            second = result(2, broken)
            assert second == person, f'{broken}: it took {second!r}, and from the person before {person!r}'
    except AssertionError as failure:
        return str(failure)
    except OSError as failure:
        # On Linux the terminal of a program that ended can't be read.
        return f'{case} ({mode}): Claude ended, or its terminal could not be read: {failure}'


def record(case, executable, version):
    call, columns, rest = CASES[case]
    with prompted(case, executable, call, columns, rest) as (claude, api):
        agents = api.agents
        if agents:
            claude.wait(lambda: api.count > 1 + len(agents), f'{case}: the turn did not end')
            claude.read(1)
            claude.press(rest['before'])
            api.agent_may_ask.set()
        claude.wait(lambda: len(claude.asked_for()) >= max(1, len(agents))
                    and re.search(rb'kind=(permission|question)', claude.status()),
                    f'{case}: Claude did not ask')
        claude.read(1)
        claude.press(rest.get('after', []))
        claude.read(1)
        output, status = claude.output, claude.status()
        saved = None
        if rest.get('ask') == []:
            # What the second option saves: the rules Claude writes as it is
            # pressed.
            claude.press([b'2'])
            claude.read(1.5)
            settings = api.project / '.claude' / 'settings.local.json'
            saved = json.loads(settings.read_text()).get('permissions', {}).get('allow', []) if settings.exists() else []
        events = claude.asked_for()
    # The one whose dialog is open, when there are more.
    name = base64.b64decode(re.search(rb'msg=([^:]*)', status).group(1)).decode()
    event = next((event for event in events if str(event['tool_input'].get('command')) in name), events[0])
    kept = lambda event: {field: event[field] for field in (
        'hook_event_name', 'session_id', 'agent_id', 'agent_type', 'cwd', 'tool_name', 'tool_input') if field in event}
    # What the other agents asked, which the Host knows of too.
    others = [kept(other) for other in events if other is not event]
    return {'claude': version, 'case': case, 'takesKeys': rest.get('takes', True), 'rows': ROWS, 'columns': columns,
            **({'savedRules': saved, 'offersAlways': rest.get('offers', False)} if saved is not None else {}),
            'event': kept(event), **({'otherEvents': others} if others else {}), 'output': output.decode()}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    where = parser.add_mutually_exclusive_group()
    where.add_argument('--update', action='store_true')
    where.add_argument('--record-only', type=Path, metavar='DIR')
    parser.add_argument('cases', nargs='*', help='only these')
    options = parser.parse_args()
    executable = shutil.which('claude')
    assert executable, 'no claude on PATH'
    version = subprocess.run([executable, '--version'], capture_output=True, text=True, check=True).stdout.split()[0]
    if options.record_only and set(options.cases) & set(ANSWERED):
        parser.error('--record-only records dialogs; leave out the answer cases')
    chosen = options.cases or [*CASES, *([] if options.record_only else ANSWERED)]
    cases = [case for case in chosen if case not in ANSWERED]
    answers = [(case, mode) for case in chosen if case in ANSWERED for mode in ('default', BYPASS['mode'])]
    with ThreadPoolExecutor(4) as pool:
        recording = pool.map(lambda case: record(case, executable, version), cases)
        failures = [failure for failure in pool.map(lambda case: answered(*case, executable), answers) if failure]
        if answers:
            print(*failures, f'Claude Code {version} passed {len(answers) - len(failures)} of {len(answers)} answer cases',
                  sep='\n', flush=True)
        recordings = list(recording)
    if not cases:
        return int(bool(failures))
    with tempfile.TemporaryDirectory(prefix='dure-claude-dialogs-') as fresh:
        directory = KEPT if options.update else options.record_only or Path(fresh)
        directory.mkdir(parents=True, exist_ok=True)
        for recording in recordings:
            text = json.dumps(recording, ensure_ascii=False, indent=1) + '\n'
            (directory / f'{recording["case"]}.json').write_text(text)
        print(f'recorded {len(recordings)} dialogs of Claude Code {version} in {directory}', flush=True)
        if options.record_only:
            return 0
        host, target = hmux_core_target()
        # Name the target only where it is not the host's, so a Mac shares its usual build.
        named = [] if target == host else ['--target', target]
        dialogs = subprocess.run(
            ['sh', str(REPOSITORY / 'scripts/build-hmux-product-runtime.sh'), target, '--',
             'cargo', 'test', *named, '-p', 'hmux-runtime', '--test', 'claude_approval_dialogs'],
            cwd=REPOSITORY / 'hmux',
            env={**os.environ, 'DURE_CLAUDE_DIALOG_RECORDINGS': str(directory.resolve())}).returncode
        return dialogs or int(bool(failures))


def hmux_core_target():
    """This host's triple, and the one it builds the shipping runtime for: its own on macOS, the static one on Linux."""
    host = next(line.split(': ', 1)[1] for line in subprocess.run(
        ['rustc', '-vV'], check=True, capture_output=True, text=True).stdout.splitlines() if line.startswith('host: '))
    if host.endswith('-apple-darwin'):
        return host, host
    if host.startswith('x86_64-unknown-linux-'):
        # A Linux host builds the terminal core only for the static target Dure ships.
        return host, 'x86_64-unknown-linux-musl'
    raise SystemExit(f'the Claude dialog check runs on macOS or Linux x86_64, not {host}')


if __name__ == '__main__':
    sys.exit(main())
