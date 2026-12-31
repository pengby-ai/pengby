#!/usr/bin/env python3
"""A real server and its commands against a mock Gemini API, a real MCP process and a real git repository.

Proves, end to end:
- Gemini 3 and later is asked for arguments while it writes them; a call whose reply ends right after its last piece of
  text runs once, with the text whole. A model that refuses the setting is asked again without it, once and for all;
- a local MCP server rests: its process ends when unused, is there again for the next call, is never stopped under a
  call that takes longer than the rest time, and one set to stay keeps its first process. The API says which is which;
- the model is told an attached image's path, inside the project the relative one, and an export names the file alone;
- the person's own memory reaches the chats of another project, a project's does not;
- `history_search` finds what a chat said earlier, and `session_create` opens a chat only once a person allowed it;
- a chat pinned over HTTP is announced, sorted first, and still pinned after a restart;
- branches are listed and switched, a new one is made from another, and a switch that would lose work is refused;
- a rewritten draft keeps its @file and its code;
- damaged rows cost the chats they belong to and no others: the list and an export still work, the log names the chat,
  `pengby db check` fails naming it, and `db status` and `db vacuum` do their work.

Usage: HAARNESS_BIN=target/debug/pengby python3 scripts/test-core-reliability.py
"""
import base64
import http.server
import json
import os
from pathlib import Path
import re
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request
import uuid

import e2e_scratch
from e2e_env import clean_env

REPO = Path(__file__).resolve().parents[1]
BINARY = Path(os.environ.get('HAARNESS_BIN', REPO / 'target/debug/pengby')).resolve()
MODEL, REFUSES = 'gemini-3.8-flash', 'gemini-3.8-flash-whole'
REST_SECONDS = 2
PNG = base64.b64decode('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==')
WRITTEN = 'first line\nsecond "quoted" line\n'
DRAFT = 'make @src/app.rs faster, `cargo bench` says 12 ms'
MCP_SERVER = '''
import json, os, sys, time
with open(os.environ["STARTS"], "a") as log:
    log.write("%d\\n" % os.getpid())
for line in sys.stdin:
    message = json.loads(line)
    if "id" not in message:
        continue
    method, params = message["method"], message.get("params", {})
    if method == "initialize":
        result = {"protocolVersion": params["protocolVersion"], "capabilities": {"tools": {}},
                  "serverInfo": {"name": "fixture", "version": "1"}}
    elif method == "tools/list":
        result = {"tools": [{"name": "work", "description": "Works for a while.", "inputSchema": {
            "type": "object", "properties": {"seconds": {"type": "number"}}}}]}
    elif method == "tools/call":
        time.sleep(params["arguments"].get("seconds", 0))
        result = {"content": [{"type": "text", "text": "worked in %d" % os.getpid()}]}
    else:
        result = {}
    print(json.dumps({"jsonrpc": "2.0", "id": message["id"], "result": result}), flush=True)
'''
REQUESTS, CHECKS = [], []


def check(label):
    CHECKS.append(label)
    print('PASS', label, flush=True)


def until(ready, label, timeout=60):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = ready()
        if value:
            return value
        time.sleep(.05)
    raise AssertionError(label)


def call(name, args):
    return [[{'functionCall': {'name': name, 'args': args}}]]


def streamed_write():
    """A `write` in pieces. Nothing closes it: the reply just stops after the last piece of its text."""
    def piece(path, text, more):
        return {'jsonPath': path, 'stringValue': text, **({'willContinue': True} if more else {})}
    return [
        [{'functionCall': {'name': 'write', 'willContinue': True}, 'thoughtSignature': 'fixture'}],
        [{'functionCall': {'partialArgs': [piece('$.path', 'stream', True)], 'willContinue': True}}],
        [{'functionCall': {'partialArgs': [piece('$.path', 'ed.txt', False)], 'willContinue': True}}],
        [{'functionCall': {'partialArgs': [piece('$.content', WRITTEN[:14], True)], 'willContinue': True}}],
        [{'functionCall': {'partialArgs': [piece('$.content', WRITTEN[14:], True)], 'willContinue': True}}],
    ]


