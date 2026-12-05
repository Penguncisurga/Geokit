"""Print the CHANGELOG.md section of one version (without its heading); fail if it is missing or empty.

Used by .github/workflows/release.yml: the verify job checks the section exists before
anything is built, and the publish job uses it as the GitHub Release body.
"""
import re
import sys


def section(text, version):
    pattern = rf"^## \[{re.escape(version)}\][^\n]*\n(.*?)(?=^## \[|\Z)"
    m = re.search(pattern, text, re.S | re.M)
    return m.group(1).strip() if m else ""


if __name__ == "__main__":
    version = sys.argv[1]
    with open("CHANGELOG.md", encoding="utf-8") as fh:
        body = section(fh.read(), version)
    if not body:
        sys.exit(f"CHANGELOG.md has no [{version}] section")
    sys.stdout.reconfigure(encoding="utf-8")  # the notes hold non-ASCII; a cp1252 console would fail
    print(body)
