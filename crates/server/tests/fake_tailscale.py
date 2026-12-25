#!/usr/bin/env python3
"""Plays `tailscale` for the tests: a connected computer named mac.tail.ts.net that serves
nothing yet and accepts every route."""
import json
import sys

args = sys.argv[1:]

if args[:1] == ["status"]:
    print(json.dumps({"BackendState": "Running", "Self": {"DNSName": "mac.tail.ts.net.", "CapMap": {"https": None}}}))
elif args[:2] == ["serve", "status"]:
    print("{}")
elif args[:1] == ["serve"]:
    sys.exit(0)
else:
    sys.exit("unknown command")
