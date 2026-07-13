#!/usr/bin/env python3
"""Read-only PDF heading inference prototype.

The prototype intentionally emits JSON and never modifies the input PDF.
It keeps visual lines as the basic unit so later inference can undo bad block
grouping rather than inheriting another parser's paragraph decisions.
"""

from __future__ import annotations

import argparse
import json
import math
import re
import resource
import statistics
import sys
import time
from collections import Counter, defaultdict
from dataclasses import asdict, dataclass, field
from difflib import SequenceMatcher
from pathlib import Path
from typing import Iterable

import pdfplumber


SUBSET_PREFIX = re.compile(r"^[A-Z]{6}\+")
NUMBERING = re.compile(
    r"^\s*(?:(?:section|chapter|part|article)\s+)?"
    r"(?P<num>(?:\d+|[IVXLCDM]+)(?:\.\d+)*\.?)\s+(?=[^\W\d_])",
    re.IGNORECASE,
)
DECIMAL_MARKER = re.compile(r"^\s*(\d+(?:\.\d+)*)\.?\s+")
ROMAN_MARKER = re.compile(r"^\s*([IVXLCDM]+)\.\s+", re.IGNORECASE)
ALPHA_MARKER = re.compile(r"^\s*([A-Z])\.\s+")
LEGAL_ARTICLE = re.compile(r"^\s*ARTICLE\s+([IVXLCDM]+|\d+)\b", re.IGNORECASE)
LEGAL_SECTION = re.compile(r"^\s*(?:§\s*)?(\d+)\.(\d+)\b")
PAREN_ALPHA = re.compile(r"^\s*\(([a-z])\)\s+", re.IGNORECASE)
PAREN_ROMAN = re.compile(r"^\s*\(([ivxlcdm]+)\)\s+", re.IGNORECASE)
BOOK_LABEL = re.compile(r"^\s*(?:Part|Chapter)\s+(?:\d+|[IVXLCDM]+|[A-Z])\s*$", re.IGNORECASE)


@dataclass
class Line:
    page: int
    text: str
    x0: float
    x1: float
    top: float
    bottom: float
    page_width: float
    page_height: float
    font: str
    size: float
    char_count: int
    style_key: str = ""
    cluster_count: int = 0
    gap_above: float | None = None
    gap_below: float | None = None
    repeated_furniture: bool = False
    region_id: int = 0
    column_id: int = 0
    reading_order: int = 0
    extraction_mode: str = "digital"
    ocr_confidence: float | None = None
    role: str = "heading"
    role_scores: dict[str, float] = field(default_factory=dict)
    confidence: float = 0.0
    confidence_tier: str = "low"
    score: float = 0.0
    level: int | None = None
    reasons: list[str] = field(default_factory=list)
    line_id: str = ""
    source_word_ids: list[str] = field(default_factory=list)
    source_line_ids: list[str] = field(default_factory=list)
    page_template: str = "ordinary_body"
    hierarchy_alternatives: list[int] = field(default_factory=list)
    hierarchy_confidence: float = 0.0


@dataclass(frozen=True)
class WordObject:
    word_id: str
    line_id: str
    page: int
    text: str
    x0: float
    x1: float
    top: float
    bottom: float
    font: str
    size: float


@dataclass(frozen=True)
class StyleRun:
    run_id: str
    line_id: str
    page: int
    text: str
    font: str
    size: float
    source_word_ids: list[str]


@dataclass(frozen=True)
class MultilineBlock:
    block_id: str
    page: int
    text: str
    source_line_ids: list[str]
    x0: float
    x1: float
    top: float
    bottom: float


@dataclass(frozen=True)
class PageInspection:
    page: int
    text_character_count: int
    selectable_text_density: float
    image_coverage: float
    corrupted_text_ratio: float
    extraction_mode: str


@dataclass(frozen=True)
class PageRegion:
    page: int
    region_id: int
    column_id: int
    x0: float
    x1: float
    top: float
    bottom: float
    kind: str


@dataclass(frozen=True)
class PolicyOptions:
    max_depth: int | None = None
    include_title: bool = False
    include_abstract: bool = False
    include_contents: bool = False
    include_references: bool = True
    include_appendix_details: bool = True
    include_unnumbered: bool = True


def normalize_font(name: str | None) -> str:
    return SUBSET_PREFIX.sub("", name or "Unknown")


def quantize_size(size: float) -> float:
    # PDF generators introduce tiny floating point differences. 0.1 pt is
    # conservative enough to join encoding noise without joining real styles.
    return round(size * 10.0) / 10.0


def is_emphasized_font(font: str) -> bool:
    compact = re.sub(r"[^a-z0-9]", "", font.casefold())
    markers = ("bold", "semibold", "demi", "heavy", "black", "cmbx", "sfbx")
    return any(marker in compact for marker in markers)


def is_display_font(font: str) -> bool:
    compact = re.sub(r"[^a-z0-9]", "", font.casefold())
    return is_emphasized_font(font) or any(marker in compact for marker in ("italic", "oblique", "slanted", "cmti"))


def numbering_level(text: str) -> int | None:
    match = NUMBERING.match(text)
    if not match:
        return None
    token = match.group("num").rstrip(".")
    return token.count(".") + 1


def infer_numbering_grammar(lines: Iterable[Line]) -> str:
    texts = [line.text for line in lines]
    articles = sum(bool(LEGAL_ARTICLE.match(text)) for text in texts)
    sections = sum(bool(LEGAL_SECTION.match(text)) for text in texts)
    parentheticals = sum(bool(PAREN_ALPHA.match(text) or PAREN_ROMAN.match(text)) for text in texts)
    return "legal" if articles >= 2 and sections >= 2 and parentheticals >= 1 else "academic"


def structural_level(text: str, grammar: str) -> int | None:
    if grammar == "legal":
        if LEGAL_ARTICLE.match(text):
            return 1
        if LEGAL_SECTION.match(text):
            return 2
        roman = PAREN_ROMAN.match(text)
        alpha = PAREN_ALPHA.match(text)
        if roman and len(roman.group(1)) > 1:
            return 4
        if alpha or roman:
            return 3
    return numbering_level(text)


def marker_kind(text: str) -> str | None:
    if DECIMAL_MARKER.match(text):
        return "decimal"
    # Single letters such as C and D are valid Roman numerals but usually form
    # an alphabetic subsection sequence when A/B occur in the same style.
    if ALPHA_MARKER.match(text):
        return "alpha"
    if ROMAN_MARKER.match(text):
        return "roman"
    return None


def repair_missing_spaces(text: str) -> str:
    """Conservatively repair common missing-space extraction artifacts."""
    text = re.sub(r"(?<=[a-z])(?=[A-Z])", " ", text)
    text = re.sub(r"(?<=[,;:])(?=[A-Za-z])", " ", text)
    return re.sub(r"\s+", " ", text).strip()


