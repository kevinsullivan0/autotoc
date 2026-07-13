import unittest

from autotoc_prototype import (
    Line,
    PolicyOptions,
    apply_policy,
    assign_unnumbered_levels,
    build_page_regions,
    calibrate_confidence,
    classify_page_templates,
    counterfactual_sequence_repair,
    compose_book_labels,
    is_emphasized_font,
    infer_numbering_grammar,
    marker_kind,
    normalize_font,
    numbering_level,
    optimize_hierarchy,
    quantize_size,
    repair_missing_spaces,
    robust_outlier,
    mark_repeated_furniture,
    structural_level,
)


class PrototypeUnitTests(unittest.TestCase):
    def test_subset_font_prefix_is_removed(self):
        self.assertEqual(normalize_font("ABCDEF+LMSans12-Regular"), "LMSans12-Regular")

    def test_real_font_name_is_preserved(self):
        self.assertEqual(normalize_font("TimesNewRomanPSMT"), "TimesNewRomanPSMT")

    def test_float_noise_is_clustered(self):
        self.assertEqual(quantize_size(11.9552), 12.0)
        self.assertEqual(quantize_size(11.9621), 12.0)

    def test_numbering_depth(self):
        self.assertEqual(numbering_level("3 Results"), 1)
        self.assertEqual(numbering_level("3.2 Results"), 2)
        self.assertEqual(numbering_level("3.2.1 Results"), 3)
        self.assertEqual(numbering_level("IV. Results"), 1)

    def test_equation_is_not_numbering(self):
        self.assertIsNone(numbering_level("3 + 4 = 7"))

    def test_common_bold_font_names(self):
        self.assertTrue(is_emphasized_font("TimesNewRomanPS-BoldMT"))
        self.assertTrue(is_emphasized_font("CMBX9"))
        self.assertFalse(is_emphasized_font("CMR10"))

    def test_contextual_marker_kinds(self):
        self.assertEqual(marker_kind("IV. Results"), "roman")
        self.assertEqual(marker_kind("C. Simulations"), "alpha")
        self.assertEqual(marker_kind("3.2 Methods"), "decimal")

    def test_legal_grammar_is_document_local(self):
        texts = ["ARTICLE I - TERMS", "1.1 Scope", "(a) Work", "ARTICLE II - END", "2.1 Term"]
        lines = [Line(1, text, 0, 100, i * 20, i * 20 + 10, 600, 800, "Body", 10, len(text)) for i, text in enumerate(texts)]
        grammar = infer_numbering_grammar(lines)
        self.assertEqual(grammar, "legal")
        self.assertEqual(structural_level("ARTICLE I - TERMS", grammar), 1)
        self.assertEqual(structural_level("1.1 Scope", grammar), 2)
        self.assertEqual(structural_level("(a) Work", grammar), 3)

    def test_missing_spaces_are_repaired_conservatively(self):
        self.assertEqual(repair_missing_spaces("Settler ColonialStudies"), "Settler Colonial Studies")
        self.assertEqual(repair_missing_spaces("Race,Gender"), "Race, Gender")

    def test_robust_gap_outlier_uses_document_local_scale(self):
        self.assertTrue(robust_outlier(20, [3, 3, 4, 4, 20]))
        self.assertFalse(robust_outlier(5, [3, 3, 4, 4, 5]))

    def test_bookmark_policies(self):
        def line(text, level, reasons=()):
            return Line(1, text, 0, 1, 0, 1, 100, 100, "Bold", 12, len(text), level=level, reasons=list(reasons))

        candidates = [
            line("Title", None),
            line("1 Main", 1),
            line("1.1 Child", 2),
            line("2 Appendix detail", 2, ["decimal child in appendix column"]),
        ]
        self.assertEqual([x.text for x in apply_policy(candidates, "minimal")], ["1 Main"])
        self.assertEqual(
            [x.text for x in apply_policy(candidates, "publisher")],
            ["1 Main", "1.1 Child"],
        )
        self.assertEqual(len(apply_policy(candidates, "detailed")), 4)
        self.assertEqual(
            [x.text for x in apply_policy(candidates, "custom", PolicyOptions(max_depth=1))],
            ["Title", "1 Main"],
        )

    def test_page_regions_find_two_columns_and_spanning_line(self):
        def line(text, x0, x1, top):
            return Line(1, text, x0, x1, top, top + 10, 600, 800, "Body", 10, len(text))

        lines = [line("Spanning", 40, 560, 30)]
        for top in range(100, 260, 20):
            lines.extend([line("left body text", 40, 270, top), line("right body text", 330, 560, top)])
        regions = build_page_regions(lines)
        self.assertTrue(any(region.kind == "whitespace_corridor" for region in regions))
        self.assertEqual(lines[0].column_id, 0)
        self.assertEqual({item.column_id for item in lines[1:]}, {1, 2})

    def test_book_label_is_composed_with_adjacent_title(self):
        label = Line(1, "Chapter 2", 40, 140, 100, 120, 600, 800, "Bold", 18, 9, reading_order=1)
        title = Line(1, "Design", 40, 160, 130, 155, 600, 800, "Bold", 24, 6, reading_order=2)
        result = compose_book_labels([label, title])
        self.assertEqual([line.text for line in result], ["Chapter 2 Design"])
        self.assertEqual(result[0].level, 1)

    def test_unnumbered_recurring_styles_define_levels(self):
        lines = []
        for text, style, size in (("A", "Head|16.0", 16), ("B", "Sub|12.0", 12), ("C", "Head|16.0", 16), ("D", "Sub|12.0", 12)):
            lines.append(Line(1, text, 0, 100, 0, 10, 600, 800, "Head", size, 1, style_key=style))
        assign_unnumbered_levels(lines)
        self.assertEqual([line.level for line in lines], [1, 2, 1, 2])

    def test_ocr_confidence_is_discounted(self):
        digital = Line(1, "Methods", 0, 100, 0, 10, 600, 800, "Bold", 14, 7, score=7, reasons=["size 1.3x body", "emphasized font"])
        ocr = Line(1, "Methods", 0, 100, 0, 10, 600, 800, "OCR", 14, 7, score=7, reasons=["size 1.3x body", "emphasized font"], extraction_mode="ocr-layer")
        calibrate_confidence([digital, ocr])
        self.assertGreater(digital.confidence, ocr.confidence)

    def test_alternating_headers_are_page_furniture(self):
        lines = []
        for page in range(1, 7):
            header = "Left Running Head" if page % 2 == 0 else "Right Running Head"
            lines.append(Line(page, header, 40, 200, 20, 30, 600, 800, "Body", 10, len(header)))
            lines.append(Line(page, "ordinary body text", 40, 500, 100, 112, 600, 800, "Body", 10, 18))
        mark_repeated_furniture(lines, 6)
        self.assertTrue(all(line.repeated_furniture for line in lines[::2]))
        templates = classify_page_templates(lines)
        self.assertEqual(templates[2], "left_body")
        self.assertEqual(templates[3], "right_body")

    def test_global_hierarchy_repairs_an_unsupported_jump(self):
        first = Line(1, "Main", 0, 100, 10, 20, 600, 800, "Head", 14, 4, level=1, style_key="Head|14.0", reading_order=1)
        jumped = Line(1, "Detail", 0, 100, 30, 40, 600, 800, "Sub", 12, 6, level=3, style_key="Sub|12.0", reading_order=2)
        optimize_hierarchy([first, jumped])
        self.assertEqual(jumped.level, 2)
        self.assertIn(3, jumped.hierarchy_alternatives)

    def test_counterfactual_repairs_one_missing_sibling(self):
        one = Line(1, "2.1 First", 0, 100, 10, 20, 600, 800, "Head", 12, 9, level=2, reading_order=1)
        two = Line(1, "2.2 Missing", 0, 100, 30, 40, 600, 800, "Head", 12, 11, reading_order=2)
        three = Line(1, "2.3 Third", 0, 100, 50, 60, 600, 800, "Head", 12, 9, level=2, reading_order=3)
        result = counterfactual_sequence_repair([one, two, three], [one, three])
        self.assertIn(two, result)
        self.assertEqual(two.level, 2)


if __name__ == "__main__":
    unittest.main()
