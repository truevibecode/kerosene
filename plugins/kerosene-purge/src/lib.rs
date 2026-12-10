use std::cell::RefCell;

use kerosene::plugin::{
   commands::{
      Command,
      Invocation,
      OptionValue,
      Outcome,
      Parameter,
      ParameterKind,
      declare,
   },
   discord::get,
   discord_write::{
      Write,
      WriteMethod,
      send,
   },
   host::{
      current_user,
      defer,
      now,
      sleep,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   types::Place,
   ui::toast,
};

#[derive(kerosene_sdk::Settings)]
struct Options {
   #[setting(
      key = "deleteDelayMs",
      title = "Delete delay (ms)",
      description = "Base wait between deletions. Higher is safer against lockouts",
      default = 1500.0
   )]
   delete_delay_ms:  f64,
   #[setting(
      key = "deleteJitterMs",
      title = "Delete jitter (ms)",
      description = "Extra random wait ceiling, so deletions do not look robotic",
      default = 1000.0
   )]
   delete_jitter_ms: f64,
}

#[derive(Clone, Copy, kerosene_sdk::Tag)]
enum Hook {
   Purge,
   Run,
}

/// Discord's epoch for snowflake timestamps, in milliseconds.
const EPOCH_MS: u64 = 1_420_070_400_000;
/// Safety cap on messages scanned in one run.
const MAX_SCANNED: usize = 10_000;

struct Run {
   channel:    u64,
   amount:     u64,
   within_ms:  Option<u64>,
   keyword:    Option<String>,
   links_only: bool,
}

thread_local! {
   static COMMAND: RefCell<Option<Command>> = const { RefCell::new(None) };
   static PENDING: RefCell<Option<Run>> = const { RefCell::new(None) };
}

fn snowflake_ms(id: u64) -> u64 {
   (id >> 22) + EPOCH_MS
}

fn within_range_ms(text: &str) -> Option<u64> {
   let day = 86_400_000;
   match text.trim().to_ascii_lowercase().as_str() {
      "day" => Some(day),
      "week" => Some(day * 7),
      "month" => Some(day * 30),
      "year" => Some(day * 365),
      _ => None,
   }
}

async fn pace(options: &Options) {
   let base = options.delete_delay_ms.max(0.0) as u64;
   let jitter_max = options.delete_jitter_ms.max(0.0) as u64;
   let jitter = if jitter_max == 0 {
      0
   } else {
      now().saturating_mul(2_654_435_761) % (jitter_max + 1)
   };
   sleep(u32::try_from(base + jitter).unwrap_or(u32::MAX)).await;
}

async fn run_purge(run: Run) {
   let options = Options::load();
   let Some(me) = current_user() else {
      toast("Purge: no signed-in user yet");
      return;
   };
   let started = now();
   let mut matched: Vec<u64> = Vec::new();
   let mut scanned: usize = 0;
   let mut before: Option<u64> = None;
   // Collect phase: page newest-first through channel history, keeping only
   // our own messages that pass the filters.
   'collect: loop {
      if scanned >= MAX_SCANNED || (matched.len() as u64) >= run.amount {
         break;
      }
      let path = match before {
         Some(cursor) => format!("/channels/{}/messages?limit=100&before={cursor}", run.channel),
         None => format!("/channels/{}/messages?limit=100", run.channel),
      };
      let Ok(response) = get(path).await else {
         toast("Purge: could not read channel history (no session?)");
         return;
      };
      if !(200..300).contains(&response.status) {
         toast(&format!("Purge: history read answered {}", response.status));
         return;
      }
      let Some(page) = Value::parse(&response.body) else {
         toast("Purge: history answer was not JSON");
         return;
      };
      let items = page.items();
      if items.is_empty() {
         break;
      }
      let mut oldest: Option<u64> = None;
      for message in &items {
         scanned += 1;
         let Some(id) = message.get("id").and_then(|value| value.unsigned()) else {
            continue;
         };
         oldest = Some(id);
         if scanned >= MAX_SCANNED {
            break;
         }
         let author = message.get("author").and_then(|author| author.get("id")).and_then(|id| id.unsigned());
         if author != Some(me) {
            continue;
         }
         if let Some(within) = run.within_ms
            && started.saturating_sub(snowflake_ms(id)) > within
         {
            // History is newest-first: everything older is out of range too.
            break 'collect;
         }
         let content = message.get("content").and_then(|value| value.text()).unwrap_or_default();
         if run.links_only && !content.contains("http") {
            continue;
         }
         if let Some(keyword) = &run.keyword
            && !content.to_ascii_lowercase().contains(&keyword.to_ascii_lowercase())
         {
            continue;
         }
         matched.push(id);
         if (matched.len() as u64) >= run.amount {
            break 'collect;
         }
      }
      before = oldest;
      if items.len() < 100 {
         break;
      }
   }
   if matched.is_empty() {
      toast("Purge: nothing of yours matched in this channel");
      return;
   }
   write(
      Level::Info,
      &format!("purge: deleting {} messages in channel {}", matched.len(), run.channel),
   );
   toast(&format!("Purge: deleting {} of your messages...", matched.len()));
   let mut deleted: usize = 0;
   let mut skipped: usize = 0;
   let total = matched.len();
   for (index, id) in matched.iter().enumerate() {
      // Delete phase: sequential, paced, 429 sleep-and-retry per message.
      let mut retries = 0;
      loop {
         let request = Write {
            method: WriteMethod::Delete,
            path:   format!("/channels/{}/messages/{id}", run.channel),
            body:   None,
         };
         match send(request).await {
            Ok(response) if (200..300).contains(&response.status) => {
               deleted += 1;
               break;
            },
            Ok(response) if response.status == 429 && retries < 3 => {
               retries += 1;
               let retry_after = Value::parse(&response.body)
                  .and_then(|body| body.get("retry_after"))
                  .and_then(|value| value.number())
                  .unwrap_or(1.0);
               sleep(u32::try_from((retry_after * 1000.0) as u64 + 250).unwrap_or(u32::MAX)).await;
            },
            Ok(_) => {
               skipped += 1;
               break;
            },
            Err(_) => {
               skipped += 1;
               break;
            },
         }
      }
      if (index + 1) % 25 == 0 {
         write(
            Level::Info,
            &format!("purge: {deleted} deleted, {skipped} skipped ({}/{total})", index + 1),
         );
      }
      if index + 1 < total {
         pace(&options).await;
      }
   }
   let done = format!("Purge done: {deleted} deleted, {skipped} skipped");
   write(Level::Info, &done);
   toast(&done);
}

