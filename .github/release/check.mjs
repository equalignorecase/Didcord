// Offline release smoke; never invokes semantic-release publishing or Apple services.
import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { delimiter, join } from 'node:path';
import { execFileSync, spawnSync } from 'node:child_process';
import { load } from 'js-yaml';
import { analyzeCommits } from '@semantic-release/commit-analyzer';
import { generateNotes } from '@semantic-release/release-notes-generator';
import getLastRelease from './node_modules/semantic-release/lib/get-last-release.js';
import { generateReleaseNotes } from './notes.mjs';

const logger = { log() {} };
for (const [message, expected] of [
  ['fix(ui): fix scrolling', 'patch'], ['feat(ui): add search', 'minor'],
  ['feat!: change storage format', 'major'], ['docs: update guide', null],
]) {
  assert.equal(await analyzeCommits({ preset: 'conventionalcommits' }, {
    cwd: process.cwd(), logger, commits: [{ message, hash: 'abcdef1' }],
  }), expected);
}
assert.equal(getLastRelease({
  branch: { type: 'release', tags: [
    { version: '1.1.0-nightly.20260913.9', gitTag: 'v1.1.0-nightly.20260913.9', channels: [null] },
    { version: '1.0.0', gitTag: 'v1.0.0', channels: [null] },
  ] }, options: { tagFormat: 'v${version}' },
}).version, '1.0.0');
const notes = await generateNotes({ preset: 'conventionalcommits' }, {
  cwd: process.cwd(), logger, options: { repositoryUrl: 'https://github.com/example/didcord' },
  commits: [{ message: 'fix(ui): fix scrolling', hash: 'abcdef1' }],
  lastRelease: { gitTag: 'v1.0.0' }, nextRelease: { version: '1.0.1', gitTag: 'v1.0.1' },
});
assert(notes.includes('fix scrolling'));

// Keep nightly filtering independent of the checkout's tags and upstream history.
const checkout = process.cwd();
const fixture = mkdtempSync(join(tmpdir(), 'didcord-release-notes-'));
try {
  process.chdir(fixture);
  const git = (...args) => execFileSync('git', args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] }).trim();
  git('init', '--quiet');
  const commit = message => {
    git('-c', 'user.name=Fixture Author', '-c', 'user.email=fixture@example.invalid', '-c', 'commit.gpgsign=false', 'commit', '--quiet', '--allow-empty', '-m', message);
    return git('rev-parse', 'HEAD');
  };
  const audioHash = commit('feat(audio): bundle notification sounds (#140)');
  git('tag', 'v1.0.0');
  const permissionsHash = commit('feat(ui): add category and channel permission settings (#149)');
  git('tag', 'v1.0.0-nightly.10.1');
  const releaseNotesContext = {
    cwd: process.cwd(), logger, options: { repositoryUrl: 'https://github.com/equalignorecase/Didcord' },
    commits: [
      { hash: permissionsHash, author: { name: 'Release Note Author', email: 'release-note-author@example.invalid' }, message: 'feat(ui): add category and channel permission settings (#149)' },
      { hash: audioHash, author: { name: 'Audio Note Author', email: 'audio-note-author@example.invalid' }, message: 'feat(audio): bundle notification sounds (#140)' },
    ],
    lastRelease: { gitTag: 'v1.0.0' },
    nextRelease: { version: '1.0.0', gitHead: 'v1.0.0-nightly.10.1' },
  };
  const prodNotes = await generateReleaseNotes('production', { preset: 'conventionalcommits' }, releaseNotesContext);
  assert(prodNotes.includes('category and channel permission settings'));
  assert(prodNotes.includes('notification sounds'));
  assert(prodNotes.includes('by Release Note Author'));
  assert(prodNotes.includes('[#149](https://github.com/equalignorecase/Didcord/pull/149)'));
  assert(prodNotes.includes('## New Contributors'));
  assert(prodNotes.indexOf('## New Contributors') > prodNotes.indexOf('notification sounds'));
  assert(prodNotes.includes('Release Note Author made their first contribution'));

  const nightlyNotes = await generateReleaseNotes('nightly', { preset: 'conventionalcommits' }, releaseNotesContext);
  assert(nightlyNotes.includes('category and channel permission settings'));
  assert(!nightlyNotes.includes('notification sounds'));
} finally {
  process.chdir(checkout);
  rmSync(fixture, { recursive: true, force: true });
}

