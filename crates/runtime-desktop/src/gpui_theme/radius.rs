use std::sync::{
   OnceLock,
   atomic::{
      AtomicBool,
      Ordering,
   },
};

use phoenix_hook::image::Image;
use phoenix_sigs::locate::mana_theme::SceneDraw;

use crate::gpui_theme::geometry::{
   QUAD_SIZE,
   read4,
   repair_quad_partitions,
   scaled_radii,
   write4,
};

static SCENE: OnceLock<SceneDraw> = OnceLock::new();
/// Whether the renderer draw is hooked, so native libraries' draw callbacks
/// run.
pub static DRAW_HOOKED: AtomicBool = AtomicBool::new(false);
/// Liquid transparent glass across all Settings pages (enabled by default).
static SETTINGS_GLASS: AtomicBool = AtomicBool::new(true);

#[must_use]
pub fn settings_glass() -> bool {
   SETTINGS_GLASS.load(Ordering::Acquire)
}

pub fn set_settings_glass(on: bool) {
   SETTINGS_GLASS.store(on, Ordering::Release);
   crate::modal::force_redraw();
}

/// Tells native libraries a draw of `renderer` starts, and that it ended when
/// dropped.
#[cfg(any(x86_desktop, arm64_desktop))]
struct NativeDraw(usize);

#[cfg(any(x86_desktop, arm64_desktop))]
impl NativeDraw {
   fn enter(renderer: usize) -> Self {
      phoenix_runtime::native::draw(renderer, true);
      Self(renderer)
   }
}

#[cfg(any(x86_desktop, arm64_desktop))]
impl Drop for NativeDraw {
   fn drop(&mut self) {
      phoenix_runtime::native::draw(self.0, false);
   }
}

/// GPUI's `#[repr(C)]` shader structs, verified by `scene_draw`. Each
/// `(radii, bounds)` pair names a `[f32; 4]` corner radii field and the
/// `[x, y, w, h]` bounds that clamp it.
struct Layout {
   size:  usize,
   radii: &'static [(usize, usize)],
}

const QUAD: Layout = Layout {
   size:  QUAD_SIZE,
   radii: &[(128, 8)],
};
/// `corner_radii` clips the blurred extent at `bounds`, and
/// `shape_corner_radii` rounds the blurred silhouette at `shape_bounds`.
const SHADOW: Layout = Layout {
   size:  112,
   radii: &[(24, 8), (88, 72)],
};
const MAX_PRIMITIVES: usize = 65_536;

/// Restores every changed geometry field when `draw` returns (or unwinds),
/// so re-presenting the same `Scene` never compounds `--radius-scale`.
struct GeometryGuard {
   saved: Vec<(*mut u8, [f32; 4])>,
}

impl Drop for GeometryGuard {
   fn drop(&mut self) {
      for &(at, orig) in &self.saved {
         // SAFETY: `at` was validated as a live geometry field inside one of
         // the scene's primitive lists for the duration of `draw`.
         unsafe {
            write4(std::slice::from_raw_parts_mut(at, 16), 0, orig);
         }
      }
   }
}

/// Reads a `Vec` in `scene` as `(cap, ptr, len)` with checked address
/// arithmetic.
///
/// # Safety
///
/// `scene + at` must point to a live `Vec` (`cap`, `ptr`, `len`).
const unsafe fn vec_at(scene: usize, at: usize) -> Option<(usize, usize, usize)> {
   let Some(addr) = scene.checked_add(at) else {
      return None;
   };
   if addr == 0 || !addr.is_multiple_of(std::mem::align_of::<usize>()) {
      return None;
   }
   // SAFETY: forwarded from the caller; Rust `Vec` layout is `cap`, `ptr`,
   // `len`.
   unsafe {
      let words = addr as *const usize;
      Some((words.read(), words.add(1).read(), words.add(2).read()))
   }
}

