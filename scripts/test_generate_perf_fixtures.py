"""Regression checks for the synthetic PPTX fixture generator."""

import importlib.util
import tempfile
import unittest
from pathlib import Path


spec = importlib.util.spec_from_file_location(
    'generate_perf_fixtures', Path(__file__).with_name('generate-perf-fixtures.py'))
generator = importlib.util.module_from_spec(spec)
spec.loader.exec_module(generator)


class ThemeValidationTest(unittest.TestCase):
    def test_shared_notes_theme_is_rejected(self):
        parts = generator.build_parts('classroom')
        with tempfile.TemporaryDirectory() as directory:
            valid = Path(directory) / 'valid.pptx'
            generator.write_package(valid, parts)
            generator.validate(valid, 'classroom')

            rel = 'ppt/notesMasters/_rels/notesMaster1.xml.rels'
            parts[rel] = parts[rel].replace(b'../theme/theme2.xml', b'../theme/theme1.xml')
            broken = Path(directory) / 'shared-theme.pptx'
            generator.write_package(broken, parts)
            with self.assertRaisesRegex(ValueError, 'distinct matching theme parts'):
                generator.validate(broken, 'classroom')


if __name__ == '__main__':
    unittest.main()
