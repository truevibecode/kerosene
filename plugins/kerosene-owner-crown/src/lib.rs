use std::{
   cell::RefCell,
   collections::HashMap,
};

use kerosene::plugin::{
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      defer,
      sleep,
   },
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
      Decorator,
      Glyph,
      GlyphArt,
      Piece,
      Rendered,
      decorate,
   },
};
use kerosene_sdk::{
   Decoration,
   Event,
};

const CROWN_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M5 16L3 6l5.5 4L12 4l3.5 6L21 6l-2 10H5zm0 2h14v2H5z"/></svg>"##;
const CROWN_COLOR: u32 = 0xFFF5A623;

#[derive(Clone, Copy, kerosene_sdk::Tag)]
enum Hook {
   Crown,
   GuildCreate,
   Poll,
}

#[derive(Default)]
struct State {
   /// Guild id -> owner user id, from the cached guilds table.
   owners:        HashMap<u64, u64>,
   /// The guild whose channel is currently selected, refreshed by polling
   /// the store's `selected` row. Decorations render with a user id only
   /// (no guild context), so the crown can only be scoped this way; with no
   /// guild selected (DM views) it never draws.
   current_guild: Option<u64>,
}

struct Held {
   _decorator: Decorator,
   _incoming:  Subscription,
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

fn owner_of(value: &Value) -> Option<u64> {
   value
      .get("owner_id")
      .and_then(|owner| owner.unsigned())
      .or_else(|| value.get("properties").and_then(|properties| properties.get("owner_id")).and_then(|owner| owner.unsigned()))
}

fn unpad(text: &str) -> Option<u64> {
   text.trim_start_matches('0').parse().ok()
}

async fn load_owners() {
   let Ok(rows) = sql(
      "SELECT k, CAST(v AS TEXT) FROM guilds".to_owned(),
      Vec::new(),
   )
   .await
   else {
      return;
   };
   STATE.with_borrow_mut(|state| {
      for row in &rows.rows {
         let (Some(key), Some(text)) = (row.first().and_then(cell_text), row.get(1).and_then(cell_text)) else {
            continue;
         };
         let (Some(guild), Some(value)) = (unpad(key), Value::parse(text)) else {
            continue;
         };
         if let Some(owner) = owner_of(&value) {
            state.owners.insert(guild, owner);
         }
      }
   });
   // DIAGNOSTIC (temporary): owners/poll/render visibility for the missing crown.
   write(
      Level::Info,
      &format!(
         "owner-crown: {} guild owners loaded",
         STATE.with_borrow(|state| state.owners.len())
      ),
   );
}

/// Reads the store's selected guild (the one being viewed right now).
async fn poll_current() {
   let Ok(rows) = sql(
      "SELECT CAST(v AS TEXT) FROM meta WHERE k = 'selected'".to_owned(),
      Vec::new(),
   )
   .await
   else {
      return;
   };
   let Some(text) = rows.rows.first().and_then(|row| row.first()).and_then(cell_text) else {
      return;
   };
   let Some(value) = Value::parse(text) else {
      return;
   };
   let guild = value.get("guild_id").and_then(|id| id.unsigned());
   let previous = STATE.with_borrow_mut(|state| {
      let previous = state.current_guild;
      state.current_guild = guild;
      previous
   });
   if previous != guild {
      write(Level::Info, &format!("owner-crown: current guild {guild:?}"));
   }
}

struct OwnerCrown;

#[kerosene_sdk::plugin(
   tags: Hook,
   grants: [gateway],
   description: "Force the owner crown next to usernames even in large servers.",
   version: "0.1.0",
   author: "kerosene"
)]
impl Plugin for OwnerCrown {
   async fn init() -> Result<(), String> {
      load_owners().await;
      let decorator = decorate(Hook::Crown.into(), Decoration::MemberName.name(), 0)
         .map_err(|err| err.name().to_owned())?;
      let incoming = subscribe(
         Hook::GuildCreate.into(),
         Event::GuildCreate.name(),
         Filter {
            channel: None,
            guild:   None,
            author:  None,
         },
      )
      .map_err(|err| err.name().to_owned())?;
      HELD.set(Some(Held {
         _decorator: decorator,
         _incoming: incoming,
      }));
      defer(Hook::Poll.into(), 0);
      Ok(())
   }

   async fn deferred(tag: Hook, _id: u64) {
      if matches!(tag, Hook::Poll) {
         poll_current().await;
         sleep(2_000).await;
         defer(Hook::Poll.into(), 0);
      }
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      if matches!(tag, Hook::GuildCreate)
         && let Some(owner) = owner_of(&payload.json())
         && let Some(guild) = payload.json().get("id").and_then(|id| id.unsigned())
      {
         STATE.with_borrow_mut(|state| {
            state.owners.insert(guild, owner);
         });
      }
   }

   fn render(_tag: Hook, id: u64) -> Option<Rendered> {
      let is_owner = STATE.with_borrow(|state| {
         state
            .current_guild
            .and_then(|guild| state.owners.get(&guild))
            .is_some_and(|owner| *owner == id)
      });
      if !is_owner {
         return None;
      }
      write(Level::Info, &format!("owner-crown: drawing for {id}"));
      Some(Rendered {
         pieces: vec![Piece {
            text:  String::new(),
            color: None,
            icons: vec![Glyph {
               art:   GlyphArt::Svg(CROWN_SVG.to_owned()),
               color: Some(CROWN_COLOR),
               uri:   None,
            }],
         }],
         tint:   None,
      })
   }
}
