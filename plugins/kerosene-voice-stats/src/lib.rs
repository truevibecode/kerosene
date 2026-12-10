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
      current_user,
      now,
   },
   json::Value,
   storage,
   stores::sql,
   ui::{
      Decorator,
      Piece,
      Rendered,
      add_profile_section,
   },
};
use kerosene_sdk::Event;

#[derive(Clone, Copy, kerosene_sdk::Tag)]
enum Hook {
   Voice,
   Stats,
}

#[derive(Default)]
struct State {
   /// user id -> total seconds accrued while sharing your voice channel.
   totals:      HashMap<u64, u64>,
   /// user id -> session start (ms) for users currently sharing it.
   starts:      HashMap<u64, u64>,
   my_channel:  Option<u64>,
}

struct Held {
   _section:    Decorator,
   _incoming:   Vec<Subscription>,
}

thread_local! {
   static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
   static STATE: RefCell<State> = RefCell::new(State::default());
}

fn persist(totals: &HashMap<u64, u64>) {
   let mut out = String::from("{");
   let mut first = true;
   for (id, secs) in totals {
      if !first {
         out.push(',');
      }
      first = false;
      out.push_str(&format!("\"{id}\":{secs}"));
   }
   out.push('}');
   let _ = storage::set("totals", &out);
}

async fn restore() {
   // The cached profile locale read also proves the store is reachable;
   // totals come from plugin storage.
   let _ = sql("SELECT CAST(v AS TEXT) FROM meta WHERE k = 'me'".to_owned(), Vec::new()).await;
   let Some(saved) = storage::get("totals").and_then(|text| Value::parse(&text)) else {
      return;
   };
   STATE.with_borrow_mut(|state| {
      for (id_text, value) in saved.entries() {
         if let (Ok(id), Some(secs)) = (id_text.parse::<u64>(), value.unsigned()) {
            state.totals.insert(id, secs);
         }
      }
   });
}

fn flush_all(state: &mut State) {
   let at = now();
   if state.starts.is_empty() {
      return;
   }
   for (user, started) in state.starts.drain() {
      let accrued = at.saturating_sub(started) / 1000;
      if accrued > 0 {
         *state.totals.entry(user).or_insert(0) += accrued;
      }
   }
   persist(&state.totals);
}

fn handle_state(value: &Value) {
   let Some(user_id) = value.get("user_id").and_then(|id| id.unsigned()) else {
      return;
   };
   let channel = value.get("channel_id").and_then(|id| id.unsigned());
   let Some(me) = current_user() else {
      return;
   };
   STATE.with_borrow_mut(|state| {
      if user_id == me {
         if state.my_channel != channel {
            flush_all(state);
            state.my_channel = channel;
         }
         return;
      }
      let Some(mine) = state.my_channel else {
         return;
      };
      if channel == Some(mine) {
         state.starts.entry(user_id).or_insert_with(now);
      } else if let Some(started) = state.starts.remove(&user_id) {
         let accrued = now().saturating_sub(started) / 1000;
         if accrued > 0 {
            *state.totals.entry(user_id).or_insert(0) += accrued;
            persist(&state.totals);
         }
      }
   });
}

fn format_duration(secs: u64) -> String {
   if secs >= 3600 {
      format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
   } else if secs >= 60 {
      format!("{}m", secs / 60)
   } else {
      format!("{secs}s")
   }
}

struct VoiceStats;

#[kerosene_sdk::plugin(
   tags: Hook,
   grants: [gateway],
   description: "Tracks voice time with you per user, shown on profiles. Port of the gooncord VoiceStats.",
   version: "0.1.0",
   author: "kerosene"
)]
impl Plugin for VoiceStats {
   async fn init() -> Result<(), String> {
      restore().await;
      let section =
         add_profile_section(Hook::Stats.into(), "Voice time", 0).map_err(|err| err.name().to_owned())?;
      let mut incoming = Vec::new();
      for (tag, event) in [
         (Hook::Voice, Event::VoiceStateUpdate.name()),
         (Hook::Voice, Event::VoiceStateUpdateBatch.name()),
      ] {
         if let Ok(subscription) = subscribe(
            tag.into(),
            event,
            Filter {
               channel: None,
               guild:   None,
               author:  None,
            },
         ) {
            incoming.push(subscription);
         }
      }
      HELD.set(Some(Held {
         _section: section,
         _incoming: incoming,
      }));
      Ok(())
   }

   async fn gateway_event(_tag: Hook, payload: &Payload) {
      let json = payload.json();
      if let Some(states) = json.get("voice_states") {
         for state in states.items() {
            handle_state(&state);
         }
      } else {
         handle_state(&json);
      }
   }

   fn render(_tag: Hook, id: u64) -> Option<Rendered> {
      let secs = STATE.with_borrow(|state| state.totals.get(&id).copied())?;
      if secs == 0 {
         return None;
      }
      Some(Rendered {
         pieces: vec![Piece {
            text:  format!("Voice time with you: {}", format_duration(secs)),
            color: None,
            icons: Vec::new(),
         }],
         tint:   None,
      })
   }
}
