use std::{
   cell::RefCell,
   collections::HashMap,
};

use kerosene::plugin::{
   discord::get,
   host::{
      defer,
      now,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   storage,
   stores::{
      Cell,
      sql,
   },
   ui::{
      Decorator,
      Glyph,
      GlyphArt,
      Piece,
      Rendered,
      decorate,
   },
};
use kerosene_sdk::Decoration;

#[derive(Clone, Copy, kerosene_sdk::Tag)]
enum Hook {
   Tooltip,
}

const ONLINE: u32 = 0xFF23A55A;
const OFFLINE: u32 = 0xFF80848E;
const DOT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="7"/></svg>"#;
const RING: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill-rule="evenodd" d="M12 5a7 7 0 1 0 0 14a7 7 0 1 0 0-14zm0 2.6a4.4 4.4 0 1 1 0 8.8a4.4 4.4 0 1 1 0-8.8z"/></svg>"#;

const NBSP: char = '\u{a0}';

const SEPARATORS: [(&str, char); 23] = [
   ("fr", NBSP),
   ("cs", NBSP),
   ("fi", NBSP),
   ("hu", NBSP),
   ("no", NBSP),
   ("pl", NBSP),
   ("ru", NBSP),
   ("sv", NBSP),
   ("uk", NBSP),
   ("bg", NBSP),
   ("da", '.'),
   ("de", '.'),
   ("el", '.'),
   ("es", '.'),
   ("hr", '.'),
   ("id", '.'),
   ("it", '.'),
   ("lt", '.'),
   ("nl", '.'),
   ("pt", '.'),
   ("ro", '.'),
   ("tr", '.'),
   ("vi", '.'),
];

/// How long the counts are kept before a tooltip asks for them again.
const FRESH_MS: u64 = 5 * 60_000;
/// The most servers `/users/@me/guilds` returns at once.
const PAGE: usize = 200;
/// Storage key for the persisted counts snapshot.
const STORE_KEY: &str = "countsV1";

#[derive(Clone, Default)]
struct Counts {
   members: Option<u64>,
   online:  Option<u64>,
}

struct State {
   counts:     HashMap<u64, Counts>,
   /// When `counts` came, 0 before they have.
   fetched_at: u64,
   /// Whether a fetch is running, so tooltips opening meanwhile start none.
   fetching:   bool,
   /// Session-not-ready retries already spent on the current fetch cycle.
   retries:    u32,
   separator:  Option<char>,
   tooltip:    Option<Decorator>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State {
      counts:     HashMap::new(),
      fetched_at: 0,
      fetching:   false,
      retries:    0,
      separator:  None,
      tooltip:    None,
   });
}

fn number_of(record: &Value, key: &str) -> Option<u64> {
   record.get(key).and_then(|value| value.unsigned())
}

fn grouped(n: u64, separator: char) -> String {
   let digits = n.to_string();
   let mut out = String::new();
   for (index, digit) in digits.chars().enumerate() {
      if index > 0 && (digits.len() - index).is_multiple_of(3) {
         out.push(separator);
      }
      out.push(digit);
   }
   out
}

fn tooltip_row(guild: u64) -> Option<Rendered> {
   let (counts, separator) = STATE.with_borrow(|state| {
      (
         state.counts.get(&guild).cloned(),
         state.separator.unwrap_or(','),
      )
   });
   let counts = counts?;
   let members = counts.members?;
   let icon = |svg: &str, color: u32| {
      Piece {
         text:  String::new(),
         color: None,
         icons: vec![Glyph {
            art:   GlyphArt::Svg(svg.to_owned()),
            color: Some(color),
            uri:   None,
         }],
      }
   };
   let number = |n: u64, color: u32| {
      Piece {
         text:  grouped(n, separator),
         color: Some(color),
         icons: Vec::new(),
      }
   };
   let mut pieces = Vec::new();
   if let Some(online) = counts.online {
      pieces.push(icon(DOT, ONLINE));
      pieces.push(number(online, ONLINE));
      // A wider gap between the two counts than within each.
      pieces.push(Piece {
         text:  "  ".to_owned(),
         color: None,
         icons: Vec::new(),
      });
   }
   pieces.push(icon(RING, OFFLINE));
   pieces.push(number(members, OFFLINE));
   Some(Rendered { pieces, tint: None })
}

/// Discord's language, for the thousands separator. The client is up once a
/// tooltip opens, not yet when the plugin loads.
fn cell_text(cell: &Cell) -> Option<&str> {
   match cell {
      Cell::Text(text) => Some(text),
      Cell::Blob(bytes) => std::str::from_utf8(bytes).ok(),
      _ => None,
   }
}

/// Discord's language, for the thousands separator, read from the cached
/// account profile. (Asking the client for it hangs the fetch on current
/// builds, which left counts unfetched entirely.)
async fn localize() {
   let language = sql(
      "SELECT CAST(v AS TEXT) FROM meta WHERE k = 'me'".to_owned(),
      Vec::new(),
   )
   .await
   .ok()
   .and_then(|rows| rows.rows.first().and_then(|row| row.first()).and_then(cell_text).map(ToOwned::to_owned))
   .and_then(|text| Value::parse(&text))
   .and_then(|me| me.get("locale"))
   .and_then(|value| value.text())
   .unwrap_or_default();
   let language = language.split('-').next().unwrap_or("");
   let separator = SEPARATORS
      .iter()
      .find(|(key, _)| *key == language)
      .map_or(',', |(_, separator)| *separator);
   STATE.with_borrow_mut(|state| state.separator = Some(separator));
}

