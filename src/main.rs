//! # Discord-MQTT Game-Server Bot
//!
//! Rust port of the original Python bot.
//!
//! * `/startup` slash command - publishes an MQTT *start* message and posts a
//!   plain-text notice to the configured output channel.
//! * Background watcher (every `STATUS_CHECK_INTERVAL` minutes):
//!     1. Initial delay once before the first check.
//!     2. Scans `STATUS_CHECK_CHANNEL_ID` for an embed containing a
//!        white-check-mark (✅ or `:white_check_mark:`).
//!     3. Ready embed found -> log info, reset the shutdown flag.
//!     4. No ready embed -> wait one more interval, publish MQTT *stop*
//!        (or dry-run), post a plain-text notice to `STATUS_OUTPUT_CHANNEL_ID`.
//!
//! All configuration is read from a `.env` file (or regular environment
//! variables); see `.env.example` for the full list.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context as _, Result};
use log::{debug, error, info, warn};
use rumqttc::{Client, Event, Incoming, MqttOptions, QoS};
use serde_json::Value;
use serenity::all::{
    ChannelId, Client as DiscordClient, CommandInteraction, Context, CreateCommand,
    CreateInteractionResponse, CreateInteractionResponseFollowup, CreateInteractionResponseMessage,
    CreateMessage, EventHandler, GatewayIntents, GetMessages, GuildId, Interaction, Ready,
};

/// MQTT topic the game server listens on.
const MQTT_TOPIC: &str = "gameserver/power";

/// Plain-text messages posted to the output channel.
const STARTUP_MESSAGE: &str = "**PC Status**: Booting! Wait for the next status update.";
const SHUTDOWN_MESSAGE: &str = "**PC Status**: All Servers Offline. Sending PC Shutdown Command.";
const DRY_RUN_SHUTDOWN_MESSAGE: &str =
    "[DRY-RUN] **PC Status**: All Servers Offline. Sending PC Shutdown Command.";

/// How long to wait for the broker to acknowledge a QoS 2 publish.
const MQTT_ACK_TIMEOUT: Duration = Duration::from_secs(15);

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

/// MQTT broker connection details.
#[derive(Clone, Debug)]
struct MqttConfig {
    host: String,
    port: u16,
    username: Option<String>,
    password: Option<String>,
}

/// Everything the bot needs, parsed from the environment.
#[derive(Clone, Debug)]
struct Config {
    discord_token: String,
    guild: GuildId,
    check_channel: Option<ChannelId>,
    output_channel: Option<ChannelId>,
    /// Interval between status checks.
    interval: Duration,
    interval_minutes: u64,
    dry_run: bool,
    mqtt: MqttConfig,
}
impl Config {
    /// Read and validate every setting from the process environment.
    fn from_env() -> Result<Self> {
        let discord_token = required("DISCORD_BOT_SECRET")?;
        let guild = GuildId::new(parse_id("DISCORD_GUILD_ID")?);

        let check_channel = optional_id("STATUS_CHECK_CHANNEL_ID").map(ChannelId::new);
        let output_channel = optional_id("STATUS_OUTPUT_CHANNEL_ID").map(ChannelId::new);

        let interval_minutes: u64 = std::env::var("STATUS_CHECK_INTERVAL")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .map(|v| {
                v.parse::<u64>().with_context(|| {
                    format!("STATUS_CHECK_INTERVAL must be a number of minutes, got {v:?}")
                })
            })
            .transpose()?
            .unwrap_or(5);
        if interval_minutes == 0 {
            bail!("STATUS_CHECK_INTERVAL must be greater than 0 minutes");
        }

        let dry_run = std::env::var("STATUS_CHECK_DRY_RUN")
            .map(|v| {
                matches!(
                    v.trim().to_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                )
            })
            .unwrap_or(false);

        let mqtt = MqttConfig::from_env()?;

        Ok(Self {
            discord_token,
            guild,
            check_channel,
            output_channel,
            interval: Duration::from_secs(interval_minutes * 60),
            interval_minutes,
            dry_run,
            mqtt,
        })
    }
}

