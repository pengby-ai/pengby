#!/usr/bin/env python3
"""Exercise publication against separate operator and public HTTP servers, and collect's record of Pengby Router and
Pengby Model Runner."""
import argparse
import hashlib
import http.server
import importlib.util
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location('release', Path(__file__).with_name('release.py'))
release = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release)
PAYLOAD = b'public release payload'
# Each program that ships beside the CLI from a repository of its own.
COMPANIONS = {'router': 'Pengby Router', 'runner': 'Pengby Model Runner'}


class PublicationTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.public_requests = []
        self.operator_gets = []
        self.operator_posts = []
        self.public_status = 200
        self.public_payload = PAYLOAD
        self.current = None
        owner = self

        class Public(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args): pass
            def do_GET(self):
                owner.public_requests.append((self.path, self.headers.get('x-haarness-internal-token')))
                self.send_response(owner.public_status)
                self.end_headers()
                self.wfile.write(owner.public_payload)

        class Operator(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args): pass
            def do_POST(self):
                self.rfile.read(int(self.headers['content-length']))
                owner.operator_posts.append(self.path)
                if self.path.startswith('/internal/releases/artifacts?'):
                    value = {'id': 'artifact-id'}
                else:
                    value = {'id': 'release-id', 'release': {'manifest': {'products': {'cli': {'artifacts': [{
                        'id': 'artifact-id', 'file': 'pengby', 'url': owner.artifact_url,
                        'size': len(PAYLOAD), 'digest': {'sha256': hashlib.sha256(PAYLOAD).hexdigest()},
                    }]}}}}}
                self.send_response(200)
                self.end_headers()
                self.wfile.write(json.dumps(value).encode())
            def do_GET(self):
                owner.operator_gets.append(self.path)
                # The channel's current release, which files without a CLI may only join.
                if self.path.startswith('/api/v1/releases?'):
                    self.send_response(200 if owner.current else 404)
                    self.end_headers()
                    self.wfile.write(json.dumps({'manifest': owner.current} if owner.current else {'code': 'not_found'}).encode())
                    return
                # The old implementation incorrectly succeeds against this copy.
                self.send_response(200)
                self.end_headers()
                self.wfile.write(PAYLOAD)

        def start(handler):
            server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), handler)
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            def stop():
                server.shutdown()
                server.server_close()
                thread.join()
            self.addCleanup(stop)
            return f'http://127.0.0.1:{server.server_port}'

        public = start(Public)
        operator = start(Operator)
        self.artifact_url = public + '/download/pengby?signature=abc%2Bdef'
        (self.root / 'pengby').write_bytes(PAYLOAD)
        index = {'version': '1.0.0', 'sourceRevision': 'a' * 40, 'releasedAt': '2026-10-02T00:00:00Z', 'artifacts': [{
            'file': 'pengby', 'product': 'cli', 'kind': 'binary', 'os': 'macos', 'arch': 'arm64',
            'size': len(PAYLOAD), 'sha256': hashlib.sha256(PAYLOAD).hexdigest(),
        }, *(self.companion(product, self.root, 'macos', 'arm64', 'b' * 40) for product in COMPANIONS)]}
        (self.root / 'index.json').write_text(json.dumps(index))
        self.args = argparse.Namespace(index=[str(self.root / 'index.json')], url=operator,
            channel='preview', allow_dirty=False, allow_unsigned=False, allow_unsigned_windows=False, notes_url=None,
            receipt=str(self.root / 'receipt.json'), without_router=False, without_runner=False)
        env = patch.dict(os.environ, HAARNESS_RELEASE_TOKEN='test-operator-secret')
        env.start()
        self.addCleanup(env.stop)

    def companion(self, product, folder, os_name, arch, revision):
        # A router or runner build in `folder`, and its artifact as collect records it.
        file = f'pengby-{product}-{os_name}-{arch}'
        (folder / file).write_bytes(product.encode())
        return {'file': file, 'product': product, 'kind': 'binary', 'os': os_name, 'arch': arch, 'size': len(product),
                'sha256': hashlib.sha256(product.encode()).hexdigest(), 'sourceRevision': revision}

    def test_downloads_exact_public_url_without_operator_credentials(self):
        release.publish(self.args)
        self.assertEqual(self.public_requests, [('/download/pengby?signature=abc%2Bdef', None)])
        self.assertEqual(self.operator_gets, [])

    def test_broken_public_url_fails_despite_working_operator_copy(self):
        self.public_status = 404
        with self.assertRaisesRegex(RuntimeError, 'Public download failed: 404'):
            release.publish(self.args)
        self.assertEqual(self.operator_gets, [])
        self.assertEqual(json.loads(Path(self.args.receipt).read_text())['id'], 'release-id')

    def test_corrupt_public_download_fails(self):
        self.public_payload = b'corrupted payload'
        with self.assertRaisesRegex(ValueError, 'integrity failure'):
            release.publish(self.args)

    def test_rejects_insecure_remote_origin(self):
        self.artifact_url = 'http://example.com/download'
        with self.assertRaisesRegex(ValueError, 'HTTPS'):
            release.publish(self.args)
        self.assertEqual(self.operator_gets, [])

    def desktop(self, **fields):
        # A Mac Desktop package beside the CLI, the router and the runner (its bytes are the CLI's file here).
        index = json.loads((self.root / 'index.json').read_text())
        index['artifacts'].append({**index['artifacts'][0], 'product': 'desktop', 'kind': 'dmg', **fields})
        (self.root / 'index.json').write_text(json.dumps(index))

    def test_publisher_off_mac_refuses_mac_desktop_without_gatekeeper_record(self):
        self.desktop()
        with patch.object(release.platform, 'system', return_value='Linux'):
            with self.assertRaisesRegex(ValueError, 'no Gatekeeper record'):
                release.publish(self.args)
        self.assertEqual(self.operator_posts, [])

    def test_publisher_off_mac_accepts_collect_record(self):
        self.desktop(gatekeeper={'signer': 'Developer ID Application: Test (TEAM)', 'source': 'Notarized Developer ID'})
        with patch.object(release.platform, 'system', return_value='Linux'):
            release.publish(self.args)
        self.assertEqual(len(self.operator_posts), 5)

    def test_mac_publisher_checks_uploaded_bytes_despite_record(self):
        self.desktop(gatekeeper={'signer': 'Developer ID Application: Test (TEAM)', 'source': 'Notarized Developer ID'})
        with patch.object(release.platform, 'system', return_value='Darwin'), \
                patch.object(release, 'gatekeeper', side_effect=ValueError('Gatekeeper rejects it')) as check:
            with self.assertRaisesRegex(ValueError, 'Gatekeeper rejects it'):
                release.publish(self.args)
        check.assert_called_once_with(self.root / 'pengby')
        self.assertEqual(self.operator_posts, [])

    def index(self, keep):
        # The index with only the artifacts of the products `keep` accepts.
        index = json.loads(self.whole)
        index['artifacts'] = [a for a in index['artifacts'] if keep(a['product'])]
        (self.root / 'index.json').write_text(json.dumps(index))

    def test_refuses_a_cli_without_its_router_or_runner(self):
        self.whole = (self.root / 'index.json').read_text()
        for product, title in COMPANIONS.items():
            with self.subTest(product):
                self.operator_posts.clear()
                self.index(lambda p: p != product)
                with self.assertRaisesRegex(ValueError, f'No {title} for macos-arm64: collect --{product}-binary'):
                    release.publish(self.args)
                self.assertEqual(self.operator_posts, [])
                # Only its own flag lets it through.
                setattr(self.args, f'without_{product}', True)
                release.publish(self.args)
                self.assertEqual(len(self.operator_posts), 3)
                setattr(self.args, f'without_{product}', False)

    def test_files_without_a_cli_only_join_the_current_release_of_their_commit(self):
        # Router-only and runner-only indexes, as collect --router-only and --runner-only write them, and one of both.
        self.whole = (self.root / 'index.json').read_text()
        for products in (['router'], ['runner'], ['router', 'runner']):
            with self.subTest(products):
                self.operator_posts.clear()
                self.index(lambda p: p in products)
                for current in (None, {'version': '0.9.0', 'source_revision': 'a' * 40}, {'version': '1.0.0', 'source_revision': 'c' * 40}):
                    self.current, self.operator_gets = current, []
                    with self.assertRaisesRegex(ValueError, "carry no CLI, so they can only join the preview channel's current release of 1.0.0"):
                        release.publish(self.args)
                    self.assertEqual(self.operator_gets, ['/api/v1/releases?channel=preview'])
                self.assertEqual(self.operator_posts, [])
                self.current = {'version': '1.0.0', 'source_revision': 'a' * 40}
                release.publish(self.args)
                self.assertEqual(self.operator_posts[:-1], [p for p in self.operator_posts if p.startswith('/internal/releases/artifacts?product=')])
                self.assertEqual(len(self.operator_posts), len(products) + 1)

    def test_refuses_router_or_runner_builds_without_one_commit(self):
        second = self.root / 'linux'
        second.mkdir()
        self.args.index = [str(self.root / 'index.json'), str(second / 'index.json')]
        index = json.loads((self.root / 'index.json').read_text())
        for product in COMPANIONS:
            for revision in ('c' * 40, None):
                with self.subTest(product, revision=revision):
                    artifact = self.companion(product, second, 'linux', 'x64', revision)
                    (second / 'index.json').write_text(json.dumps({**index, 'artifacts': [artifact]}))
                    with self.assertRaisesRegex(ValueError, f'one {product} commit'):
                        release.publish(self.args)
        self.assertEqual(self.operator_posts, [])

    def test_stable_refuses_unsigned_mac_desktop(self):
        self.args.channel, self.args.allow_unsigned = 'stable', True
        with self.assertRaisesRegex(ValueError, 'Stable never ships'):
            release.publish(self.args)
        self.assertEqual(self.operator_posts, [])