def normalized_heading(text: str) -> str:
    text = re.sub(r"\.{2,}|(?:\s+\.\s*){2,}", " ", text)
    text = re.sub(r"\s+\d+\s*$", "", text)
    text = re.sub(r"^\s*(?:part|chapter)\s+(?:\d+|[ivxlcdm]+|[a-z])\s+", "", text, flags=re.IGNORECASE)
    text = re.sub(r"^\s*\d+(?:\.\d+)*\.?\s+", "", text)
    return re.sub(r"[^a-z0-9]+", " ", text.casefold()).strip()


def _median(values: Iterable[float], default: float = 0.0) -> float:
    values = list(values)
    return statistics.median(values) if values else default


def robust_outlier(value: float, values: Iterable[float], minimum_ratio: float = 1.5) -> bool:
    """Return whether value is a high outlier using median/MAD and a ratio guard."""
    sample = [item for item in values if item >= 0]
    if len(sample) < 3:
        return False
    center = _median(sample)
    deviations = [abs(item - center) for item in sample]
    mad = _median(deviations)
    robust_threshold = center + max(2.5 * mad, 1.0)
    return value >= robust_threshold and value >= max(1.0, center * minimum_ratio)


def column_peers(line: Line, lines: Iterable[Line]) -> list[Line]:
    """Approximate column membership without assuming a fixed page midpoint."""
    width = max(1.0, line.x1 - line.x0)
    return [
        other for other in lines
        if abs(other.x0 - line.x0) <= max(24.0, min(54.0, width * 0.22))
    ]


def extract_lines(
    path: Path,
    first_page: int,
    last_page: int,
    words_out: list[WordObject] | None = None,
    style_runs_out: list[StyleRun] | None = None,
    inspections_out: list[PageInspection] | None = None,
) -> list[Line]:
    result: list[Line] = []
    with pdfplumber.open(path) as pdf:
        last_page = min(last_page, len(pdf.pages))
        for page_number in range(first_page, last_page + 1):
            page = pdf.pages[page_number - 1]
            words = page.extract_words(
                x_tolerance=2,
                y_tolerance=2,
                keep_blank_chars=False,
                extra_attrs=["fontname", "size"],
            )
            image_area = sum(
                max(0.0, float(image.get("x1", 0)) - float(image.get("x0", 0)))
                * max(0.0, float(image.get("bottom", 0)) - float(image.get("top", 0)))
                for image in page.images
            )
            image_coverage = min(1.0, image_area / max(1.0, float(page.width) * float(page.height)))
            character_count = sum(len(word.get("text", "")) for word in words)
            text_density = character_count / max(1.0, float(page.width) * float(page.height)) * 10_000
            suspicious_characters = sum(
                char == "�" or unicategory(char) == "Co"
                for word in words for char in word.get("text", "")
            )
            corrupted_ratio = suspicious_characters / max(1, character_count)
            if image_coverage >= 0.80:
                extraction_mode = "ocr-layer" if words else "image-only"
            elif image_coverage >= 0.15 and words:
                extraction_mode = "mixed"
            else:
                extraction_mode = "digital"
            if inspections_out is not None:
                inspections_out.append(PageInspection(
                    page=page_number,
                    text_character_count=character_count,
                    selectable_text_density=round(text_density, 4),
                    image_coverage=round(image_coverage, 4),
                    corrupted_text_ratio=round(corrupted_ratio, 4),
                    extraction_mode=extraction_mode,
                ))
            # Group words by baseline/top proximity. Splitting widely separated
            # horizontal regions prevents accidental cross-column lines.
            rows: list[list[dict]] = []
            for word in sorted(words, key=lambda w: (w["top"], w["x0"])):
                row = next(
                    (
                        candidate
                        for candidate in reversed(rows[-8:])
                        if abs(_median(w["top"] for w in candidate) - word["top"]) <= 1.8
                    ),
                    None,
                )
                if row is None:
                    rows.append([word])
                else:
                    row.append(word)

            for row in rows:
                row.sort(key=lambda w: w["x0"])
                segments: list[list[dict]] = [[]]
                for word in row:
                    # Ordinary inter-word gaps are only a few points. A much
                    # larger gap on one baseline usually crosses a column or
                    # separates independently positioned display material.
                    gap = word["x0"] - segments[-1][-1]["x1"] if segments[-1] else 0
                    crosses_midline = (
                        segments[-1]
                        and segments[-1][-1]["x1"] < float(page.width) / 2 < word["x0"]
                    )
                    if segments[-1] and (
                        gap > 72
                        or (crosses_midline and gap > 6)
                    ):
                        segments.append([])
                    segments[-1].append(word)
                for segment in segments:
                    text = repair_missing_spaces(" ".join(w["text"] for w in segment).strip())
                    if not text:
                        continue
                    weighted_fonts = Counter()
                    weighted_sizes = Counter()
                    for word in segment:
                        weight = max(1, len(word["text"]))
                        weighted_fonts[normalize_font(word.get("fontname"))] += weight
                        weighted_sizes[quantize_size(float(word.get("size", 0)))] += weight
                    font = weighted_fonts.most_common(1)[0][0]
                    size = weighted_sizes.most_common(1)[0][0]
                    line_id = f"p{page_number}-l{len(result) + 1}"
                    source_word_ids: list[str] = []
                    for source in segment:
                        word_id = f"p{page_number}-w{len(words_out) + 1 if words_out is not None else len(source_word_ids) + 1}"
                        source_word_ids.append(word_id)
                        if words_out is not None:
                            words_out.append(WordObject(
                                word_id=word_id,
                                line_id=line_id,
                                page=page_number,
                                text=source["text"],
                                x0=float(source["x0"]),
                                x1=float(source["x1"]),
                                top=float(source["top"]),
                                bottom=float(source["bottom"]),
                                font=normalize_font(source.get("fontname")),
                                size=quantize_size(float(source.get("size", 0))),
                            ))
                    line = Line(
                            page=page_number,
                            text=text,
                            x0=min(w["x0"] for w in segment),
                            x1=max(w["x1"] for w in segment),
                            top=min(w["top"] for w in segment),
                            bottom=max(w["bottom"] for w in segment),
                            page_width=float(page.width),
                            page_height=float(page.height),
                            font=font,
                            size=size,
                            char_count=len(text),
                            extraction_mode=extraction_mode,
                            line_id=line_id,
                            source_word_ids=source_word_ids,
                            source_line_ids=[line_id],
                        )
                    result.append(line)
                    if style_runs_out is not None:
                        run_words: list[dict] = []
                        run_word_ids: list[str] = []
                        for source, word_id in zip(segment, source_word_ids):
                            key = (normalize_font(source.get("fontname")), quantize_size(float(source.get("size", 0))))
                            previous_key = None if not run_words else (
                                normalize_font(run_words[-1].get("fontname")),
                                quantize_size(float(run_words[-1].get("size", 0))),
                            )
                            if run_words and key != previous_key:
                                style_runs_out.append(StyleRun(
                                    run_id=f"{line_id}-r{len(style_runs_out) + 1}", line_id=line_id, page=page_number,
                                    text=" ".join(item["text"] for item in run_words), font=previous_key[0], size=previous_key[1],
                                    source_word_ids=list(run_word_ids),
                                ))
                                run_words, run_word_ids = [], []
                            run_words.append(source)
                            run_word_ids.append(word_id)
                        if run_words:
                            final_key = (normalize_font(run_words[-1].get("fontname")), quantize_size(float(run_words[-1].get("size", 0))))
                            style_runs_out.append(StyleRun(
                                run_id=f"{line_id}-r{len(style_runs_out) + 1}", line_id=line_id, page=page_number,
                                text=" ".join(item["text"] for item in run_words), font=final_key[0], size=final_key[1],
                                source_word_ids=list(run_word_ids),
                            ))
    return sorted(result, key=lambda line: (line.page, line.top, line.x0))


