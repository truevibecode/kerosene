//! The Plugins tab: one toolbar for search, install and bulk actions, then an
//! equal-height card grid.

use phoenix_runtime::PluginInfo;

use super::{
   Action,
   BtnSize,
   BtnVariant,
   Builder,
   DesktopCompat,
   PluginFilter,
   RawDiv,
   UiState,
   W_FULL,
   chain,
   chrome::Theme,
   gpui_px,
   matches_query,
};

/// Settings' gear, for a card whose plugin has settings.
const GEAR_SVG: &str =
   "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path fill-rule=\"evenodd\" \
    d=\"M19.90 9.81 L22.64 10.17 L22.64 13.83 L19.90 14.19 L19.13 16.04 L20.82 18.23 L18.23 20.82 \
    L16.04 19.13 L14.19 19.90 L13.83 22.64 L10.17 22.64 L9.81 19.90 L7.96 19.13 L5.77 20.82 L3.18 \
    18.23 L4.87 16.04 L4.10 14.19 L1.36 13.83 L1.36 10.17 L4.10 9.81 L4.87 7.96 L3.18 5.77 L5.77 \
    3.18 L7.96 4.87 L9.81 4.10 L10.17 1.36 L13.83 1.36 L14.19 4.10 L16.04 4.87 L18.23 3.18 L20.82 \
    5.77 L19.13 7.96Z M12 8.6 A3.4 3.4 0 1 0 12 15.4 A3.4 3.4 0 1 0 12 8.6Z\"/></svg>";

/// An `i` in a ring, for a card whose plugin has only details.
const INFO_SVG: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path \
                        fill-rule=\"evenodd\" d=\"M12 2 A10 10 0 1 0 12 22 A10 10 0 1 0 12 2Z M12 \
                        3.8 A8.2 8.2 0 1 1 12 20.2 A8.2 8.2 0 1 1 12 3.8Z M10.9 10.5 H13.1 V17 \
                        H10.9Z M12 6.4 A1.35 1.35 0 1 0 12 9.1 A1.35 1.35 0 1 0 12 6.4Z\"/></svg>";

/// The filters, the install buttons and the bulk controls, then the plugin
/// grid.
pub(super) fn render_tab(
   b: &Builder,
   root: RawDiv,
   plugins: &[PluginInfo],
   ui: &UiState,
   search: Option<crate::modal::PageField>,
) -> RawDiv {
   const FILTERS: [PluginFilter; 3] = [
      PluginFilter::All,
      PluginFilter::Enabled,
      PluginFilter::Disabled,
   ];
   let dropdown = super::page::Dropdown {
      label:   ui.filter.label(),
      open:    ui.filter_open,
      toggle:  Action::ToggleFilterMenu,
      options: FILTERS
         .into_iter()
         .map(|filter| {
            (
               filter.label(),
               filter == ui.filter,
               Action::SetFilter(filter),
            )
         })
         .collect(),
   };
   let (root, query) = super::page::toolbar(b, root, search, &dropdown, toolbar_actions(b));

   let cards = plugins
      .iter()
      .filter(|plugin| {
         ui.filter.keeps(plugin)
            && matches_query(&plugin.name, plugin.header.description.as_deref(), &query)
      })
      .map(|plugin| card(b, plugin))
      .collect();
   let empty = if plugins.is_empty() {
      "Open Plugin Catalog to install plugins."
   } else {
      "No plugins match the current filters."
   };
   b.push_div(root, grid(b, "Plugins", cards, empty))
}

/// Shows Kerosene's plugins folder in the file manager. The opener waits for
/// its child, so it runs off Discord's UI thread.
pub(super) fn open_folder() {
   let Some(dir) = phoenix_runtime::state().map(phoenix_runtime::State::plugins_dir) else {
      return;
   };
   std::thread::spawn(move || crate::gpui_theme::open_dir(&dir));
}

/// The install buttons, the folder button and the bulk switches beside the
/// filter.
fn toolbar_actions(b: &Builder) -> RawDiv {
   let mut actions = b.h_row(6.0, false);
   actions = b.push_button(
      actions,
      "kerosene-toolbar-install-url",
      "+ URL",
      BtnVariant::Primary,
      BtnSize::Small,
      Action::OpenInstallUrl,
   );
   actions = b.push_button(
      actions,
      "kerosene-toolbar-install-file",
      "+ File",
      BtnVariant::Secondary,
      BtnSize::Small,
      Action::InstallFromFile,
   );
   actions = b.push_button(
      actions,
      "kerosene-plugins-folder",
      "Open Folder",
      BtnVariant::Secondary,
      BtnSize::Small,
      Action::OpenPluginsFolder,
   );

   actions = b.push_button(
      actions,
      "kerosene-bulk-enable",
      "Enable All",
      BtnVariant::Secondary,
      BtnSize::Small,
      Action::SetAllPlugins(true),
   );
   actions = b.push_button(
      actions,
      "kerosene-bulk-disable",
      "Disable All",
      BtnVariant::Secondary,
      BtnSize::Small,
      Action::SetAllPlugins(false),
   );
   actions
}

