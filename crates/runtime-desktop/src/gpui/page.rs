//! Minimal monochrome Kerosene settings shell: borderless header strip,
//! hairline divider, inline toolbar, and single-column content flow.

use std::{
   collections::HashSet,
   ffi::c_void,
};

use phoenix_runtime::{
   PluginInfo,
   update,
};

use super::{
   Action,
   BtnSize,
   BtnVariant,
   Builder,
   RELEASE,
   RawAnyElement,
   RawDiv,
   SELECT_FN_VTBL,
   Tab,
   UiState,
   W_FULL,
   catalog,
   chrome,
   general,
   gpui_px,
   native_select,
   plugins,
   register_action,
   themes,
};
use crate::modal::PageField;

/// Draws the whole page into `sret`, centred in Discord's settings pane.
pub(super) fn render(
   b: &Builder,
   ui: &UiState,
   all: &[PluginInfo],
   sret: *mut RawAnyElement,
   window: *mut c_void,
   app: *mut c_void,
) {
   const ALIGN_CENTER: u8 = 4;
   let mut page = b.v_stack(0.0);
   b.style_div(&mut page, |s| {
      s.length(s.at.size[0], W_FULL);
      s.set(s.at.align_items, ALIGN_CENTER);
   });
   let mut column = b.v_stack(18.0);
   b.style_div(&mut column, |s| {
      s.length(s.at.size[0], W_FULL);
      s.length(s.at.max_size[0], gpui_px(chrome::CONTENT_WIDTH));
   });

   column = b.push_div(column, header(b, all));
   column = b.push_div(column, b.divider());
   if !crate::settings::has_sidebar_pages() {
      column = b.push_div(column, tabs(b, ui));
   }

   column = match ui.tab {
      Tab::Plugins => {
         let search = crate::modal::search_field(app, window);
         plugins::render_tab(b, column, all, ui, search)
      },
      Tab::Catalog => {
         let search = crate::modal::search_field(app, window);
         let installed: HashSet<String> = all.iter().map(|plugin| plugin.name.clone()).collect();
         catalog::render_tab(b, column, &installed, ui, search)
      },
      Tab::Themes => themes::render_tab(b, column),
      Tab::General => general::render_tab(b, column),
      Tab::Updater => general::render_updater_tab(b, column),
   };

   page = b.push_div(page, column);
   b.write_any(page, sret);
}

/// Borderless monochrome header strip: wordmark + quiet status line on the
/// left, compact utility actions on the right.
fn header(b: &Builder, all: &[PluginInfo]) -> RawDiv {
   let total = all.len();
   let enabled = all.iter().filter(|plugin| plugin.state.is_on()).count();
   let failed = crate::health::snapshot().feature_failures().len();
   let safe_mode = crate::safe_mode::reason().is_some();

   let status = if safe_mode {
      "safe mode".to_owned()
   } else if failed > 0 {
      format!("{failed} off")
   } else if let Some(found) = update::found() {
      if crate::update_is_staged(&found) {
         "restart to update".to_owned()
      } else {
         "update available".to_owned()
      }
   } else {
      "ok".to_owned()
   };
   let meta = format!("v{RELEASE}  ·  {enabled}/{total} active  ·  {status}");

   let mut top = b.h_row(16.0, true);
   let mut left = b.v_stack(3.0);
   match (
      b.text_line_weighted("Kerosene", b.theme.text, 22.0, Some(700.0)),
      b.text_line(
         &meta,
         if safe_mode || failed > 0 {
            b.theme.danger
         } else {
            b.theme.muted
         },
         12.5,
      ),
   ) {
      (Some(title), Some(sub)) => {
         left = b.push_div(left, title);
         left = b.push_div(left, sub);
      },
      _ => left = b.push_div(left, b.text_block("Kerosene", &meta)),
   }
   top = b.push_div(top, left);

   let mut actions = b.h_row(6.0, false);
   actions = b.push_button(
      actions,
      "kerosene-header-github",
      "GitHub",
      BtnVariant::Secondary,
      BtnSize::Small,
      Action::OpenGitHub,
   );
   actions = b.push_button(
      actions,
      "kerosene-header-reload",
      "Reload",
      BtnVariant::Secondary,
      BtnSize::Small,
      Action::ReloadAll,
   );
   actions = b.push_button(
      actions,
      "kerosene-header-devtools",
      "DevTools",
      BtnVariant::Secondary,
      BtnSize::Small,
      Action::OpenDevTools,
   );
   b.push_div(top, actions)
}

