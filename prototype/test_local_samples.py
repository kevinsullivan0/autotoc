import json
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from local_samples import samples


class LocalSampleTests(unittest.TestCase):
    def test_manifest_is_opt_in_and_ranges_are_bounded(self):
        with TemporaryDirectory() as temp:
            path = Path(temp) / "samples.json"
            self.assertEqual(samples("broad", path), [])
            sample = {"id": "one", "pdf": "local.pdf", "pages": [3, 32]}
            path.write_text(json.dumps({"broad": [sample]}))
            self.assertEqual(samples("broad", path), [("one", path.parent / "local.pdf", 3, 32)])
            self.assertEqual(samples("backends", path), [])
            for bad in ([0, 10], [4, 3], [1, 31], [True, 10]):
                path.write_text(json.dumps({"broad": [{**sample, "pages": bad}]}))
                with self.assertRaises(ValueError):
                    samples("broad", path)
            path.write_text(json.dumps({"broad": [sample, sample]}))
            with self.assertRaises(ValueError):
                samples("broad", path)