/// Repairs split quads and scales primitive radii in the `Vec` at `scene + at`,
/// recording original geometry fields in `saved`.
///
/// # Safety
///
/// `scene + at` must be a live `Vec` of `layout` primitives not accessed
/// concurrently.
unsafe fn scale_list(
   scene: usize,
   at: usize,
   layout: &Layout,
   scale: f32,
   saved: &mut Vec<(*mut u8, [f32; 4])>,
) -> Option<()> {
   // SAFETY: forwarded from the caller.
   let (cap, ptr, len) = unsafe { vec_at(scene, at)? };
   if ptr == 0
      || len > cap
      || len > MAX_PRIMITIVES
      || !ptr.is_multiple_of(std::mem::align_of::<f32>())
   {
      return None;
   }
   let byte_len = len.checked_mul(layout.size)?;
   // Rollback uses the original allocation pointer, which outlives the
   // temporary mutable borrows used to update masks and radii.
   let base = ptr as *mut u8;
   let mut save = |offset, original| saved.push((base.wrapping_add(offset), original));
   // SAFETY: `ptr` holds `len` live primitives of `layout.size` bytes.
   let items = unsafe { std::slice::from_raw_parts_mut(base, byte_len) };
   if layout.size == QUAD_SIZE && scale > 1.0 {
      repair_quad_partitions(items, scale, &mut save);
   }
   for (index, item) in items.chunks_exact_mut(layout.size).enumerate() {
      for &(radii, bounds) in layout.radii {
         let orig = read4(item, radii);
         let scaled = scaled_radii(read4(item, bounds), orig, scale);
         if scaled.map(f32::to_bits) != orig.map(f32::to_bits) {
            save(index * layout.size + radii, orig);
            write4(item, radii, scaled);
         }
      }
   }
   Some(())
}

/// Turns opaque Settings-layer surface quads into see-through liquid glass
/// over the live Discord workspace behind them, recording every modified
/// `[f32; 4]` in `saved` so [`GeometryGuard`] restores them when `draw` exits.
///
/// # Safety
///
/// `scene + at` must be a live `Vec<Quad>` not accessed concurrently.
unsafe fn apply_settings_glass(
   scene: usize,
   at: usize,
   saved: &mut Vec<(*mut u8, [f32; 4])>,
) -> Option<()> {
   // SAFETY: forwarded from caller.
   let (cap, ptr, len) = unsafe { vec_at(scene, at)? };
   if ptr == 0
      || len < 8
      || len > cap
      || len > MAX_PRIMITIVES
      || !ptr.is_multiple_of(std::mem::align_of::<f32>())
   {
      return None;
   }
   let byte_len = len.checked_mul(QUAD_SIZE)?;
   let base = ptr as *mut u8;
   // SAFETY: `ptr` holds `len` live `Quad`s of `QUAD_SIZE` bytes.
   let items = unsafe { std::slice::from_raw_parts_mut(base, byte_len) };

   // Pass 1: find viewport size and detect the Settings overlay's root quad
   // (a second opaque full-viewport quad drawn above the Workspace root).
   let mut max_w = 0.0_f32;
   let mut max_h = 0.0_f32;
   for q in items.chunks_exact(QUAD_SIZE) {
      let [_, _, w, h] = read4(q, 8);
      if w.is_finite() && h.is_finite() {
         max_w = max_w.max(w);
         max_h = max_h.max(h);
      }
   }
   if max_w < 300.0 || max_h < 200.0 {
      return None;
   }
   let full_w = max_w * 0.85;
   let full_h = max_h * 0.85;

   let quad_alpha = |q: &[u8]| -> f32 {
      match u32::from_le_bytes([q[40], q[41], q[42], q[43]]) {
         0 | 2 | 3 => read4(q, 48)[3],
         1 => read4(q, 68)[3].max(read4(q, 88)[3]),
         _ => 0.0,
      }
   };

   let mut first_root: Option<u32> = None;
   let mut settings_root: Option<u32> = None;
   for q in items.chunks_exact(QUAD_SIZE) {
      let [_, _, w, h] = read4(q, 8);
      if w < full_w || h < full_h || quad_alpha(q) < 0.92 {
         continue;
      }
      let order = u32::from_le_bytes([q[0], q[1], q[2], q[3]]);
      match first_root {
         None => first_root = Some(order),
         Some(first) if order > first.saturating_add(4) => {
            settings_root = Some(settings_root.map_or(order, |cur| cur.min(order)));
         },
         _ => {},
      }
   }
   let root_order = settings_root?;

   // Pass 2: convert opaque surface quads inside the Settings layer to liquid
   // transparent glass while leaving text, icons, buttons, and switches crisp.
   for (index, q) in items.chunks_exact_mut(QUAD_SIZE).enumerate() {
      let order = u32::from_le_bytes([q[0], q[1], q[2], q[3]]);
      if order < root_order {
         continue;
      }
      let [_, _, w, h] = read4(q, 8);
      if !w.is_finite() || !h.is_finite() || w < 140.0 || h < 44.0 {
         continue;
      }
      let is_full = w >= full_w && h >= full_h;
      let is_pane = w >= 200.0 && h >= 200.0;
      let target_alpha = if is_full {
         0.52
      } else if is_pane {
         0.38
      } else {
         0.44
      };

      let tag = u32::from_le_bytes([q[40], q[41], q[42], q[43]]);
      let color_offsets: &[usize] = match tag {
         0 | 2 | 3 => &[48],
         1 => &[68, 88],
         _ => &[],
      };
      let mut glassed = false;
      for &off in color_offsets {
         let c = read4(q, off);
         // Only glass neutral surface backgrounds (low saturation, opaque/near-opaque).
         if c[3] >= 0.80 && c[1] <= 0.28 {
            let mut next = c;
            if is_full && c[2] < 0.5 {
               // Slightly deepen dark full-screen glass backdrop for crisp contrast.
               next[2] = (c[2] * 0.65).min(0.08);
            }
            next[3] = target_alpha;
            saved.push((base.wrapping_add(index * QUAD_SIZE + off), c));
            write4(q, off, next);
            glassed = true;
         }
      }

      // Add a subtle specular glass rim on bordered cards/panels inside Settings.
      if glassed && !is_full {
         let bw = read4(q, 144);
         if bw.iter().any(|&v| v > 0.0) {
            let bc = read4(q, 112);
            let light_bg = read4(q, 48)[2] > 0.5;
            let rim = if light_bg {
               [0.0, 0.0, 0.0, 0.14]
            } else {
               [0.0, 0.0, 1.0, 0.16]
            };
            saved.push((base.wrapping_add(index * QUAD_SIZE + 112), bc));
            write4(q, 112, rim);
         }
      }
   }
   Some(())
}