class Gemini(http.server.BaseHTTPRequestHandler):
    """Answers the last prompt by the word in capitals in it: that word's call first, then `DONE <word>`."""
    calls = {}

    def log_message(self, *args):
        pass

    def reply(self, status, body, kind='application/json'):
        self.send_response(status)
        self.send_header('Content-Type', kind)
        self.end_headers()
        self.wfile.write(body.encode())

    def do_GET(self):
        self.reply(200, json.dumps({'models': [{
            'name': f'models/{name}', 'displayName': name, 'thinking': True, 'inputTokenLimit': 1048576,
            'outputTokenLimit': 65536, 'supportedGenerationMethods': ['generateContent'],
        } for name in (MODEL, REFUSES)]}))

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        streams = body.get('toolConfig', {}).get('functionCallingConfig', {}).get('streamFunctionCallArguments')
        marker, answered = None, False
        for content in body.get('contents', []):
            for part in content.get('parts', []):
                found = re.search(r'\b[A-Z]+_[A-Z]+\b', part.get('text', '')) if content.get('role') == 'user' else None
                if found and found[0] in self.calls | {'JUST_TALK': None}:
                    marker, answered = found[0], False
                answered = answered or 'functionResponse' in part
        REQUESTS.append({'path': self.path, 'body': body, 'marker': marker, 'streams': streams})
        if f'/{REFUSES}:' in self.path and streams is not None:
            self.reply(400, json.dumps({'error': {'code': 400, 'status': 'INVALID_ARGUMENT', 'message':
                       'streamFunctionCallArguments is not supported by this model.'}}))
            return
        if 'cargo bench' in json.dumps(body['contents']):
            chunks = [[{'text': 'Make @src/app.rs faster.\n\nMeasure it with `cargo bench`, which says 12 ms now.'}]]
        elif marker in self.calls and not answered:
            chunks = self.calls[marker]
        else:
            chunks = [[{'text': f'DONE {marker}'}]]
        events = [{'candidates': [{'content': {'role': 'model', 'parts': parts}}]} for parts in chunks]
        events[-1]['candidates'][0]['finishReason'] = 'STOP'
        events[-1]['usageMetadata'] = {'promptTokenCount': 40, 'candidatesTokenCount': 5}
        self.reply(200, ''.join(f'data: {json.dumps(event)}\n\n' for event in events), 'text/event-stream')


service = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Gemini)
threading.Thread(target=service.serve_forever, daemon=True).start()
root = Path(tempfile.mkdtemp(prefix='haarness-core-reliability-', dir=os.environ.get('HAARNESS_E2E_DIR'))).resolve()
home, workspace, other = root / 'home', root / 'project', root / 'other'
env = {**clean_env('GEMINI_', 'GOOGLE_', 'ANTHROPIC_', 'OPENAI_'), 'HOME': str(home), 'HAARNESS_DATA_DIR': str(root / 'data'),
       'GEMINI_API_KEY': 'fixture-key', 'GEMINI_BASE_URL': f'http://127.0.0.1:{service.server_port}'}
server_script = root / 'server.py'


def git(*args):
    identity = ('-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.test')
    return subprocess.run(['git', *identity, *args], cwd=workspace, env=env, check=True, capture_output=True,
                          text=True).stdout.strip()


def pengby(*args, folder=workspace, code=0, **options):
    done = subprocess.run([str(BINARY), '--workspace', str(folder), '--trust-project', *args], env=env,
                          capture_output=True, text=True, timeout=120, **options)
    assert done.returncode == code, (args, done.returncode, done.stdout, done.stderr)
    return done.stdout


class Server:
    """The project's own background server, as Desktop starts and finds it."""
    def __init__(self, folder):
        self.at = json.loads(pengby('desktop', folder=folder, input='{"action":"connect"}'))

    def request(self, path, body=None, method=None):
        return urllib.request.Request(
            self.at['url'] + '/v1' + path, data=None if body is None else json.dumps(body).encode(), method=method,
            headers={'Authorization': 'Bearer ' + self.at['token'], 'Content-Type': 'application/json'})

    def __call__(self, path, body=None, method=None, status=None):
        try:
            with urllib.request.urlopen(self.request(path, body, method), timeout=60) as response:
                raw, got = response.read(), response.status
        except urllib.error.HTTPError as error:
            raw, got = error.read(), error.code
        assert got == status if status else got < 300, (path, got, raw[:600])
        return json.loads(raw) if raw else None

    def chat(self, title, model=MODEL):
        return self('/threads', {'title': title, 'provider': 'gemini', 'model': model})['id']

    def start(self, chat, text, **more):
        self(f'/threads/{chat}/turns', {'requestId': str(uuid.uuid4()), 'text': text, **more})

    def turn(self, chat, marker, **more):
        """Runs a turn to its end: the requests it made and the items it left."""
        sent, before = len(REQUESTS), len(self(f'/threads/{chat}/items'))
        self.start(chat, f'{marker} please', **more)
        until(lambda: any(item['data'].get('text') == f'DONE {marker}' for item in
                          self(f'/threads/{chat}/items')[before:]), f'{marker} did not finish: {REQUESTS[sent:]}')
        until(lambda: not self('/turns/active'), f'{marker} stayed active')
        return ([one for one in REQUESTS[sent:] if one['marker'] == marker],
                [item['data'] for item in self(f'/threads/{chat}/items')[before:]])


