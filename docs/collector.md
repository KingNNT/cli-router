# llm-hub-collector

`llm-hub-collector` reads the usage that OpenCode, Claude Code and Codex record on a
machine and sends it to the hub. The web UI shows it under **Local usage**, priced with the
hub's pricing table. One run sends what is new since the last run and exits; schedule it to
keep the view current.

## What it reads and sends

| source | read from | row id |
|---|---|---|
| OpenCode | `~/.local/share/opencode/opencode.db` (read-only) | the message id |
| Claude Code | `~/.claude/projects/**/*.jsonl`, sub-agent transcripts included | `message.id` |
| Codex | `~/.codex/sessions/**/rollout-*.jsonl` | `<session>:<n>` |

Each assistant message becomes one row: the source, ids, session, project directory, model,
provider, time, token counts, and the cost the tool recorded (OpenCode only). **No prompt or
response text is sent.**

The hub stores rows by `(machine_name, source, id)`, so sending a row again replaces it.
Each source has a watermark (the newest time the hub acknowledged), kept in
`~/.local/state/llm-hub/collector-state.json`. A run sends rows from six hours before the
watermark on, so a message that finished after a newer one was sent (OpenCode fills a
message's tokens when the step ends) still reaches the hub with its final counts, and it
advances the watermark only after the hub accepts a batch, never past the current time. If the hub is down or refuses the key, the
next run picks up where the last good batch ended. Deleting the state file makes the next run
send all history again, which is safe but slower.

## Setup

1. In the web UI, **Keys → New key**, with only the `usage.ingest` permission. Copy the key
   (shown once). Use a separate key per machine if you want to revoke one machine alone.
2. Install the binary (`mise run prod:apps:install-collector`, or
   `cargo install --path crates/collector`).
3. Run `llm-hub-collector` once in a terminal. With no config it asks for the hub URL, the
   key and a machine name, writes `~/.config/llm-hub/collector.toml` (mode 0600), and syncs:

   ```text
   opencode     287 rows sent
   claude_code  7632 rows sent
   codex        27 rows sent
   ```

The config file, for reference:

```toml
server_url = "https://hub.example.com"
api_key = "sk-hub-..."            # a key with usage.ingest
machine_name = "laptop"
# Optional, when the tools keep their data elsewhere:
# opencode_db = "/path/to/opencode.db"
# claude_projects = "/path/to/.claude/projects"
# codex_sessions = "/path/to/.codex/sessions"
```

`XDG_CONFIG_HOME` and `XDG_STATE_HOME` move the config and state files. The run exits 1 when a
source failed, so a scheduler can report it.

## Schedule it

### macOS (launchd), every 15 minutes

`~/Library/LaunchAgents/dev.llm-hub.collector.plist`:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>dev.llm-hub.collector</string>
  <key>ProgramArguments</key>
  <array><string>/Users/YOU/.cargo/bin/llm-hub-collector</string></array>
  <key>StartInterval</key><integer>900</integer>
  <key>RunAtLoad</key><true/>
  <key>StandardOutPath</key><string>/tmp/llm-hub-collector.log</string>
  <key>StandardErrorPath</key><string>/tmp/llm-hub-collector.log</string>
</dict>
</plist>
```

```bash
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/dev.llm-hub.collector.plist
```

### Linux (systemd user timer), every 15 minutes

`~/.config/systemd/user/llm-hub-collector.service`:

```ini
[Unit]
Description=Send local LLM usage to llm-hub

[Service]
Type=oneshot
ExecStart=%h/.cargo/bin/llm-hub-collector
```

`~/.config/systemd/user/llm-hub-collector.timer`:

```ini
[Unit]
Description=Run llm-hub-collector every 15 minutes

[Timer]
OnBootSec=2min
OnUnitActiveSec=15min

[Install]
WantedBy=timers.target
```

```bash
systemctl --user daemon-reload
systemctl --user enable --now llm-hub-collector.timer
```

Run the binary once by hand first: the scheduler has no terminal to ask for the config.

## Troubleshooting

- **"the hub refused the key"**: the key is revoked or expired, lacks `usage.ingest`, or its
  owner lost that permission.
- **A model shows a cost of $0**: the hub has no price for it and the tool recorded none
  (Claude Code and Codex never do). Costs follow the hub's pricing table; rows are priced when
  they arrive.
