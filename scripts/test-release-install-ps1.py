#!/usr/bin/env python3
"""install.ps1 against a deliberately faulty loopback release service, under
PowerShell 7 (`pwsh`, on any OS) or Windows PowerShell 5.1 (`powershell`).

Every fault leaves an existing pengby.exe and the folder untouched. On
Windows with HAARNESS_BIN set, the real release binary installs, replaces a
running-style previous copy and reports its version.

Pengby Router goes through the same checks with PENGBY_PRODUCT=router and
through install-router.ps1, the same script with router as its default product
(the Cloud's one-line substitution, made here as the Cloud makes it). On Windows
with HAARNESS_ROUTER_BIN set, the real router build installs and runs. Pengby
Model Runner (PENGBY_PRODUCT=runner, install-runner.ps1) is checked likewise.
"""
import hashlib, http.server, os, shutil, subprocess, sys, tempfile, threading
from pathlib import Path
from urllib.parse import parse_qs, urlsplit
import e2e_env  # noqa: F401 (usage statistics stay off for every Pengby this script starts)

ROOT = Path(__file__).resolve().parents[1]
SHELL = os.environ.get('HAARNESS_POWERSHELL') or shutil.which('pwsh') or shutil.which('powershell')
# edge: the Content-Location the service names when asked with HEAD ({port} filled in); None has it refuse HEAD,
# as a service from before the release domain did. The edge, under /edge/, sends the file as R2 does (no checksum
# headers), edge_status instead, or other bytes when edge_corrupt.
state = {'mode': 'corrupt', 'payload': b'', 'version': '0.1.0', 'queries': [], 'paths': [],
         'edge': None, 'edge_status': 200, 'edge_corrupt': False}

