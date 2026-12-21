# Cloud backend protocol (draft, v1)

The optional paid backend is for machines that cannot run the local models.
The **client** (`crates/tolmachuk-cloud`) is open source so users can audit what
leaves their machine; the server, accounts and billing are closed.

Status in this prototype: the client validates its config and the message
types are defined (`ClientMessage`, `ServerMessage`), but no network transport
is implemented. A session that uses `kind = "cloud"` fails at start with a
clear error.

## Config

```toml
[engines.mt_cloud]
role = "mt"                 # asr | mt | tts | s2s; one engine per role
kind = "cloud"
endpoint = "wss://api.example.invalid/v1/translate"   # wss:// or https:// only
api_key_env = "TOLMACHUK_CLOUD_KEY"   # the key itself is never written to the config
```

Roles can be mixed freely: local ASR + cloud MT + local TTS is a valid session,
and so is a single cloud `s2s` engine.

## Transport

One WebSocket per session stream (per direction of a conversation).

* Auth: `Authorization: Bearer <key>` on the upgrade request.
* Text frames: JSON objects tagged by `"type"` (snake_case).
* Binary frames: audio. Client → server: 16 kHz mono signed 16-bit LE.
  Server → client: mono s16le at the rate given in `audio_start`.

## Messages

Client → server:

| type | fields | meaning |
|------|--------|---------|
| `hello` | `protocol`, `role`, `session`, `source_lang`, `target_lang`, `sample_rate` | first frame; `role` = asr/mt/tts/s2s |
| (binary) | PCM | audio of the current utterance (asr, s2s) |
| `end_of_utterance` | | the local VAD closed the utterance |
| `translate` | `id`, `text` | mt only |
| `speak` | `id`, `text`, `voice?` | tts only |
| `bye` | | close the stream |

Server → client:

| type | fields | meaning |
|------|--------|---------|
| `ready` | `session_id` | after `hello` |
| `transcript` | `text`, `is_final` | asr, s2s |
| `translation` | `id?`, `text`, `is_final` | mt, s2s; partials allowed |
| `audio_start` | `id?`, `sample_rate` | followed by binary frames |
| `audio_end` | `id?` | |
| `usage` | `seconds`, `characters` | for the billing display |
| `error` | `code`, `message` | e.g. `quota_exceeded`, `unsupported_language` |

## Open questions

* VAD on the client (saves bandwidth, already exists) vs. on the server
  (better quality): the protocol allows both, `end_of_utterance` is optional
  for s2s.
* Audio codec: raw PCM is simple; Opus would cut traffic about 10x.
* Reconnect and resume within a conversation (keep MT history server-side).
