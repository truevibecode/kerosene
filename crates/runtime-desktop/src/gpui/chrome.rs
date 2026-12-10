//! Kerosene's monochrome palette and layout metrics shared across every
//! settings tab.

use crate::mana_theme::{
   color_to_hsla,
   kerosene_palette,
};

/// Kerosene's GitHub repository and releases page.
pub(super) const REPO_URL: &str = "https://github.com/truevibecode/kerosene";
pub(super) const RELEASES_URL: &str = "https://github.com/truevibecode/kerosene/releases";

/// Focused single-column content width in logical pixels.
pub(super) const CONTENT_WIDTH: f32 = 860.0;

/// Monochrome palette derived from the live theme, read once per frame.
#[derive(Clone, Copy)]
pub(super) struct Theme {
   pub(super) text:     [f32; 4],
   pub(super) muted:    [f32; 4],
   pub(super) accent:   [f32; 4],
   pub(super) danger:   [f32; 4],
   pub(super) positive: [f32; 4],
   pub(super) border:   [f32; 4],
   pub(super) code:     [f32; 4],
}

impl Theme {
   /// The palette Discord paints with right now, desaturated to clean B&W
   /// neutrals for chrome and borders.
   pub(super) fn live() -> Self {
      let pal = kerosene_palette();
      let text = color_to_hsla(pal.text, None);
      let muted = color_to_hsla(pal.text_muted, None);
      let border = color_to_hsla(pal.border, None);
      let code = color_to_hsla(pal.bg_code, None);
      Self {
         // Strip hue/saturation so chrome, menus, and borders stay pure B&W.
         text:     [0.0, 0.0, text[2], 1.0],
         muted:    [0.0, 0.0, muted[2], 0.72],
         accent:   [0.0, 0.0, text[2], 0.90],
         danger:   color_to_hsla(pal.danger, None),
         positive: [0.0, 0.0, text[2], 0.92],
         border:   [0.0, 0.0, border[2], 1.0],
         code:     [0.0, 0.0, code[2], 1.0],
      }
   }

   /// `color` with only its alpha replaced.
   #[must_use]
   pub(super) const fn alpha(color: [f32; 4], alpha: f32) -> [f32; 4] {
      [color[0], color[1], color[2], alpha]
   }

   /// Faint neutral lift that works on both dark and light backgrounds.
   #[must_use]
   pub(super) const fn surface(self, alpha: f32) -> [f32; 4] {
      Self::alpha(self.text, alpha)
   }
}