def annotate_geometry(lines: list[Line]) -> None:
    by_page: dict[int, list[Line]] = defaultdict(list)
    for line in lines:
        by_page[line.page].append(line)
    for page_lines in by_page.values():
        # Geometry is column-local: compare only lines with a nearby left edge.
        for line in page_lines:
            column = column_peers(line, page_lines)
            above = [other for other in column if other.bottom <= line.top]
            below = [other for other in column if other.top >= line.bottom]
            line.gap_above = line.top - max((other.bottom for other in above), default=line.top)
            line.gap_below = min((other.top for other in below), default=line.bottom) - line.bottom


def _vertical_corridor(page_lines: list[Line]) -> tuple[float, float] | None:
    """Find a persistent central whitespace corridor from line geometry."""
    if len(page_lines) < 8:
        return None
    width = page_lines[0].page_width
    narrow = [line for line in page_lines if line.x1 - line.x0 <= width * 0.55]
    left_support = sum((line.x0 + line.x1) / 2 < width * 0.45 for line in narrow)
    right_support = sum((line.x0 + line.x1) / 2 > width * 0.55 for line in narrow)
    if len(narrow) < 8 or min(left_support, right_support) < 3:
        return None
    step = max(2.0, width / 240)
    xs = [index * step for index in range(1, int(width / step))]
    # Headings may span columns; a corridor only needs to be clear through the
    # majority of ordinary lines, not every display object.
    occupied = [
        sum(line.x0 <= x <= line.x1 for line in narrow) / len(narrow)
        for x in xs
    ]
    clear = [x for x, ratio in zip(xs, occupied) if ratio <= 0.16 and width * 0.25 <= x <= width * 0.75]
    runs: list[list[float]] = []
    for x in clear:
        if not runs or x - runs[-1][-1] > step * 1.5:
            runs.append([x])
        else:
            runs[-1].append(x)
    viable = [run for run in runs if run[-1] - run[0] >= max(step * 1.5, width * 0.005)]
    if not viable:
        return None
    run = max(viable, key=lambda item: (item[-1] - item[0], -abs(_median(item) - width / 2)))
    return run[0], run[-1]


def build_page_regions(lines: list[Line]) -> list[PageRegion]:
    """Assign corridor-derived columns and banded reading order."""
    by_page: dict[int, list[Line]] = defaultdict(list)
    for line in lines:
        by_page[line.page].append(line)
    regions: list[PageRegion] = []
    for page, page_lines in by_page.items():
        page_lines.sort(key=lambda item: (item.top, item.x0))
        corridor = _vertical_corridor(page_lines)
        if corridor is None:
            for order, line in enumerate(page_lines):
                line.region_id = 0
                line.column_id = 0
                line.reading_order = order
            regions.append(PageRegion(page, 0, 0, 0, page_lines[0].page_width, 0, page_lines[0].page_height, "body"))
            continue

        left_edge, right_edge = corridor
        spanning: list[Line] = []
        columns: dict[int, list[Line]] = {1: [], 2: []}
        span_margin = max(6.0, (right_edge - left_edge) * 0.5)
        for line in page_lines:
            if line.x0 < left_edge - span_margin and line.x1 > right_edge + span_margin:
                line.column_id = 0
                spanning.append(line)
            elif (line.x0 + line.x1) / 2 <= (left_edge + right_edge) / 2:
                line.column_id = 1
                columns[1].append(line)
            else:
                line.column_id = 2
                columns[2].append(line)

        boundaries = sorted(spanning, key=lambda item: item.top)
        ordered: list[Line] = []
        band_top = -math.inf
        for boundary in boundaries + [None]:
            band_bottom = boundary.top if boundary else math.inf
            for column_id in (1, 2):
                band = [item for item in columns[column_id] if band_top <= item.top < band_bottom]
                ordered.extend(sorted(band, key=lambda item: (item.top, item.x0)))
            if boundary:
                ordered.append(boundary)
                band_top = boundary.bottom
        for order, line in enumerate(ordered):
            line.reading_order = order
            line.region_id = sum(item.bottom <= line.top for item in boundaries)
        height = page_lines[0].page_height
        width = page_lines[0].page_width
        regions.extend([
            PageRegion(page, 0, 1, 0, left_edge, 0, height, "column"),
            PageRegion(page, 0, 0, left_edge, right_edge, 0, height, "whitespace_corridor"),
            PageRegion(page, 0, 2, right_edge, width, 0, height, "column"),
        ])
    return regions


def mark_repeated_furniture(lines: list[Line], page_count: int) -> None:
    occurrences: dict[tuple[str, int], set[int]] = defaultdict(set)
    for line in lines:
        zone = 0 if line.top < line.page_height * 0.14 else 2 if line.bottom > line.page_height * 0.86 else 1
        normalized = re.sub(r"\d+", "#", re.sub(r"\s+", " ", line.text.casefold())).strip()
        if zone != 1 and len(normalized) <= 100:
            occurrences[(normalized, zone)].add(line.page)
    threshold = max(3, math.ceil(page_count * 0.4))
    repeated = {key for key, pages in occurrences.items() if len(pages) >= threshold}
    pages_by_parity = {
        parity: {line.page for line in lines if line.page % 2 == parity}
        for parity in (0, 1)
    }
    parity_occurrences: dict[tuple[str, int, int], set[int]] = defaultdict(set)
    for (normalized, zone), pages in occurrences.items():
        for parity in (0, 1):
            parity_occurrences[(normalized, zone, parity)] = {page for page in pages if page % 2 == parity}
    alternating = {
        (normalized, zone)
        for (normalized, zone, parity), pages in parity_occurrences.items()
        if len(pages) >= max(2, math.ceil(len(pages_by_parity[parity]) * 0.55))
    }
    body_size = _median([line.size for line in lines], 10.0)
    for line in lines:
        zone = 0 if line.top < line.page_height * 0.14 else 2 if line.bottom > line.page_height * 0.86 else 1
        normalized = re.sub(r"\d+", "#", re.sub(r"\s+", " ", line.text.casefold())).strip()
        structural_display = line.size >= body_size * 1.20 and sum(ch.isalpha() for ch in line.text) >= 4
        line.repeated_furniture = ((normalized, zone) in repeated or (normalized, zone) in alternating) and not structural_display