/// Applies `--radius-scale` and liquid-glass Settings translucency in `scene`,
/// returning a [`GeometryGuard`] that restores all original values on drop.
///
/// # Safety
///
/// `scene` must be a live `&gpui::Scene` pointer not accessed concurrently.
unsafe fn scale_scene_radii(scene: usize) -> Option<GeometryGuard> {
   let scale = crate::mana_theme::radius_scale()
      .filter(|&s| s.is_finite() && (s - 1.0).abs() > 0.001);
   let glass = settings_glass();
   if scale.is_none() && !glass {
      return None;
   }
   let found = SCENE.get()?;
   if scene == 0 {
      return None;
   }
   let mut guard = GeometryGuard { saved: Vec::new() };
   // A panic must not unwind into the renderer.
   std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
      // SAFETY: `scene` is live for the duration of `draw`, and both
      // offsets were decoded from the renderer binary.
      unsafe {
         if let Some(scale) = scale {
            scale_list(scene, found.quads, &QUAD, scale, &mut guard.saved);
            if let Some(shadows) = found.shadows {
               scale_list(scene, shadows, &SHADOW, scale, &mut guard.saved);
            }
         }
         if glass {
            apply_settings_glass(scene, found.quads, &mut guard.saved);
         }
      }
   }))
   .ok()?;
   (!guard.saved.is_empty()).then_some(guard)
}

/// Linux `WgpuRenderer::draw` takes six integer registers (`rdi..r9` or
/// `x0..x5`) and returns a 16-byte `Result` in `(rax, rdx)` or `(x0, x1)`.
#[cfg(all(any(x86_desktop, arm64_desktop), target_os = "linux"))]
mod abi {
   use std::sync::OnceLock;

