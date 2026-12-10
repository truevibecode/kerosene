//! The Kerosene page shell: the content column, the original Kerosene hero
//! banner, the tab bar, and the elevated toolbar shared by plugins and catalog.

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
   chrome::{
      self,
      Theme,
   },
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
   let mut column = b.v_stack(16.0);
   b.style_div(&mut column, |s| {
      s.length(s.at.size[0], W_FULL);
      s.length(s.at.max_size[0], gpui_px(chrome::CONTENT_WIDTH));
   });

   column = b.push_div(column, hero(b, all));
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

/// Kerosene's hero banner: ember-accented masthead, quick links (including
/// GitHub), and a 3-tile live telemetry strip.
fn hero(b: &Builder, all: &[PluginInfo]) -> RawDiv {
   let total = all.len();
   let enabled = all.iter().filter(|plugin| plugin.state.is_on()).count();
   let failed = crate::health::snapshot().feature_failures().len();
   let safe_mode = crate::safe_mode::reason().is_some();

   let mut hero = b.v_stack(14.0);
   b.style_div(&mut hero, |s| {
      s.lengths(&s.at.border_widths, gpui_px(1.0));
      s.length(s.at.border_widths[3], gpui_px(3.0));
      s.lengths(&s.at.corner_radii, gpui_px(14.0));
      s.lengths(&s.at.padding, gpui_px(20.0));
      s.hsla(s.at.border_color, Theme::alpha(b.theme.ember, 0.34));
      s.solid_background(Theme::alpha(b.theme.ember, 0.055));
   });

   // Masthead row: brand title + version pill on the left, actions on the right.
   let mut top = b.h_row(16.0, true);
   let mut brand = b.v_stack(5.0);
   let mut title_row = b.h_row(10.0, false);
   if let Some(title) = b.text_line_weighted("KEROSENE", b.theme.text, 24.0, Some(800.0)) {
      title_row = b.push_div(title_row, title);
      if let Some(ver) = b.chip(&format!("v{RELEASE}"), b.theme.ember, 0.18) {
         title_row = b.push_div(title_row, ver);
      }
      brand = b.push_div(brand, title_row);
      if let Some(sub) = b.text_line(
         "Native Discord Phoenix Mod · github.com/truevibecode/kerosene",
         b.theme.muted,
         13.0,
      ) {
         brand = b.push_div(brand, sub);
      }
   } else {
      brand = b.push_div(
         brand,
         b.text_block(
            "Kerosene",
            &format!("v{RELEASE} · github.com/truevibecode/kerosene"),
         ),
      );
   }
   top = b.push_div(top, brand);

   let mut actions = b.h_row(8.0, false);
   actions = b.push_button(
      actions,
      "kerosene-header-github",
      "GitHub",
      BtnVariant::Primary,
      BtnSize::Small,
      Action::OpenGitHub,
   );
   actions = b.push_button(
      actions,
      "kerosene-header-reload",
      "Reload All",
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
   top = b.push_div(top, actions);
   hero = b.push_div(hero, top);

   // 3-tile telemetry strip: Plugins, Runtime Health, Channel/Updates.
   let plugins_val = if total == 0 {
      "None installed".to_owned()
   } else {
      format!("{enabled} / {total} active")
   };
   let plugins_tint = if enabled > 0 {
      b.theme.ember
   } else {
      b.theme.muted
   };

   let (health_val, health_tint) = if safe_mode {
      ("Safe mode (plugins off)".to_owned(), b.theme.danger)
   } else if failed > 0 {
      let plural = if failed == 1 { "patch" } else { "patches" };
      (format!("{failed} {plural} off"), b.theme.danger)
   } else {
      ("All hooks healthy".to_owned(), b.theme.positive)
   };

   let (build_val, build_tint) = if let Some(found) = update::found() {
      if crate::update_is_staged(&found) {
         ("Restart to apply".to_owned(), b.theme.positive)
      } else {
         ("Update available".to_owned(), b.theme.positive)
      }
   } else {
      let chan = update::channel().label();
      (format!("{chan} · {}", update::VERSION), b.theme.text)
   };

   let mut strip = b.h_row(10.0, false);
   strip = b.push_div(strip, b.stat_tile("PLUGINS", &plugins_val, plugins_tint));
   strip = b.push_div(strip, b.stat_tile("RUNTIME", &health_val, health_tint));
   strip = b.push_div(strip, b.stat_tile("BUILD", &build_val, build_tint));
   b.push_div(hero, strip)
}

/// The pill tab bar shown when the native sidebar cannot host Kerosene's pages.
fn tabs(b: &Builder, ui: &UiState) -> RawDiv {
   let wrap = b.card(0.0, 8.0, 12.0, 0.18);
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
   b.push_div(wrap, bar)
}

/// A dropdown above the grid: its label, whether its menu shows, and each
/// option with whether it is the chosen one.
pub(super) struct Dropdown {
   pub(super) label:   &'static str,
   pub(super) open:    bool,
   pub(super) toggle:  Action,
   pub(super) options: Vec<(&'static str, bool, Action)>,
}

/// The elevated toolbar: search, then the filter picker with `actions` beside it.
/// Returns what the search box holds.
pub(super) fn toolbar(
   b: &Builder,
   root: RawDiv,
   search: Option<PageField>,
   dropdown: &Dropdown,
   actions: RawDiv,
) -> (RawDiv, String) {
   let mut bar = b.card(10.0, 14.0, 12.0, 0.20);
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
      b.style_div(&mut wrap, |s| s.length(s.at.size[0], gpui_px(190.0)));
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
      b.style_div(&mut picker, |s| s.length(s.at.size[0], gpui_px(190.0)));
      row = b.push_div(row, picker);
      picker_menu
   };
   row = b.push_div(row, actions);
   bar = b.push_div(bar, row);

   if let Some(mut menu) = menu {
      b.style_div(&mut menu, |s| s.length(s.at.size[0], gpui_px(190.0)));
      bar = b.push_div(bar, menu);
   }
   (b.push_div(root, bar), query)
}
