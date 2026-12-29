#[cfg(test)]
#[macro_use]
extern crate insta;
#[macro_use]
extern crate tracing;
#[macro_use]
extern crate lazy_static;

use crate::app::App;
use crate::classifieds::ClassifiedsApi;
use crate::telegram::TelegramApi;
use anyhow::Result;
use clap::{CommandFactory, Parser};
use sentry::integrations::tracing::{BreadcrumbLayer, ErrorLayer, SpanLayer};
use teloxide::Bot;
use tokio::time::Duration;
use tracing::Level;
use tracing_subscriber::filter::{self, LevelFilter};
use tracing_subscriber::prelude::*;

mod app;
mod classifieds;
mod guids;
mod telegram;

const SEGELFLUG_DE_FEED_URL: &str = "https://www.segelflug.de/index.php/de/?option=com_djclassifieds&view=items&format=feed&type=rss";

#[derive(clap::Parser, Debug)]
struct Opts {
    /// Run continuously and poll the server in random intervals
    #[arg(short, long)]
    watch: bool,

    /// Minimum time to wait between server requests (in minutes)
    #[arg(long, default_value = "10")]
    min_time: f32,

    /// Maximum time to wait between server requests (in minutes)
    #[arg(long, default_value = "30")]
    max_time: f32,

    /// Telegram chat ID
    #[arg(
        long,
        env = "TELEGRAM_CHAT_ID",
        default_value = "@segelflug_classifieds"
    )]
    telegram_chat_id: String,

    /// Telegram bot token
    #[arg(long, env = "TELEGRAM_TOKEN", hide_env_values = true)]
    telegram_token: Option<String>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let log_filter = std::env::var("RUST_LOG")
        .unwrap_or_default()
        .parse::<filter::Targets>()
        .expect("Invalid RUST_LOG value");

    let log_layer = tracing_subscriber::fmt::layer()
        .pretty()
        .with_filter(log_filter);

    let sentry_span_layer = SpanLayer::new().with_filter(LevelFilter::INFO);
    let sentry_breadcrumb_layer =
        BreadcrumbLayer::new().with_filter(filter::filter_fn(|metadata| {
            matches!(*metadata.level(), Level::WARN | Level::INFO)
        }));
    let sentry_error_layer = ErrorLayer::new().with_filter(LevelFilter::ERROR);

    tracing_subscriber::registry()
        .with(log_layer)
        .with(sentry_span_layer)
        .with(sentry_breadcrumb_layer)
        .with(sentry_error_layer)
        .init();

    let sha = env!("VERGEN_GIT_SHA");
    event!(Level::INFO, sha = sha);

    let sentry_dsn = std::env::var("SENTRY_DSN");
    let _guard = sentry_dsn.map(|dsn| {
        let options = sentry::ClientOptions::new().release(sha);
        sentry::init((dsn, options))
    });

    let opts: Opts = Opts::parse();
    event!(Level::DEBUG, opts = ?opts);
    if opts.min_time > opts.max_time {
        Opts::command()
            .error(
                clap::error::ErrorKind::ValueValidation,
                "--min-time must not be larger than --max-time",
            )
            .exit();
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()?;

    let feed_urls = vec![SEGELFLUG_DE_FEED_URL];
    let classifieds = ClassifiedsApi::new(feed_urls, client.clone());

    let cwd = std::env::current_dir()?;
    event!(Level::INFO, cwd = ?cwd);

    let guids_path = cwd.join("last-guids.json");

    // Telegram can publish a photo long after the upload started. The separate
    // connect timeout tells us that a request was never sent, so that it is safe
    // to send another one.
    let telegram_client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(120))
        .build()?;

    let telegram = opts.telegram_token.as_ref().map(|token| {
        let bot = Bot::with_client(token, telegram_client);
        TelegramApi::new(bot, &opts.telegram_chat_id, client)
    });

    let app = App::new(classifieds, guids_path, telegram);
    if opts.watch {
        app.watch(opts.min_time, opts.max_time).await;
    } else {
        app.run().await?;
    }

    Ok(())
}
