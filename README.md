# Discord-MQTT Game-Server Bot

A tiny Discord bot, written in **Rust**, that lets you start (and automatically
stop) a remote game server via MQTT.

| Command | Purpose |
| --- | --- |
| `/startup` | Boot the game server (publishes MQTT `start`) and post a notice. |

A background watcher checks a status channel every *N* minutes for an embed
containing a white-check-mark (✅ / `:white_check_mark:`). If the server is not
ready, it waits one more interval and then publishes MQTT `stop` plus a
plain-text *"All Servers Offline"* notice.

## Run with Docker

No clone, no build — just pull the published image. Copy the compose file below
into a file named `docker-compose.yml`, fill in the values marked *you*, and
start it:

```yaml
services:
  mqttdiscordbot:
    container_name: mqttdiscordbot
    image: ghcr.io/lemonjoey/mqttdiscordbot:latest
    restart: unless-stopped
    environment:
      # --- Discord ---
      DISCORD_BOT_SECRET: you-discord-bot-token
      DISCORD_GUILD_ID: "you-guild-id"
      STATUS_CHECK_CHANNEL_ID: "you-status-check-channel-id"
      STATUS_OUTPUT_CHANNEL_ID: "you-output-channel-id"
      STATUS_CHECK_INTERVAL: "5"          # minutes between checks
      BOT_ACTIVITY: "Connected to MQTT"       # shown as "Playing <value>"
      # --- MQTT broker (plain TCP) ---
      MQTT_SERVER: you-mqtt-host:1883
      MQTTUSERNAME: ""                    # optional
      MQTTPASSWORD: ""                    # optional
```

Start it and view its logs:

```bash
docker compose pull
docker compose up -d
docker compose logs -f mqttdiscordbot
```

To update to the latest image later:

```bash
docker compose pull && docker compose up -d
```

Stop the bot with `docker compose down`.

> Images are published to GitHub Container Registry on every release tag
> (`vX.Y.Z`): `ghcr.io/lemonjoey/mqttdiscordbot:<version>` plus `:latest`.
> template also lives in [`docker-compose.example.yml`](docker-compose.example.yml)
> for people who clone the repo.

## Discord application setup

1. Create an application at the [Developer Portal](https://discord.com/developers/applications)
   and add a **Bot**.
2. Copy the bot token into `DISCORD_BOT_SECRET`.
3. Enable **Message Content Intent** under *Bot → Privileged Gateway Intents*.
4. Invite the bot with the `bot` + `applications.commands` scopes and grant it
   *View Channels*, *Send Messages*, *Read Message History* and
   *Use Application Commands*.
5. Grab the numeric IDs (right-click → *Copy ID* with Developer Mode on) for
   the guild and the two channels.

## Configuration reference

All values are environment variables in the compose file:

| Variable | Required | Default | Description |
| --- | --- | --- | --- |
| `DISCORD_BOT_SECRET` | ✅ | - | Discord bot token (Developer Portal → Bot → Token). |
| `DISCORD_GUILD_ID` | ✅ | - | Numeric server ID where `/startup` is registered. |
| `STATUS_CHECK_CHANNEL_ID` | - | - | Channel scanned for the server-status embed. |
| `STATUS_OUTPUT_CHANNEL_ID` | - | - | Channel receiving the plain-text boot/shutdown notices. |
| `STATUS_CHECK_INTERVAL` | - | `5` | Minutes between status checks. |
| `BOT_ACTIVITY` | - | `Connected to MQTT` | Text shown as "Playing <value>" next to the bot's name (activity type is fixed to `Playing`). |
| `MQTT_SERVER` | ✅ | - | Broker as `host`, `host:port`, `mqtt://host:port` or `tcp://host:port` (plain TCP, default port `1883`). |
| `MQTTUSERNAME` | - | - | Broker username (optional). |
| `MQTTPASSWORD` | - | - | Broker password (optional). |

## Run natively with Rust (without Docker)

Install Rust with [rustup](https://rustup.rs), then from a clone of the repo:

```bash
cargo build --release
./target/release/mqttdiscordbot
```

The bot reads its configuration from a `.env` file in the working directory (or
from real environment variables) using the same names as the table above.
`RUST_LOG=debug` enables verbose logging. Press `Ctrl+C` to stop.

## Development

```bash
cargo test        # run the unit tests
cargo run         # development run
```

## Build the container from source

If you'd rather compile the image yourself (or modify the bot), clone the repo
and build locally:

```bash
git clone https://github.com/lemonjoey/mqttdiscordbot.git
cd mqttdiscordbot
docker build -t mqttdiscordbot:local .
```

Then point your compose file at `mqttdiscordbot:local`, or run the binary
directly with `cargo run --release`.

## Notes & limitations

* MQTT uses plain TCP; TLS (`mqtts://`) and WebSocket brokers are not
  supported.
* The `/startup` command is registered in the single guild given by
  `DISCORD_GUILD_ID` (instant sync, unlike global commands).
* The MQTT topic (`gameserver/power`) and payloads (`start`/`stop`) are fixed.
* Messages are published with QoS 2 and acknowledged by the broker.

## License

[MIT](LICENSE)