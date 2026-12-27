"""Exercise a native CLI from a temporary game workspace, independent of the source checkout."""
import argparse
import json
import os
import platform
import importlib.util
import shutil
import tempfile
from pathlib import Path


spec = importlib.util.spec_from_file_location("upgrade_check", Path(__file__).with_name("check-upgrade.py"))
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)


WEB_MODULES = (
    'scene.json', 'kardyn.js', 'index.html', 'webgpu.mjs', 'physics.mjs',
    'animation.mjs', 'gameplay.mjs', 'net.mjs', 'ui_audio_input.mjs', 'audio_stream.mjs',
)


def check_web(folder, version, mode, required_assets):
    manifest = json.loads((folder / 'manifest.json').read_bytes())
    if manifest['format'] != 'kardyn-web-v1':
        raise RuntimeError('Unexpected web manifest format')
    if manifest['engine_version'] != version or manifest['entry_scene'] != 'scene.json':
        raise RuntimeError('Wrong web runtime version or entry scene')
    actual = {file.relative_to(folder).as_posix(): file
              for file in folder.rglob('*') if file.is_file()}
    actual.pop('manifest.json')
    entries = manifest['files']
    if len(entries) != len(actual) or {entry['path'] for entry in entries} != set(actual):
        raise RuntimeError('Web manifest differs from packaged resources')
    for path in (*WEB_MODULES, *required_assets):
        if path not in actual or not actual[path].stat().st_size:
            raise RuntimeError(f'Missing web resource: {path}')
    for entry in entries:
        asset = actual[entry['path']]
        if (asset.stat().st_size != entry['bytes'] or
                gate.file_digest(asset) != entry['sha256']):
            raise RuntimeError(f'Web resource digest mismatch: {asset.name}')
    if json.loads(actual['scene.json'].read_bytes())['scene']['mode'] != mode:
        raise RuntimeError('Wrong scene mode')
    return len(entries)


def export_web(cli, project, workspace, env, version, mode, required_assets):
    gate.run(cli, 'validate', project, '--target', 'web', cwd=workspace, env=env)
    web = workspace / ('Browser export ' + mode)
    gate.run(cli, 'export', '--web', project, '--out', web, cwd=workspace, env=env)
    relocated = workspace / ('Browser moved ' + mode)
    web.rename(relocated)
    return check_web(relocated, version, mode, required_assets)


def verify(cli, version):
    run = gate.run
    with tempfile.TemporaryDirectory(prefix="Kardyn desktop ") as area:
        root = Path(area)
        env = gate.isolated_env(root)
        workspace = root / 'Games Δ'
        workspace.mkdir()
        current = run(cli, '--version', cwd=root, env=env).strip()
        if current != 'kardyn ' + version:
            raise RuntimeError(current)
        report = dict(version=current, os=platform.system(), arch=platform.machine(),
                      binary_sha256=gate.file_digest(cli), projects=[])
        animated = workspace / 'Animated arm'
        source = Path(__file__).resolve().parents[1] / 'examples' / 'animated-3d'
        shutil.copytree(source, animated)
        original_scene = gate.snapshot_tree(animated)
        report['web'] = {'animated-3d': export_web(
            cli, animated, workspace, env, version, '3d',
            ('assets/script.js', 'assets/assets/robot_arm.gltf', 'assets/assets/robot_arm.bin',
             'assets/assets/cad_pedestal.glb', 'assets/assets/chime.wav'),
        )}
        gate.require_unchanged(animated, original_scene, 'Animated browser export')
        projects = [('signal-drift', gate.check_signal_drift), ('third-person-3d', gate.check_beacon)]
        for name, check in projects:
            project = workspace / name
            run(cli, 'init', project, '--template', name, cwd=root, env=env)
            marker = project / 'kardyn.project'
            original = marker.read_bytes()
            run(cli, 'upgrade', project, '--apply', cwd=root, env=env)
            if original != marker.with_suffix('.project.bak').read_bytes():
                raise RuntimeError('Project backup mismatch')
            snapshot = gate.snapshot_tree(project)
            run(cli, 'validate', project, '--target', 'desktop', cwd=root, env=env)
            check(cli, project, env)
            if name == 'signal-drift':
                report['web'][name] = export_web(
                    cli, project, workspace, env, version, '2d',
                    ('assets/title.js', 'assets/shared.js', 'assets/arena.json', 'assets/summary.json'),
                )
                gate.require_unchanged(project, snapshot, 'Browser export')
            output = root / 'native build'
            run(cli, 'export', '--native', 'scene.toml', '--name', 'trial', '--out', output, cwd=project, env=env)
            gate.require_unchanged(project, snapshot, 'Native export')
            moved = workspace / ('Moved ' + name)
            output.rename(moved)
            hidden = project.with_name('Source offline')
            project.rename(hidden)
            try:
                binary = moved / ('trial.exe' if os.name == 'nt' else 'trial')
                before = gate.snapshot_tree(moved)
                for _ in range(2):
                    run(binary, '--headless', '--ticks', '120', cwd=root, env=env)
                gate.require_unchanged(moved, before, 'Standalone launches')
                if project.exists():
                    raise RuntimeError('Export wrote to the original project directory')
            finally:
                hidden.rename(project)
            gate.require_unchanged(project, snapshot, 'Standalone launches')
            report['projects'].append({
                'name': name,
                'started_twice': True,
                'ticks_per_launch': 120,
                'exported_sha256': gate.file_digest(binary),
            })
        print(json.dumps(report, indent=2))


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--cli', required=True, type=Path)
    parser.add_argument('--version', required=True)
    args = parser.parse_args()
    verify(args.cli.resolve(strict=True), args.version)
