use crate::classifieds::{ClassifiedsApi, ClassifiedsDetails, ClassifiedsItem, ClassifiedsUser};
use crate::guids;
use crate::telegram::{may_have_been_delivered, TelegramApi};
use anyhow::Result;
use rand::RngExt;
use std::fmt::Write;
use std::path::PathBuf;
use std::time::Duration;
use tokio::time::sleep;
use tracing::Level;

pub struct App {
    classifieds: ClassifiedsApi,
    guids_path: PathBuf,
    telegram: Option<TelegramApi>,
}

impl App {
    pub fn new(
        classifieds: ClassifiedsApi,
        guids_path: PathBuf,
        telegram: Option<TelegramApi>,
    ) -> Self {
        Self {
            classifieds,
            guids_path,
            telegram,
        }
    }

    #[instrument(skip(self))]
    pub async fn run(&self) -> anyhow::Result<()> {
        let mut guids = guids::read_guids_file(&self.guids_path).unwrap_or_default();
        event!(Level::TRACE, guids = ?guids);

        let items = self.classifieds.load_feeds().await;
        event!(Level::DEBUG, num_items = items.len());

        let new_items: Vec<_> = items
            .into_iter()
            .rev()
            .filter(|it| !guids.contains(&it.guid))
            .collect();

        let num_new_items = new_items.len();
        event!(Level::DEBUG, num_new_items = num_new_items);

        println!("✈️  Found {} new items on Segelflug.de", num_new_items);
        println!();

        for item in new_items.into_iter() {
            match self.handle_item(&item).await {
                Ok(_) => {
                    guids.insert(item.guid);
                }
                Err(error) => {
                    event!(Level::WARN, error = ?error, "Failed to handle classifieds item");
                }
            }
        }

        guids::write_guids_file(&self.guids_path, &guids)?;
        Ok(())
    }

    #[instrument(skip(self))]
    async fn handle_item(&self, item: &ClassifiedsItem) -> Result<()> {
        let item = self.load_extra_data(item).await?;

        // print item to the console

        println!(" - {}", item.title());
        if let Some(price) = item.price() {
            println!("   💶  {}", price);
        }
        if let (Some(user), Some(emoji)) = (item.user_description(), item.user_emoji()) {
            println!("   {}  {}", emoji, user);
        }
        println!("   {}", item.link());
        println!();

        // send item to Telegram

        if self.telegram.is_some() {
            self.send_item(&item).await?;
        }

        Ok(())
    }

    #[instrument(skip(self))]
    async fn load_extra_data<'a>(
        &self,
        item: &'a ClassifiedsItem,
    ) -> Result<ItemWithExtraData<'a>> {
        let link = &item.link;

        let details = match self.classifieds.load_details(link).await {
            Ok(details) => Some(details),
            Err(error) => {
                event!(Level::WARN, error = ?error, "Failed to load details");
                None
            }
        };

        let user_link = details
            .as_ref()
            .and_then(|details| details.user_link.as_ref());
        let user = match user_link.as_ref() {
            Some(user_link) => match self.classifieds.load_user(user_link).await {
                Ok(details) => Some(details),
                Err(error) => {
                    event!(Level::WARN, error = ?error, "Failed to load user details");
                    None
                }
            },
            None => None,
        };

        Ok(ItemWithExtraData {
            item,
            details,
            user,
        })
    }

    async fn send_item(&self, item: &ItemWithExtraData<'_>) -> Result<()> {
        assert!(self.telegram.is_some());
        let telegram = self.telegram.as_ref().unwrap();

        let photo_urls = item.photo_url().into_iter().chain(item.thumbnail_url());
        for photo_url in photo_urls {
            let Err(error) = self.send_item_as_photo(item, photo_url).await else {
                return Ok(());
            };
            event!(Level::WARN, error = ?error, "Failed to send photo to Telegram");

            // Another photo could be a duplicate, but the text is still needed
            // because this photo could also be lost.
            if may_have_been_delivered(&error) {
                break;
            }
        }

        telegram.send_message(&item.telegram_text(), None).await?;

        Ok(())
    }

    async fn send_item_as_photo(
        &self,
        item: &ItemWithExtraData<'_>,
        photo_url: &str,
    ) -> Result<()> {
        assert!(self.telegram.is_some());
        let telegram = self.telegram.as_ref().unwrap();

        let telegram_text = item.telegram_text();
        let telegram_short_text = item.telegram_short_text();
        let needs_extra_message = telegram_text.len() > 900;

        let caption = if needs_extra_message {
            &telegram_short_text
        } else {
            &telegram_text
        };

        let message = telegram.send_photo(photo_url, caption).await?;

        if needs_extra_message {
            if let Err(error) = telegram
                .send_message(&telegram_text, Some(message.id))
                .await
            {
                event!(Level::WARN, error = ?error, "Failed to send reply message to Telegram");
            }
        }

        Ok(())
    }

    pub async fn watch(&self, min_time: f32, max_time: f32) {
        loop {
            if let Err(error) = self.run().await {
                event!(Level::WARN, error = ?error);
            }

            let mins = rand::rng().random_range(min_time..max_time);
            println!("⏳  Running again in {:.1} minutes", mins);
            println!();
            let secs = mins * 60.;
            sleep(Duration::from_secs_f32(secs)).await;
        }
    }
}

