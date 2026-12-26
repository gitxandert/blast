# Driving Descant from a program

`dsc --card` prints the language card and exits. `dsc --agent [ASSETS_DIR]` starts a session without the terminal UI: it reads one JSON object per line on stdin and writes one JSON object per line on stdout. Everything else (track list, output device, latency) goes to stderr, so stdout is only JSON lines.

Requests (unknown keys are ignored; `id` is any JSON number or string, echoed back, or `null` if missing):

```json
{"id": 7, "script": "voice kick from \"kick\"\nkick { seq pat 1 2 3 4 in 4 | trig }\nstart kick"}
{"id": 8, "check": "kick { lfo w dpth=0.3 to=pan freq=8b }"}
{"id": 9, "script": "kick gain=1"}
```

- `script`: checked whole against a copy of the session, then applied; if anything is wrong nothing is applied. What `state`, `help` and `source NAME read` print is in `output`.
- `check`: checked against a copy of the session, nothing applied.

Answers:

```json
{"id": 7, "ok": true, "output": "", "warnings": []}
{"id": 8, "ok": false, "errors": [{"code": "E401", "line": 1, "col": 14, "message": "lfo has no setting 'dpth'", "suggestion": "did you mean 'depth'?"}]}
{"id": 9, "ok": true, "output": "", "warnings": [{"code": "W101", "line": 1, "col": 1, "message": "'kick' is already as stated"}]}
```

An error may also carry `file` (when it is in a sourced file). A line that is not a JSON object with a string `script` or `check` is answered with code `J001` ("not a request: ..."); a failure that is not a language error (a full command queue) has line and col 0.

Notices have an `event` and no `id`:

```json
{"event": "warn", "message": "Warn: tempo not active for voice 'kick'"}
{"event": "buf", "message": "buf take: wrote take.wav (0:42, 8.1 MB)"}
{"event": "info", "message": "..."}
{"event": "script", "ok": true, "output": ""}
{"event": "quit"}
```

`info` is what scripts running in the background and waiting lines report: a skipped or dropped line, a warning. `script` is the result of `--script`, which runs before the first request. `quit` (or `exit`) as a script, end of stdin, SIGTERM or a failed audio stream ends the session (running takes with `to=` are written first); `{"event":"quit"}` is the last line. History does not exist in agent mode (`source NAME history` is ignored).
