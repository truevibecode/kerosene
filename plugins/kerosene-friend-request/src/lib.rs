use std::{
   cell::RefCell,
   collections::HashSet,
};

use kerosene::plugin::{
   discord_write::{
      Write,
      WriteMethod,
      send,
   },
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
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
      Action,
      Choice,
      MenuTarget,
      MessageAction,
      add_menu_action,
      toast,
   },
};
use kerosene_sdk::Event;

#[derive(Clone, Copy, kerosene_sdk::Tag)]
enum Hook {
   Cancel,
   Relationships,
}

/// Relationship type for outgoing friend requests.
const OUTGOING: u64 = 4;

#[derive(Default)]
struct State {
   outgoing: HashSet<u64>,
}

struct Held {
   _action:   Action,
   _incoming: Vec<Subscription>,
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

fn payload_user(value: &Value) -> Option<u64> {
   value
      .get("user")
      .and_then(|user| user.get("id"))
      .and_then(|id| id.unsigned())
      .or_else(|| value.get("user_id").and_then(|id| id.unsigned()))
}

async fn load_outgoing() {
   let Ok(rows) = sql(
      "SELECT CAST(v AS TEXT) FROM relationships".to_owned(),
      Vec::new(),
   )
   .await
   else {
      return;
   };
   STATE.with_borrow_mut(|state| {
      for row in &rows.rows {
         let Some(text) = row.first().and_then(cell_text) else {
            continue;
         };
         let Some(value) = Value::parse(text) else {
            continue;
         };
         if value.get("type").and_then(|kind| kind.unsigned()) == Some(OUTGOING)
            && let Some(user) = payload_user(&value)
         {
            state.outgoing.insert(user);
         }
      }
   });
}

struct FriendRequest;

#[kerosene_sdk::plugin(
   tags: Hook,
   grants: [gateway, discord_write],
   description: "Adds Cancel Friend Request to a person's context menu for outgoing requests.",
   version: "0.1.0",
   author: "kerosene"
)]
impl Plugin for FriendRequest {
   async fn init() -> Result<(), String> {
      load_outgoing().await;
      let action = add_menu_action(
         Hook::Cancel.into(),
         MenuTarget::User,
         &MessageAction {
            row:         Choice {
               label:  "Cancel Friend Request".to_owned(),
               icon:   None,
               danger: true,
            },
            priority:    0,
            conditional: true,
            children:    Vec::new(),
         },
      )
      .map_err(|err| err.name().to_owned())?;
      let mut incoming = Vec::new();
      for event in [
         Event::RelationshipAdd.name(),
         Event::RelationshipUpdate.name(),
         Event::RelationshipRemove.name(),
      ] {
         if let Ok(subscription) = subscribe(
            Hook::Relationships.into(),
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
         _action: action,
         _incoming: incoming,
      }));
      Ok(())
   }

   async fn gateway_event(_tag: Hook, payload: &Payload) {
      let json = payload.json();
      let Some(user) = payload_user(&json) else {
         return;
      };
      let kind = payload.event();
      STATE.with_borrow_mut(|state| {
         if kind == Event::RelationshipRemove.name() {
            state.outgoing.remove(&user);
         } else if json.get("type").and_then(|kind| kind.unsigned()) == Some(OUTGOING) {
            state.outgoing.insert(user);
         } else {
            state.outgoing.remove(&user);
         }
      });
   }

   fn menu_action_visible(_tag: Hook, _target: MenuTarget, id: u64) -> bool {
      STATE.with_borrow(|state| state.outgoing.contains(&id))
   }

   async fn menu_action(_tag: Hook, _child: Option<u32>, _target: MenuTarget, id: u64) {
      let request = Write {
         method: WriteMethod::Delete,
         path: format!("/users/@me/relationships/{id}"),
         body: None,
      };
      match send(request).await {
         Ok(response) if (200..300).contains(&response.status) => {
            STATE.with_borrow_mut(|state| {
               state.outgoing.remove(&id);
            });
            toast("Friend request cancelled");
         },
         Ok(response) => {
            toast(&format!("Could not cancel: Discord answered {}", response.status));
         },
         Err(err) => {
            write(Level::Warn, &format!("cancel friend request: {}", err.name()));
            toast("Could not cancel friend request");
         },
      }
   }
}