def git(cwd, *args):
    return subprocess.run(['git', '-c', 'user.name=Test', '-c', 'user.email=test@example.invalid', *args], cwd=cwd,
                          check=True, capture_output=True, text=True).stdout.strip()


def executable(path, output):
    path.write_text(f'#!/bin/sh\nprintf "{output}\\n"\n')
    path.chmod(0o755)
    return path


class RouterCollectTest(unittest.TestCase):
    """collect puts Pengby Router in the platform's index with its own commit, at the release's version."""
    product, other = 'router', 'runner'

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        # A release checkout and checkouts of the router and the runner, so the test reads none of the real ones.
        repo = self.repo = self.root / 'pengby'
        (repo / 'apps/desktop').mkdir(parents=True)
        (repo / 'apps/desktop/package.json').write_text('{"version": "1.0.0"}')
        git(repo, 'init', '-q'); git(repo, 'add', '.'); git(repo, 'commit', '-qm', 'release')
        self.revision = git(repo, 'rev-parse', 'HEAD')
        root = patch.object(release, 'ROOT', repo)
        root.start()
        self.addCleanup(root.stop)
        companions, self.revisions = {}, {}
        for product in COMPANIONS:
            source = self.root / f'pengby-{product}'
            source.mkdir()
            self.cargo(product, '1.0.0')
            git(source, 'init', '-q'); git(source, 'add', '.'); git(source, 'commit', '-qm', product)
            self.revisions[product] = git(source, 'rev-parse', 'HEAD')
            companions.update({f'{product}_source': str(source), f'{product}_only': False, f'{product}_binary': None})
        packages = self.root / 'packages'
        packages.mkdir()
        (packages / 'Pengby-1.0.0-linux-x86_64.AppImage').write_bytes(b'appimage')
        self.args = argparse.Namespace(
            binary=str(executable(self.root / 'cli-build', 'pengby 1.0.0')), out=str(self.root / 'out'), allow_dirty=False,
            os='linux', arch='x64', version=None, desktop_dir=str(packages), authenticode=None, **companions)
        self.source = self.root / f'pengby-{self.product}'
        self.build = self.with_binary(self.product)

    def cargo(self, product, version):
        (self.root / f'pengby-{product}/Cargo.toml').write_text(
            f'[workspace]\nmembers = []\n\n[workspace.package]\nversion = "{version}"\n'
            'edition = "2024"\n\n[workspace.dependencies]\nversion_check = "1.0"\n')

    def with_binary(self, product, version='1.0.0'):
        build = executable(self.root / f'{product}-build', f'pengby-{product} {version}')
        setattr(self.args, f'{product}_binary', str(build))
        return build

    def collect(self):
        release.collect(self.args)
        return json.loads((self.root / 'out/index-linux-x64.json').read_text())

    def test_records_it_beside_cli_and_desktop(self):
        index = self.collect()
        self.assertEqual((index['version'], index['sourceRevision'], index['dirty']), ('1.0.0', self.revision, False))
        self.assertEqual([(a['product'], a['file']) for a in index['artifacts']],
                         [('cli', 'pengby-linux-x64'), ('desktop', 'Pengby-1.0.0-linux-x64.AppImage'),
                          (self.product, f'pengby-{self.product}-linux-x64')])
        artifact = index['artifacts'][-1]
        self.assertEqual((artifact['kind'], artifact['os'], artifact['arch'], artifact['sourceRevision']),
                         ('binary', 'linux', 'x64', self.revisions[self.product]))
        self.assertEqual(artifact['sha256'], hashlib.sha256(self.build.read_bytes()).hexdigest())

    def test_one_that_runs_here_must_report_the_release_version(self):
        self.with_binary(self.product, '0.9.0')
        with self.assertRaisesRegex(ValueError, f'The {self.product} binary reports version 0.9.0'):
            self.collect()
        # A cross build is not run; its checkout's version still counts.
        self.args.version = '1.0.0'
        self.collect()

    def test_refuses_a_checkout_of_another_version(self):
        self.cargo(self.product, '0.9.0')
        git(self.source, 'commit', '-qam', 'older')
        self.args.version = '1.0.0'
        with self.assertRaisesRegex(ValueError, 'is version 0.9.0, not 1.0.0'):
            self.collect()

    def test_refuses_a_dirty_checkout_unless_local_proof(self):
        cargo = self.source / 'Cargo.toml'
        cargo.write_text(cargo.read_text() + '# edited\n')
        with self.assertRaisesRegex(ValueError, f'Commit the {self.product} sources'):
            self.collect()
        self.args.allow_dirty = True
        self.assertTrue(self.collect()['dirty'])

    def test_an_index_of_it_alone_adds_it_to_a_published_release(self):
        setattr(self.args, f'{self.product}_only', True)
        self.args.binary, self.args.desktop_dir = str(self.root / 'no-cli'), str(self.root / 'nowhere')
        index = self.collect()
        self.assertEqual([a['file'] for a in index['artifacts']], [f'pengby-{self.product}-linux-x64'])
        self.assertEqual((index['version'], index['sourceRevision']), ('1.0.0', self.revision))
        # The other one is not dropped silently, and joins when asked for.
        self.with_binary(self.other)
        with self.assertRaisesRegex(ValueError, f'add --{self.other}-only'):
            self.collect()
        setattr(self.args, f'{self.other}_only', True)
        self.assertEqual([a['product'] for a in self.collect()['artifacts']], ['router', 'runner'])
        setattr(self.args, f'{self.product}_binary', None)
        with self.assertRaisesRegex(ValueError, f'--{self.product}-only collects the --{self.product}-binary'):
            self.collect()

    def test_on_windows_it_carries_its_signature_record(self):
        self.args.os, self.args.version = 'windows', '1.0.0'
        (Path(self.args.desktop_dir) / 'Pengby-1.0.0-win-x64.exe').write_bytes(b'setup')
        record = {'publicTrust': True, 'files': {hashlib.sha256(self.build.read_bytes()).hexdigest():
                                                  {'signer': 'Pengby', 'programs': [{}]}}}
        (self.root / 'record.json').write_text(json.dumps(record))
        self.args.authenticode = str(self.root / 'record.json')
        release.collect(self.args)
        index = json.loads((self.root / 'out/index-windows-x64.json').read_text())
        artifact = next(a for a in index['artifacts'] if a['product'] == self.product)
        self.assertEqual(artifact['file'], f'pengby-{self.product}-windows-x64.exe')
        self.assertEqual(artifact['authenticode'], {'signer': 'Pengby', 'publicTrust': True, 'programs': 1})


