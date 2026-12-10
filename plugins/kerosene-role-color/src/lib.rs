use std::{
   cell::RefCell,
   collections::HashMap,
};

use kerosene::plugin::{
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
      decorate,
   },
};
use kerosene_sdk::Decoration;

#[derive(Clone, Copy, kerosene_sdk::Tag)]
enum Hook {
   AuthorColor,
}

#[derive(Default)]
struct State {
   /// user id -> ARGB of their highest-position colored role in any guild.
   colors: HashMap<u64, u32>,
}

struct Held {
   _decorator: Decorator,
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

fn unpad(text: &str) -> Option<u64> {
   text.trim_start_matches('0').parse().ok()
}

async fn load_colors() {
   // Role id -> (position, sRGB color) across every cached guild.
   let mut role_rank: HashMap<u64, (u64, u32)> = HashMap::new();
   if let Ok(rows) = sql("SELECT CAST(v AS TEXT) FROM guilds".to_owned(), Vec::new()).await {
      for row in &rows.rows {
         let Some(text) = row.first().and_then(cell_text) else {
            continue;
         };
         let Some(value) = Value::parse(text) else {
            continue;
         };
         let Some(roles) = value.get("roles") else {
            continue;
         };
         for role in roles.items() {
            let (Some(id), Some(color)) = (
               role.get("id").and_then(|v| v.unsigned()),
               role.get("color").and_then(|v| v.unsigned()),
            ) else {
               continue;
            };
            if color == 0 {
               continue;
            }
            let position = role.get("position").and_then(|v| v.unsigned()).unwrap_or(0);
            let entry = role_rank.entry(id).or_insert((0, 0));
            if position > entry.0 {
               *entry = (position, color as u32);
            }
         }
      }
   }
   if role_rank.is_empty() {
      write(Level::Warn, "role-color: no guild roles in cache");
      return;
   }
   // Members scan (the store caps rows at 10000). A user's color is their
   // highest role's across guilds; the header tint has no guild context.
   let Ok(rows) = sql("SELECT k, CAST(v AS TEXT) FROM members".to_owned(), Vec::new()).await else {
      return;
   };
   let mut scanned = 0usize;
   STATE.with_borrow_mut(|state| {
      for row in &rows.rows {
         scanned += 1;
         let (Some(key), Some(text)) = (row.first().and_then(cell_text), row.get(1).and_then(cell_text)) else {
            continue;
         };
         let Some(user_id) = key.split(':').nth(1).and_then(unpad) else {
            continue;
         };
         let Some(member) = Value::parse(text) else {
            continue;
         };
         let mut best: Option<(u64, u32)> = None;
         for role_id in member.get("roles").map(|roles| roles.items()).unwrap_or_default() {
            let Some(role_id) = role_id.unsigned() else {
               continue;
            };
            if let Some(&(position, color)) = role_rank.get(&role_id)
               && best.is_none_or(|(best_position, _)| position > best_position)
            {
               best = Some((position, color));
            }
         }
         if let Some((_, color)) = best {
            state.colors.insert(user_id, 0xFF00_0000 | color);
         }
      }
   });
   write(
      Level::Info,
      &format!(
         "role-color: {} roles, {} members scanned, {} users colored",
         role_rank.len(),
         scanned,
         STATE.with_borrow(|state| state.colors.len())
      ),
   );
}

struct RoleColor;

#[kerosene_sdk::plugin(
   tags: Hook,
   grants: [gateway],
   description: "Colors author names in message headers by their highest role everywhere.",
   version: "0.1.0",
   author: "kerosene"
)]
impl Plugin for RoleColor {
   async fn init() -> Result<(), String> {
      load_colors().await;
      let decorator = decorate(Hook::AuthorColor.into(), Decoration::AuthorName.name(), 0)
         .map_err(|err| err.name().to_owned())?;
      HELD.set(Some(Held {
         _decorator: decorator,
      }));
      Ok(())
   }

   fn render(_tag: Hook, id: u64) -> Option<kerosene::plugin::ui::Rendered> {
      let color = STATE.with_borrow(|state| state.colors.get(&id).copied())?;
      Some(kerosene::plugin::ui::Rendered {
         pieces: Vec::new(),
         tint:   Some(color),
      })
   }
}