def classify_page_templates(lines: list[Line]) -> dict[int, str]:
    """Classify coarse page templates from geometry, parity, and opening displays."""
    by_page: dict[int, list[Line]] = defaultdict(list)
    for line in lines:
        by_page[line.page].append(line)
    body_size = _median([line.size for line in lines], 10.0)
    templates: dict[int, str] = {}
    for page, page_lines in by_page.items():
        content = sorted((line for line in page_lines if not line.repeated_furniture), key=lambda item: (item.top, item.x0))
        first = content[0] if content else None
        opening = bool(
            first
            and first.top <= first.page_height * 0.32
            and first.size >= body_size * 1.20
            and first.char_count <= 120
        )
        if opening:
            template = "chapter_opening"
        else:
            template = "left_body" if page % 2 == 0 else "right_body"
        templates[page] = template
        for line in page_lines:
            line.page_template = template
    return templates


def detect_page_roles(lines: list[Line], body_size: float) -> dict[int, str]:
    by_page: dict[int, list[Line]] = defaultdict(list)
    for line in lines:
        by_page[line.page].append(line)
    roles: dict[int, str] = {}
    for page, page_lines in by_page.items():
        has_contents_title = any(
            line.text.strip().casefold() in {"contents", "table of contents"}
            for line in page_lines
        )
        numbered_short_lines = sum(
            numbering_level(line.text) is not None and line.char_count <= 100
            for line in page_lines
        )
        dot_leader_lines = sum("...." in line.text for line in page_lines)
        roles[page] = "toc" if has_contents_title else "body"
    # Printed TOCs frequently continue onto following pages without repeating
    # their title. Extend only across pages that retain strong TOC geometry.
    toc_run_start: int | None = None
    for page in sorted(by_page):
        if roles[page] == "toc" and roles.get(page - 1) != "toc":
            toc_run_start = page
        if roles[page] == "body" and roles.get(page - 1) == "toc":
            page_lines = by_page[page]
            numbered_short_lines = sum(
                numbering_level(line.text) is not None and line.char_count <= 100
                for line in page_lines
            )
            short_ratio = sum(line.char_count <= 90 for line in page_lines) / max(1, len(page_lines))
            within_frontmatter_run = toc_run_start is not None and page - toc_run_start <= 4
            if within_frontmatter_run and (
                sum("...." in line.text for line in page_lines) >= 3
                or (numbered_short_lines >= 4 and short_ratio >= 0.70)
            ):
                roles[page] = "toc"
    return roles


def is_printed_toc_entry(line: Line, page_lines: list[Line], page_role: str) -> bool:
    """Classify TOC regions without assuming an entire mixed page is a TOC."""
    if page_role != "toc":
        return False
    if line.text.strip().casefold() in {"contents", "table of contents", "contents (continued)"}:
        return False
    leader_lines = [
        item for item in page_lines
        if re.search(r"\.{2,}|(?:\s+\.\s*){2,}", item.text)
    ]
    if leader_lines and line.top <= max(item.bottom for item in leader_lines) + 24:
        return True
    anchors = [item for item in page_lines if "contents" in item.text.strip().casefold()]
    if anchors:
        anchor = anchors[0]
        anchor_center = (anchor.x0 + anchor.x1) / 2
        line_center = (line.x0 + line.x1) / 2
        return line.top >= anchor.top and abs(line_center - anchor_center) <= line.page_width * 0.30
    return False


def join_multiline_candidates(candidates: list[Line]) -> list[Line]:
    result: list[Line] = []
    for line in sorted(candidates, key=lambda item: (item.page, item.top, item.x0)):
        if result:
            previous = result[-1]
            vertical_gap = line.top - previous.bottom
            same_style = line.font == previous.font and abs(line.size - previous.size) <= 0.2
            aligned = abs(line.x0 - previous.x0) <= 28 or abs(
                (line.x0 + line.x1) / 2 - (previous.x0 + previous.x1) / 2
            ) <= 36
            continuation = numbering_level(line.text) is None
            if (
                line.page == previous.page
                and same_style
                and aligned
                and -1 <= vertical_gap <= max(8, line.size * 1.5)
                and continuation
            ):
                previous.text = f"{previous.text.rstrip()} {line.text.lstrip()}"
                previous.x0 = min(previous.x0, line.x0)
                previous.x1 = max(previous.x1, line.x1)
                previous.bottom = max(previous.bottom, line.bottom)
                previous.char_count = len(previous.text)
                previous.score = round(max(previous.score, line.score) + 0.3, 2)
                previous.reasons.append("multiline heading joined")
                previous.source_line_ids.extend(line.source_line_ids or ([line.line_id] if line.line_id else []))
                previous.source_word_ids.extend(line.source_word_ids)
                continue
        result.append(line)
    return result


def compose_book_labels(candidates: list[Line]) -> list[Line]:
    """Compose a small `Chapter 2` label with the adjacent display title."""
    ordered = sorted(candidates, key=reading_order_key)
    result: list[Line] = []
    skip: set[int] = set()
    for index, line in enumerate(ordered):
        if index in skip:
            continue
        if BOOK_LABEL.match(line.text) and index + 1 < len(ordered):
            title = ordered[index + 1]
            if (
                title.page == line.page
                and 0 <= title.top - line.bottom <= max(70, title.size * 3)
                and title.char_count <= 100
                and not BOOK_LABEL.match(title.text)
            ):
                line.text = f"{line.text} {title.text}"
                line.x0 = min(line.x0, title.x0)
                line.x1 = max(line.x1, title.x1)
                line.bottom = max(line.bottom, title.bottom)
                line.char_count = len(line.text)
                line.level = 1
                line.score = max(line.score, title.score)
                line.reasons.append("book label and title composed")
                line.source_line_ids.extend(title.source_line_ids or ([title.line_id] if title.line_id else []))
                line.source_word_ids.extend(title.source_word_ids)
                skip.add(index + 1)
        result.append(line)
    return result


def assign_unnumbered_levels(candidates: list[Line]) -> list[Line]:
    """Infer stable unnumbered levels, or one flat level for one-off styles."""
    unknown = [line for line in candidates if line.level is None]
    if len(unknown) < 2:
        return candidates
    styles = Counter(line.style_key for line in unknown)
    recurring = [style for style, count in styles.items() if count >= 2]
    if len(recurring) >= 2:
        ranked = sorted(recurring, key=lambda style: float(style.rsplit("|", 1)[1]), reverse=True)
        style_levels = {style: index + 1 for index, style in enumerate(ranked)}
        for line in unknown:
            if line.style_key in style_levels:
                line.level = style_levels[line.style_key]
                line.reasons.append(f"unnumbered recurring style level {line.level}")
    else:
        for line in unknown:
            line.level = 1
            line.reasons.append("flat unnumbered document grammar")
    return candidates


