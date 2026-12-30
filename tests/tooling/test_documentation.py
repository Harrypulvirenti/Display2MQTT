"""Offline checks for the public Markdown pages and the Windows walkthrough."""
import re
import unittest
from html.parser import HTMLParser
from pathlib import Path
from unittest.mock import Mock
from urllib.parse import unquote, urlsplit

ROOT = Path(__file__).resolve().parents[2]
DOCS = ROOT / "docs"
USER = [ROOT / "README.md"] + [DOCS / (name + ".md") for name in
        ("guide", "installation", "tray", "recovery", "troubleshooting", "limits", "home-assistant")]
PAGES = [USER[0], ROOT / "SECURITY.md", ROOT / "CONTRIBUTING.md", ROOT / "AGENTS.md",
         ROOT / "CLAUDE.md", *DOCS.rglob("*.md"), *ROOT.glob("crates/*/README.md"),
         ROOT / ".github/release-notes.md"]


def prose(page):
    return re.sub(r"^```.*?^```[ \t]*$", "", page.read_text(encoding="utf-8"), flags=re.M | re.S)


class HTMLLinks(HTMLParser):
    def __init__(self):
        super().__init__()
        self.targets = []

    def handle_starttag(self, tag, attrs):
        values = dict(attrs)
        if tag == "a" and "href" in values:
            self.targets.append((False, "", values["href"] or ""))
        elif tag == "img":
            self.targets.append((True, values.get("alt") or "", values.get("src") or ""))


def links(page):
    body = prose(page)
    for image, alt, url in re.findall(r'(!?)\[([^\]]*)\]\(([^)]+)\)', body):
        yield bool(image), alt, url
    html = HTMLLinks()
    html.feed(body)
    html.close()
    yield from html.targets
    for url in re.findall(r"^\[[^]]+\]:\s+(\S+)", body, re.M):
        yield False, "", url


def anchors(page):
    used = set()
    for title in re.findall(r"^#+ (.+)$", prose(page), re.M):
        base = re.sub(r"[^\w -]", "", title.lower()).replace(" ", "-")
        slug = base
        n = 0
        while slug in used:
            n += 1
            slug = f"{base}-{n}"
        used.add(slug)
    return used


class Documentation(unittest.TestCase):
    def check_target(self, page, url):
        parts = urlsplit(url)
        path = unquote(parts.path)
        target = (page.parent / path).resolve() if path else page
        self.assertTrue(url and not Path(path).is_absolute() and ROOT in target.parents
                        and target.exists(), f"{page.name}: {url}")
        # A case-insensitive checkout can hide broken links on the website.
        folder = ROOT
        for item in target.relative_to(ROOT).parts:
            self.assertIn(item, [entry.name for entry in folder.iterdir()])
            folder = folder / item
        if parts.fragment:
            self.assertIn(unquote(parts.fragment), anchors(target), f"{page.name}: {url}")

    def test_relative_links(self):
        for page in PAGES:
            for image, _, url in links(page):
                if not image and not urlsplit(url).scheme:
                    with self.subTest(page=page.name, link=url):
                        self.check_target(page, url)

    def test_html_links(self):
        page = Mock()
        page.read_text.return_value = """
            <a class="doc" href="docs/missing.html">Missing</a>
            <A HREF = 'docs/guide.md#missing'>Bad heading</A>
            <a href=docs/guide.md#try-a-layout>Valid</a>
        """
        urls = [url for image, _, url in links(page) if not image]
        self.assertEqual(urls, ["docs/missing.html", "docs/guide.md#missing",
                                "docs/guide.md#try-a-layout"])
        for url in urls[:2]:
            with self.assertRaises(AssertionError):
                self.check_target(USER[0], url)
        self.check_target(USER[0], urls[2])

    def test_picture_links(self):
        for page in PAGES:
            for image, alt, url in links(page):
                if image:
                    self.assertTrue(alt.strip(), page)
                    self.check_target(page, url)
                    self.assertTrue((page.parent / unquote(urlsplit(url).path)).is_file(), url)

    def test_user_pictures(self):
        pictures = set()
        for page in USER:
            images = [url for image, _, url in links(page) if image]
            if page == USER[0]:
                self.assertEqual(len(images), 1)
            pictures.update((page.parent / url).resolve() for url in images)
        self.assertLessEqual(len(pictures), 4)
        self.assertLess(sum(p.stat().st_size for p in pictures), 1_000_000)
        for picture in pictures:
            data = picture.read_bytes()
            self.assertEqual(data[:16], b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")
            self.assertEqual(data[-8:], b"IEND\xaeB`\x82")

    def test_window_labels(self):
        # Bold in the walkthrough is reserved for exact Display2MQTT labels.
        source = ROOT / "crates/ui/src/text"
        labels = set(re.findall(r'property <string> [\w-]+: "([^"]+)"',
                                (source / "english.slint").read_text(encoding="utf8")))
        labels.update(messages())
        for page in USER:
            for label in re.findall(r"\*\*(.+?)\*\*", prose(page), re.S):
                self.assertTrue(" ".join(label.split()) in labels, f"{page.name}: {label}")
        self.assertIn("**Keep layout**", prose(DOCS / "guide.md"))

    def test_program_messages(self):
        rows = re.findall(r"^\| (.*?) \|", prose(DOCS / "troubleshooting.md"), re.M)
        actual = messages()
        entries = [row for row in rows if row not in ("What you see", "---")]
        self.assertTrue(entries)
        for message in entries:
            self.assertTrue(message in actual, f"Unknown message: {message}")


def messages():
    text = (ROOT / "crates/ui/src/text/mod.rs").read_text(encoding="utf8")
    return set(re.findall(r'pub const \w+: &str =\s*"([^"]+)";', text))