def results(items):
    return [item['output'] for item in items if item['type'] == 'tool_result' and not item['is_error']]


def runs(pid):
    try:
        os.kill(int(pid), 0)
        return True
    except ProcessLookupError:
        return False


def streamed_arguments(api):
    chat = api.chat('Streamed')
    sent, items = api.turn(chat, 'WRITE_FILE')
    assert [one['streams'] for one in sent] == [True, True], sent
    assert (workspace / 'streamed.txt').read_text() == WRITTEN
    calls = [item for item in items if item['type'] == 'tool_call']
    assert len(calls) == 1 and calls[0]['arguments'] == {'path': 'streamed.txt', 'content': WRITTEN}, calls
    check('a call Gemini streamed and never closed ran once, with its text whole')
    refused = api.chat('Refused', REFUSES)
    first, _ = api.turn(refused, 'JUST_TALK')
    second, _ = api.turn(refused, 'JUST_TALK')
    assert [one['streams'] for one in first] == [True, None], first
    assert [one['streams'] for one in second] == [None], second
    check('a model that refuses streamed arguments is asked without them, and not asked for them again')


def resting_servers(api):
    def state(name):
        return next(one for one in api('/mcp') if one['name'] == name)

    def starts(name):
        log = root / f'{name}.starts'
        return log.read_text().split() if log.exists() else []

    until(lambda: state('rests')['status'] == state('stays')['status'] == 'connected', 'MCP servers did not connect')
    until(lambda: state('rests').get('process') == 'idle', 'the unused server did not rest')
    begun = starts('rests')
    until(lambda: not runs(begun[-1]), 'the resting server kept its process')
    chat = api.chat('MCP')
    _, items = api.turn(chat, 'CALL_SERVER')
    woken = starts('rests')
    assert len(woken) == len(begun) + 1 and results(items) == [f'worked in {woken[-1]}'], (woken, items)
    check('a resting MCP server starts for the call that needs it')
    began = time.monotonic()
    api.start(chat, 'CALL_LONG please')
    until(lambda: any(one['type'] == 'tool_call' and one['arguments'].get('seconds') for one in
                      (item['data'] for item in api(f'/threads/{chat}/items'))), 'the long call did not start')
    until(lambda: not api('/turns/active'), 'the long call did not end')
    said = results([item['data'] for item in api(f'/threads/{chat}/items')])[-1]
    pid = said.removeprefix('worked in ')
    assert time.monotonic() - began >= REST_SECONDS * 2 and pid == starts('rests')[-1], (said, starts('rests'))
    check('a call that takes longer than the rest time is not cut off')
    until(lambda: state('rests').get('process') == 'idle' and not runs(pid), 'the server did not rest again')
    count = len(starts('rests'))
    _, items = api.turn(chat, 'CALL_SERVER')
    assert len(starts('rests')) == count + 1 and results(items) == [f"worked in {starts('rests')[-1]}"], items
    stays = state('stays')
    assert (stays['process'], stays['keepAlive'], len(starts('stays'))) == ('running', True, 1), stays
    assert runs(starts('stays')[0]) and state('rests')['keepAlive'] is False
    check('it rests and starts again, while a server set to stay keeps its first process')


def images_and_memory(api):
    chat = api.chat('Images')
    (workspace / 'shots').mkdir()
    (workspace / 'shots/login page.png').write_bytes(PNG)
    outside = root / 'outside.png'
    outside.write_bytes(PNG)
    sent, _ = api.turn(chat, 'JUST_TALK', attachments=[str(workspace / 'shots/login page.png'), str(outside)])
    told = json.dumps(sent[0]['body']['contents'])
    assert '[Attached image: shots/login page.png]' in told and f'[Attached image: {outside}]' in told, told[-1500:]
    exported = json.dumps(api(f'/threads/{chat}/archive'))
    assert 'outside.png' in exported and str(outside) not in exported and 'shots/login' not in exported, exported[:3000]
    check("the model is told an attached image's path, and an export names the file alone")
    api.turn(chat, 'MEMORY_OWN')
    api.turn(chat, 'MEMORY_PROJECT')
    assert len(list((root / 'data').rglob('memory/user/tone.md'))) == 1, 'user memory was not written'
    here, _ = api.turn(chat, 'JUST_TALK')
    assert 'OWN-MEMORY' in json.dumps(here[0]['body']) and 'PROJECT-MEMORY' in json.dumps(here[0]['body'])
    assert here[0]['body']['systemInstruction'] == sent[0]['body']['systemInstruction']
    there = Server(other)
    elsewhere, _ = there.turn(there.chat('Elsewhere'), 'JUST_TALK')
    said = json.dumps(elsewhere[0]['body'])
    assert 'OWN-MEMORY' in said and 'PROJECT-MEMORY' not in said, said[-1500:]
    check("the person's memory reaches another project, a project's does not, and the system prompt stays as it was")
    _, items = api.turn(chat, 'FIND_EARLIER')
    assert any('OWN-MEMORY' in one for one in results(items)), results(items)
    check('history_search finds what the chat did earlier')