class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args): pass
    def do_HEAD(self):
        if state['edge'] is None or state['mode'] != 'ok':
            self.send_error(501)
            return
        self.send_response(200)
        self.send_header('x-content-sha256', hashlib.sha256(state['payload']).hexdigest())
        self.send_header('x-pengby-version', state['version'])
        self.send_header('content-location', state['edge'].format(port=self.server.server_port))
        self.send_header('content-length', str(len(state['payload'])))
        self.end_headers()
    def do_GET(self):
        state['paths'].append(urlsplit(self.path).path)
        if self.path.startswith('/edge/'):
            content = b'MZ other bytes' if state['edge_corrupt'] else state['payload']
            self.send_response(state['edge_status'])
            self.send_header('etag', '"0f3e-3"')
            self.send_header('content-length', str(len(content)))
            self.end_headers()
            self.wfile.write(content)
            return
        state['queries'].append(parse_qs(urlsplit(self.path).query))
        if state['mode'] == 'absent' or (state.get('no_desktop_release') and '/desktop/' in self.path):
            body = b'{"code":"not_found","message":"release not found"}'
            self.send_response(404)
            self.send_header('content-type', 'application/json')
            self.send_header('content-length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        content = b'corrupt release' if state['mode'] == 'corrupt' else state['payload']
        self.send_response(200)
        if state['mode'] != 'missing':
            expected = hashlib.sha256(b'expected release' if state['mode'] == 'corrupt' else content).hexdigest()
            self.send_header('x-content-sha256', expected)
        self.send_header('x-pengby-version', state['version'])
        self.send_header('content-length', str(len(content)))
        self.end_headers()
        self.wfile.write(content)

def install(env, script=ROOT / 'install.ps1'):
    return subprocess.run([SHELL, '-NoProfile', '-NonInteractive', '-Command',
                           f"Get-Content -Raw -LiteralPath '{script}' | Invoke-Expression"],
                          env=env, capture_output=True, text=True, timeout=600)

def product_variant(text, product):
    # install-router.ps1 and install-runner.ps1 as the Cloud serves them (haarness-cloud releases.rs): exactly one
    # line changes.
    line = "\n$DefaultProduct = 'all'\n"
    assert text.count(line) == 1, 'install.ps1 must name its default product on one line'
    variant = text.replace(line, f"\n$DefaultProduct = '{product}'\n")
    changed = [(a, b) for a, b in zip(text.splitlines(), variant.splitlines()) if a != b]
    assert changed == [("$DefaultProduct = 'all'", f"$DefaultProduct = '{product}'")], changed
    return variant

def main():
    if not SHELL:
        print('SKIP: no pwsh or powershell on PATH')
        return
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        with tempfile.TemporaryDirectory(prefix='pengby-install-ps1-') as folder:
            folder = Path(folder)
            installed = folder / 'pengby.exe'
            installed.write_bytes(b'existing binary')
            env = {**os.environ, 'PENGBY_INSTALL_DIR': str(folder), 'PENGBY_CHANNEL': 'preview', 'PENGBY_PRODUCT': 'cli',
                   'PENGBY_RELEASE_URL': f'http://127.0.0.1:{server.server_port}', 'PENGBY_NO_MODIFY_PATH': '1'}
            # Off Windows there is no registry: the architecture comes from the environment.
            env.setdefault('PROCESSOR_ARCHITECTURE', 'AMD64')
            for mode in ('corrupt', 'missing', 'absent'):
                state['mode'] = mode
                result = install(env)
                assert result.returncode != 0, (mode, result.stdout, result.stderr)
                assert installed.read_bytes() == b'existing binary', mode
                assert sorted(p.name for p in folder.iterdir()) == ['pengby.exe'], mode
            # A platform without a release says so instead of a bare HTTP error.
            assert 'No preview release of Pengby cli for windows x64 yet' in result.stdout + result.stderr, result
            assert state['queries'][-1] == {'os': ['windows'], 'arch': ['x64'], 'kind': ['binary']}, state['queries'][-1]
            print('PASS: corrupt/missing checksum and an unpublished platform rejected; previous binary and clean folder preserved')
            for name, value in (('PENGBY_RELEASE_URL', 'http://example.com'), ('PENGBY_CHANNEL', 'nightly')):
                result = install({**env, name: value})
                assert result.returncode != 0 and installed.read_bytes() == b'existing binary', (name, result.stdout)
            # The settings' former names count where the new ones are unset.
            former = {k.replace('PENGBY_', 'HAARNESS_'): v for k, v in env.items() if k.startswith('PENGBY_')}
            state['mode'], state['queries'] = 'absent', []
            result = install({**{k: v for k, v in env.items() if not k.startswith('PENGBY_')}, **former})
            assert 'No preview release of Pengby cli for windows x64 yet' in result.stdout + result.stderr, result
            assert installed.read_bytes() == b'existing binary' and len(state['queries']) == 1
            print('PASS: plain-HTTP origins and unknown channels refused; settings read under their former names')
            state['mode'], state['payload'], state['version'] = 'ok', b'MZ not a program', '1.2.3'
            result = install(env)
            assert result.returncode != 0 and 'does not run on this computer' in result.stdout + result.stderr, result.stdout + result.stderr
            assert installed.read_bytes() == b'existing binary'
            print('PASS: a download that cannot run is refused with a plain message')
            # A service that names the file's address on its release domain: the bytes come from there and are checked
            # against the service's checksum ("does not run" comes after the checksum); an edge that does not deliver,
            # or a plain-HTTP address, leaves the service to send the file.
            service = '/api/v1/releases/preview/cli/download'
            for edge, status, corrupt, paths, message in (
                    ('http://127.0.0.1:{port}/edge/cli', 200, False, ['/edge/cli'], 'does not run on this computer'),
                    ('http://127.0.0.1:{port}/edge/cli', 200, True, ['/edge/cli'], 'Checksum mismatch'),
                    ('http://127.0.0.1:{port}/edge/cli', 404, False, ['/edge/cli', service], 'did not deliver'),
                    ('http://example.com/edge/cli', 200, False, [service], 'does not run on this computer')):
                state.update(edge=edge, edge_status=status, edge_corrupt=corrupt, paths=[])
                result = install(env)
                output = result.stdout + result.stderr
                assert result.returncode != 0 and message in output, (edge, status, output)
                assert state['paths'] == paths, (edge, status, state['paths'])
                assert installed.read_bytes() == b'existing binary'
            state.update(edge=None, edge_status=200, edge_corrupt=False)
            print('PASS: files come from the release domain the service names and match its checksum, or from the service')
            # The default installs the CLI, then Desktop; a CLI that fails stops before Desktop is downloaded.
            default = {k: v for k, v in env.items() if k != 'PENGBY_PRODUCT'}
            state['mode'], state['queries'] = 'corrupt', []
            result = install(default)
            assert result.returncode != 0 and installed.read_bytes() == b'existing binary', result.stdout + result.stderr
            assert all(q.get('kind') == ['binary'] for q in state['queries']), state['queries']
            print('PASS: by default a failed CLI install stops before Desktop')
            if os.name != 'nt': names(env)
            binary = os.environ.get('HAARNESS_BIN')
            if os.name == 'nt' and binary:
                state['mode'] = 'ok'
                state['payload'] = Path(binary).read_bytes()
                state['version'] = subprocess.check_output([binary, '--version'], text=True).split()[-1]
                env['PENGBY_VERSION'] = state['version']
                result = install(env)
                assert result.returncode == 0, result.stdout + result.stderr
                reported = subprocess.check_output([str(installed), '--version'], text=True).strip()
                assert reported == f"pengby {state['version']}", reported
                assert sorted(p.name for p in folder.iterdir()) == ['haarness.exe', 'pengby.exe']
                former = subprocess.check_output([str(folder / 'haarness.exe'), '--version'], text=True).strip()
                assert former == f"haarness {state['version']}", former
                print('PASS: the release binary installs over a previous copy and runs')
                # By default Desktop follows; without a Desktop release the CLI stays installed and a warning says so.
                state['no_desktop_release'], state['queries'] = True, []
                result = install({**default, 'PENGBY_VERSION': state['version']})
                state['no_desktop_release'] = False
                assert result.returncode == 0, result.stdout + result.stderr
                assert 'Pengby Desktop was not installed (the CLI is)' in result.stdout + result.stderr, result.stdout + result.stderr
                assert [q.get('kind') for q in state['queries']] == [['binary'], ['exe']], state['queries']
                assert subprocess.check_output([str(installed), '--version'], text=True).strip() == f"pengby {state['version']}"
                print('PASS: the default install reports a missing Desktop and keeps the CLI')
        for product, title in (('router', 'Pengby Router'), ('runner', 'Pengby Model Runner')):
            with tempfile.TemporaryDirectory(prefix=f'pengby-install-{product}-ps1-') as folder:
                folder = Path(folder)
                variant = folder.parent / f'{folder.name}-install-{product}.ps1'
                variant.write_text(product_variant((ROOT / 'install.ps1').read_text(), product))
                try:
                    product_cases(server, folder, variant, product, title)
                finally:
                    variant.unlink()
    finally:
        server.shutdown()
        server.server_close()

def names(env):
    """Which files an install leaves, with stand-in programs: off Windows the script runs with the one line that
    clears a download's mark, which has no meaning there, making it executable instead."""
    text = (ROOT / 'install.ps1').read_text()
    line = 'if ($IsWindows -ne $false) { Unblock-File -LiteralPath $Binary }'
    assert text.count(line) == 1
    program = lambda name, version: f'#!/bin/sh\necho "{name} {version}"\n'.encode()
    with tempfile.TemporaryDirectory(prefix='haarness-install-names-') as folder:
        folder = Path(folder)
        script, local = folder / 'install.ps1', folder / 'local'
        script.write_text(text.replace(line, 'chmod +x $Binary'))
        # An install of the former name, in the folder it is in by default.
        former = local / 'Haarness\\bin'
        env = {**{k: v for k, v in env.items() if k != 'PENGBY_INSTALL_DIR'}, 'LOCALAPPDATA': str(local)}
        def step(name, version, folder):
            state.update(mode='ok', payload=program(name, version), version=version)
            result = install(env, script)
            assert result.returncode == 0, result.stdout + result.stderr
            files = {p.name: subprocess.check_output([str(p)], text=True).strip() for p in folder.iterdir()}
            assert not [p for p in files if 'previous' in p or 'install' in p], files
            return files
        # Off Windows Join-Path keeps the backslash or not, by version: ask where it goes.
        former = Path(subprocess.check_output([SHELL, '-NoProfile', '-Command', "Join-Path $env:LOCALAPPDATA 'Haarness\\bin'"],
                                              env=env, text=True).strip())
        current = Path(str(former).replace('Haarness', 'Pengby'))
        former.mkdir(parents=True)
        (former / 'haarness.exe').write_bytes(program('haarness', '1.9.0'))
        assert step('pengby', '2.0.0', former) == {'haarness.exe': 'pengby 2.0.0', 'pengby.exe': 'pengby 2.0.0'}
        assert (former / 'haarness.exe').stat().st_ino == (former / 'pengby.exe').stat().st_ino and not current.exists()
        # A release of the former name has no other command, and leaves none that runs another version.
        assert step('haarness', '1.9.1', former) == {'haarness.exe': 'haarness 1.9.1'}
        assert step('pengby', '2.0.1', former) == {'haarness.exe': 'pengby 2.0.1', 'pengby.exe': 'pengby 2.0.1'}
        shutil.rmtree(former)
        assert step('pengby', '2.0.1', current) == {'haarness.exe': 'pengby 2.0.1', 'pengby.exe': 'pengby 2.0.1'}
        assert not former.exists()
        # Pengby Model Runner never had another name: only its own command is left, and the next step names it.
        shutil.rmtree(current)
        env['PENGBY_PRODUCT'] = 'runner'
        assert step('pengby-runner', '2.0.0', current) == {'pengby-runner.exe': 'pengby-runner 2.0.0'}
        assert step('pengby-runner', '2.0.1', current) == {'pengby-runner.exe': 'pengby-runner 2.0.1'}
    print('PASS: over an install of the former name both commands run the new program, in the folder it has; '
          'a first install has a folder of the new name; the runner is alone in it')

def product_cases(server, folder, variant, product, title):
    installed = folder / f'pengby-{product}.exe'
    installed.write_bytes(b'existing program')
    env = {**os.environ, 'PENGBY_INSTALL_DIR': str(folder), 'PENGBY_CHANNEL': 'preview',
           'PENGBY_RELEASE_URL': f'http://127.0.0.1:{server.server_port}', 'PENGBY_NO_MODIFY_PATH': '1'}
    env.pop('PENGBY_PRODUCT', None)
    env.setdefault('PROCESSOR_ARCHITECTURE', 'AMD64')
    service = f'/api/v1/releases/preview/{product}/download'
    state.update(edge=None, edge_status=200, edge_corrupt=False, no_desktop_release=False)
    # Through PENGBY_PRODUCT and through the variant's own default.
    for script, extra in ((ROOT / 'install.ps1', {'PENGBY_PRODUCT': product}), (variant, {})):
        for mode, message in (('corrupt', 'Checksum mismatch'), ('missing', 'Checksum mismatch'),
                              ('absent', f'No preview release of Pengby {product} for windows x64 yet')):
            state.update(mode=mode, version='0.1.0', paths=[], queries=[])
            result = install({**env, **extra}, script)
            output = result.stdout + result.stderr
            assert result.returncode != 0 and message in output, (script.name, mode, output)
            assert state['paths'] == [service] and state['queries'] == [{'os': ['windows'], 'arch': ['x64'], 'kind': ['binary']}], state
            assert installed.read_bytes() == b'existing program' and sorted(p.name for p in folder.iterdir()) == [installed.name], mode
        state.update(mode='ok', payload=b'MZ not a program', version='1.2.3', paths=[])
        result = install({**env, **extra}, script)
        assert result.returncode != 0 and f'The downloaded {title} does not run on this computer' in result.stdout + result.stderr, result
        assert installed.read_bytes() == b'existing program' and state['paths'] == [service]
    print(f'PASS: PENGBY_PRODUCT={product} and install-{product}.ps1 fetch the {product} binary; corrupt, unchecked, '
          f'unpublished and broken downloads leave the previous {installed.name} and a clean folder')
    state['paths'] = []
    result = install({**env, 'PENGBY_PRODUCT': f'{product}s'}, variant)
    assert result.returncode != 0 and 'Invalid release selection' in result.stdout + result.stderr and not state['paths'], result
    print('PASS: an unknown product is refused before any request')
    binary = os.environ.get('HAARNESS_ROUTER_BIN')
    if product == 'router' and os.name == 'nt' and binary:
        state['payload'] = Path(binary).read_bytes()
        state['version'] = subprocess.check_output([binary, '--version'], text=True).split()[-1]
        result = install(env, variant)
        assert result.returncode == 0, result.stdout + result.stderr
        assert subprocess.check_output([str(installed), '--version'], text=True).strip() == f"pengby-router {state['version']}"
        assert sorted(p.name for p in folder.iterdir()) == ['haarness-router.exe', 'pengby-router.exe']
        assert f'Run {installed} to start it' in result.stdout and 'http://127.0.0.1:8080/ui' in result.stdout, result.stdout
        print('PASS: the router build installs over a previous copy, runs, and says how to start it')

if __name__ == '__main__':
    main()
