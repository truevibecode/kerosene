use std::{
   cell::RefCell,
   collections::HashMap,
};

use kerosene::plugin::{
   discord::get,
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::current_user,
   json::Value,
   log::{
      Level,
      write,
   },
   stores::{
      Cell,
      sql,
   },
   ui::{
      PictureShape,
      notify,
      notify_picture,
   },
};
use kerosene_sdk::Event;

#[derive(kerosene_sdk::Settings)]
struct Options {
   #[setting(
      key = "showInActive",
      title = "Show in active channel",
      description = "Also toast when you are already viewing that channel",
      default = false
   )]
   show_in_active: bool,
   #[setting(
      key = "dms",
      title = "DMs",
      description = "Toast for pings in direct messages",
      default = true
   )]
   dms:           bool,
   #[setting(
      key = "everyone",
      title = "@everyone and @here",
      description = "Also toast when everyone or here is pinged in servers you are in",
      default = false
   )]
   everyone:      bool,
   #[setting(
      key = "roles",
      title = "Role pings",
      description = "Also toast when a role you have is pinged",
      default = false
   )]
   roles:         bool,
}

#[derive(Clone, Copy, kerosene_sdk::Tag)]
enum Hook {
   Incoming,
}

#[derive(Default)]
struct State {
   guild_names:   HashMap<String, String>,
   channel_names: HashMap<String, String>,
}

struct Held {
   _incoming: Subscription,
}

thread_local! {
   static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
   static STATE: RefCell<State> = RefCell::new(State::default());
}

fn cell_text(cell: &Cell) -> Option<&str> {
   match cell {
      Cell::Text(text) => Some(text),
      Cell::Blob(bytes) => std::str::from_utf8(bytes).ok(),
      _ => None,
   }
}

fn cell_owned(cell: &Cell) -> Option<String> {
   cell_text(cell).map(ToOwned::to_owned)
}

/// Cache keys zero-pad ids to 20 digits.
fn unpad(text: &str) -> Option<String> {
   let trimmed = text.trim_start_matches('0');
   Some(if trimmed.is_empty() { "0".to_owned() } else { trimmed.to_owned() })
}

/// The channel's display name from the client cache, then the API. Threads
/// are not in the cache table, hence the API fallback.
async fn channel_name(id: u64) -> String {
   let id_text = id.to_string();
   if let Some(name) = STATE.with_borrow(|state| state.channel_names.get(&id_text).cloned()) {
      return name;
   }
   let cached = sql(
      "SELECT json_extract(CAST(v AS TEXT), '$.name') FROM channels WHERE k LIKE ?".to_owned(),
      vec![format!("%:{id:0>20}")],
   )
   .await
   .ok()
   .and_then(|rows| rows.rows.first().and_then(|row| row.first()).and_then(cell_owned))
   .filter(|name| !name.is_empty());
   let name = match cached {
      Some(name) => Some(name),
      None => {
         let path = format!("/channels/{id}");
         get(path)
            .await
            .ok()
            .filter(|response| (200..300).contains(&response.status))
            .and_then(|response| Value::parse(&response.body))
            .and_then(|value| value.get("name"))
            .and_then(|value| value.text())
            .filter(|name| !name.is_empty())
      },
   };
   let Some(name) = name else {
      return format!("channel {id}");
   };
   STATE.with_borrow_mut(|state| state.channel_names.insert(id_text, name.clone()));
   name
}

async fn load_guilds() {
   let Ok(rows) = sql(
      "SELECT k, json_extract(CAST(v AS TEXT), '$.properties.name') AS name FROM guilds".to_owned(),
      Vec::new(),
   )
   .await
   else {
      return;
   };
   STATE.with_borrow_mut(|state| {
      for row in &rows.rows {
         let (Some(key), Some(name)) = (row.first().and_then(cell_text), row.get(1).and_then(cell_text)) else {
            continue;
         };
         if let Some(id) = unpad(key)
            && !name.is_empty()
         {
            state.guild_names.insert(id, name.to_owned());
         }
      }
   });
}

/// Message content with mention tokens replaced by display names, truncated.
fn plain_body(json: &Value, content: &str) -> String {
   let mut text = content.to_owned();
   if let Some(mentions) = json.get("mentions") {
      for user in mentions.items() {
         let (Some(id), Some(name)) = (
            user.get("id").and_then(|v| v.unsigned()),
            user.get("username").and_then(|v| v.text()),
         ) else {
            continue;
         };
         text = text.replace(&format!("<@{id}>"), &format!("@{name}"));
         text = text.replace(&format!("<@!{id}>"), &format!("@{name}"));
      }
   }
   if text.chars().count() > 100 {
      text = text.chars().take(100).collect::<String>() + "...";
   }
   text
}

/// The author's CDN avatar url, default avatar when they have none.
fn avatar_url(author: &Value) -> Option<String> {
   let id = author.get("id")?.unsigned()?;
   let hash = author.get("avatar").and_then(|value| value.text());
   let path = match hash {
      Some(hash) if !hash.is_empty() => {
         let ext = if hash.starts_with("a_") { "gif" } else { "png" };
         format!("avatars/{id}/{hash}.{ext}?size=80")
      },
      _ => format!("embed/avatars/{}.png", (id >> 22) % 6),
   };
   Some(format!("https://cdn.discordapp.com/{path}"))
}

