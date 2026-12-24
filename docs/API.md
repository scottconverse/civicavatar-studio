# CivicAvatar local API

The app runs a small HTTP API on **127.0.0.1 only**. It is meant for programs on
this computer: curl, scripts and the `civic-avatar.exe mcp` server.
It is not reachable from other machines, even when the app is running.

## Where it listens

The port is `8787` unless `CIVICAVATAR_PORT` says otherwise. In the examples
below the app is on `http://127.0.0.1:8787`. Send no `Origin` header — that is
what a browser sends, and outside callers never need one.

```bash
curl http://127.0.0.1:8787/api/health
```

## The browser guard (what it blocks)

Every `/api` route is behind a guard against web pages. A page the user opens in a
browser must not be able to post a file to this app or read local files from it.

The guard answers **403** with a JSON body in plain words when:

- `Origin` is present and is not this app's own page. Allowed origins are
  `http://127.0.0.1:<port>`, `http://localhost:<port>`, `http://[::1]:<port>`
  and anything listed in `CIVICAVATAR_ALLOWED_ORIGINS` (comma separated, e.g.
  `http://localhost:5173` for the Vite dev server). `Origin: null` is refused.
- `Host` is present and is not `127.0.0.1:<port>`, `localhost:<port>` or
  `[::1]:<port>` (this stops DNS rebinding).
- `Sec-Fetch-Site: cross-site` is present (a request made by another site,
  including an `<img>`, `<video>` or form post).

```json
{ "error": "This request came from another website. The CivicAvatar API only accepts requests from this computer." }
```

Requests with no `Origin`, no `Sec-Fetch-Site` and no `Host` (as curl and the
MCP server send) pass. The Studio page at `/` and the UI at `/app` are not API
routes and are served normally.

Other routes return a plain-text error body with their status code, unless a
route says otherwise below.

## Routes

### `GET /api/health`

Liveness. No body needed.

```json
{
  "status": "ok",
  "runtime": "rust-native",
  "version": "1.1.3",
  "local_only": true,
  "update_check": false,
  "gpu": "AMD Radeon 8060S (ROCm 10.0)"
}
```

`version` is the app's build version. `update_check` is the opt-in setting
below; `local_only` is `true` when the update check is off (the app makes no
outbound calls), `false` when it is on.

```bash
curl http://127.0.0.1:8787/api/health
```

### `GET /api/settings` and `PUT /api/settings`

The app's saved settings. Today there is one: `update_check`, **off by
default**.

```bash
curl http://127.0.0.1:8787/api/settings
# { "update_check": false }

curl -X PUT http://127.0.0.1:8787/api/settings \
  -H "Content-Type: application/json" -d '{"update_check":true}'
# { "update_check": true }
```

### `GET /api/update`

The newest release, when the update check is on. Off means no network call at
all:

```json
{ "enabled": false, "current": "1.1.3" }
```

On:

```json
{
  "enabled": true,
  "current": "1.1.3",
  "latest": "v1.1.3",
  "newer": false,
  "url": "https://github.com/scottconverse/civicavatar-studio/releases/tag/v1.1.3",
  "checked_at": "2026-12-24T12:00:00Z",
  "error": null
}
```

- Versions compare as numbers (`0.10.0` is newer than `0.9.0`); a release is
  newer than its pre-release (`1.0.0` > `1.0.0-rc.1`).