struct ItemWithExtraData<'a> {
    item: &'a ClassifiedsItem,
    details: Option<ClassifiedsDetails>,
    user: Option<ClassifiedsUser>,
}

impl ItemWithExtraData<'_> {
    pub fn title(&self) -> &str {
        &self.item.title
    }

    pub fn link(&self) -> &str {
        &self.item.link
    }

    pub fn price(&self) -> Option<&str> {
        self.details
            .as_ref()
            .and_then(|details| details.price.as_deref())
    }

    pub fn description(&self) -> Option<&str> {
        self.details
            .as_ref()
            .and_then(|details| details.description.as_deref())
            .or(self.item.description.as_deref())
    }

    pub fn photo_url(&self) -> Option<&str> {
        self.details
            .as_ref()
            .and_then(|details| details.photo_urls.first())
            .map(|it| it.as_str())
    }

    pub fn thumbnail_url(&self) -> Option<&str> {
        self.item.image_url.as_deref()
    }

    pub fn location(&self) -> Option<&str> {
        self.item_location().or_else(|| self.user_location())
    }

    pub fn item_location(&self) -> Option<&str> {
        self.details
            .as_ref()
            .and_then(|details| details.location.as_deref())
    }

    pub fn user_name(&self) -> Option<&str> {
        self.user.as_ref().and_then(|user| user.name.as_deref())
    }

    pub fn user_location(&self) -> Option<&str> {
        self.user.as_ref().and_then(|user| user.location.as_deref())
    }

    pub fn user_link(&self) -> Option<&str> {
        self.details
            .as_ref()
            .and_then(|details| details.user_link.as_deref())
    }
    pub fn user_description(&self) -> Option<String> {
        match (self.user_name(), self.location()) {
            (Some(name), Some(location)) => Some(format!("{} ({})", name, location)),
            (Some(name), None) => Some(name.to_string()),
            (None, Some(location)) => Some(location.to_string()),
            (None, None) => None,
        }
    }

    pub fn user_emoji(&self) -> Option<&str> {
        match (self.user_name(), self.location()) {
            (Some(_), Some(_)) => Some("🧑‍✈️"),
            (Some(_), None) => Some("🧑‍✈️"),
            (None, Some(_)) => Some("🌍"),
            (None, None) => None,
        }
    }

    pub fn telegram_text(&self) -> String {
        self._telegram_text(self.description())
    }

    pub fn telegram_short_text(&self) -> String {
        self._telegram_text(None)
    }

    fn _telegram_text(&self, description: Option<&str>) -> String {
        let mut text = format!("<a href=\"{}\"><b>{}</b></a>\n", self.link(), self.title());

        if let Some(price) = self.price() {
            writeln!(text, "<b>💶  {}</b>", price).unwrap();
        }

        if let (Some(user), Some(emoji)) = (self.user_description(), self.user_emoji()) {
            let user_link = self.user_link().unwrap();
            writeln!(
                text,
                "{}  <a href=\"{}\"><b>{}</b></a>",
                emoji, user_link, user
            )
            .unwrap();
        }

        if let Some(description) = description {
            writeln!(text).unwrap();
            writeln!(text, "{}", description).unwrap();
        }

        writeln!(text).unwrap();
        write!(text, "{}", self.link()).unwrap();

        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::Client;
    use serde_json::json;
    use teloxide::Bot;
    use wiremock::matchers::path;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const PHOTO: &str = "photo";
    const THUMBNAIL: &str = "thumbnail";

    /// Starts a server that acts as Telegram and as the host of the photos.
    async fn start_server(send_photo_response: ResponseTemplate) -> MockServer {
        let server = MockServer::start().await;

        for name in [PHOTO, THUMBNAIL] {
            let response = ResponseTemplate::new(200).set_body_string(name);
            let mock = Mock::given(path(format!("/{name}"))).respond_with(response);
            mock.mount(&server).await;
        }

        let mock = Mock::given(path("/bottoken/SendPhoto")).respond_with(send_photo_response);
        mock.mount(&server).await;

        let mock = Mock::given(path("/bottoken/SendMessage")).respond_with(message_response());
        mock.mount(&server).await;

        server
    }

    fn message_response() -> ResponseTemplate {
        let chat = json!({ "id": -1, "type": "channel", "title": "" });
        let message = json!({ "message_id": 1, "date": 0, "chat": chat, "text": "" });
        ResponseTemplate::new(200).set_body_json(json!({ "ok": true, "result": message }))
    }

    /// Sends an item with the given photo and a thumbnail, and returns what
    /// Telegram received, in order.
    async fn send_item(server: &MockServer, photo_url: String) -> Vec<&'static str> {
        let client = Client::new();
        let bot_client = Client::builder().timeout(Duration::from_millis(500));
        let bot = Bot::with_client("token", bot_client.build().unwrap())
            .set_api_url(server.uri().parse().unwrap());

        let classifieds = ClassifiedsApi::new(vec![], client.clone());
        let telegram = TelegramApi::new(bot, "@channel", client);
        let app = App::new(classifieds, PathBuf::new(), Some(telegram));

        let item = ClassifiedsItem {
            guid: "guid".into(),
            title: "title".into(),
            link: "https://example.com".into(),
            description: None,
            image_url: Some(format!("{}/{THUMBNAIL}", server.uri())),
        };
        let details = ClassifiedsDetails {
            description: None,
            location: None,
            photo_urls: vec![photo_url],
            price: None,
            user_link: None,
        };
        let item = ItemWithExtraData {
            item: &item,
            details: Some(details),
            user: None,
        };
        app.send_item(&item).await.unwrap();

        let requests = server.received_requests().await.unwrap();
        let telegram_requests = requests.iter().filter(|it| it.method == "POST");
        telegram_requests
            .map(|request| {
                let body = String::from_utf8_lossy(&request.body);
                match request.url.path() {
                    "/bottoken/SendMessage" => "message",
                    _ if body.contains(&format!("\r\n{PHOTO}\r\n")) => PHOTO,
                    _ if body.contains(&format!("\r\n{THUMBNAIL}\r\n")) => THUMBNAIL,
                    path => panic!("unexpected request to {}: {}", path, body),
                }
            })
            .collect()
    }

    #[tokio::test]
    async fn sends_only_the_photo_if_it_is_accepted() {
        let server = start_server(message_response()).await;
        let sent = send_item(&server, format!("{}/{PHOTO}", server.uri())).await;
        assert_eq!(sent, [PHOTO]);
    }

    #[tokio::test]
    async fn falls_back_to_thumbnail_and_message_if_photos_are_rejected() {
        let error = json!({ "ok": false, "error_code": 400, "description": "Bad Request" });
        let response = ResponseTemplate::new(400).set_body_json(error);
        let server = start_server(response).await;
        let sent = send_item(&server, format!("{}/{PHOTO}", server.uri())).await;
        assert_eq!(sent, [PHOTO, THUMBNAIL, "message"]);
    }

    #[tokio::test]
    async fn falls_back_to_thumbnail_if_photo_download_fails() {
        let server = start_server(message_response()).await;
        let sent = send_item(&server, "http://127.0.0.1:1".into()).await;
        assert_eq!(sent, [THUMBNAIL]);
    }

    #[tokio::test]
    async fn skips_thumbnail_if_photo_request_times_out() {
        let response = message_response().set_delay(Duration::from_secs(60));
        let server = start_server(response).await;
        let sent = send_item(&server, format!("{}/{PHOTO}", server.uri())).await;
        assert_eq!(sent, [PHOTO, "message"]);
    }
}
