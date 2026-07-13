import unittest

from benchmark import aggregate, expected_entries, regressions


class BenchmarkTests(unittest.TestCase):
    def test_manifest_outline_conversion(self):
        self.assertEqual(expected_entries([[2, "Methods"]])[0].level, 2)
        entry = expected_entries([{"level": 2, "title": "Methods", "page": 7}])[0]
        self.assertEqual(entry.page, 7)

    def test_micro_aggregate(self):
        rows = [
            {"ground_truth_count": 2, "prediction_count": 2, "matched_count": 1, "f1": 0.5, "exact_page_accuracy": 1.0, "hierarchy_accuracy": 1.0, "runtime_seconds": 1.0, "peak_memory_mb": 10.0},
            {"ground_truth_count": 1, "prediction_count": 1, "matched_count": 1, "f1": 1.0, "exact_page_accuracy": 1.0, "hierarchy_accuracy": 1.0, "runtime_seconds": 2.0, "peak_memory_mb": 12.0},
        ]
        result = aggregate(rows)
        self.assertEqual(result["micro_f1"], 0.6667)
        self.assertEqual(result["max_peak_memory_mb"], 12.0)

    def test_material_regression_fails(self):
        old = {"fixtures": [{"id": "x", "precision": 1, "recall": 1, "f1": 1, "exact_page_accuracy": 1, "hierarchy_accuracy": 1}]}
        new = {"fixtures": [{"id": "x", "precision": 1, "recall": .9, "f1": .95, "exact_page_accuracy": 1, "hierarchy_accuracy": 1}]}
        self.assertEqual(len(regressions(new, old, 0.02)), 2)


if __name__ == "__main__":
    unittest.main()