impl MqttConfig {
    fn from_env() -> Result<Self> {
        let server = required("DEFAULT_MQTT_SERVER")?;
        let (host, port) = parse_mqtt_server(&server)?;
        let username = optional("MQTTUSERNAME");
        let password = optional("MQTTPASSWORD");
        if username.is_some() != password.is_some() {
            warn!("Only one of MQTTUSERNAME/MQTTPASSWORD is set - the broker may reject the connection.");
        }
        Ok(Self {
            host,
            port,
            username,
            password,
        })
    }
}

/// Parse `host`, `host:port`, `mqtt://host:port` or `tcp://host:port`.
/// (Plain TCP is used - TLS brokers are not supported by this bot.)
fn parse_mqtt_server(raw: &str) -> Result<(String, u16)> {
    let mut s = raw.trim();
    for scheme in ["mqtts://", "ssl://", "tls://", "mqtt://", "tcp://"] {
        if let Some(rest) = s.strip_prefix(scheme) {
            if scheme.starts_with('m') && scheme.contains('s') || scheme.starts_with("tls") || scheme.starts_with("ssl") {
                warn!("Scheme {scheme} implies TLS, which this bot does not support - connecting with plain TCP instead.");
            }
            s = rest;
        }
    }
    if s.is_empty() {
        bail!("DEFAULT_MQTT_SERVER is empty after stripping the scheme");
    }

    // Handle "[::1]:1883" style IPv6, plain "host:port" and bare "host".
    let (host, port) = if let Some(rest) = s.strip_prefix('[') {
        let (addr, remainder) = rest
            .split_once(']')
            .context("DEFAULT_MQTT_SERVER contains '[' without a matching ']'")?;
        let port = remainder
            .strip_prefix(':')
            .map(|p| {
                p.parse::<u16>()
                    .with_context(|| format!("invalid port in DEFAULT_MQTT_SERVER: {p:?}"))
            })
            .transpose()?
            .unwrap_or(1883);
        (format!("[{addr}]"), port)
    } else {
        match s.rsplit_once(':') {
            Some((h, p)) if !h.is_empty() => {
                let port = p
                    .parse::<u16>()
                    .with_context(|| format!("invalid port in DEFAULT_MQTT_SERVER: {p:?}"))?;
                (h.to_string(), port)
            }
            _ => (s.to_string(), 1883),
        }
    };

    Ok((host, port))
}

fn required(key: &str) -> Result<String> {
    let value = std::env::var(key)
        .with_context(|| format!("{key} is not set - check your .env file"))?;
    let value = value.trim();
    if value.is_empty() {
        bail!("{key} is set but empty");
    }
    Ok(value.to_string())
}

