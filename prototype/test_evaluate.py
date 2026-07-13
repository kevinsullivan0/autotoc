import unittest

from evaluate import Entry, evaluate, normalize_title, similarity


class EvaluationTests(unittest.TestCase):
    def test_numbering_is_ignored_for_title_matching(self):
        self.assertEqual(normalize_title("IV. RESULTS"), "results")
        self.assertEqual(normalize_title("4.2 Twirled Channels"), "twirled channels")

    def test_minor_title_variation_matches(self):
        self.assertGreater(similarity("Noise Models", "4 Noise models"), 0.95)

    def test_metrics_and_hierarchy(self):
        truth = [Entry("Introduction", 2, 1), Entry("Methods", 3, 2)]
        predictions = [Entry("1 Introduction", 2, 1), Entry("Methods", 3, 1)]
        result = evaluate(truth, predictions)
        self.assertEqual(result["f1"], 1.0)
        self.assertEqual(result["raw_absolute_hierarchy_accuracy"], 0.5)
        self.assertEqual(result["hierarchy_accuracy"], 0.5)

    def test_hierarchy_allows_document_root_offset(self):
        truth = [Entry("Introduction", 2, 2), Entry("Methods", 3, 3)]
        predictions = [Entry("Introduction", 2, 1), Entry("Methods", 3, 2)]
        result = evaluate(truth, predictions)
        self.assertEqual(result["hierarchy_level_offset"], 1)
        self.assertEqual(result["hierarchy_accuracy"], 1.0)


if __name__ == "__main__":
    unittest.main()