def toc_supervised_candidates(
    lines: list[Line], candidates: list[Line], page_roles: dict[int, str], grammar: str
) -> list[Line]:
    """Align printed-TOC titles to body lines in document order."""
    toc_titles: list[tuple[str, int]] = []
    for line in sorted(lines, key=reading_order_key):
        if page_roles.get(line.page) != "toc":
            continue
        if line.text.strip().casefold() in {"contents", "table of contents", "contents (continued)"}:
            continue
        title = normalized_heading(line.text)
        if len(title) < 3 or title.isdigit():
            continue
        has_entry_shape = bool(
            numbering_level(line.text)
            or re.search(r"\.{2,}|(?:\s+\.\s*){2,}", line.text)
            or re.match(r"^\s*\d+(?:\.\d+)*\s+\D", line.text)
        )
        if has_entry_shape:
            toc_titles.append((title, structural_level(line.text, grammar) or 1))

    body_lines = [line for line in sorted(lines, key=reading_order_key) if page_roles.get(line.page) != "toc"]
    accepted = {id(line) for line in candidates}
    cursor = 0
    for title, level in toc_titles:
        best: tuple[float, int, Line] | None = None
        for index in range(cursor, len(body_lines)):
            line = body_lines[index]
            if line.char_count > 130:
                continue
            score = SequenceMatcher(None, title, normalized_heading(line.text)).ratio()
            if score >= 0.86 and (best is None or score > best[0]):
                best = (score, index, line)
                if score == 1.0:
                    break
        if best is None:
            continue
        score, index, line = best
        cursor = index + 1
        line.reasons.append(f"printed TOC ordered match ({score:.2f})")
        if line.level is None:
            line.level = level
        if id(line) not in accepted:
            line.score = max(line.score, 4.5)
            candidates.append(line)
            accepted.add(id(line))
    return candidates


def counterfactual_sequence_repair(lines: list[Line], candidates: list[Line]) -> list[Line]:
    """Recover a locally missed member of a strong decimal sibling sequence."""
    accepted = {id(line) for line in candidates}
    ordered_candidates = sorted(candidates, key=reading_order_key)
    positions = {id(line): index for index, line in enumerate(sorted(lines, key=reading_order_key))}
    ordered_lines = sorted(lines, key=reading_order_key)
    additions: list[Line] = []
    for left, right in zip(ordered_candidates, ordered_candidates[1:]):
        left_match, right_match = DECIMAL_MARKER.match(left.text), DECIMAL_MARKER.match(right.text)
        if not left_match or not right_match:
            continue
        left_parts = tuple(int(part) for part in left_match.group(1).split("."))
        right_parts = tuple(int(part) for part in right_match.group(1).split("."))
        if len(left_parts) != len(right_parts) or left_parts[:-1] != right_parts[:-1]:
            continue
        if not 2 <= right_parts[-1] - left_parts[-1] <= 3:
            continue
        start, end = positions.get(id(left), -1), positions.get(id(right), -1)
        if start < 0 or end <= start:
            continue
        for missing in range(left_parts[-1] + 1, right_parts[-1]):
            token = ".".join(map(str, left_parts[:-1] + (missing,)))
            pattern = re.compile(rf"^\s*{re.escape(token)}\.?\s+\D")
            matches = [
                line for line in ordered_lines[start + 1:end]
                if id(line) not in accepted
                and pattern.match(line.text)
                and line.char_count <= 120
                and not line.repeated_furniture
                and sum(char.isalpha() for char in line.text) / max(1, len(line.text)) >= 0.45
            ]
            if len(matches) == 1:
                line = matches[0]
                line.level = len(left_parts)
                line.score = max(line.score, 4.5)
                line.reasons.append(f"counterfactual repair of {token} sibling sequence")
                additions.append(line)
                accepted.add(id(line))
    return candidates + additions


def repair_hierarchy(candidates: list[Line], grammar: str = "academic") -> list[Line]:
    by_style: dict[str, list[Line]] = defaultdict(list)
    for line in candidates:
        by_style[line.style_key].append(line)

    rejected: set[int] = set()
    for style_lines in by_style.values():
        kinds = Counter(marker_kind(line.text) for line in style_lines)
        alpha_sequence = kinds["alpha"] >= 2
        dominant_roman = kinds["roman"] >= 3 and kinds["roman"] > kinds["decimal"]
        for line in style_lines:
            kind = marker_kind(line.text)
            alpha_token = ALPHA_MARKER.match(line.text)
            token = alpha_token.group(1).upper() if alpha_token else None
            if kind == "alpha" and token in {"I", "V", "X", "L", "M"} and kinds["roman"] >= 2:
                line.level = 1
                line.reasons.append("single-symbol member of Roman section sequence")
            elif kind == "alpha" and alpha_sequence:
                line.level = 2
                line.reasons.append("alphabetic subsection sequence")
            elif kind == "roman":
                line.level = 1
                line.reasons.append("Roman section sequence")
            elif kind == "decimal":
                line.level = numbering_level(line.text)
                if dominant_roman and line.level == 1:
                    rejected.add(id(line))
                    line.reasons.append("rejected: incompatible with dominant Roman hierarchy")

    if grammar == "legal":
        for line in candidates:
            legal_level = structural_level(line.text, grammar)
            if legal_level is not None:
                line.level = legal_level
                line.reasons.append(f"legal grammar level {legal_level}")

    cleaned: list[Line] = []
    for line in candidates:
        # Dense single-letter columns are characteristic of table headers and
        # matrices, not prose headings.
        single_letter_tokens = sum(len(token.strip(".,;:()")) == 1 for token in line.text.split())
        if (
            single_letter_tokens >= 2
            and len(line.text.split()) >= 4
            and marker_kind(line.text) is None
            and structural_level(line.text, grammar) is None
        ):
            continue
        if id(line) not in rejected:
            cleaned.append(line)

    # Appendix headings establish a local hierarchy that may use a fresh
    # decimal sequence. Use page/column geometry to attach those children
    # without confusing a simultaneous left-column main section.
    appendices = [line for line in cleaned if line.text.casefold().startswith("appendix ")]
    for appendix in appendices:
        appendix.level = 1
        appendix.reasons.append("appendix root")
        for line in cleaned:
            if (
                line.page == appendix.page
                and line.top > appendix.top
                and abs(line.x0 - appendix.x0) <= 80
                and marker_kind(line.text) == "decimal"
            ):
                line.level = 2
                line.reasons.append("decimal child in appendix column")
    return cleaned


