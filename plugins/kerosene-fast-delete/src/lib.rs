use std::{
   cell::RefCell,
   collections::HashMap,
};

use exports::kerosene::plugin::ui_handler::Event as UiEvent;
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
   types::Place,
   ui::{
      Action,
      Align,
      Button,
      ButtonStyle,
      Choice,
      Component,
      Dialog,
      DialogSize,
      MenuTarget,
      MessageAction,
      Mounted,
      Node,
      Space,
      Stack,
      Text,
      TextStyle,
      add_menu_action,
      open_dialog,
      toast,
   },
};
use kerosene_sdk::Event;

#[derive(Clone, Copy, kerosene_sdk::Tag)]
enum Hook {
   DeleteChannel,
   Channels,
   CancelDelete,
   ConfirmDelete,
}

#[derive(Default)]
struct State {
   /// Guild channel id -> name, for the menu visibility check and dialog.
   guild_channels: HashMap<u64, String>,
}

struct Held {
   _action:   Action,
   _incoming: Vec<Subscription>,
}

struct Pending {
   _dialog: Mounted,
   channel: u64,
}

thread_local! {
   static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
   static STATE: RefCell<State> = RefCell::new(State::default());
   static PENDING: RefCell<Option<Pending>> = const { RefCell::new(None) };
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

async fn load_channels() {
   let Ok(rows) = sql(
      "SELECT k, CAST(v AS TEXT) FROM channels".to_owned(),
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
         let mut parts = key.split(':');
         let (Some(guild), Some(channel)) = (parts.next().and_then(unpad), parts.nth(0).and_then(unpad)) else {
            continue;
         };
         if guild == 0 {
            continue;
         }
         let name = Value::parse(text)
            .and_then(|value| value.get("name"))
            .and_then(|value| value.text())
            .unwrap_or_default();
         state.guild_channels.insert(channel, name);
      }
   });
}

fn text_node(tag: Hook, text: &str, style: TextStyle) -> Result<Node, String> {
   Node::create(
      tag.into(),
      &Component::Text(Text {
         value: text.to_owned(),
         style,
         color: None,
      }),
   )
   .map_err(|err| err.name().to_owned())
}

fn open_confirm(channel: u64, name: &str) -> Result<(), String> {
   let stack = Stack {
      gap:   Space::Sm,
      align: Align::Stretch,
      wrap:  false,
   };
   let root = Node::create(Hook::DeleteChannel.into(), &Component::Column(stack.clone()))?;
   let label = if name.is_empty() {
      format!("Delete channel {channel} permanently? This cannot be undone.")
   } else {
      format!("Delete #{name} permanently? This cannot be undone.")
   };
   root.insert(&text_node(Hook::DeleteChannel, &label, TextStyle::Body)?, None);
   let footer = Node::create(Hook::DeleteChannel.into(), &Component::Row(stack))?;
   for (tag, label, style) in [
      (Hook::CancelDelete, "Cancel", ButtonStyle::Secondary),
      (Hook::ConfirmDelete, "Delete", ButtonStyle::Danger),
   ] {
      let button = Node::create(
         tag.into(),
         &Component::Button(Button {
            label: label.to_owned(),
            icon:  None,
            style,
            active: false,
            disabled: false,
         }),
      )
      .map_err(|err| err.name().to_owned())?;
      footer.insert(&button, None);
   }
   let dialog = open_dialog(
      &Dialog {
         title:    "Delete channel".to_owned(),
         subtitle: None,
         size:     DialogSize::Medium,
      },
      &root,
      Some(&footer),
   )
   .map_err(|err| err.name().to_owned())?;
   PENDING.set(Some(Pending {
      _dialog: dialog,
      channel,
   }));
   Ok(())
}

struct FastDelete;

#[kerosene_sdk::plugin(
   tags: Hook,
   grants: [gateway, discord_write],
   description: "Delete a server channel from its context menu, with confirmation.",
   version: "0.1.0",
   author: "kerosene"
)]
impl Plugin for FastDelete {
   async fn init() -> Result<(), String> {
      load_channels().await;
      let action = add_menu_action(
         Hook::DeleteChannel.into(),
         MenuTarget::Channel,
         &MessageAction {
            row:         Choice {
               label:  "Delete Channel".to_owned(),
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
      for event in [Event::ChannelCreate.name(), Event::ChannelDelete.name()] {
         if let Ok(subscription) = subscribe(
            Hook::Channels.into(),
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

   async fn gateway_event(tag: Hook, payload: &Payload) {
      if !matches!(tag, Hook::Channels) {
         return;
      }
      let json = payload.json();
      let Some(channel) = json.get("id").and_then(|id| id.unsigned()) else {
         return;
      };
      let guild = json.get("guild_id").and_then(|id| id.unsigned());
      STATE.with_borrow_mut(|state| {
         if payload.event() == Event::ChannelDelete.name() {
            state.guild_channels.remove(&channel);
         } else if guild.is_some_and(|guild| guild != 0) {
            let name = json.get("name").and_then(|value| value.text()).unwrap_or_default();
            state.guild_channels.insert(channel, name);
         }
      });
   }

   fn menu_action_visible(_tag: Hook, _target: MenuTarget, id: u64) -> bool {
      STATE.with_borrow(|state| state.guild_channels.contains_key(&id))
   }

   async fn menu_action(_tag: Hook, _child: Option<u32>, _target: MenuTarget, id: u64) {
      let name = STATE.with_borrow(|state| state.guild_channels.get(&id).cloned().unwrap_or_default());
      if let Err(err) = open_confirm(id, &name) {
         write(Level::Warn, &format!("fast-delete dialog: {err}"));
         toast("Could not open delete confirmation");
      }
   }

   async fn ui_event(tag: Hook, event: UiEvent, _place: Place) {
      if !matches!(event, UiEvent::Press) {
         return;
      }
      match tag {
         Hook::CancelDelete => {
            PENDING.with_borrow_mut(|pending| drop(pending.take()));
         },
         Hook::ConfirmDelete => {
            let Some(pending) = PENDING.with_borrow_mut(|pending| pending.take()) else {
               return;
            };
            let channel = pending.channel;
            drop(pending);
            let request = Write {
               method: WriteMethod::Delete,
               path: format!("/channels/{channel}"),
               body: None,
            };
            match send(request).await {
               Ok(response) if (200..300).contains(&response.status) => {
                  STATE.with_borrow_mut(|state| {
                     state.guild_channels.remove(&channel);
                  });
                  toast("Channel deleted");
               },
               Ok(response) => {
                  toast(&format!("Could not delete channel: Discord answered {}", response.status));
               },
               Err(err) => {
                  write(Level::Warn, &format!("delete channel: {}", err.name()));
                  toast("Could not delete channel");
               },
            }
         },
         _ => {},
      }
   }
}