/// Every server's counts from `/users/@me/guilds`, one request per
/// [`PAGE`] servers, so the first tooltip draws both counts together and the
/// rest draw at once.
async fn fetch() -> Result<(), String> {
   let mut counts = HashMap::new();
   let mut after = String::new();
   loop {
      let res = get(format!("/users/@me/guilds?with_counts=true&limit={PAGE}{after}"))
         .await
         .map_err(|err| err.name().to_owned())?;
      if res.status != 200 {
         return Err(format!("HTTP {}", res.status));
      }
      let page = Value::parse(&res.body).ok_or("guild list is not JSON")?.items();
      let mut last = None;
      for guild in &page {
         let Some(id) = guild.get("id").and_then(|id| id.text()) else {
            continue;
         };
         let Ok(id) = id.parse::<u64>() else {
            continue;
         };
         counts.insert(id, Counts {
            members: number_of(guild, "approximate_member_count"),
            online:  number_of(guild, "approximate_presence_count"),
         });
         last = Some(id);
      }
      match last {
         Some(last) if page.len() == PAGE => after = format!("&after={last}"),
         _ => break,
      }
   }
   let fetched_at = now();
   persist(&counts, fetched_at);
   STATE.with_borrow_mut(|state| {
      state.counts = counts;
      state.fetched_at = fetched_at;
      if let Some(tooltip) = &state.tooltip {
         tooltip.invalidate(None);
      }
   });
   Ok(())
}

/// Writes the counts snapshot so the next start's first tooltip is instant.
fn persist(counts: &HashMap<u64, Counts>, fetched_at: u64) {
   let mut out = String::from("{\"fetchedAt\":");
   out.push_str(&fetched_at.to_string());
   out.push_str(",\"counts\":{");
   let mut first = true;
   for (id, count) in counts {
      if !first {
         out.push(',');
      }
      first = false;
      out.push('"');
      out.push_str(&id.to_string());
      out.push_str("\":{\"m\":");
      match count.members {
         Some(members) => out.push_str(&members.to_string()),
         None => out.push_str("null"),
      }
      out.push_str(",\"o\":");
      match count.online {
         Some(online) => out.push_str(&online.to_string()),
         None => out.push_str("null"),
      }
      out.push_str("}");
   }
   out.push_str("}}");
   match storage::set(STORE_KEY, &out) {
      Ok(()) => write(Level::Info, "member-count: persisted"),
      Err(err) => write(Level::Warn, &format!("member-count: persist failed: {}", err.name())),
   }
}

/// Reads the persisted snapshot back at init, so tooltips draw at once and
/// only a stale snapshot triggers a fresh fetch.
fn restore() {
   let Some(saved) = storage::get(STORE_KEY).and_then(|text| Value::parse(&text)) else {
      return;
   };
   let fetched_at = saved.get("fetchedAt").and_then(|value| value.unsigned()).unwrap_or(0);
   let Some(entries) = saved.get("counts") else {
      return;
   };
   let mut counts = HashMap::new();
   for (id_text, record) in entries.entries() {
      let Ok(id) = id_text.parse::<u64>() else {
         continue;
      };
      counts.insert(
         id,
         Counts {
            members: record.get("m").and_then(|value| value.unsigned()),
            online:  record.get("o").and_then(|value| value.unsigned()),
         },
      );
   }
   if !counts.is_empty() {
      STATE.with_borrow_mut(|state| {
         state.counts = counts;
         state.fetched_at = fetched_at;
      });
   }
}

struct MemberCount;

#[kerosene_sdk::plugin(
   platform: "desktop",
   grants: [gateway, discord_write],
   description: "Shows how many members a server has, and how many are online, in its tooltip in the server list",
   version: "1.0.0",
   author: "acasamit",
   tags: Hook,
)]
impl Plugin for MemberCount {
   async fn init() -> Result<(), String> {
      let decorator = decorate(Hook::Tooltip.into(), Decoration::ServerTooltip.name(), 0)?;
      STATE.with_borrow_mut(|state| state.tooltip = Some(decorator));
      // Prefetch counts at startup (from the persisted snapshot when fresh)
      // so the first server tooltip does not sit loading on a network fetch.
      restore();
      localize().await;
      let stale = STATE.with_borrow_mut(|state| {
         let stale = now().saturating_sub(state.fetched_at) > FRESH_MS;
         state.fetching |= stale;
         stale
      });
      if stale {
         defer(Hook::Tooltip.into(), 0);
      }
      Ok(())
   }

   fn render(_tag: Hook, id: u64) -> Option<Rendered> {
      let stale = STATE.with_borrow_mut(|state| {
         let stale = !state.fetching && now().saturating_sub(state.fetched_at) > FRESH_MS;
         state.fetching |= stale;
         stale
      });
      if stale {
         defer(Hook::Tooltip.into(), id);
      }
      tooltip_row(id)
   }

   async fn deferred(_tag: Hook, _id: u64) {
      match fetch().await {
         Ok(()) => STATE.with_borrow_mut(|state| state.retries = 0),
         // At startup the session is not up yet; retry shortly instead of
         // staying stale until the first tooltip. `fetching` stays set so
         // renders do not stack more retries. Capped so a permanently
         // sessionless start (login screen) does not poll forever; the next
         // tooltip render re-triggers after the cap.
         Err(err) if err.contains("no-session") => {
            let attempt = STATE.with_borrow_mut(|state| {
               state.retries += 1;
               state.retries
            });
            if attempt <= 15 {
               kerosene::plugin::host::sleep(2_000).await;
               defer(Hook::Tooltip.into(), 0);
               return;
            }
         },
         Err(err) => write(Level::Warn, &format!("member-count: {err}")),
      }
      STATE.with_borrow_mut(|state| state.fetching = false);
   }
}
