"""Validate links in rendered guide pages without contacting external sites."""

from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import unquote, urlsplit


class Page(HTMLParser):
    def __init__(self):
        super().__init__()
        self.ids = set()
        self.links = []

    def handle_starttag(self, tag, attrs):
        for key, value in attrs:
            if key == "id":
                self.ids.add(value)
            elif key in ("href", "src") and value:
                self.links.append((self.getpos()[0], value))


def check(root):
    pages = {}
    for path in root.rglob("*.html"):
        # Rustdoc owns its internal navigation. Check guide links into it below.
        if path.is_relative_to(root / "api"):
            continue
        page = Page()
        page.feed(path.read_text(encoding="utf-8"))
        pages[path] = page

    if root / "index.html" not in pages:
        raise SystemExit("Missing guide index.html")

    errors = []
    for path, page in pages.items():
        for line, link in page.links:
            url = urlsplit(link)
            if url.scheme or url.netloc:
                continue
            base = root if url.path.startswith("/") else path.parent
            target = (base / unquote(url.path.lstrip("/"))).resolve() if url.path else path
            if target.is_dir():
                target /= "index.html"
            if not target.is_relative_to(root) or not target.is_file():
                errors.append(f"{path.name}:{line}: missing file {link}")
            elif target in pages and url.fragment and unquote(url.fragment) not in pages[target].ids:
                errors.append(f"{path.name}:{line}: missing anchor {link}")
    if errors:
        raise SystemExit("\n".join(errors))
    print(f"Checked local links in {len(pages)} guide pages")


if __name__ == "__main__":
    check(Path("target/guide").resolve())
