#!/usr/bin/env python3
"""Check text destined for public PRs or commits without printing its contents."""

import html
import ipaddress
import re
import sys
from pathlib import Path
from urllib.parse import unquote

PATTERNS = {
    "email": r"(?<![\w.%+-])[\w.%+-]+@[\w.-]+\.[\w-]+",
    "local path": (
        r"\bfile:/|(?<![\w/])(?:~|\$HOME|\$\{HOME\}|%USERPROFILE%)[/\\]"
        r"|(?<![\w/])/(?:Users|home|root|tmp|private|var|etc|opt|Volumes|mnt|media|"
        r"Applications|Library|usr|run|srv|storage|System)/"
        r"|\b[A-Z]:[/\\](?!/)|\\\\[^\s\\]+\\[^\s]+"
    ),
    "local host": r"(?<![\w.-])(?:localhost|[\w.-]+\.(?:local|internal|lan))\b",
    "secret": (
        r"\b(?:gh[pousr]_\w{20,}|github_pat_\w{20,}|sk-(?:proj-)?[\w-]{20,}"
        r"|(?:AKIA|ASIA)[A-Z0-9]{16}|xox[baprs]-[\w-]{10,})\b"
        r"|-----BEGIN (?:[A-Z ]+ )?PRIVATE KEY-----"
        r"|\b(?:api[_-]?key|(?:access[_-]?|refresh[_-]?)?token|password|passwd|"
        r"(?:client[_-]?)?secret|aws_secret_access_key)\b['\"]?\s*[:=]\s*['\"]?[^\s'\"]+"
        r"|\b(?:bearer|basic)\s+[\w.+/=-]{12,}|://[^/\s:]+:[^/\s@]+@"
    ),
}
COMPILED = [(category, re.compile(pattern, re.I)) for category, pattern in PATTERNS.items()]
IPV4 = re.compile(r"(?<![\w.])(?:\d{1,3}\.){3}\d{1,3}(?!\w|\.\d)")
IPV6 = re.compile(r"(?<![\w:])(?:\[[0-9a-fA-F:]+\]|(?:[0-9a-fA-F]{0,4}:){2,}[0-9a-fA-F:]*)(?![\w:])")


def findings(line):
    # Include Markdown link destinations and encoded text in the same check.
    line = html.unescape(unquote(line))
    categories = {category for category, pattern in COMPILED if pattern.search(line)}
    for match in list(IPV4.finditer(line)) + list(IPV6.finditer(line)):
        try:
            address = ipaddress.ip_address(match.group().strip("[]"))
        except ValueError:
            continue
        if address.is_private or address.is_loopback or address.is_link_local:
            categories.add("local address")
    return sorted(categories)


def main(paths):
    if not paths:
        print("Provide one or more UTF-8 text files.", file=sys.stderr)
        return 2
    failed = False
    for ordinal, path in enumerate(paths, 1):
        try:
            content = Path(path).read_text(encoding="utf-8")
        except (OSError, UnicodeError, ValueError):
            print(f"input {ordinal}: unreadable", file=sys.stderr)
            failed = True
            continue
        if not content.strip():
            print(f"input {ordinal}: empty", file=sys.stderr)
            failed = True
            continue
        for number, line in enumerate(content.splitlines(), 1):
            for category in findings(line):
                print(f"input {ordinal}, line {number}: {category}", file=sys.stderr)
                failed = True
    return int(failed)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