def optimize_hierarchy(candidates: list[Line], beam_width: int = 8) -> list[Line]:
    """Choose a globally coherent level sequence with a small deterministic beam."""
    ordered = sorted(candidates, key=reading_order_key)
    if not ordered:
        return candidates
    option_sets: list[list[int]] = []
    for line in ordered:
        current = line.level or 1
        explicit = any(
            token in reason
            for reason in line.reasons
            for token in ("numbering depth", "legal grammar", "Roman section", "alphabetic subsection", "appendix root")
        )
        options = {current}
        if not explicit:
            if current > 1:
                options.add(current - 1)
            if current < 4:
                options.add(current + 1)
        line.hierarchy_alternatives = sorted(options)
        option_sets.append(sorted(options))

    # (cost, levels, active ancestor levels). Stable tuple ordering makes ties deterministic.
    beams: list[tuple[float, tuple[int, ...], frozenset[int]]] = [(0.0, (), frozenset())]
    for index, (line, options) in enumerate(zip(ordered, option_sets)):
        current = line.level or 1
        next_beams: list[tuple[float, tuple[int, ...], frozenset[int]]] = []
        for cost, levels, ancestors in beams:
            previous = levels[-1] if levels else 1
            for level in options:
                emission = 0.0 if level == current else 0.9
                jump = max(0, level - previous - 1) * 2.0
                missing_parent = 0.6 if level > 1 and level - 1 not in ancestors and previous < level else 0.0
                style_penalty = 0.0
                for prior_index in range(index - 1, -1, -1):
                    if ordered[prior_index].style_key == line.style_key:
                        style_penalty = 0.7 if levels[prior_index] != level else -0.15
                        break
                active = {ancestor for ancestor in ancestors if ancestor < level}
                active.add(level)
                next_beams.append((cost + emission + jump + missing_parent + style_penalty, levels + (level,), frozenset(active)))
        beams = sorted(next_beams, key=lambda state: (round(state[0], 8), state[1]))[:beam_width]

    best = beams[0]
    second_cost = beams[1][0] if len(beams) > 1 else best[0] + 3.0
    margin = max(0.0, second_cost - best[0])
    global_confidence = min(0.98, 0.62 + margin * 0.12)
    for line, chosen, options in zip(ordered, best[1], option_sets):
        original = line.level or 1
        line.level = chosen
        line.hierarchy_confidence = round(global_confidence if len(options) > 1 else 0.98, 3)
        if chosen != original:
            line.reasons.append(f"global hierarchy repair {original}→{chosen}")
        elif len(options) > 1 and line.hierarchy_confidence < 0.8:
            line.reasons.append("multiple plausible hierarchy levels")
    return ordered


def reading_order_key(line: Line) -> tuple[int, int, float, float]:
    return line.page, line.reading_order, line.top, line.x0


def apply_policy(candidates: list[Line], policy: str, options: PolicyOptions | None = None) -> list[Line]:
    """Select navigation detail without changing detection evidence."""
    if options is None:
        options = PolicyOptions(
            include_title=policy == "detailed",
            include_abstract=policy == "detailed",
            include_contents=policy == "detailed",
            include_appendix_details=policy == "detailed",
        )
    if policy == "detailed":
        selected = list(candidates)
    elif policy == "minimal":
        selected = [line for line in candidates if line.level == 1]
    elif policy == "publisher":
        selected = [
            line
            for line in candidates
            if (
                line.level is not None
                or line.page > 1
                or line.top > line.page_height * 0.30
                or line.text.casefold() in {"contents", "table of contents"}
            )
        ]
    elif policy == "custom":
        selected = list(candidates)
    else:
        raise ValueError(f"unknown policy: {policy}")

    selected = [
        line for line in selected
        if (options.max_depth is None or line.level is None or line.level <= options.max_depth)
        and (options.include_title or line.role != "document_title")
        and (options.include_abstract or line.role != "abstract")
        and (options.include_contents or line.role != "contents")
        and (options.include_references or normalized_heading(line.text) not in {"references", "bibliography"})
        and (options.include_appendix_details or "decimal child in appendix column" not in line.reasons)
        and (options.include_unnumbered or not any("unnumbered" in reason for reason in line.reasons))
    ]
    return selected


def calibrate_confidence(candidates: list[Line]) -> None:
    """Assign conservative evidence-based confidence tiers."""
    for line in candidates:
        evidence_count = sum(
            any(token in reason for reason in line.reasons)
            for token in ("size ", "font", "gap", "change point", "numbering", "grammar", "TOC", "style")
        )
        confidence = 0.58 + max(0.0, line.score - 4.5) * 0.075 + min(0.12, evidence_count * 0.025)
        if line.extraction_mode == "ocr-layer":
            confidence -= 0.08
        if any("printed TOC ordered match" in reason for reason in line.reasons):
            confidence += 0.07
        line.confidence = round(max(0.35, min(0.98, confidence)), 3)
        line.confidence_tier = "high" if line.confidence >= 0.85 else "medium" if line.confidence >= 0.65 else "low"


def review_records(lines: list[Line], raw_candidates: list[Line]) -> list[dict]:
    accepted = {id(line) for line in raw_candidates}
    records: list[dict] = []
    for line in raw_candidates:
        memberships = [policy for policy in ("minimal", "publisher", "detailed") if line in apply_policy(raw_candidates, policy)]
        records.append({
            "decision": "accepted",
            "text": line.text,
            "page": line.page,
            "level": line.level,
            "confidence": line.confidence,
            "confidence_tier": line.confidence_tier,
            "role": line.role,
            "policies": memberships,
            "evidence": line.reasons,
        })
    for line in lines:
        if id(line) in accepted or not (2.5 <= line.score < 4.5):
            continue
        records.append({
            "decision": "rejected",
            "text": line.text,
            "page": line.page,
            "level": line.level,
            "confidence": round(max(0.2, line.score / 8), 3),
            "confidence_tier": "low",
            "role": line.role,
            "policies": [],
            "evidence": line.reasons,
            "rejection_reasons": ["below candidate threshold"],
        })
    return sorted(records, key=lambda item: (item["page"], 0 if item["decision"] == "accepted" else 1, item["text"]))


def policy_report(raw_candidates: list[Line], selected: list[Line], policy: str) -> dict:
    selected_ids = {id(line) for line in selected}
    omitted = []
    for line in raw_candidates:
        if id(line) in selected_ids:
            continue
        reasons = []
        if line.role in {"document_title", "abstract", "contents"}:
            reasons.append(f"{line.role} excluded by {policy} policy")
        if "decimal child in appendix column" in line.reasons:
            reasons.append("appendix detail excluded")
        if line.level and policy == "minimal" and line.level > 1:
            reasons.append("below minimal-policy depth")
        if not reasons:
            reasons.append("excluded by policy controls")
        omitted.append({"line_id": line.line_id, "text": line.text, "page": line.page, "reasons": reasons})
    return {"policy": policy, "detected_count": len(raw_candidates), "included_count": len(selected), "omitted_count": len(omitted), "omitted": omitted}


def multiline_blocks(candidates: list[Line]) -> list[MultilineBlock]:
    return [
        MultilineBlock(
            block_id=f"b{index}", page=line.page, text=line.text,
            source_line_ids=list(line.source_line_ids or ([line.line_id] if line.line_id else [])),
            x0=line.x0, x1=line.x1, top=line.top, bottom=line.bottom,
        )
        for index, line in enumerate(candidates, 1)
    ]