class RunnerCollectTest(RouterCollectTest):
    """The same for Pengby Model Runner, and both through the command line itself."""
    product, other = 'runner', 'router'

    def command(self, *flags):
        # release.py as a release runs it, in the test's own checkout: its defaults find the checkouts beside it.
        script = self.repo / 'scripts/release.py'
        script.parent.mkdir(exist_ok=True)
        shutil.copy2(Path(__file__).with_name('release.py'), script)
        out = self.root / 'command-out'
        done = subprocess.run([sys.executable, str(script), 'collect', '--os', 'linux', '--arch', 'x64', '--out', str(out), *flags],
                              capture_output=True, text=True)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(done.stdout.strip(), str((out / 'index-linux-x64.json').resolve()))
        index = json.loads((out / 'index-linux-x64.json').read_text())
        self.assertEqual((index['version'], index['sourceRevision'], index['dirty']), ('1.0.0', self.revision, False))
        for a in index['artifacts']:
            data = (out / a['file']).read_bytes()
            self.assertEqual((a['os'], a['arch'], a['size'], a['sha256']), ('linux', 'x64', len(data), hashlib.sha256(data).hexdigest()))
        return [(a['product'], a['kind'], a['file'], a.get('sourceRevision')) for a in index['artifacts']]

    def test_command_line_collects_the_runner_alone_or_in_a_whole_release(self):
        runner = ('runner', 'binary', 'pengby-runner-linux-x64', self.revisions['runner'])
        self.assertEqual(self.command('--runner-only', '--runner-binary', str(self.build)), [runner])
        whole = self.command('--binary', self.args.binary, '--desktop-dir', self.args.desktop_dir,
                             '--router-binary', str(self.with_binary('router')), '--router-source', self.args.router_source,
                             '--runner-binary', str(self.build), '--runner-source', self.args.runner_source)
        self.assertEqual(whole, [('cli', 'binary', 'pengby-linux-x64', None), ('desktop', 'AppImage', 'Pengby-1.0.0-linux-x64.AppImage', None),
                                 ('router', 'binary', 'pengby-router-linux-x64', self.revisions['router']), runner])


