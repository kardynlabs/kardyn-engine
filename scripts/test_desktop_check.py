"""Negative cases for the desktop CLI's browser package check."""
import json
from pathlib import Path
import runpy
import tempfile
import unittest

checks = runpy.run_path(str(Path(__file__).with_name('check-desktop.py')))


class BrowserPackage(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.entries = []
        for name in (*checks['WEB_MODULES'], 'script.js'):
            path = self.root / name
            path.write_bytes(b'{"scene":{"mode":"3d"}}' if name == 'scene.json' else b'data')
            self.entries.append(dict(path=name, bytes=path.stat().st_size,
                                     sha256=checks['gate'].file_digest(path)))
        self.manifest = dict(format='kardyn-web-v1', engine_version='0.27.0',
                             entry_scene='scene.json', files=self.entries)

    def check(self, mode='3d'):
        (self.root / 'manifest.json').write_text(json.dumps(self.manifest))
        return checks['check_web'](self.root, '0.27.0', mode, ['script.js'])

    def test_scene_mode_and_module_inventory(self):
        self.assertEqual(self.check(), len(self.entries))
        with self.assertRaisesRegex(RuntimeError, 'mode'):
            self.check('2d')
        (self.root / 'animation.mjs').unlink()
        self.entries[:] = [e for e in self.entries if e['path'] != 'animation.mjs']
        with self.assertRaisesRegex(RuntimeError, 'Missing web resource'):
            self.check()

    def test_same_size_corruption_and_size_mismatch(self):
        (self.root / 'script.js').write_bytes(b'edit')
        with self.assertRaisesRegex(RuntimeError, 'digest mismatch'):
            self.check()
        (self.root / 'script.js').write_bytes(b'data')
        self.entries[-1]['bytes'] += 1
        with self.assertRaisesRegex(RuntimeError, 'digest mismatch'):
            self.check()

    def test_duplicate_and_undeclared_resource(self):
        self.entries.append(self.entries[0])
        with self.assertRaisesRegex(RuntimeError, 'differs'):
            self.check()
        self.entries.pop()
        (self.root / 'extra').write_bytes(b'x')
        with self.assertRaisesRegex(RuntimeError, 'differs'):
            self.check()

    def test_manifest_identity(self):
        for key in ['format', 'entry_scene', 'engine_version']:
            original = self.manifest[key]
            self.manifest[key] = 'invalid'
            with self.assertRaises(RuntimeError):
                self.check()
            self.manifest[key] = original


if __name__ == '__main__':
    unittest.main()
