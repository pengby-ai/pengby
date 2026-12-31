#!/usr/bin/env python3
"""The VS Code extension against a real Pengby server, and inside a real editor when one is here.

1. The extension's modules (sdks/vscode/tests/live.ts) start a server through the binary, find it again, and hold a
   chat with the echo provider: a message with a selection, an approved and a rejected edit, a second client, a stop.
2. With --editor <command line>, such as `code`: that editor starts in the background with settings and extensions
   folders of this run's own, installs the packaged extension through `pengby ide install`, and runs
   sdks/vscode/tests/host.ts in it, which uses the commands and reads from the server what they sent.

Usage: python3 scripts/test-vscode.py [--editor code [--editor-only]]   (HAARNESS_BIN picks the binary,
HAARNESS_E2E_WAIT how many seconds the editor gets, 60 unless set)
Needs `npm --prefix sdks/vscode ci`. No model is called, and the person's editor and Pengby are left alone.
"""
import argparse
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path
import e2e_env

REPO = Path(__file__).resolve().parents[1]
EXTENSION = REPO / 'sdks/vscode'
BINARY = Path(os.environ.get('HAARNESS_BIN', REPO / 'target/debug/pengby')).resolve()
options = argparse.ArgumentParser()
options.add_argument('--editor', help="an editor's command line, to test inside it")
options.add_argument('--editor-only', action='store_true', help='leave the first part out')
options = options.parse_args()

# Short, since the editor makes a socket in it.
root = Path(tempfile.mkdtemp(prefix='pvs-', dir='/tmp')).resolve()
home = root / 'home'
home.mkdir()
env = {'PATH': os.environ['PATH'], 'HOME': str(home), 'USER': os.environ.get('USER', 'fixture'), 'LANG': 'en_US.UTF-8',
       'PENGBY_DATA_DIR': str(root / 'data'), 'PENGBY_TEST_PROVIDER': '1', **e2e_env.ISOLATED}


def project(name):
    folder = root / name
    (folder / 'src').mkdir(parents=True)
    (folder / 'pengby.json').write_text(json.dumps({
        'model': 'echo/echo-1', 'permission': {'edit': 'ask'},
        # Chats start in Auto, where the reviewer answers.
        'defaults': {'approval_mode': 'review'}}))
    (folder / 'src/sum.ts').write_text('export const sum = (a: number, b: number) =>\n  a + b;\n\nconst wrong: string = 1;\n')
    subprocess.run(['git', 'init', '-q', str(folder)], check=True)
    return folder


def run(*command, **changes):
    done = subprocess.run([str(part) for part in command], timeout=150, stdin=subprocess.DEVNULL, cwd=EXTENSION,
                          env={**env, **changes})
    if done.returncode:
        sys.exit(f'{Path(str(command[0])).name} ended with code {done.returncode}')


def stop_editor():
    """Ends every process of the editor this run started: each names the run's own folder."""
    for sent in (signal.SIGTERM, signal.SIGKILL):
        listing = subprocess.run(['ps', '-axo', 'pid=,command='], capture_output=True, text=True).stdout
        left = [int(line.split()[0]) for line in listing.splitlines() if str(root / 'user') in line]
        for pid in left:
            try:
                os.kill(pid, sent)
            except ProcessLookupError:
                pass
        if not left:
            break
        time.sleep(2)


folders = []
try:
    if not options.editor_only:
        folders.append(project('modules'))
        run('node', '--import', 'tsx', EXTENSION / 'tests/live.ts', BINARY, folders[-1])
    if options.editor:
        editor = shutil.which(options.editor) or sys.exit(f'{options.editor} is not here')
        folders.append(project('editor'))
        own = ['--user-data-dir', root / 'user', '--extensions-dir', root / 'extensions']
        settings = root / 'user/User/settings.json'
        settings.parent.mkdir(parents=True)
        settings.write_text(json.dumps({
            'pengby.path': str(BINARY), 'telemetry.telemetryLevel': 'off', 'update.mode': 'none',
            'extensions.autoUpdate': False, 'extensions.autoCheckUpdates': False,
            'security.workspace.trust.enabled': False, 'workbench.startupEditor': 'none'}))
        # `pengby ide` finds this one first; it is the editor with this run's folders.
        tools = root / 'bin'
        tools.mkdir()
        wrapper = tools / 'code'
        quoted = ' '.join(f"'{part}'" for part in [editor, *own])
        wrapper.write_text(f'#!/bin/sh\nexec {quoted} "$@"\n')
        wrapper.chmod(0o755)
        run('npm', 'run', '--silent', 'package')
        run(BINARY, 'ide', 'install', '--editor', 'vscode', '--vsix', EXTENSION / 'pengby-vscode.vsix',
            PATH=f'{tools}:{env["PATH"]}')
        tests = root / 'tests'
        run(EXTENSION / 'node_modules/.bin/esbuild', EXTENSION / 'tests/host.ts', '--bundle', '--platform=node',
            '--format=cjs', '--external:vscode', f'--outfile={tests / "host.js"}', '--log-level=warning')
        # Tests run beside an extension under development: an empty one, so the installed package is what is tested.
        holder = root / 'holder'
        holder.mkdir()
        (holder / 'package.json').write_text(json.dumps(
            {'name': 'holder', 'publisher': 'test', 'version': '1.0.0', 'engines': {'vscode': '^1.90.0'}}))
        # In a home folder of its own there is no keychain, and macOS would hold the editor up to ask for one. The
        # window may stay behind others: it has to work at full speed there too.
        run(wrapper, '--use-mock-keychain', '--disable-gpu', '--disable-renderer-backgrounding',
            '--disable-backgrounding-occluded-windows', '--disable-background-timer-throttling', '--skip-welcome',
            '--skip-release-notes', '--disable-workspace-trust',
            f'--extensionDevelopmentPath={holder}', f'--extensionTestsPath={tests / "host.js"}', folders[-1])
        result, end = tests / 'result.txt', time.monotonic() + float(os.environ.get('HAARNESS_E2E_WAIT', 60))
        said = ''
        while time.monotonic() < end and 'DONE' not in said and 'FAIL' not in said:
            time.sleep(.5)
            said = result.read_text() if result.exists() else ''
        print(said.replace('DONE\n', ''), end='')
        if 'DONE' not in said:
            for log in sorted((root / 'user/logs').rglob('exthost.log')) + sorted((root / 'user/logs').rglob('main.log')):
                print(f'--- {log.name}\n{log.read_text()[-1200:]}')
            sys.exit('the checks inside the editor did not pass')
finally:
    stop_editor()
    for folder in folders:
        subprocess.run([str(BINARY), '--workspace', str(folder), 'serve', '--stop'], env=env, capture_output=True,
                       timeout=60)
    shutil.rmtree(root, ignore_errors=True)
print('All passed.')