@unittest.skipUnless(platform.system() == 'Darwin', 'codesign and Gatekeeper are macOS-only')
class GatekeeperTest(unittest.TestCase):
    def test_rejects_ad_hoc_signed_app(self):
        # How 0.1.1 and 0.1.2 shipped: a browser download of it was "damaged" and went to the Trash.
        with tempfile.TemporaryDirectory() as d:
            app = Path(d) / 'Pengby.app'
            (app / 'Contents/MacOS').mkdir(parents=True)
            (app / 'Contents/Info.plist').write_text('<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict>'
                '<key>CFBundleExecutable</key><string>Pengby</string>'
                '<key>CFBundleIdentifier</key><string>dev.haarness.test</string></dict></plist>')
            (app / 'Contents/MacOS/Pengby').write_bytes(Path('/usr/bin/true').read_bytes())
            (app / 'Contents/MacOS/Pengby').chmod(0o755)
            subprocess.run(['codesign', '--force', '--sign', '-', str(app)], check=True, capture_output=True)
            package = Path(d) / 'Pengby-1.0.0-mac-arm64.zip'
            subprocess.run(['ditto', '-c', '-k', '--keepParent', str(app), str(package)], check=True)
            with self.assertRaisesRegex(ValueError, 'signed ad-hoc, not with a Developer ID'):
                release.gatekeeper(package)


if __name__ == '__main__':
    unittest.main()
