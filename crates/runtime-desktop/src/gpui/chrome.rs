//! Kerosene's palette, brand tokens, and layout metrics shared across every
//! settings tab.

use crate::mana_theme::{
   color_to_hsla,
   kerosene_palette,
};

/// Kerosene's GitHub repository and releases page.
pub(super) const REPO_URL: &str = "https://github.com/truevibecode/kerosene";
pub(super) const RELEASES_URL: &str = "https://github.com/truevibecode/kerosene/releases";

/// The widest the content column grows, in logical pixels.
pub(super) const CONTENT_WIDTH: f32 = 960.0;

/// Kerosene's signature ember accent in GPUI HSLA (`#f77226`).
pub(super) const EMBER: [f32; 4] = [0.068, 0.92, 0.56, 1.0];

/// Discord's live palette as GPUI `[h, s, l, a]` colors, read once per frame.
#[derive(Clone, Copy)]
pub(super) struct Theme {
   pub(super) text:     [f32; 4],
   pub(super) muted:    [f32; 4],
   pub(super) accent:   [f32; 4],
   pub(super) ember:    [f32; 4],
   pub(super) danger:   [f32; 4],
   pub(super) positive: [f32; 4],
   pub(super) border:   [f32; 4],
   pub(super) code:     [f32; 4],
}

impl Theme {
   /// The palette Discord paints with right now.
   pub(super) fn live() -> Self {
      let pal = kerosene_palette();
      Self {
         text:     color_to_hsla(pal.text, None),
         muted:    color_to_hsla(pal.text_muted, None),
         accent:   color_to_hsla(pal.accent, None),
         ember:    EMBER,
         danger:   color_to_hsla(pal.danger, None),
         positive: color_to_hsla(pal.positive, None),
         border:   color_to_hsla(pal.border, None),
         code:     color_to_hsla(pal.bg_code, None),
      }
   }

   /// `color` with only its alpha replaced.
   #[must_use]
   pub(super) const fn alpha(color: [f32; 4], alpha: f32) -> [f32; 4] {
      [color[0], color[1], color[2], alpha]
   }

   /// Subtle elevated surface fill that adapts to both dark and light Discord themes.
   #[must_use]
   pub(super) const fn surface(self, alpha: f32) -> [f32; 4] {
      Self::alpha(self.text, alpha)
   }
}
