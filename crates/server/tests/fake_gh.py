#!/usr/bin/env python3
"""A `gh` for the server's tests: pull requests are kept in `pulls.json` beside it."""
import json
import os
import sys

STORE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "pulls.json")
args = sys.argv[1:]
pulls = json.load(open(STORE)) if os.path.exists(STORE) else []


def flag(name):
    return args[args.index(name) + 1]


if args == ["--version"]:
    print("gh version 9.9.9 (2026-01-01)")
elif args[:2] == ["auth", "status"]:
    print(json.dumps({"hosts": {"github.com": [{"state": "success", "active": True, "host": "github.com", "login": "tester"}]}}))
elif args[:2] == ["pr", "list"]:
    print(json.dumps([p for p in pulls if p["headRefName"] == flag("--head")]))
elif args[:2] == ["pr", "view"]:
    found = [p for p in pulls if str(p["number"]) == args[-1]]
    if not found:
        print("no pull requests found for %s" % args[-1], file=sys.stderr)
        sys.exit(1)
    print(json.dumps(found[0]))
elif args[:2] == ["pr", "create"]:
    number = len(pulls) + 1
    url = "https://github.com/acme/web/pull/%d" % number
    pulls.append({"number": number, "title": flag("--title"), "body": sys.stdin.read(), "url": url, "baseRefName": flag("--base"),
                  "headRefName": flag("--head"), "state": "OPEN", "isDraft": False, "isCrossRepository": False})
    json.dump(pulls, open(STORE, "w"))
    print(url)
else:
    print("unexpected: %s" % args, file=sys.stderr)
    sys.exit(2)