/// The channel currently selected in the client, from the store's
/// `selected` row (guild context) and the DM selection pref. Phoenix writes
/// both on navigation, so a ping landing in the viewed channel reads back
/// as that channel here.
async fn selected_channels() -> Vec<u64> {
   let mut out = Vec::new();
   if let Ok(rows) = sql(
      "SELECT CAST(v AS TEXT) FROM meta WHERE k = 'selected'".to_owned(),
      Vec::new(),
   )
   .await
      && let Some(text) = rows.rows.first().and_then(|row| row.first()).and_then(cell_text)
      && let Some(value) = Value::parse(text)
      && let Some(channel) = value.get("channel_id").and_then(|id| id.unsigned())
   {
      out.push(channel);
   }
   if let Ok(rows) = sql(
      "SELECT CAST(v AS TEXT) FROM prefs WHERE k = 'libdiscord.selected_channels'".to_owned(),
      Vec::new(),
   )
   .await
      && let Some(text) = rows.rows.first().and_then(|row| row.first()).and_then(cell_text)
      && let Some(value) = Value::parse(text)
      && let Some(channel) = value.get("dm").and_then(|id| id.unsigned())
   {
      out.push(channel);
   }
   out
}

struct PingToast;

#[kerosene_sdk::plugin(
   tags: Hook,
   settings: Options,
   grants: [gateway, discord_read],
   description: "In-app toast when @you get pinged anywhere. Port of the gooncord GoonPingToast.",
   version: "0.2.0",
   author: "kerosene"
)]
impl Plugin for PingToast {
   async fn init() -> Result<(), String> {
      let incoming = subscribe(
         Hook::Incoming.into(),
         Event::MessageCreate.name(),
         Filter {
            channel: None,
            guild:   None,
            author:  None,
         },
      )
      .map_err(|err| err.name().to_owned())?;
      HELD.set(Some(Held {
         _incoming: incoming,
      }));
      load_guilds().await;
      Ok(())
   }

   async fn gateway_event(_tag: Hook, payload: &Payload) {
      let Some(me) = current_user() else {
         return;
      };
      let Some(message) = payload.message() else {
         return;
      };
      let Some(author) = message.author() else {
         return;
      };
      let Some(author_id) = author.id() else {
         return;
      };
      // Never toast for our own messages.
      if author_id == me {
         return;
      }
      let options = Options::load();
      let json = payload.json();
      let user_ping = json.get("mentions").is_some_and(|mentions| {
         mentions
            .items()
         .iter()
         .any(|user| user.get("id").and_then(|id| id.unsigned()) == Some(me))
      });
      let everyone_ping = json
         .get("mention_everyone")
         .and_then(|value| value.boolean())
         .unwrap_or(false);
      let role_ping = json
         .get("mention_roles")
         .is_some_and(|roles| !roles.items().is_empty());
      let reply_ping = message.reply_ping()
         && message
            .referenced()
            .and_then(|referenced| referenced.author())
            .and_then(|referenced_author| referenced_author.id())
            == Some(me);
      let is_dm = payload.guild().is_none();
      // Direct mentions and replies to you only by default; @everyone and
      // role pings are opt-in (role precision is unavailable from the
      // payload, and bot role pings were the noisy case).
      let pinged = user_ping
         || reply_ping
         || (everyone_ping && options.everyone)
         || (role_ping && options.roles);
      if !pinged {
         return;
      }
      if is_dm && !options.dms && !user_ping && !reply_ping {
         return;
      }
      // No toast for pings in the channel already on screen (unless the
      // show-in-active setting says otherwise).
      if !options.show_in_active
         && let Some(channel) = payload.channel()
         && selected_channels().await.contains(&channel)
      {
         write(Level::Info, "ping-toast: suppressed, channel already viewed");
         return;
      }
      // Display name and avatar come from the payload's author object,
      // which carries fields the typed user view does not expose.
      let author_json = json.get("author");
      let avatar = author_json.as_ref().and_then(avatar_url);
      let display = author_json
         .and_then(|author| author.get("global_name"))
         .and_then(|value| value.text())
         .filter(|name| !name.is_empty())
         .or_else(|| author.username())
         .unwrap_or_else(|| "Someone".to_owned());
      let content = message.content().unwrap_or_default();
      let body = plain_body(&json, &content);
      let whereabouts = match payload.channel() {
         Some(channel) => {
            let channel_name = channel_name(channel).await;
            match payload.guild() {
               Some(guild) => {
                  let guild_name = STATE.with_borrow(|state| state.guild_names.get(&guild.to_string()).cloned());
                  match guild_name {
                     Some(guild_name) => format!("#{channel_name} in {guild_name}"),
                     None => format!("#{channel_name}"),
                  }
               },
               None => format!("DMs with {channel_name}"),
            }
         },
         None => String::new(),
      };
      let text = if whereabouts.is_empty() {
         body
      } else {
         format!("{whereabouts}: {body}")
      };
      let link = (|| {
         let channel = payload.channel()?;
         let message_id = message.id()?;
         Some(match payload.guild() {
            Some(guild) => {
               format!("discord://-/channels/{guild}/{channel}/{message_id}")
            },
            None => format!("discord://-/channels/@me/{channel}/{message_id}"),
         })
      })();
      match avatar {
         Some(url) => notify_picture(&display, Some(&text), false, &url, PictureShape::Circle, link.as_deref()),
         None => notify(&display, Some(&text), false, link.as_deref()),
      }
   }
}