   #[repr(C)]
   pub struct DrawRet(usize, usize);

   pub type DrawFn = unsafe extern "C" fn(usize, usize, usize, usize, usize, usize) -> DrawRet;

   static ORIG_DRAW: OnceLock<DrawFn> = OnceLock::new();

   pub fn set_orig(trampoline: usize) {
      // SAFETY: `trampoline` runs `WgpuRenderer::draw`'s displaced prologue.
      let orig = unsafe { std::mem::transmute::<usize, DrawFn>(trampoline) };
      let _ = ORIG_DRAW.set(orig);
   }

   pub unsafe extern "C" fn draw_detour(
      a0: usize,
      a1: usize,
      a2: usize,
      a3: usize,
      a4: usize,
      a5: usize,
   ) -> DrawRet {
      let Some(orig) = ORIG_DRAW.get().copied() else {
         return DrawRet(0, 0);
      };
      // SAFETY: `a1` (`rsi` or `x1`) is `&Scene`; `_guard` restores radii on
      // exit.
      let _guard = unsafe { super::scale_scene_radii(a1) };
      let _draw = super::NativeDraw::enter(a0);
      // SAFETY: forwarding all six register arguments to `orig`.
      unsafe { orig(a0, a1, a2, a3, a4, a5) }
   }
}

/// Windows `DirectXRenderer::draw` takes `(rcx, rdx, r8d)` or `(x0, x1, w2)`
/// and returns a pointer-sized `Result` in `rax` or `x0`.
#[cfg(windows)]
mod abi {
   use std::sync::OnceLock;

   pub type DrawFn = unsafe extern "C" fn(usize, usize, usize, usize) -> usize;

   static ORIG_DRAW: OnceLock<DrawFn> = OnceLock::new();

   pub fn set_orig(trampoline: usize) {
      // SAFETY: `trampoline` runs `DirectXRenderer::draw`'s displaced prologue.
      let orig = unsafe { std::mem::transmute::<usize, DrawFn>(trampoline) };
      let _ = ORIG_DRAW.set(orig);
   }

   pub unsafe extern "C" fn draw_detour(a0: usize, a1: usize, a2: usize, a3: usize) -> usize {
      let Some(orig) = ORIG_DRAW.get().copied() else {
         return 0;
      };
      // SAFETY: `a1` (`rdx`) is `&Scene`; `_guard` restores radii on exit.
      let _guard = unsafe { super::scale_scene_radii(a1) };
      let _draw = super::NativeDraw::enter(a0);
      // SAFETY: forwarding Win64 register arguments to `orig`.
      unsafe { orig(a0, a1, a2, a3) }
   }
}

/// macOS `MetalRenderer::draw(&mut self, scene: &Scene)` takes `(x0, x1)`
/// or `(rdi, rsi)` and returns `()`.
#[cfg(target_os = "macos")]
mod abi {
   use std::sync::OnceLock;

   pub type DrawFn = unsafe extern "C" fn(usize, usize);

   static ORIG_DRAW: OnceLock<DrawFn> = OnceLock::new();

   pub fn set_orig(trampoline: usize) {
      // SAFETY: `trampoline` runs `MetalRenderer::draw`'s displaced prologue.
      let orig = unsafe { std::mem::transmute::<usize, DrawFn>(trampoline) };
      let _ = ORIG_DRAW.set(orig);
   }

   pub unsafe extern "C" fn draw_detour(a0: usize, a1: usize) {
      let Some(orig) = ORIG_DRAW.get().copied() else {
         return;
      };
      // SAFETY: `a1` is `&Scene`; `_guard` restores radii on exit.
      let _guard = unsafe { super::scale_scene_radii(a1) };
      let _draw = super::NativeDraw::enter(a0);
      // SAFETY: forwarding `(renderer, scene)` to `orig`.
      unsafe { orig(a0, a1) };
   }
}

