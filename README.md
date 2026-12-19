# Discord-MQTT Game-Server Bot

A tiny Discord bot, written in **Rust**, that lets you start (and automatically
stop) a remote game server via MQTT.

* `/startup` slash command publishes `gameserver/power = start` to your MQTT
  broker and posts a plain-text *"Booting!"* notice to a Discord channel.
* A background watcher checks a status channel every *N* minutes for an embed
  containing a white-check-mark (✅ / `:white_check_mark:`).
  If the server is not ready, it waits one more interval and then publishes
  `gameserver/power = stop` plus a plain-text *"All Servers Offline"* notice.
* All settings and secrets come from a `.env` file.
## Quick start (Docker + docker-compose)

```bash
# 1. Get the code
git clone https://github.com/lemonjoey/mqttdiscordbot.git
cd mqttdiscordbot

# 2. Create your secrets file
cp .env.example .env
nano .env        # fill in tokens, guild/channel IDs and broker address

# 3. Build & start
docker compose up -d --build

# 4. Watch the logs
docker compose logs -f
```

Prebuilt images are published to GitHub Container Registry on every release
tag (`vX.Y.Z`): `ghcr.io/lemonjoey/mqttdiscordbot:<version>` plus `:latest`
(adjust the username in `docker-compose.yml` if your GitHub handle differs).

### Moving the `.env` file

The compose file mounts the secrets file through the `ENV_FILE` variable:

```yaml
volumes:
  - ${ENV_FILE:-./.env}:/app/.env:ro
```

By default Compose reads `./.env` (next to `docker-compose.yml`). If you ever
want the file to live somewhere else, just point `ENV_FILE` at it - nothing
else has to change:

```bash
ENV_FILE=/etc/mqttdiscordbot/bot.env docker compose up -d
```

## Configuration

All values live in `.env` (see [`.env.example`](.env.example) for a template):

| Variable | Required | Default | Description |
| --- | --- | --- | --- |
| `DISCORD_BOT_SECRET` | ✅ | - | Discord bot token (Developer Portal → Bot → Token). |
| `DISCORD_GUILD_ID` | ✅ | - | Numeric server ID where `/startup` is registered. |
| `STATUS_CHECK_CHANNEL_ID` | - | - | Channel scanned for the server-status embed. |
| `STATUS_OUTPUT_CHANNEL_ID` | - | - | Channel receiving the plain-text boot/shutdown notices. |
| `STATUS_CHECK_INTERVAL` | - | `5` | Minutes between status checks. |
| `STATUS_CHECK_DRY_RUN` | - | off | `1`/`true`/`yes`/`on` → simulate shutdowns without publishing MQTT. |
| `DEFAULT_MQTT_SERVER` | ✅ | - | Broker as `host`, `host:port`, `mqtt://host:port` or `tcp://host:port` (plain TCP, default port `1883`). |
| `MQTTUSERNAME` | - | - | Broker username (optional). |
| `MQTTPASSWORD` | - | - | Broker password (optional). |

## Discord application setup

1. Create an application at the [Developer Portal](https://discord.com/developers/applications)
   and add a **Bot**.
2. Copy the bot token into `DISCORD_BOT_SECRET`.
3. Enable **Message Content Intent** under *Bot → Privileged Gateway Intents*
   (the bot requests this intent).
4. Invite the bot with the `bot` + `applications.commands` scopes and grant it
   *View Channels*, *Send Messages*, *Read Message History* and
   *Use Application Commands* in your server.
5. Grab the numeric IDs (right-click → *Copy ID* with Developer Mode on) for
   the guild and channels.

## Running without Docker

```bash
cargo build --release
./target/release/mqttdiscordbot     # reads ./.env automatically
```

Or with `cargo run` for development. `RUST_LOG=debug` enables verbose logging.

## Notes & limitations

* MQTT uses plain TCP; TLS (`mqtts://`) and WebSocket brokers are not
  supported. The scheme is ignored with a warning if you use it anyway.
* The `/startup` command is registered in the single guild given by
  `DISCORD_GUILD_ID` (instant sync, unlike global commands).
* The MQTT topic (`gameserver/power`) and payload values (`start`/`stop`)
  are fixed - matching the original game-server scripts.
* Messages are published with QoS 2 and the bot waits for the broker to
  acknowledge them before continuing.

## License

[MIT](LICENSE)