def opened_chats(api):
    chat = api.chat('Opener')
    api(f'/threads/{chat}/approval-mode', {'mode': 'review'}, 'PUT')
    before = {one['id'] for one in api('/threads')}
    api.start(chat, 'OPEN_CHAT please')
    asked = until(lambda: api('/permissions'), 'session_create did not ask')
    assert len(asked) == 1 and {one['id'] for one in api('/threads')} == before, asked
    api('/permissions/' + asked[0]['permissionId'], {'decision': 'reject'})
    until(lambda: not api('/turns/active'), 'the refused turn did not end')
    assert {one['id'] for one in api('/threads')} == before
    api.start(chat, 'OPEN_CHAT please')
    asked = until(lambda: api('/permissions'), 'session_create did not ask again')
    api('/permissions/' + asked[0]['permissionId'], {'decision': 'once'})
    opened = until(lambda: {one['id'] for one in api('/threads')} - before, 'no chat was opened')
    until(lambda: not api('/turns/active'), 'the opened chat did not end')
    assert len(opened) == 1 and any(item['data'].get('text') == 'DONE JUST_TALK'
                                    for item in api(f'/threads/{opened.pop()}/items'))
    check('session_create opens a chat only once a person allowed it')


def pins(api):
    first, last = api.chat('First'), api.chat('Last')
    heard = []

    def listen():
        try:
            with urllib.request.urlopen(api.request('/events'), timeout=60) as stream:
                for line in stream:
                    heard.append(line.decode())
        except (OSError, ValueError):
            pass
    threading.Thread(target=listen, daemon=True).start()
    until(lambda: heard, 'no event stream')
    assert api(f'/threads/{first}', {'pinned': True}, 'PATCH')['pinned'] is True
    until(lambda: any('thread.updated' in line and first in line and '"pinned":true' in line for line in heard),
          f'the pin was not announced: {heard[-5:]}')
    assert api('/threads')[0]['id'] != first and api('/threads?sort=pinned')[0]['id'] == first
    assert [one['id'] for one in api('/threads?pinned=true')] == [first]
    assert last in {one['id'] for one in api('/threads?pinned=false')}
    return first


def branches(api):
    listed = api('/vcs/branches')
    assert (listed['current'], listed['dirty']) == ('main', True), listed
    assert {one['name'] for one in listed['branches']} >= {'main', 'feature'}, listed
    (workspace / 'app.txt').write_text('my own change\n')
    refused = api('/vcs/checkout', {'branch': 'feature'}, status=409)
    assert (workspace / 'app.txt').read_text() == 'my own change\n' and git('branch', '--show-current') == 'main', refused
    git('checkout', '--', 'app.txt')
    assert api('/vcs/checkout', {'branch': 'feature'})['previous'] == 'main'
    assert (workspace / 'app.txt').read_text() == 'feature\n'
    made = api('/vcs/checkout', {'branch': 'topic/new', 'create': True, 'base': 'main'})
    assert made['created'] and git('branch', '--show-current') == 'topic/new'
    assert git('rev-parse', 'HEAD') == git('rev-parse', 'main') and api('/vcs/branches')['current'] == 'topic/new'
    check('branches are listed, switched and made, and a switch that would lose a change is refused')


def enhanced(api):
    better = api('/prompt/enhance', {'draft': DRAFT})
    assert '@src/app.rs' in better['text'] and '`cargo bench`' in better['text'] and better['text'] != DRAFT, better
    assert better['model'] == MODEL, better
    check('a rewritten draft keeps its @file and its code')


