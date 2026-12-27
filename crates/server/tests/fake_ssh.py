#!/usr/bin/env python3
"""Plays `ssh` for the tests. What it does is told by the file `fake-ssh` beside the key it is
given: `refuse` the key, or be `lost` once after the tunnel opened; else the tunnel stays open."""
import os
import sys
import time

args = sys.argv[1:]
folder = os.path.dirname(args[args.index("-i") + 1])
plan = os.path.join(folder, "fake-ssh")
told = open(plan).read() if os.path.exists(plan) else ""


def say(text):
    print(text, file=sys.stderr, flush=True)


with open(os.path.join(folder, "fake-ssh-calls"), "a") as calls:
    calls.write(" ".join(args) + "\n")
say("debug1: Connecting to server.")
if told == "refuse":
    say("zerux@server: Permission denied (publickey).")
    sys.exit(255)
say("debug1: remote forward success for: listen " + args[args.index("-R") + 1])
if told == "lost":
    os.remove(plan)
    say("Timeout, server not responding.")
    sys.exit(255)
with open(os.path.join(folder, "fake-ssh-pid"), "w") as pid:
    pid.write(str(os.getpid()))
time.sleep(600)
