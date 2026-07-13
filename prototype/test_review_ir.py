import unittest

from review_ir import apply_decisions, format_tree


class ReviewIrTests(unittest.TestCase):
    def test_tree_preview_indents_levels(self):
        text = format_tree([
            {"text": "Main", "page": 1, "level": 1, "confidence_tier": "high"},
            {"text": "Child", "page": 2, "level": 2, "confidence_tier": "low"},
        ])
        self.assertIn("  Child", text)
        self.assertIn("?", text)

    def test_decisions_drop_and_relevel_without_extraction(self):
        data = {
            "raw_candidates": [
                {"line_id": "a", "text": "A", "page": 1, "level": 1},
                {"line_id": "b", "text": "B", "page": 2, "level": 1},
            ],
            "candidates": [
                {"line_id": "a", "text": "A", "page": 1, "level": 1},
                {"line_id": "b", "text": "B", "page": 2, "level": 1},
            ],
        }
        result = apply_decisions(data, {"a": {"action": "drop"}, "b": {"action": "keep", "level": 2}})
        self.assertEqual([item["line_id"] for item in result["candidates"]], ["b"])
        self.assertEqual(result["raw_candidates"][0]["level"], 2)

    def test_explicit_style_and_geometry_propagation(self):
        candidates = [
            {"line_id": "a", "text": "One", "page": 1, "level": 1, "style_key": "Bold|14", "role": "heading", "column_id": 0, "x0": 50},
            {"line_id": "b", "text": "Two", "page": 2, "level": 1, "style_key": "Bold|14", "role": "heading", "column_id": 0, "x0": 52},
            {"line_id": "c", "text": "Caption", "page": 2, "level": 1, "style_key": "Bold|14", "role": "detail", "column_id": 0, "x0": 52},
        ]
        data = {"raw_candidates": candidates, "candidates": list(candidates)}
        result = apply_decisions(data, {"a": {"action": "keep", "level": 2, "propagate": "style_and_geometry"}})
        levels = {item["line_id"]: item["level"] for item in result["raw_candidates"]}
        self.assertEqual(levels, {"a": 2, "b": 2, "c": 1})


if __name__ == "__main__":
    unittest.main()