struct Purge;

#[kerosene_sdk::plugin(
   tags: Hook,
   settings: Options,
   grants: [discord_write],
   description: "Bulk-delete your own messages in the current channel, with amount, age, \
                 keyword and links-only filters. Port of the gooncord Purge engine core.",
   version: "0.1.0",
   author: "kerosene"
)]
impl Plugin for Purge {
   async fn init() -> Result<(), String> {
      if let Some(command) = declare(
         Hook::Purge.into(),
         "kerosene-purge",
         "Delete your own messages in this channel",
         None,
         &[
            Parameter {
               name:        "amount".to_owned(),
               description: "Max messages to delete (default 100)".to_owned(),
               kind:        ParameterKind::Integer,
               required:    false,
            },
            Parameter {
               name:        "within".to_owned(),
               description: "Only newer than: day, week, month, year, all (default all)".to_owned(),
               kind:        ParameterKind::Text,
               required:    false,
            },
            Parameter {
               name:        "keyword".to_owned(),
               description: "Only messages containing this text".to_owned(),
               kind:        ParameterKind::Text,
               required:    false,
            },
            Parameter {
               name:        "links".to_owned(),
               description: "Only messages containing a link".to_owned(),
               kind:        ParameterKind::Boolean,
               required:    false,
            },
         ],
      )
      .ok()
      {
         COMMAND.set(Some(command));
      }
      Ok(())
   }

   async fn invoked(_tag: Hook, invocation: Invocation, place: Place) -> Outcome {
      let Some(channel) = place.channel else {
         return Outcome::Reply("kerosene-purge needs a channel context".to_owned());
      };
      let mut amount: u64 = 100;
      let mut within_ms: Option<u64> = None;
      let mut keyword: Option<String> = None;
      let mut links_only = false;
      for argument in &invocation.arguments {
         match (argument.name.as_str(), &argument.value) {
            ("amount", OptionValue::Integer(value)) if *value > 0 => {
               amount = (*value as u64).min(5000);
            },
            ("amount", OptionValue::Number(value)) if *value > 0.0 => {
               amount = (*value as u64).min(5000);
            },
            ("within", OptionValue::Text(text)) => {
               within_ms = within_range_ms(text);
            },
            ("keyword", OptionValue::Text(text)) if !text.is_empty() => {
               keyword = Some(text.clone());
            },
            ("links", OptionValue::Boolean(value)) => {
               links_only = *value;
            },
            _ => {},
         }
      }
      PENDING.set(Some(Run {
         channel,
         amount,
         within_ms,
         keyword,
         links_only,
      }));
      defer(Hook::Run.into(), 0);
      Outcome::Reply(format!("Purge queued: up to {amount} of your messages in this channel"))
   }

   async fn deferred(tag: Hook, _id: u64) {
      if matches!(tag, Hook::Run)
         && let Some(run) = PENDING.with_borrow_mut(|pending| pending.take())
      {
         run_purge(run).await;
      }
   }
}