- `url` is present only for an `https://github.com/` link.
- The answer is cached in memory for 24 hours. `?force=1` re-checks now (the
  Setup page's "Check now" button).
- Any problem (offline, a 404, bad JSON) still
  answers 200 with `error` in plain words and `newer: false`.
- The request has a 5 s timeout and the User-Agent `CivicAvatar-update-check`.
  It sends no cookies, no query data and nothing about the person.
- `CIVICAVATAR_UPDATE_URL` overrides the release URL (tests and the dev app
  point it at a stub).

```bash
curl http://127.0.0.1:8787/api/update
curl "http://127.0.0.1:8787/api/update?force=1"
```

### `GET /api/profiles`

The presenters, newest folder last. Response is an array:

| field | meaning |
| --- | --- |
| `id` | folder name, used everywhere as `profile_id` |
| `name` | display name (folder's `display_name.txt`, or the id) |
| `has_portrait` | a `portrait.png` exists |
| `has_voice` | a picked reference voice clip exists |
| `has_twin_footage` | a `twin_footage.mp4` exists (twin mode needs it) |
| `transcript` | text of the picked voice reference clip |
| `portrait_url`, `voice_url` | relative URLs, or `null` |
| `voice_refs` | which reference clips exist: `best`, `calm`, `energetic` |

```bash
curl http://127.0.0.1:8787/api/profiles
```

### `GET /api/backgrounds`

```json
{ "custom": ["Studio_Civic_Hall.jpg", "my-office.png"] }
```

Built-in backgrounds are not listed here; `custom` is the files in the
backgrounds folder. Upload one with a multipart `POST /api/backgrounds/upload`
(field `file`); the answer is `{"filename": "...", "bg_mode": "custom:<name>"}`.
A background's `bg_mode` value can be passed to a job below.

```bash
curl http://127.0.0.1:8787/api/backgrounds
```

### `POST /api/jobs` — make a video

JSON body. `script_text` is the only required field. The job is queued and the
call returns at once; poll `GET /api/jobs/:id` until `status` is `SUCCEEDED`,
`FAILED`, `CANCELLED` or `INTERRUPTED`. A video takes several minutes (it renders on the local GPU).

| field | type | default | notes |
| --- | --- | --- | --- |
| `script_text` | string | — | required, at least 2 characters (`text` is accepted as an alias) |
| `title` | string | `"Untitled Presenter Clip"` | used for the job id slug |
| `profile_id` | string | the only presenter, if there is exactly one | a presenter id from `GET /api/profiles`; required when there are two or more (else 400 "Pick a presenter.") |
| `mode` | string | `"photo"` | `"photo"` or `"twin"`; `"twin"` needs `twin_footage.mp4` |
| `pace` | number | `0.94` | speaking pace, clamped to 0.75–1.25 |
| `level_audio` | bool | `true` | normalise loudness |
| `trim_breaths` | bool | `true` | trim long pauses |
| `audio_only` | bool | `false` | no video, only the WAV |
| `model_type` | string | `"pro"` | `"lite"` or `"pro"` |
| `language` | string | `"English"` | full name or ISO code; English, Spanish, French, German, Portuguese, Italian, Chinese, Japanese, Korean |
| `aspect_ratio` | string | `"16:9"` | `"16:9"`, `"1:1"` or `"9:16"` |
| `bg_mode` | string | `"real_room"` | e.g. `"real_room"`, or `"custom:<file>"` from an upload |
| `layout` | string | `"center"` | `"center"` or `"pip_br"` |
| `captions` | bool | `false` photo / `true` twin | write `captions.srt` and `captions.vtt` |

The response is the new job, in the same shape as one item of
`GET /api/jobs` (below).

```bash
curl -X POST http://127.0.0.1:8787/api/jobs \
  -H "Content-Type: application/json" \
  -d '{"title":"Town update","profile_id":"town-clerk","script_text":"Good evening. Here is the news from town hall.","mode":"photo","language":"English","aspect_ratio":"16:9","captions":true}'
```

```json
{ "id": "town-update-a1b2c3", "status": "QUEUED", "stage": "Waiting for GPU queue", "progress_pct": 0.0, "...": "..." }
```

### `GET /api/jobs`

The 60 newest jobs, newest first. Each item is:

| field | meaning |
| --- | --- |
| `id` | job id |
| `title`, `script_text` | as submitted |
| `profile_id`, `mode`, `language`, `aspect_ratio`, `bg_mode`, `layout` | as submitted |
| `pace`, `level_audio`, `trim_breaths`, `audio_only`, `model_type`, `captions` | as submitted (booleans stored as 0/1) |
| `status` | `QUEUED`, `RUNNING`, `SUCCEEDED`, `FAILED`, `CANCELLED` or `INTERRUPTED` (the app restarted during the render) |
| `stage` | a plain-words line for a person |
| `progress_pct` | 0–100 |
| `chunk_current`, `chunk_total` | progress in render chunks |
| `output_mp4`, `output_wav`, `log_path`, `partial_mkv` | local file paths, or `null` |
| `duration_sec`, `peak_vram_gib` | numbers, or `null` |
| `error_msg` | a plain-words failure, or `null` |
| `created_at`, `updated_at` | Unix seconds |

```bash
curl http://127.0.0.1:8787/api/jobs
```

### `GET /api/jobs/:id`

One job, the same JSON as one item of `GET /api/jobs`, plus an `outputs`
object holding the absolute local paths of the files that exist on this
computer:

```json
{
  "id": "town-update-a1b2c3",
  "status": "SUCCEEDED",
  "...": "...",
  "outputs": {
    "video": "C:\\Users\\you\\AppData\\Local\\CivicAvatar\\private-outputs\\studio\\town-update-a1b2c3.mp4",
    "captions_srt": "C:\\Users\\you\\AppData\\Local\\CivicAvatar\\private-outputs\\studio\\town-update-a1b2c3.srt",
    "captions_vtt": "C:\\Users\\you\\AppData\\Local\\CivicAvatar\\private-outputs\\studio\\town-update-a1b2c3.vtt"
  }
}
```

Keys are left out when the file does not exist (no captions, no video yet).
**404** with `{"error":"There is no job with id \"...\"."}` when the id is
unknown.

```bash
curl http://127.0.0.1:8787/api/jobs/town-update-a1b2c3
```

### Job files

| route | answer |
| --- | --- |
| `GET /api/jobs/:id/video` | the finished MP4 (supports byte ranges), 404 if not ready |
| `GET /api/jobs/:id/audio` | the WAV, 404 if none |
| `GET /api/jobs/:id/thumb` | a JPG still from the video (made on first request), 404 if none |
| `GET /api/jobs/:id/captions.srt` | SubRip captions, 404 if the job wrote none |
| `GET /api/jobs/:id/captions.vtt` | WebVTT captions, 404 if none |
| `GET /api/jobs/:id/logs` | `{"id":"...","logs":"..."}` — the last 12000 characters of the job log; empty string when there is no log |

`GET /api/backgrounds/:file` serves one uploaded background image or video.

### `POST /api/jobs/:id/cancel`

Asks the worker to stop a queued or running job.
`{"cancelled": true, "id": "..."}`. **400** when the job is not running or
queued.

```bash
curl -X POST http://127.0.0.1:8787/api/jobs/town-update-a1b2c3/cancel
```

### `POST /api/jobs/:id/recover`

Saves a stored partial MKV as a recovered MP4. If the mastered WAV exists, the
app muxes it into the recovered video. On success the app updates the job's
video path, marks it `SUCCEEDED`, and returns `{"recovered_mp4":"..."}`.
The route returns 404 when the job or partial MKV record is missing and 500
when recovery muxing fails.

### `DELETE /api/jobs/:id`

Removes the job and its files. `{"deleted": true, "id": "..."}`. Deleting an
unknown id also answers `{"deleted": true, ...}`.

```bash
curl -X DELETE http://127.0.0.1:8787/api/jobs/town-update-a1b2c3
```

### `POST /api/script/draft`

Writes a spoken script with the chosen Writer (a local or cloud model). JSON
body:

| field | type | default | notes |
| --- | --- | --- | --- |
| `source` | string | — | `"topic"`, `"url"` or `"text"` |
| `value` | string | — | the topic, the link, or your notes |
| `seconds` | number | `60` | target length, clamped to 10–1800 |

Answer: `{"text": "...", "engine": "writer.ollama-cloud", "seconds_taken": 2.4}`.
**400** for a bad `source` or empty `value`; **502** when the Writer fails.

```bash
curl -X POST http://127.0.0.1:8787/api/script/draft \
  -H "Content-Type: application/json" \
  -d '{"source":"topic","value":"the new town library hours","seconds":45}'
```

### `POST /api/script/translate`

JSON body `{"text":"...","language":"Spanish"}`. Same answer shape as draft.
**400** for empty text or an unsupported language; **502** when the Writer
fails.

```bash
curl -X POST http://127.0.0.1:8787/api/script/translate \
  -H "Content-Type: application/json" \
  -d '{"text":"Good evening.","language":"Spanish"}'
```

## Engine settings and tests

- `GET /api/engines` returns the engine catalog, readiness, saved choices, and
  automatic order for each job. Automatic voice cloning prefers
  `voice.omnivoice`, with `voice.gufo` as the fallback. Gufo transcription is
  listed separately as `ears.gufo`.
- `PUT /api/engines/choice` saves a choice. Send `{"job":"voice","engine":"auto"}`
  for automatic voice selection or use a specific engine ID. The response
  contains the updated `choices` map.
- `POST /api/engines/voice.omnivoice/test` runs a short sample with OmniVoice
  and returns `ok`, `engine`, `seconds`, `summary`, and `output_url` on success.
  Use `voice.gufo` in the URL to test Gufo synthesis or `ears.gufo` to
  test transcription. A failed test returns
  `ok: false` and an `error` message.

## MCP server (`civic-avatar.exe mcp`)

The app's exe also speaks the Model Context Protocol over stdio, so Claude
Code, Codex or another MCP client can make videos by calling tools instead of
HTTP by hand. It starts no server, no GPU worker, no window and no browser:
it calls this same local API.

- Port: `--port N`, else `CIVICAVATAR_PORT`, else 8787.
- stdout carries only JSON-RPC; logs go to stderr.
- No `Origin` header is sent (the guard allows that).
- When the app is not running, every tool answers with text:
  `CivicAvatar is not running on port N. Start the CivicAvatar app first.`
  It does not start the app.

Tools: `list_presenters`, `list_backgrounds`, `make_video` (returns at once
with a job id), `job_status`, `job_result` (local file paths when the job has
SUCCEEDED), `cancel_job`. Every result is text; media is never sent.

Setup for Claude Code and Codex, and a JSON config example: [MCP](MCP.md).

## Make a video and wait (bash)

Submit, then poll every 10 seconds until the job finishes, then fetch the MP4.
A photo job on a warm GPU takes 3–7 minutes.

```bash
BASE=http://127.0.0.1:8787
JOB=$(curl -s -X POST $BASE/api/jobs \
  -H "Content-Type: application/json" \
  -d '{"title":"Town update","script_text":"Good evening. Here is the news from town hall."}' \
  | sed -E 's/.*"id":"([^"]+)".*/\1/')
echo "job: $JOB"

while true; do
  STATUS=$(curl -s $BASE/api/jobs/$JOB | sed -E 's/.*"status":"([^"]+)".*/\1/')
  echo "status: $STATUS"
  case "$STATUS" in
    SUCCEEDED|FAILED|CANCELLED|INTERRUPTED) break ;;
  esac
  sleep 10
done

curl -o town-update.mp4 $BASE/api/jobs/$JOB/video
```

The job JSON also carries the local path (`output_mp4`), so a program on this
computer can copy the file directly instead of downloading it.