#[cfg(any(x86_desktop, arm64_desktop))]
pub(super) fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = match crate::located::SCENE_DRAW.get(ix) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("desktop themes: radius hook disabled: {err}");
         return;
      },
   };
   // Publish `SCENE` before activating the hook.
   let _ = SCENE.set(found);
   // SAFETY: runs during `prepare` before Discord's render thread exists.
   match unsafe { image.hook_entry(found.draw, abi::draw_detour as *const () as usize) } {
      Ok(trampoline) => {
         abi::set_orig(trampoline);
         DRAW_HOOKED.store(true, std::sync::atomic::Ordering::Release);
         log::info!(
            "desktop themes: hooked renderer draw @ {:#x} for --radius-scale (quads +{:#x})",
            found.draw,
            found.quads
         );
      },
      Err(err) => log::warn!("desktop themes: hooking renderer draw: {err}"),
   }
}

#[cfg(not(any(x86_desktop, arm64_desktop)))]
pub(super) fn install(_image: &Image<'static>, _ix: &crate::located::LazyIndex<'_>) {}

#[cfg(test)]
mod tests {
   use crate::gpui_theme::{
      geometry::{
         read4,
         write4,
      },
      radius::{
         GeometryGuard,
         QUAD,
         scale_list,
      },
   };

   #[repr(align(4))]
   #[derive(Clone, Debug, PartialEq)]
   struct Quad([u8; 160]);

   const BOUNDS: [f32; 4] = [906.0, 244.0, 137.0, 32.0];

   // GPUI's fill masks for the General & Updates tab at its native 8px radius.
   const FILL: [([f32; 4], f32); 5] = [
      ([913.180_36, 245.209_69, 122.639_22, 29.580_627], 0.0),
      ([906.0, 244.0, 137.0, 1.209_686_3], 8.0),
      ([906.0, 274.790_3, 137.0, 1.209_686_3], 8.0),
      ([906.0, 245.209_69, 7.180_359, 29.580_627], 8.0),
      ([1_035.819_6, 245.209_69, 7.180_42, 29.580_627], 8.0),
   ];

   fn piece(mask: [f32; 4], radius: f32) -> Quad {
      let mut quad = Quad([0; 160]);
      quad.0[..4].copy_from_slice(&6_u32.to_le_bytes());
      write4(&mut quad.0, 8, BOUNDS);
      write4(&mut quad.0, 24, mask);
      write4(&mut quad.0, 128, [radius; 4]);
      quad
   }

   fn draw(quads: &mut [Quad], scale: f32, inspect: impl FnOnce(&[Quad])) {
      let original = quads.to_vec();
      let header = [quads.len(), quads.as_mut_ptr() as usize, quads.len()];
      let mut guard = GeometryGuard { saved: Vec::new() };
      // SAFETY: the header describes aligned 160-byte quads that stay live
      // through guard drop.
      unsafe { scale_list(header.as_ptr() as usize, 0, &QUAD, scale, &mut guard.saved) }.unwrap();
      for (quad, before) in quads.iter().zip(&original) {
         assert_eq!(quad.0[..24], before.0[..24]);
         assert_eq!(quad.0[40..128], before.0[40..128]);
         assert_eq!(quad.0[144..], before.0[144..]);
      }
      inspect(quads);
      drop(guard);
      assert_eq!(quads, original);
   }

   #[test]
   fn doubled_tab_radius_cuts_the_corner_out_of_the_fill() {
      let mut quads = FILL.map(|(mask, radius)| {
         let mut quad = piece(mask, radius);
         write4(&mut quad.0, 48, [0.0, 0.0, 1.0, 1.0]);
         quad
      });
      draw(&mut quads, 2.0, |quads| {
         let fills_pixel = |px: f32, py: f32| {
            quads.iter().any(|quad| {
               let [left, top, width, height] = read4(&quad.0, 24);
               let radius = read4(&quad.0, 128)[0];
               (left..left + width).contains(&(px + BOUNDS[0]))
                  && (top..top + height).contains(&(py + BOUNDS[1]))
                  && (radius - px).max(0.0).hypot((radius - py).max(0.0)) <= radius
            })
         };
         assert!(
            !fills_pixel(7.5, 1.5),
            "square of fill outside the themed corner"
         );
         assert!(
            fills_pixel(12.5, 1.5),
            "missing fill inside the themed corner"
         );
      });
   }
}