/// HSLA red for a plugin whose patch this Discord build lacks.
const BROKEN: [f32; 4] = [0.0, 0.85, 0.68, 1.0];

/// A plugin's card: its name, description and desktop support on the left,
/// the gear or info icon and its switch on the right.
fn card(b: &Builder, plugin: &PluginInfo) -> RawDiv {
   let mut desc = plugin.header.description.clone().unwrap_or_default();
   // The modal shows the whole error; a stack trace would stretch the card.
   if let Some(err) = plugin.state.error().and_then(|err| err.lines().next()) {
      if !desc.is_empty() {
         desc.push_str(" · ");
      }
      desc.push_str("Error: ");
      desc.push_str(err);
   }
   let broken = plugin.state.is_on() && !crate::holds::missing(&plugin.name).is_empty();
   let active = plugin.state.is_on();
   let badge = if broken {
      b.chip("Broken", BROKEN, 0.14)
   } else {
      b.compat_badge(DesktopCompat::of(&plugin.name, &plugin.header.platform))
   };
   let text = row_text(b, &plugin.name, &desc, active, broken, badge);

   let mut controls = b.h_row(8.0, false);
   let (svg, fallback) = if plugin.settings.is_empty() {
      (INFO_SVG, "i")
   } else {
      (GEAR_SVG, "\u{2699}")
   };
   if let Some(icon) = b.icon_button(svg, fallback, Action::OpenPlugin(plugin.name.clone())) {
      controls = b.push_div(controls, icon);
   }
   // A plugin this platform cannot run has nothing to switch.
   if plugin.state.supported() {
      controls = b.push_div(
         controls,
         b.switch_row(
            &format!("kerosene-plugin-{}", plugin.name),
            "",
            None,
            active,
            Action::TogglePlugin(plugin.name.clone()),
         ),
      );
   }
   list_row(b, text, controls)
}

/// A list row's name, optional inline badge, and quiet description.
pub(super) fn row_text(
   b: &Builder,
   name: &str,
   desc: &str,
   active: bool,
   _broken: bool,
   badge: Option<RawDiv>,
) -> RawDiv {
   let mut text = b.v_stack(3.0);
   let mut head = b.h_row(8.0, false);
   if let Some(title) = b.text_line_weighted(
      name,
      if active { b.theme.text } else { b.theme.muted },
      14.0,
      Some(600.0),
   ) {
      head = b.push_div(head, title);
      if let Some(badge) = badge {
         head = b.push_div(head, badge);
      }
      text = b.push_div(text, head);
      if !desc.is_empty()
         && let Some(line) = b.text_line(desc, b.theme.muted, 12.5)
      {
         text = b.push_div(text, line);
      }
   } else {
      text = b.push_div(text, b.text_block(name, desc));
   }
   text
}

/// Frosted glass single-column list container with 1px hairline row dividers.
pub(super) fn grid(b: &Builder, title: &str, rows_in: Vec<RawDiv>, empty: &str) -> RawDiv {
   let mut body = b.v_stack(10.0);
   let count = format!("{}", rows_in.len());
   body = b.push_div(body, b.section_header(title, Some(&count)));
   if rows_in.is_empty() {
      let mut message = b.card(4.0, 18.0, 12.0, 0.14);
      if let Some(line) = b.text_line(empty, b.theme.muted, 13.0) {
         message = b.push_div(message, line);
      }
      return b.push_div(body, message);
   }
   let mut list = b.v_stack(0.0);
   b.style_div(&mut list, |s| {
      s.length(s.at.size[0], W_FULL);
      s.lengths(&s.at.border_widths, gpui_px(1.0));
      s.lengths(&s.at.corner_radii, gpui_px(14.0));
      s.hsla(s.at.border_color, Theme::alpha(b.theme.text, 0.14));
      s.solid_background(b.theme.surface(0.055));
   });
   for (index, row) in rows_in.into_iter().enumerate() {
      if index > 0 {
         list = b.push_div(list, b.divider());
      }
      list = b.push_div(list, row);
   }
   b.push_div(body, list)
}

/// A full-width editorial list row: `body` on the left, `controls` on the right.
pub(super) fn list_row(b: &Builder, body: RawDiv, controls: RawDiv) -> RawDiv {
   const ALIGN_CENTER: u8 = 4;
   const JUSTIFY_SPACE_BETWEEN: u8 = 6;
   let mut row = chain(b.sym.div_flex, b.raw_div());
   b.style_div(&mut row, |s| {
      s.length(s.at.size[0], W_FULL);
      s.length(s.at.min_size[0], gpui_px(0.0));
      s.lengths(&s.at.gap, gpui_px(16.0));
      s.set(s.at.align_items, ALIGN_CENTER);
      s.set(s.at.justify_content, JUSTIFY_SPACE_BETWEEN);
      s.pad_xy(18.0, 13.0);
   });
   let mut body = body;
   b.style_div(&mut body, |s| {
      s.length(s.at.min_size[0], gpui_px(0.0));
      s.float(s.at.flex_shrink, 1.0);
   });
   row = b.push_div(row, body);
   let mut controls = controls;
   b.style_div(&mut controls, |s| s.float(s.at.flex_shrink, 0.0));
   b.push_div(row, controls)
}