def unicategory(char: str) -> str:
    # Kept behind a tiny helper so extraction remains easy to port and test.
    import unicodedata
    return unicodedata.category(char)


def build_ocr_plan(pdf: Path, inspections: list[PageInspection], mode: str) -> dict:
    image_pages = [item.page for item in inspections if item.extraction_mode == "image-only"]
    degraded_pages = [item.page for item in inspections if item.corrupted_text_ratio >= 0.03]
    target_pages = [item.page for item in inspections] if mode == "force" else sorted(set(image_pages + degraded_pages))
    recommended = bool(target_pages) and mode != "never"
    return {
        "mode": mode,
        "status": "recommended" if recommended else "disabled" if target_pages else "not_needed",
        "target_pages": target_pages,
        "estimated_page_count": len(target_pages),
        "command_preview": [
            "ocrmypdf", "--skip-text", "--pages", ",".join(map(str, target_pages)),
            str(pdf), f"{pdf.stem}_ocr.pdf",
        ] if recommended else [],
        "executed": False,
    }


def infer(lines: list[Line]) -> tuple[list[Line], dict[int, str]]:
    if not lines:
        return [], {}
    style_chars: Counter[str] = Counter()
    style_lines: Counter[str] = Counter()
    style_pages: dict[str, set[int]] = defaultdict(set)
    for line in lines:
        line.style_key = f"{line.font}|{line.size:.1f}"
        style_chars[line.style_key] += line.char_count
        style_lines[line.style_key] += 1
        style_pages[line.style_key].add(line.page)
    body_style = style_chars.most_common(1)[0][0]
    body_size = float(body_style.rsplit("|", 1)[1])
    body_font = body_style.rsplit("|", 1)[0]
    page_roles = detect_page_roles(lines, body_size)
    numbering_grammar = infer_numbering_grammar(lines)
    positive_style_counts = [count for count in style_lines.values() if count > 1]
    recurring_cutoff = _median(positive_style_counts, 2)

    gap_values = [line.gap_above or 0 for line in lines if line.style_key == body_style]
    typical_gap = max(1.0, _median(gap_values, 1.0))

    # Learn display styles from the document itself. Requiring a measurable
    # size contrast gates out the many rare fonts used by equations.
    display_style_support: Counter[str] = Counter()
    for line in lines:
        alpha_ratio = sum(ch.isalpha() for ch in line.text) / max(1, len(line.text))
        visually_distinct = line.size >= body_size * 1.08 or is_emphasized_font(line.font)
        structurally_repeated = (numbering_level(line.text) or 0) >= 2
        if (visually_distinct or structurally_repeated) and 3 <= line.char_count <= 120 and alpha_ratio >= 0.45:
            display_style_support[line.style_key] += 1
    display_styles = {style for style, count in display_style_support.items() if count >= 2}

    candidates: list[Line] = []
    by_page: dict[int, list[Line]] = defaultdict(list)
    for item in lines:
        by_page[item.page].append(item)
    for line in lines:
        line.cluster_count = style_lines[line.style_key]
        relative_size = line.size / body_size if body_size else 1.0
        level_hint = structural_level(line.text, numbering_grammar)
        score = 0.0
        reasons: list[str] = []

        peers = sorted(column_peers(line, by_page[line.page]), key=lambda item: (item.top, item.x0))
        peer_gaps = [item.gap_above or 0 for item in peers]
        gap_change = robust_outlier(line.gap_above or 0, peer_gaps)
        following = next((item for item in peers if item.top >= line.bottom), None)
        resumes_body = following is not None and following.style_key == body_style
        short_display_transition = (
            line.char_count <= 100
            and resumes_body
            and (line.style_key != body_style or gap_change)
        )
        transition_count = 0
        if following is not None:
            transition_count += line.font != following.font
            transition_count += abs(line.size - following.size) >= 0.7
            transition_count += abs(line.x0 - following.x0) >= 14
            transition_count += abs((line.x1 - line.x0) - (following.x1 - following.x0)) >= 40
        alpha_ratio_local = sum(ch.isalpha() for ch in line.text) / max(1, len(line.text))
        alpha_tokens = sum(any(ch.isalpha() for ch in token) for token in line.text.split())
        math_ratio_local = sum(ch in "=+−∑∫√^_{}[]|⟩⟨" for ch in line.text) / max(1, len(line.text))
        letter_count = sum(ch.isalpha() for ch in line.text)
        italic_oneoff = (
            is_display_font(line.font)
            and not is_emphasized_font(line.font)
            and style_lines[line.style_key] == 1
        )
        visual_contrast = relative_size >= 1.05 or is_emphasized_font(line.font) or italic_oneoff
        page_top_display = (
            line.page > 1
            and line.top <= line.page_height * 0.16
            and short_display_transition
            and alpha_tokens >= 2
            and letter_count >= 8
            and alpha_ratio_local >= 0.55
            and math_ratio_local <= 0.03
            and visual_contrast
        )
        local_structure = (
            (gap_change or page_top_display)
            and short_display_transition
            and transition_count >= 2
            and alpha_tokens >= 2
            and letter_count >= 8
            and alpha_ratio_local >= 0.55
            and math_ratio_local <= 0.03
            and visual_contrast
        )
        novel_change_point = local_structure and line.style_key not in display_styles
        ocr_display = (
            line.extraction_mode == "ocr-layer"
            and relative_size >= 1.30
            and short_display_transition
        )

        if line.style_key not in display_styles and not novel_change_point and not ocr_display:
            continue

        if relative_size >= 1.18:
            score += 2.4
            reasons.append(f"size {relative_size:.2f}x body")
        elif relative_size >= 1.08:
            score += 1.2
            reasons.append(f"size {relative_size:.2f}x body")
        if is_emphasized_font(line.font):
            score += 2.0
            reasons.append("emphasized font")
        elif italic_oneoff:
            score += 1.0
            reasons.append("display italic font")
        if line.font != body_font:
            score += 1.3
            reasons.append("non-body font")
        if 2 <= line.cluster_count <= max(14, recurring_cutoff * 3):
            score += 1.2
            reasons.append(f"stable rare style ({line.cluster_count} lines)")
        if level_hint is not None:
            score += 1.8
            reasons.append(f"numbering depth {level_hint}")
        if (line.gap_above or 0) >= typical_gap * 1.6:
            score += 0.8
            reasons.append("large gap above")
        if gap_change and (novel_change_point or ocr_display):
            score += 1.5
            reasons.append("column-local whitespace change point")
        if short_display_transition and (novel_change_point or ocr_display):
            score += 1.2
            reasons.append("short display line followed by body resumption")
        if transition_count >= 2 and (novel_change_point or ocr_display):
            score += min(1.2, transition_count * 0.3)
            reasons.append(f"{transition_count} local style/geometry transitions")
        if ocr_display:
            score += 0.8
            reasons.append("OCR word-box height display change")
        if len(line.text) <= 100:
            score += 0.5
            reasons.append("title-like length")
        elif len(line.text) > 180:
            score -= 2.5
            reasons.append("paragraph-like length")
        if line.text.endswith((".", ",", ";", ":")) and level_hint is None:
            score -= 1.0
            reasons.append("sentence punctuation")
        math_ratio = sum(ch in "=+−∑∫√^_{}[]" for ch in line.text) / max(1, len(line.text))
        if math_ratio > 0.06:
            score -= 2.5
            reasons.append("math-like")
        if line.repeated_furniture:
            score -= 5.0
            reasons.append("repeated page furniture")
        if line.page == 1 and line.top < line.page_height * 0.22 and level_hint is None:
            score -= 1.2
            reasons.append("title/author region")
        is_contents_anchor = line.text.strip().casefold() in {"contents", "table of contents"}
        if is_printed_toc_entry(line, by_page[line.page], page_roles.get(line.page, "body")):
            # TOC entries are supervision, not body destinations. Keep their
            # evidence on the raw line but never let strong typography or a
            # change point promote the printed entry itself.
            score = min(score - 6.0, 0.0)
            reasons.append("printed TOC page")

        line.score = round(score, 2)
        if level_hint is None and line.extraction_mode == "ocr-layer":
            if relative_size >= 1.30:
                level_hint = 1
                reasons.append("OCR major heading height cluster")
            elif relative_size >= 1.12:
                level_hint = 2
                reasons.append("OCR minor heading height cluster")
        line.level = level_hint
        line.reasons = reasons
        role_scores = {"heading": max(0.0, min(1.0, score / 8.0))}
        if is_contents_anchor:
            line.role = "contents"
            role_scores["contents"] = 1.0
        elif line.text.strip().casefold() == "abstract" and line.page == 1:
            line.role = "abstract"
            role_scores["abstract"] = 1.0
        elif (
            line.page == 1
            and line.top < line.page_height * 0.22
            and relative_size >= 1.25
            and level_hint is None
            and len(style_pages[line.style_key]) == 1
        ):
            line.role = "document_title"
            role_scores["document_title"] = min(1.0, relative_size / 1.5)
        line.role_scores = role_scores
        if score >= 4.5:
            candidates.append(line)

    # Self-supervised label propagation: a strongly supported recurring style
    # can rescue a sibling line, but only in body regions and with local evidence.
    strong_styles = Counter(line.style_key for line in candidates if line.score >= 5.0)
    for line in lines:
        if line in candidates or not strong_styles[line.style_key]:
            continue
        if line.page == 1 and line.top < line.page_height * 0.12:
            continue
        if line.char_count <= 100 and (numbering_level(line.text) is not None or (line.gap_above or 0) >= typical_gap * 1.6):
            line.score = round(line.score + 1.4, 2)
            line.reasons.append("label propagation from heading style")
            if line.score >= 4.5:
                candidates.append(line)

    candidates = toc_supervised_candidates(lines, candidates, page_roles, numbering_grammar)
    candidates = counterfactual_sequence_repair(lines, candidates)
    candidates = join_multiline_candidates(candidates)
    candidates = compose_book_labels(candidates)
    candidates = assign_unnumbered_levels(candidates)
    candidates = repair_hierarchy(candidates, numbering_grammar)
    candidates = optimize_hierarchy(candidates)
    return sorted(candidates, key=reading_order_key), page_roles


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("pdf", type=Path)
    parser.add_argument("--pages", default="1-10", help="inclusive page range, e.g. 1-10")
    parser.add_argument(
        "--policy",
        choices=("minimal", "publisher", "detailed", "custom"),
        default="publisher",
        help="bookmark detail policy (default: publisher)",
    )
    parser.add_argument("--pretty", action="store_true")
    parser.add_argument("--max-depth", type=int)
    parser.add_argument("--include-title", action="store_true")
    parser.add_argument("--include-abstract", action="store_true")
    parser.add_argument("--include-contents", action="store_true")
    parser.add_argument("--exclude-references", action="store_true")
    parser.add_argument("--exclude-appendix-details", action="store_true")
    parser.add_argument("--exclude-unnumbered", action="store_true")
    parser.add_argument("--ocr", choices=("auto", "never", "force"), default="never")
    args = parser.parse_args()
    first, last = (int(part) for part in args.pages.split("-", 1))
    if first < 1 or last < first:
        parser.error("--pages must be an ascending 1-based range")

    started = time.perf_counter()
    words: list[WordObject] = []
    style_runs: list[StyleRun] = []
    inspections: list[PageInspection] = []
    lines = extract_lines(args.pdf, first, last, words, style_runs, inspections)
    annotate_geometry(lines)
    regions = build_page_regions(lines)
    mark_repeated_furniture(lines, last - first + 1)
    page_templates = classify_page_templates(lines)
    raw_candidates, page_roles = infer(lines)
    calibrate_confidence(raw_candidates)
    policy_options = PolicyOptions(
        max_depth=args.max_depth,
        include_title=args.include_title or args.policy == "detailed",
        include_abstract=args.include_abstract or args.policy == "detailed",
        include_contents=args.include_contents or args.policy == "detailed",
        include_references=not args.exclude_references,
        include_appendix_details=not args.exclude_appendix_details and args.policy != "publisher",
        include_unnumbered=not args.exclude_unnumbered,
    )
    candidates = apply_policy(raw_candidates, args.policy, policy_options)
    peak_rss = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
    # macOS reports bytes; Linux and most BSD-derived Python builds report KiB.
    peak_memory_mb = peak_rss / (1024 * 1024) if sys.platform == "darwin" else peak_rss / 1024
    output = {
        "schema_version": "autotoc-ir-v1",
        "pdf": str(args.pdf),
        "pages": [first, last],
        "line_count": len(lines),
        "policy": args.policy,
        "policy_options": asdict(policy_options),
        "policy_report": policy_report(raw_candidates, candidates, args.policy),
        "page_roles": page_roles,
        "page_templates": page_templates,
        "page_inspections": [asdict(item) for item in inspections],
        "ocr_plan": build_ocr_plan(args.pdf, inspections, args.ocr),
        "regions": [asdict(region) for region in regions],
        "words": [asdict(word) for word in words],
        "style_runs": [asdict(run) for run in style_runs],
        "multiline_blocks": [asdict(block) for block in multiline_blocks(raw_candidates)],
        "candidates": [asdict(candidate) for candidate in candidates],
        "raw_candidates": [asdict(candidate) for candidate in raw_candidates],
        "review": review_records(lines, raw_candidates),
        "performance": {
            "runtime_seconds": round(time.perf_counter() - started, 4),
            "peak_memory_mb": round(peak_memory_mb, 2),
        },
    }
    print(json.dumps(output, indent=2 if args.pretty else None, ensure_ascii=False))


if __name__ == "__main__":
    main()