/// Minimal inline tab strip shown when the native sidebar cannot host Kerosene.
fn tabs(b: &Builder, ui: &UiState) -> RawDiv {
   let mut bar = b.h_row(6.0, false);
   for tab in Tab::ALL.into_iter().filter(|tab| tab.shown()) {
      let variant = if ui.tab == tab {
         BtnVariant::Primary
      } else {
         BtnVariant::Secondary
      };
      bar = b.push_button(
         bar,
         tab.id(),
         tab.title(),
         variant,
         BtnSize::Small,
         Action::SetTab(tab),
      );
   }
   bar
}

/// A dropdown above the list: its label, whether its menu shows, and each
/// option with whether it is the chosen one.
pub(super) struct Dropdown {
   pub(super) label:   &'static str,
   pub(super) open:    bool,
   pub(super) toggle:  Action,
   pub(super) options: Vec<(&'static str, bool, Action)>,
}

/// Borderless inline control bar: search input, then filter select + actions.
pub(super) fn toolbar(
   b: &Builder,
   root: RawDiv,
   search: Option<PageField>,
   dropdown: &Dropdown,
   actions: RawDiv,
) -> (RawDiv, String) {
   let mut bar = b.v_stack(10.0);
   let mut query = String::new();
   if let Some(mut field) = search {
      let mut wrap = b.raw_div();
      b.style_div(&mut wrap, |s| s.length(s.at.size[0], W_FULL));
      if b.push_any(&mut wrap, &mut field.element) {
         bar = b.push_div(bar, wrap);
         query = field.text;
      }
   }

   let mut row = b.h_row(10.0, true);
   let mut native = false;
   let names: Vec<&str> = dropdown.options.iter().map(|&(label, ..)| label).collect();
   let chosen = dropdown.options.iter().position(|&(_, chosen, _)| chosen);
   let choose = register_action(Action::Choose(
      dropdown
         .options
         .iter()
         .map(|(.., action)| action.clone())
         .collect(),
   ));
   let id = match dropdown.toggle {
      Action::ToggleCatalogFilterMenu => "kerosene-catalog-filter",
      _ => "kerosene-plugin-filter",
   };
   if b.sym.div_push_any.is_some()
      && let Some(mut select) = native_select(id, &names, chosen, &raw const SELECT_FN_VTBL, choose)
   {
      let mut wrap = b.raw_div();
      b.style_div(&mut wrap, |s| s.length(s.at.size[0], gpui_px(176.0)));
      if b.push_any(&mut wrap, &mut select) {
         row = b.push_div(row, wrap);
         native = true;
      }
   }
   let menu = if native {
      None
   } else {
      let labels: Vec<(&str, bool)> = dropdown
         .options
         .iter()
         .map(|&(label, chosen, _)| (label, chosen))
         .collect();
      let (mut picker, picker_menu) =
         b.dropdown(dropdown.label, dropdown.open, &labels, false, |div, at| {
            let action = at.map_or_else(
               || dropdown.toggle.clone(),
               |at| dropdown.options[at].2.clone(),
            );
            b.clickable(div, action)
         });
      b.style_div(&mut picker, |s| s.length(s.at.size[0], gpui_px(176.0)));
      row = b.push_div(row, picker);
      picker_menu
   };
   row = b.push_div(row, actions);
   bar = b.push_div(bar, row);

   if let Some(mut menu) = menu {
      b.style_div(&mut menu, |s| s.length(s.at.size[0], gpui_px(176.0)));
      bar = b.push_div(bar, menu);
   }
   (b.push_div(root, bar), query)
}
