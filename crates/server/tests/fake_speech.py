#!/usr/bin/env python3
"""Plays the speech worker for the tests. It writes what it is asked to `fake-speech` beside the
model, and hears `git hub um` and the number of samples. With a file `fake-speech-plan` there it
does as told: `gpu-fails` at work unless it runs on the CPU, or `hangs` when it should transcribe.
It speaks each line for half a second, and hears a word every tenth of one. `mute` lets it fail to
speak, `chokes` after the first line, and `slowly` makes it take its time for each."""
import json
import os
import struct
import sys
import time

source, sink = sys.stdin.buffer, sys.stdout.buffer
cpu = os.environ.get("TRANSCRIBE_BACKENDS") == "cpu"
folder, heard = "", 0


def reply(value):
    text = json.dumps(value).encode()
    sink.write(struct.pack("<I", len(text)) + text)
    sink.flush()


if sys.argv[2] == "discover":
    reply([{"id": "fake0", "name": "Fake GPU"}])
    sys.exit()

while lengths := source.read(8):
    size, audio = struct.unpack("<II", lengths)
    request = json.loads(source.read(size))
    samples = len(source.read(audio)) // 4
    kind = request["kind"]
    if kind.startswith("load"):
        folder = os.path.dirname(request["path"])
    with open(os.path.join(folder, "fake-speech"), "a") as calls:
        calls.write(json.dumps({**request, "samples": samples}) + "\n")
    plan = os.path.join(folder, "fake-speech-plan")
    told = open(plan).read() if os.path.exists(plan) else ""
    if kind == "load":
        reply({"reply": "loaded", "backend": "cpu" if cpu else "FakeGPU", "languages": ["en-US", "vi"], "supportsStreaming": "streaming" in request["path"],
               "supportsLongForm": True, "supportsTranslation": True, "supportsVocabulary": False})
    elif told == "gpu-fails" and not cpu and kind in ("feed", "transcribe"):
        reply({"reply": "failed", "error": "The GPU gave up."})
    elif kind == "transcribe":
        if told == "hangs":
            time.sleep(600)
        reply({"reply": "text", "text": f"git hub um {samples}"})
    elif kind.startswith("load"):
        reply({"reply": "ready", "backend": "fake", "languages": ["en", "vi"]})
    elif kind == "align":
        reply({"reply": "aligned", "words": [{"word": word, "start": at / 10, "end": (at + 1) / 10} for at, word in enumerate(request["text"].split())]})
    elif kind == "speak":
        ending = {"reply": "done"}
        for line in range(len(request["lines"])):
            if told == "mute" or (told == "chokes" and line):
                ending = {"reply": "failed", "error": "No voice."}
                break
            if told == "slowly":
                time.sleep(0.2)
            reply({"reply": "sound", "rate": 24000, "line": line, "bytes": 24000})
            sink.write(struct.pack("<h", 8000) * 12000)
            sink.flush()
            size, _ = struct.unpack("<II", source.read(8))
            if json.loads(source.read(size))["kind"] == "reset":
                break
        reply(ending)
    elif kind == "feed":
        heard += samples
        reply({"reply": "heard", "preview": {"committed": "git hub", "tentative": f" {heard}"}})
    elif kind == "finish":
        reply({"reply": "text", "text": f"git hub um {heard}"})
        heard = 0
    else:
        heard = 0
        reply({"reply": "done"})