const workflow = load(readFileSync('.github/workflows/release.yml', 'utf8'));
assert.deepEqual(Object.keys(workflow.on), ['schedule', 'workflow_dispatch']);
assert(workflow.jobs.build.strategy.matrix.os.includes('windows-11-arm'));
for (const job of Object.values(workflow.jobs)) {
  for (const step of job.steps ?? []) {
    if (step.run && step.shell !== 'pwsh') execFileSync('bash', ['-n'], { input: step.run });
  }
}
execFileSync('bash', ['-n', 'packaging/macos/sign-release.sh']);
execFileSync('bash', ['-n', 'packaging/macos/create-dmg.sh']);
execFileSync('bash', ['packaging/macos/test_sign_release.sh'], { stdio: 'inherit' });

const publishFixture = mkdtempSync(join(tmpdir(), 'didcord-nightly-publish-'));
try {
  const target = join(publishFixture, 'target');
  mkdirSync(target);
  mkdirSync(join(publishFixture, 'release-assets'));
  const plan = {
    channel: 'nightly', stableVersion: '1.2.3', version: '1.2.3-nightly.1.1',
    gitHead: 'abcdef1', gitTag: 'v1.2.3-nightly.1.1', notes: 'Synthetic release notes.',
  };
  const publish = channel => {
    writeFileSync(join(target, 'release-plan.json'), JSON.stringify({ ...plan, channel }));
    return spawnSync(process.execPath, [join(checkout, '.github/release/release.mjs'), 'publish'], {
      cwd: publishFixture, encoding: 'utf8', env: {
        ...process.env, PATH: [publishFixture, process.env.PATH].join(delimiter),
        RELEASE_CHANNEL: channel, GITHUB_REF_NAME: 'main', HOMEBREW_TAP_TOKEN: '',
      },
    });
  };
  writeFileSync(join(publishFixture, 'gh'), `#!/bin/sh
case "$1 $2" in
  "release view") exit 1 ;;
  "release create"|"release edit") echo "$1 $2" >> gh.log ;;
  *) exit 99 ;;
esac
`, { mode: 0o700 });

  const nightly = publish('nightly');
  assert.equal(nightly.status, 0, nightly.stderr);
  assert.equal(readFileSync(join(publishFixture, 'gh.log'), 'utf8'), 'release create\nrelease edit\n');

  const production = publish('production');
  assert.equal(production.status, 1, production.stderr);
  assert.match(production.stderr, /HOMEBREW_TAP_TOKEN is required/);
} finally {
  rmSync(publishFixture, { recursive: true, force: true });
}

execFileSync(process.env.PYTHON || 'python3', ['-c', `
import glob, os, pathlib, shutil, subprocess, tempfile, tomllib
root = pathlib.Path.cwd()
manifest = tomllib.loads((root / 'Cargo.toml').read_text())
with tempfile.TemporaryDirectory() as directory:
    fixture = pathlib.Path(directory)
    paths = ['Cargo.toml', 'Cargo.lock', 'fuzz/Cargo.lock', 'packaging/macos/Info.plist']
    for member in manifest['workspace']['members']:
        paths.extend(glob.glob(member + '/Cargo.toml'))
    for path in paths:
        (fixture / path).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(root / path, fixture / path)
    os.chdir(fixture)
    for version in ['1.2.3-nightly.20260913.9', '1.2.3']:
        subprocess.run([os.sys.executable, str(root / '.github/release/version.py'), version], check=True)
        assert tomllib.loads(pathlib.Path('Cargo.toml').read_text())['workspace']['package']['version'] == version
        for lock in ['Cargo.lock', 'fuzz/Cargo.lock']:
            packages = tomllib.loads(pathlib.Path(lock).read_text())['package']
            original = tomllib.loads((root / lock).read_text())['package']
            assert [p for p in packages if 'source' in p] == [p for p in original if 'source' in p]
            assert next(p['version'] for p in packages if p['name'] == 'model' and 'source' not in p) == version
    import plistlib
    assert plistlib.loads(pathlib.Path('packaging/macos/Info.plist').read_bytes())['CFBundleShortVersionString'] == '1.2.3'
`], { stdio: 'inherit' });
console.log('Release smoke passed: semantic bumps/notes, nightly isolation, manifest/lock versions, YAML and shell syntax.');
