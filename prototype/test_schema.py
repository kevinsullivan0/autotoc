import json
import unittest
from dataclasses import fields
from pathlib import Path

from autotoc_prototype import Line, MultilineBlock, PageInspection, PageRegion, StyleRun, WordObject


SCHEMA = Path(__file__).parent / "schema" / "autotoc-ir-v1.schema.json"


class SchemaContractTests(unittest.TestCase):
    def test_schema_is_valid_json_and_versioned(self):
        schema = json.loads(SCHEMA.read_text())
        self.assertEqual(schema["properties"]["schema_version"]["const"], "autotoc-ir-v1")

    def test_line_and_region_dataclasses_match_schema(self):
        schema = json.loads(SCHEMA.read_text())
        rust_evidence = {"raw_index", "page_label", "reading_order_ambiguous", "printed_page_offset",
                         "toc_source_page", "toc_rects", "page_only"}
        line = schema["$defs"]["line"]
        self.assertEqual(set(line["properties"]), {field.name for field in fields(Line)} | rust_evidence)
        self.assertTrue(rust_evidence.isdisjoint(line["required"]))
        self.assertEqual(set(schema["$defs"]["region"]["properties"]), {field.name for field in fields(PageRegion)})
        self.assertEqual(set(schema["$defs"]["word"]["properties"]), {field.name for field in fields(WordObject)})
        self.assertEqual(set(schema["$defs"]["style_run"]["properties"]), {field.name for field in fields(StyleRun)})
        self.assertEqual(set(schema["$defs"]["multiline_block"]["properties"]), {field.name for field in fields(MultilineBlock)})
        self.assertEqual(set(schema["$defs"]["page_inspection"]["properties"]), {field.name for field in fields(PageInspection)})


if __name__ == "__main__":
    unittest.main()
