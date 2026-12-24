import unittest

from review_ir import apply_decisions, format_tree


class ReviewIrTests(unittest.TestCase):
    def test_tree_preview_indents_levels(self):
        text = format_tree(
            [
                {"text": "Main", "page": 1, "level": 1, "confidence_tier": "high"},
                {"text": "Child", "page": 2, "level": 2, "confidence_tier": "low"},
            ]
        )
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
        result = apply_decisions(
            data, {"a": {"action": "drop"}, "b": {"action": "keep", "level": 2}}
        )
        self.assertEqual([item["line_id"] for item in result["candidates"]], ["b"])
        self.assertEqual(result["raw_candidates"][0]["level"], 2)
        self.assertEqual(result["candidates"][0]["level"], 2)

    def test_review_cleans_dropped_source_blocks_and_preserves_policy(self):
        source = {
            "line_id": "a",
            "text": "New",
            "page": 1,
            "source_line_ids": ["x", "y"],
        }
        data = {
            "raw_candidates": [
                source,
                {**source, "line_id": "b", "source_line_ids": ["z"]},
            ],
            "candidates": [dict(source)],
            "multiline_blocks": [{"source_line_ids": ["x", "y"]}],
        }
        corrected = apply_decisions(data, {"a": {"action": "drop"}, "b": {"level": 1}})
        self.assertEqual(corrected["multiline_blocks"], [])
        self.assertEqual(corrected["candidates"], [])
        self.assertEqual(corrected["raw_candidates"][0]["level"], 1)
        for bad in (True, 0, -1, 1.5, 256):
            with self.assertRaises(ValueError):
                apply_decisions(corrected, {"b": {"level": bad}})

    def test_ambiguous_nesting_and_title_correction(self):
        row = {
            "line_id": "x",
            "text": "Hel1o",
            "page": 1,
            "level": 3,
            "confidence_tier": "high",
            "hierarchy_alternatives": [2, 3],
            "hierarchy_confidence": 0.6,
        }
        data = {"raw_candidates": [row], "candidates": [dict(row)]}
        self.assertIn("[check level]", format_tree(data["candidates"]))
        for key, correction in [
            ("x", {"title": "a\nb"}),
            ("x", {"title": "hello", "propagate": "style"}),
            ("x", {"title": ""}),
            ("missing", {"action": "drop"}),
        ]:
            with self.assertRaises(ValueError):
                apply_decisions(data, {key: correction})
        result = apply_decisions(data, {"x": {"title": "Hello!", "level": 2}})
        self.assertNotIn("[check level]", format_tree(result["candidates"]))
        for field in ["raw_candidates", "candidates"]:
            item = result[field][0]
            self.assertEqual(item["text"], "Hello!")
            self.assertEqual(item["char_count"], 6)
            self.assertEqual(item["hierarchy_alternatives"], [2])
            self.assertEqual(item["hierarchy_confidence"], 1.0)

    def test_explicit_style_and_geometry_propagation(self):
        candidates = [
            {
                "line_id": "a",
                "text": "One",
                "page": 1,
                "level": 1,
                "style_key": "Bold|14",
                "role": "heading",
                "column_id": 0,
                "x0": 50,
            },
            {
                "line_id": "b",
                "text": "Two",
                "page": 2,
                "level": 1,
                "style_key": "Bold|14",
                "role": "heading",
                "column_id": 0,
                "x0": 52,
            },
            {
                "line_id": "c",
                "text": "Caption",
                "page": 2,
                "level": 1,
                "style_key": "Bold|14",
                "role": "detail",
                "column_id": 0,
                "x0": 52,
            },
        ]
        data = {"raw_candidates": candidates, "candidates": list(candidates)}
        result = apply_decisions(
            data,
            {"a": {"action": "keep", "level": 2, "propagate": "style_and_geometry"}},
        )
        levels = {item["line_id"]: item["level"] for item in result["raw_candidates"]}
        self.assertEqual(levels, {"a": 2, "b": 2, "c": 1})


if __name__ == "__main__":
    unittest.main()
