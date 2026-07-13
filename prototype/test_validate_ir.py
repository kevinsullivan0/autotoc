import unittest

from validate_ir import REQUIRED_TOP_LEVEL, validate


class IrValidationTests(unittest.TestCase):
    def minimal_ir(self):
        data = {key: [] for key in REQUIRED_TOP_LEVEL}
        data.update({
            "schema_version": "autotoc-ir-v1", "pdf": "x.pdf", "pages": [1, 1],
            "line_count": 0, "policy": "publisher", "policy_options": {},
            "page_roles": {}, "page_templates": {}, "performance": {},
        })
        return data

    def test_minimal_ir_is_valid(self):
        self.assertEqual(validate(self.minimal_ir()), [])

    def test_unknown_word_link_is_rejected(self):
        data = self.minimal_ir()
        data["raw_candidates"] = [{
            "line_id": "l1", "source_word_ids": ["missing"], "source_line_ids": ["l1"],
            "x0": 0, "x1": 1, "top": 0, "bottom": 1, "level": 1,
            "confidence": 0.8, "text": "Heading", "page": 1,
        }]
        self.assertTrue(any("unknown source_word_id" in error for error in validate(data)))


if __name__ == "__main__":
    unittest.main()
