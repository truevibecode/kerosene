use std::cell::RefCell;

use kerosene::plugin::{
   discord_write::{
      Write,
      WriteMethod,
      send,
   },
   entities::Message,
   log::{
      Level,
      write,
   },
   types::Icon,
   ui::{
      Action,
      Choice,
      MessageAction,
      add_message_action,
      toast,
   },
};

const REPEAT_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 -960 960 960"><path d="m274-200 34 34q12 12 11.5 28T308-110q-12 12-28.5 12.5T251-109L148-212q-6-6-8.5-13t-2.5-15q0-8 2.5-15t8.5-13l103-103q12-12 28.5-11.5T308-370q11 12 11.5 28T308-314l-34 34h406v-120q0-17 11.5-28.5T720-440q17 0 28.5 11.5T760-400v120q0 33-23.5 56.5T680-200H274Zm412-480H280v120q0 17-11.5 28.5T240-520q-17 0-28.5-11.5T200-560v-120q0-33 23.5-56.5T280-760h406l-34-34q-12-12-11.5-28t11.5-28q12-12 28.5-12.5T709-851l103 103q6 6 8.5 13t2.5 15q0 8-2.5 15t8.5-13L709-589q-12 12-28.5 11.5T652-590q-11-12-11.5-28l34-34Z"/></svg>"##;

#[derive(Clone, Copy, kerosene_sdk::Tag)]
enum Hook {
   Repeat,
}

struct Held {
   _action: Action,
}

thread_local! {
   static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
}

fn json_escape(text: &str) -> String {
   let mut out = String::with_capacity(text.len() + 2);
   for ch in text.chars() {
      match ch {
         '"' => out.push_str("\\\""),
         '\\' => out.push_str("\\\\"),
         '\n' => out.push_str("\\n"),
         '\r' => out.push_str("\\r"),
         '\t' => out.push_str("\\t"),
         c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
         c => out.push(c),
      }
   }
   out
}

struct RepeatMessages;

#[kerosene_sdk::plugin(
   tags: Hook,
   grants: [messages, discord_write],
   description: "Re-send a message (content, attachments as links, stickers) from its message menu.",
   version: "0.1.0",
   author: "kerosene"
)]
impl Plugin for RepeatMessages {
   async fn init() -> Result<(), String> {
      let action = add_message_action(
         Hook::Repeat.into(),
         &MessageAction {
            row:         Choice {
               label:  "Repeat".to_owned(),
               icon:   Some(Icon::Svg(REPEAT_SVG.to_owned())),
               danger: false,
            },
            priority:    0,
            conditional: false,
            children:    Vec::new(),
         },
      )
      .map_err(|err| err.name().to_owned())?;
      HELD.set(Some(Held {
         _action: action,
      }));
      Ok(())
   }

   async fn message_action(_tag: Hook, _child: Option<u32>, message: &Message) {
      let Some(channel) = message.channel() else {
         return;
      };
      let mut content = message.content().unwrap_or_default();
      let mut attachments: Vec<String> = Vec::new();
      let mut collect = |message: &Message, out: &mut Vec<String>| {
         for attachment in message.attachments() {
            if let (Some(filename), Some(url)) = (attachment.filename(), attachment.url()) {
               out.push(format!("- {filename} ({url})"));
            }
         }
      };
      collect(message, &mut attachments);
      for snapshot in message.snapshots() {
         collect(&snapshot, &mut attachments);
      }
      if !attachments.is_empty() {
         content.push_str("\nAttachments:\n");
         content.push_str(&attachments.join("\n"));
      }
      let stickers = message
         .sticker_items()
         .iter()
         .map(|sticker| sticker.id.to_string())
         .collect::<Vec<_>>()
         .join(",");
      let body = format!(
         "{{\"content\":\"{}\",\"allowed_mentions\":{{\"parse\":[]}},\"sticker_ids\":[{stickers}]}}",
         json_escape(&content)
      );
      let request = Write {
         method: WriteMethod::Post,
         path: format!("/channels/{channel}/messages"),
         body: Some(body),
      };
      match send(request).await {
         Ok(response) if (200..300).contains(&response.status) => {},
         Ok(response) => {
            toast(&format!("Repeat failed: Discord answered {}", response.status));
         },
         Err(err) => {
            write(Level::Warn, &format!("repeat send: {}", err.name()));
            toast("Repeat failed to send");
         },
      }
   }
}