def damage(api, pinned):
    healthy, broken = api.chat('Healthy'), api.chat('Broken')
    half, unreadable = api.chat('One date'), api.chat('No dates')
    api.turn(healthy, 'JUST_TALK')
    before = {one['id'] for one in api('/threads')}
    status = json.loads(pengby('db', 'status', '--json'))
    assert status['threads'] >= len(before) and status['pinnedThreads'] == 1 and status['sizeBytes'] > 0, status
    assert json.loads(pengby('db', 'check', '--json'))['ok'] is True
    vacuumed = json.loads(pengby('db', 'vacuum', '--json'))
    assert vacuumed['afterBytes'] > 0, vacuumed
    pengby('serve', '--stop')
    database = Path(status['path'])
    with sqlite3.connect(database) as rows:
        rows.execute('UPDATE threads SET created_at=? WHERE id=?', ('not a date', half))
        rows.execute('UPDATE threads SET created_at=?, updated_at=? WHERE id=?', ('not a date', '', unreadable))
        rows.execute('UPDATE threads SET schedule_json=? WHERE id=?', ('{broken', broken))
    rows.close()
    again = Server(workspace)
    listed = {one['id']: one for one in again('/threads')}
    assert set(listed) == before - {unreadable}, before ^ set(listed)
    assert (listed[broken]['title'], listed[half]['title']) == ('Broken', 'One date') and listed[pinned]['pinned'] is True
    check('a pinned chat is announced, sorted first, filtered, and still pinned after a restart')
    again.turn(broken, 'JUST_TALK')
    assert again(f'/threads/{healthy}/archive')
    logs = '\n'.join(path.read_text(errors='replace') for path in (root / 'data').rglob('*.log*') if path.is_file())
    assert re.search(r'WARN.*' + unreadable, logs), logs[-3000:]
    found = json.loads(pengby('db', 'check', '--json', code=1))
    assert found['ok'] is False and {one['id'] for one in found['damagedChats']} == {broken, half, unreadable}, found
    print(pengby('db', 'check', code=1), end='')
    print(pengby('db', 'status'), end='')
    print(pengby('db', 'vacuum'), end='')
    assert {one['id'] for one in again('/threads')} == set(listed)
    check('damaged rows cost their own chats at most; the log and `pengby db check` name them')


try:
    for folder in (home, workspace / '.haarness', other / '.haarness'):
        folder.mkdir(parents=True)
    server_script.write_text(MCP_SERVER)
    for folder in (workspace, other):
        (folder / '.haarness/config.toml').write_text(
            f'[defaults]\nprovider="gemini"\nmodel="{MODEL}"\nsmall_model="gemini/{MODEL}"\napproval_mode="review"\n'
            '[permissions]\n"*"="allow"\n[lsp]\nenabled=false\n')
    servers = {name: {'command': sys.executable, 'args': [str(server_script)],
                      'env': {'STARTS': str(root / f'{name}.starts')}, **more}
               for name, more in (('rests', {'idleTimeoutSecs': REST_SECONDS}), ('stays', {'keepAlive': True}))}
    (workspace / '.haarness/haarness.json').write_text(json.dumps({'mcp': servers}))
    git('init', '-q', '-b', 'main')
    (workspace / 'app.txt').write_text('main\n')
    git('add', '.')
    git('commit', '-qm', 'First')
    git('checkout', '-qb', 'feature')
    (workspace / 'app.txt').write_text('feature\n')
    git('commit', '-qam', 'Feature')
    git('checkout', '-q', 'main')
    Gemini.calls = {
        'WRITE_FILE': streamed_write(),
        'CALL_SERVER': call('mcp__rests__work', {}),
        'CALL_LONG': call('mcp__rests__work', {'seconds': REST_SECONDS * 2.5}),
        'MEMORY_OWN': call('memory_save', {'scope': 'user', 'name': 'tone', 'description': 'OWN-MEMORY', 'content': 'Brief.'}),
        'MEMORY_PROJECT': call('memory_save', {'name': 'tabs', 'description': 'PROJECT-MEMORY', 'content': 'Tabs.'}),
        'FIND_EARLIER': call('history_search', {'query': 'own-memory'}),
        'OPEN_CHAT': call('session_create', {'message': 'JUST_TALK please', 'title': 'Opened'}),
    }
    api = Server(workspace)
    until(lambda: any(one['id'] == 'gemini' and any(m['id'] == MODEL for m in one['models'])
                      for one in api('/providers')), 'the mock Gemini catalog was not discovered')
    streamed_arguments(api)
    resting_servers(api)
    images_and_memory(api)
    opened_chats(api)
    pinned = pins(api)
    branches(api)
    enhanced(api)
    damage(api, pinned)
    print(f'{len(CHECKS)} live checks passed')
finally:
    for folder in (workspace, other):
        e2e_scratch.stop_server(BINARY, folder, env)
    service.shutdown()
    e2e_scratch.settle(root)