fn optional(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn parse_id(key: &str) -> Result<u64> {
    let value = required(key)?;
    value
        .parse::<u64>()
        .with_context(|| format!("{key} must be a numeric Discord ID, got {value:?}"))
}

fn optional_id(key: &str) -> Option<u64> {
    optional(key).and_then(|v| match v.parse::<u64>() {
        Ok(id) => Some(id),
        Err(_) => {
            warn!("{key} is not a numeric Discord ID ({v:?}) - ignoring it.");
            None
        }
    })
}
// ---------------------------------------------------------------------------
// MQTT helpers
// ---------------------------------------------------------------------------

/// Publish a single message with QoS 2 and wait for the broker to acknowledge
/// it. Runs synchronously; async callers should use [`publish_async`].
fn publish_mqtt(cfg: &MqttConfig, payload: &str) -> Result<()> {
    let mut options = MqttOptions::new("mqttdiscordbot", cfg.host.clone(), cfg.port);
    options.set_keep_alive(Duration::from_secs(30));
    options.set_clean_session(true);
    if let (Some(user), Some(pass)) = (&cfg.username, &cfg.password) {
        options.set_credentials(user.clone(), pass.clone());
    }

    let (client, mut connection) = Client::new(options, 10);
    client
        .publish(MQTT_TOPIC, QoS::ExactlyOnce, false, payload.as_bytes().to_vec())
        .context("failed to queue MQTT publish")?;

    // Pump the event loop until the single outstanding publish is acked.
    let deadline = Instant::now() + MQTT_ACK_TIMEOUT;
    for notification in connection.iter() {
        if Instant::now() > deadline {
            bail!(
                "timed out after {MQTT_ACK_TIMEOUT:?} waiting for the MQTT broker to ack {payload:?}"
            );
        }
        match notification.context("MQTT connection error")? {
            Event::Incoming(Incoming::PubAck(_)) | Event::Incoming(Incoming::PubComp(_)) => {
                info!("MQTT -> topic={MQTT_TOPIC:?} payload={payload:?} acknowledged by broker");
                return Ok(());
            }
            _ => {}
        }
    }
    bail!("MQTT connection closed before the broker acknowledged {payload:?}")
}

/// Convenience wrapper: run [`publish_mqtt`] on a blocking thread.
async fn publish_async(cfg: Arc<MqttConfig>, payload: String) -> Result<()> {
    tokio::task::spawn_blocking(move || publish_mqtt(&cfg, &payload))
        .await?
}

// ---------------------------------------------------------------------------
// Discord helpers
// ---------------------------------------------------------------------------

/// Return true if any text of the embed contains a white-check-mark
/// (✅ or `:white_check_mark:`). Mirrors the original Python behaviour of
/// scanning the serialised embed dict (title, description, author, footer,
/// fields).
fn embed_is_ready(embed: &serenity::all::Embed) -> bool {
    fn collect(value: &Value, out: &mut String) {
        match value {
            Value::String(s) => {
                out.push_str(s);
                out.push(' ');
            }
            Value::Array(items) => items.iter().for_each(|item| collect(item, out)),
            Value::Object(map) => map.values().for_each(|value| collect(value, out)),
            _ => {}
        }
    }

    let mut searchable = String::new();
    match serde_json::to_value(embed) {
        Ok(value) => collect(&value, &mut searchable),
        Err(err) => {
            warn!("Could not serialise embed for checking: {err}");
            return false;
        }
    }

    searchable = searchable.to_lowercase();
    searchable.contains('✅') || searchable.contains(":white_check_mark:")
}
/// Scan the most recent messages of `channel` for a ready embed.
async fn scan_for_ready(ctx: &Context, channel: ChannelId) -> Result<bool> {
    let messages = channel
        .messages(&ctx.http, GetMessages::new().limit(100))
        .await
        .context("could not fetch message history of the status channel")?;

    for message in &messages {
        for embed in &message.embeds {
            if embed_is_ready(embed) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Post a plain-text notice to the output channel, if configured.
async fn post_notice(ctx: &Context, cfg: &Config, text: &str) {
    match cfg.output_channel {
        Some(channel) => {
            if let Err(err) = channel
                .send_message(&ctx.http, CreateMessage::new().content(text))
                .await
            {
                error!("Failed to post notice to the output channel: {err}");
            }
        }
        None => error!("STATUS_OUTPUT_CHANNEL_ID not set - cannot send status messages."),
    }
}

// ---------------------------------------------------------------------------
// Background status watcher
// ---------------------------------------------------------------------------

/// Periodic task: watches the status channel and shuts the server down when
/// no "Ready" embed is found for two consecutive intervals.
async fn status_monitor(ctx: Context, cfg: Arc<Config>, shutdown_sent: Arc<AtomicBool>) {
    info!(
        "🕒 Initial delay: waiting {} minute(s) before first check.",
        cfg.interval_minutes
    );
    tokio::time::sleep(cfg.interval).await;

    loop {
        // ----- Scan the status channel for a Ready embed -----
        let Some(check_channel) = cfg.check_channel else {
            warn!("STATUS_CHECK_CHANNEL_ID not set - skipping status check.");
            tokio::time::sleep(cfg.interval).await;
            continue;
        };

        match scan_for_ready(&ctx, check_channel).await {
            Err(err) => {
                error!("Status scan failed: {err:#}");
            }
            Ok(true) => {
                info!("✅ Ready embed found - resetting shutdown timer.");
                shutdown_sent.store(false, Ordering::SeqCst);
            }
            Ok(false) => {
                if shutdown_sent.load(Ordering::SeqCst) {
                    debug!("⚠️ Shutdown already sent - waiting for next interval.");
                } else {
                    warn!(
                        "⚠️ No Ready embed found - waiting {} minute(s) before shutdown.",
                        cfg.interval_minutes
                    );
                    tokio::time::sleep(cfg.interval).await;

                    // Publish the shutdown (or simulate it) and notify.
                    let published = if cfg.dry_run {
                        info!("[DRY-RUN] Would publish MQTT shutdown payload now.");
                        true
                    } else {
                        match publish_async(Arc::new(cfg.mqtt.clone()), "stop".to_string()).await {
                            Ok(()) => {
                                info!("🚨 Published MQTT shutdown payload after delay.");
                                true
                            }
                            Err(err) => {
                                error!("Failed to publish MQTT shutdown: {err:#}");
                                error!("Will retry on the next interval (shutdown flag not set).");
                                false
                            }
                        }
                    };

                    if published {
                        let message = if cfg.dry_run {
                            DRY_RUN_SHUTDOWN_MESSAGE
                        } else {
                            SHUTDOWN_MESSAGE
                        };
                        post_notice(&ctx, &cfg, message).await;
                        shutdown_sent.store(true, Ordering::SeqCst);
                    }
                }
            }
        }

        // Cadence: wait one interval before the next check.
        tokio::time::sleep(cfg.interval).await;
    }
}
// ---------------------------------------------------------------------------
// Event handler
// ---------------------------------------------------------------------------

struct Handler {
    cfg: Arc<Config>,
    shutdown_sent: Arc<AtomicBool>,
}

#[serenity::async_trait]
impl EventHandler for Handler {
    async fn ready(&self, ctx: Context, ready: Ready) {
        info!("🤖 Logged in as {} (ID: {})", ready.user.name, ready.user.id);

        // Register the /startup slash command in the configured guild.
        let command = CreateCommand::new("startup").description("Start the game server");
        match self.cfg.guild.set_commands(&ctx.http, vec![command]).await {
            Ok(commands) => info!(
                "🔄 Synced {} slash command(s) to guild {}",
                commands.len(),
                self.cfg.guild.get()
            ),
            Err(err) => error!("Failed to sync slash commands: {err}"),
        }

        // Start the periodic status checker.
        let ctx = ctx.clone();
        let cfg = Arc::clone(&self.cfg);
        let shutdown_sent = Arc::clone(&self.shutdown_sent);
        tokio::spawn(async move {
            status_monitor(ctx, cfg, shutdown_sent).await;
        });
        info!("✅ Background server-status checker started.");
    }

    async fn interaction_create(&self, ctx: Context, interaction: Interaction) {
        let Interaction::Command(command) = &interaction else {
            return;
        };
        if command.data.name.as_str() != "startup" {
            return;
        }
        if let Err(err) = self.handle_startup(&ctx, command).await {
            error!("Failed to handle /startup: {err:#}");
        }
    }
}

impl Handler {
    /// Handle `/startup`: publish MQTT start, post the notice, acknowledge.
    async fn handle_startup(&self, ctx: &Context, command: &CommandInteraction) -> Result<()> {
        // Defer so we have time to do the work before answering.
        command
            .create_response(
                &ctx.http,
                CreateInteractionResponse::Defer(CreateInteractionResponseMessage::new()),
            )
            .await
            .context("failed to defer the /startup interaction")?;

        // Publish the MQTT start payload.
        publish_async(Arc::new(self.cfg.mqtt.clone()), "start".to_string()).await?;

        // Post the plain-text startup notice to the output channel.
        let Some(output_channel) = self.cfg.output_channel else {
            error!("STATUS_OUTPUT_CHANNEL_ID not set - cannot send startup message.");
            command
                .create_followup(
                    &ctx.http,
                    CreateInteractionResponseFollowup::new()
                        .content("✅ Startup command processed (no output channel configured)."),
                )
                .await?;
            return Ok(());
        };

        if let Err(err) = output_channel
            .send_message(&ctx.http, CreateMessage::new().content(STARTUP_MESSAGE))
            .await
        {
            error!("Failed to post startup message: {err}");
            command
                .create_followup(
                    &ctx.http,
                    CreateInteractionResponseFollowup::new()
                        .content("✅ Startup command processed (could not find output channel)."),
                )
                .await?;
            return Ok(());
        }

        // Quick acknowledgement to the user who ran the command.
        command
            .create_followup(
                &ctx.http,
                CreateInteractionResponseFollowup::new()
                    .content("✅ Startup command sent and message posted."),
            )
            .await?;

        Ok(())
    }
}
// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

#[tokio::main]
async fn main() -> Result<()> {
    // Load .env (if present) without overriding real environment variables.
    dotenvy::dotenv().ok();

    // Logging. RUST_LOG can override; by default our own logs are at INFO
    // while noisy dependencies (serenity internals, HTTP stack) stay quiet
    // unless they warn/error.
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or(
            "mqttdiscordbot=info,serenity=warn,hyper=warn,reqwest=warn,rustls=warn,h2=warn,tokio_util=warn,warp=warn",
        ),
    )
    .format_target(false)
    .init();

    let cfg = Arc::new(Config::from_env()?);
    info!(
        "Configuration loaded (guild {}, interval {} minute(s), dry-run: {})",
        cfg.guild.get(),
        cfg.interval_minutes,
        if cfg.dry_run { "yes" } else { "no" }
    );

    let intents =
        GatewayIntents::GUILDS | GatewayIntents::GUILD_MESSAGES | GatewayIntents::MESSAGE_CONTENT;

    let handler = Handler {
        cfg: Arc::clone(&cfg),
        shutdown_sent: Arc::new(AtomicBool::new(false)),
    };

    let mut client = DiscordClient::builder(&cfg.discord_token, intents)
        .event_handler(handler)
        .await
        .context("failed to build the Discord client")?;

    info!("Starting bot...");
    client.start().await.context("Discord client errored")?;

    Ok(())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mqtt_server_addresses() {
        assert_eq!(parse_mqtt_server("10.0.0.5").unwrap(), ("10.0.0.5".into(), 1883));
        assert_eq!(parse_mqtt_server("10.0.0.5:1884").unwrap(), ("10.0.0.5".into(), 1884));
        assert_eq!(parse_mqtt_server("mqtt://broker.local:1883").unwrap(), ("broker.local".into(), 1883));
        assert_eq!(parse_mqtt_server("tcp://host:1883").unwrap(), ("host".into(), 1883));
        assert_eq!(parse_mqtt_server("[::1]:1883").unwrap(), ("[::1]".into(), 1883));
        assert!(parse_mqtt_server("mqtt://").is_err());
        assert!(parse_mqtt_server("host:notaport").is_err());
    }

    #[test]
    fn dry_run_values() {
        let is_dry = |v: &str| {
            matches!(v.trim().to_lowercase().as_str(), "1" | "true" | "yes" | "on")
        };
        assert!(is_dry("1"));
        assert!(is_dry("TRUE"));
        assert!(is_dry(" yes "));
        assert!(!is_dry(""));
        // The old Python code treated "0" as dry-run; the Rust port does not.
        assert!(!is_dry("0"));
        assert!(!is_dry("no"));
    }
}