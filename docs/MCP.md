# CivicAvatar MCP server

`civic-avatar.exe mcp` runs a Model Context Protocol server over **stdio**.
Claude Code, Codex and other MCP clients can then make presenter videos on
this computer by calling tools. The server does not start the app: it calls
the **running** app's local API (see the [HTTP API](API.md)). Queued jobs use the app's saved Voice choice.
Automatic tries OmniVoice first and falls back to Gufo.

- Transport: stdio, newline-delimited JSON-RPC 2.0.
- stdout carries only protocol messages; logs go to stderr.
- It starts no web server, no GPU worker, no window and no browser.
- Port: `--port N`, else `CIVICAVATAR_PORT`, else `8787`.
- No `Origin` header is sent, which the local API's browser guard allows.
- If the app is not running, every tool answers with plain text:
  `CivicAvatar is not running on port N. Start the CivicAvatar app first.`
  It does not start the app for you.
- Every tool result is **text**. The server never sends images, audio or
  video, and never base64 media. `job_result` returns local file paths only.

## Tools

| tool | arguments | what it does |
| --- | --- | --- |
| `list_presenters` | none | id and name of each presenter (`GET /api/profiles`) |
| `list_backgrounds` | none | custom background names usable in `make_video` (`GET /api/backgrounds`) |
| `make_video` | `text` (required, 1–5000 chars), `presenter` (required id), `mode` `"photo"`\|`"twin"` (default `photo`), `language` (default `English`), `captions` (bool, default `true`), `background` (optional, photo mode only), `title` (optional) | queues a job (`POST /api/jobs`) and returns **at once** with a job id. The video is rendered in the background; a video takes about 3–7 minutes. |
| `job_status` | `job_id` | status, stage and progress (`GET /api/jobs/:id`) |
| `job_result` | `job_id` | when the job is `SUCCEEDED`: local paths of the video, `.srt` and `.vtt` (those that exist) |
| `cancel_job` | `job_id` | asks the app to stop a queued or running job (`POST /api/jobs/:id/cancel`) |

A typical model flow: `list_presenters` → `make_video` → `job_status` every
20–30 seconds → `job_result`.

## Add it to Claude Code

```bash
claude mcp add civicavatar -- "C:\path\to\civic-avatar.exe" mcp
```

Add `--port 8788` after `mcp` when the app is on a non-default port:

```bash
claude mcp add civicavatar -- "C:\path\to\civic-avatar.exe" mcp --port 8788
```

## Add it to Codex

```bash
codex mcp add civicavatar -- "C:\path\to\civic-avatar.exe" mcp
```

## JSON config example

The same server in an MCP client's JSON configuration (Claude Desktop style;
other clients use the same `command` / `args` shape):

```json
{
  "mcpServers": {
    "civicavatar": {
      "command": "C:\\path\\to\\civic-avatar.exe",
      "args": ["mcp", "--port", "8787"]
    }
  }
}
```

`--port` may be omitted when the app runs on 8787 or `CIVICAVATAR_PORT` is set
in the client's environment.

## Notes for integrators

- Start the CivicAvatar app first. The MCP server is a thin client of its
  local API and is idle until a tool is called.
- `make_video` returns a job id. Poll `job_status`; do not expect the video in
  the `make_video` reply.
- `job_result` gives absolute paths on this PC. `outputs` in
  `GET /api/jobs/:id` is the same list the tool prints.
- `background` must be a name from `list_backgrounds` and is only used in
  `photo` mode; twin jobs keep the footage's own room.
